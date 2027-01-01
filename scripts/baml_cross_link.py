"""The 3 hosts x 6 targets cross-link matrix behind baml-verify-native-release.

Three phases, one JSON file each, so CI can spread them over machines:

    build    on a host with no compiler, linker or SDK: `baml build --target`
             for every target -> cross-link-build.json beside the binaries
    run      on the target platform: execute what each host built and check the
             output -> cross-link-run-<target>.json
    summary  join both -> one result per pair and a Markdown table

A pair passes only when both programs were built on a clean host AND ran
correctly in every environment in RUN_ENVIRONMENTS. A pair that only linked is
`not_executed` and is never counted.
"""

import hashlib
import json
import os
import platform
import re
import shutil
import struct
import subprocess
import tarfile
import time
import zipfile
from pathlib import Path

FIXTURES = Path(__file__).resolve().parent / "cross_link_fixtures"

HOSTS = {
    "macos": "aarch64-apple-darwin",
    "linux": "x86_64-unknown-linux-gnu",
    "windows": "x86_64-pc-windows-msvc",
}

TARGETS = [
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "x86_64-pc-windows-msvc",
    "aarch64-pc-windows-msvc",
]

# Where a target's binaries must run. Linux names are container images: the
# release archives are built against glibc 2.17 (x86_64) and 2.28 (arm64), so
# those are the oldest supported systems. "native" is the machine itself.
RUN_ENVIRONMENTS = {
    "aarch64-apple-darwin": ["native"],
    "x86_64-apple-darwin": ["native"],
    "x86_64-unknown-linux-gnu": ["centos:7", "ubuntu:26.04"],
    "aarch64-unknown-linux-gnu": ["almalinux:8", "ubuntu:26.04"],
    "x86_64-pc-windows-msvc": ["native"],
    "aarch64-pc-windows-msvc": ["native"],
}

HTTPS_URL = "https://pkg.boundaryml.com/manifest/v1/wrapper.json"

PURE_OUTPUT = ["pure=ok name=matrix a:42 b:rejected(-7) half=3.5"]
STDLIB_CHECKS = ["fs=ok", "process=ok", "time=ok", "random=ok", "https=ok"]
PROGRAMS = ["pure", "stdlib"]

# Worst last: a pair takes the worst status of its programs.
STATUSES = ["pass", "install_failed", "run_failed", "not_executed", "build_failed", "not_clean", "missing"]

LABELS = {
    "pass": "pass",
    "install_failed": "**install failed**",
    "run_failed": "**ran, failed**",
    "not_executed": "**linked only**",
    "build_failed": "**build failed**",
    "not_clean": "**host not clean**",
    "missing": "**no result**",
}

# Programs that would let a host borrow a linker or an SDK.
FORBIDDEN_TOOLS = [
    "cc", "c++", "gcc", "g++", "clang", "clang++", "clang-cl", "cl", "zig",
    "ld", "ld.lld", "ld64.lld", "lld", "lld-link", "rust-lld", "ar",
    "rustc", "cargo", "rustup", "xcrun", "xcodebuild", "vswhere",
]  # fmt: skip
# Elsewhere `link` is the coreutils command that makes hard links.
FORBIDDEN_WINDOWS_TOOLS = ["link", "lib"]

HIDDEN_SUFFIX = ".hidden-by-baml-verify"

LINK_INPUT = re.compile(r"(\.(o|obj|a|lib|tbd)|/lib[^/]*\.so)$")


def expected_output(program: str, target: str) -> list:
    return PURE_OUTPUT if program == "pure" else [f"target={target}", *STDLIB_CHECKS]


def program_args(program: str, directory: str, url: str = HTTPS_URL) -> list:
    if program == "pure":
        return ["--name", "matrix"]
    return ["--dir", directory, "--url", url]


def binary_name(program: str, target: str) -> str:
    return program + (".exe" if "windows" in target else "")


def binary_target(data: bytes) -> str:
    """The target triple an executable's own headers claim, or what they are."""
    if data[:4] == b"\x7fELF" and len(data) > 20:
        arch = {0x3E: "x86_64", 0xB7: "aarch64"}.get(struct.unpack_from("<H", data, 18)[0], "unknown")
        loader = {"x86_64": b"/ld-linux-x86-64.so.2\0", "aarch64": b"/ld-linux-aarch64.so.1\0"}.get(arch)
        return f"{arch}-unknown-linux-{'gnu' if loader and loader in data else 'other'}"
    if data[:4] == b"\xcf\xfa\xed\xfe" and len(data) > 8:
        arch = {0x01000007: "x86_64", 0x0100000C: "aarch64"}.get(struct.unpack_from("<I", data, 4)[0], "unknown")
        return f"{arch}-apple-darwin"
    if data[:2] == b"MZ" and len(data) > 0x40:
        header = struct.unpack_from("<I", data, 0x3C)[0]
        if data[header : header + 4] == b"PE\0\0":
            arch = {0x8664: "x86_64", 0xAA64: "aarch64"}.get(struct.unpack_from("<H", data, header + 4)[0], "unknown")
            return f"{arch}-pc-windows-msvc"
    return "not a known executable"


def redistributables(data: bytes) -> list:
    """Visual C++ runtime DLLs a Windows binary names: they are not part of
    Windows, so the binary fails to start on a machine without them."""
    found = re.findall(rb"(?i)\b((?:vcruntime|msvcp)\d+[a-z0-9_]*\.dll)", data)
    return sorted({name.decode().upper() for name in found})


def machine_arch() -> str:
    if os.name == "nt":
        # An emulated x64 Python on Windows arm64 sees AMD64 in its environment.
        import winreg

        path = r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment"
        with winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, path) as key:
            name = winreg.QueryValueEx(key, "PROCESSOR_ARCHITECTURE")[0]
    else:
        name = platform.machine()
    return {"amd64": "x86_64", "arm64": "aarch64"}.get(name.lower(), name.lower())


# --- a clean host ---------------------------------------------------------


def toolchain_locations() -> list:
    user = Path.home()
    rust = [user / ".cargo", user / ".rustup"]
    system = platform.system()
    if system == "Darwin":
        return [*sorted(Path("/Applications").glob("Xcode*.app")), Path("/Library/Developer/CommandLineTools"), *rust]
    if system == "Windows":
        drive = Path("C:/")
        return [
            drive / "Program Files" / "Microsoft Visual Studio",
            drive / "Program Files (x86)" / "Microsoft Visual Studio",
            drive / "Program Files (x86)" / "Windows Kits",
            drive / "Program Files" / "LLVM",
            drive / "Strawberry",
            drive / "msys64",
            drive / "mingw64",
            drive / "mingw32",
            *rust,
        ]
    return rust


def hide_toolchains() -> list:
    """Rename every compiler and SDK on this machine out of reach. Only for
    disposable CI machines: nothing puts them back."""
    hidden = []
    for location in toolchain_locations():
        if not location.exists() and not location.is_symlink():
            continue
        away = location.with_name(location.name + HIDDEN_SUFFIX)
        if os.name == "nt":
            for attempt in range(5):
                try:
                    location.rename(away)
                    break
                except OSError as error:
                    print(f"cannot rename {location} yet: {error}", flush=True)
                    time.sleep(3)
        else:
            subprocess.run(["sudo", "-n", "mv", str(location), str(away)], check=True)
        if location.exists():
            raise SystemExit(f"could not hide {location}")
        print(f"hid {location}", flush=True)
        hidden.append(str(location))
    return hidden


def clean_host_env(work: Path, home: Path, settings: dict) -> dict:
    """An environment built from nothing, so no CC, LIB, SDKROOT,
    DEVELOPER_DIR or PATH entry of the machine reaches the build."""
    user = work / "user-home"
    temp = work / "tmp"
    user.mkdir(exist_ok=True)
    temp.mkdir(exist_ok=True)
    if os.name == "nt":
        keep = [
            "SystemRoot", "SystemDrive", "windir", "ComSpec", "PATHEXT", "ProgramData", "ProgramFiles",
            "ProgramFiles(x86)", "ProgramW6432", "PROCESSOR_ARCHITECTURE", "NUMBER_OF_PROCESSORS", "OS",
        ]  # fmt: skip
        env = {name: os.environ[name] for name in keep if name in os.environ}
        system = Path(os.environ["SystemRoot"])
        path = [home / "bin", system / "System32", system, system / "System32" / "WindowsPowerShell" / "v1.0"]
        env.update(
            {
                "USERPROFILE": str(user),
                "LOCALAPPDATA": str(user / "AppData" / "Local"),
                "APPDATA": str(user / "AppData" / "Roaming"),
                "TEMP": str(temp),
                "TMP": str(temp),
            }
        )
        for name in ("LOCALAPPDATA", "APPDATA"):
            Path(env[name]).mkdir(parents=True, exist_ok=True)
    else:
        path = [home / "bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"]
        env = {"HOME": str(user), "TMPDIR": str(temp), "LANG": "C.UTF-8"}
    env["PATH"] = os.pathsep.join(str(p) for p in path)
    env.update(settings)
    return env


def unpack_toolchain(archive: Path, home: Path, version: str, env: dict) -> Path:
    """Put the toolchain where the installer would, without the wrapper."""
    shutil.rmtree(home, ignore_errors=True)
    root = home / "toolchains" / version
    root.mkdir(parents=True)
    if archive.suffix == ".zip":
        with zipfile.ZipFile(archive) as source:
            source.extractall(root)
    else:
        with tarfile.open(archive) as source:
            source.extractall(root, filter="data")
    env["BAML_CLI_ALLOW_DIRECT"] = "1"
    return root / "bin" / ("baml-cli.exe" if os.name == "nt" else "baml-cli")


def reachable_tools(env: dict) -> dict:
    """Each forbidden tool on PATH that works. macOS keeps stubs such as
    /usr/bin/cc that only forward to Xcode, so there a tool counts when it can
    still find a compiler."""
    found = {}
    for tool in FORBIDDEN_TOOLS + (FORBIDDEN_WINDOWS_TOOLS if os.name == "nt" else []):
        path = shutil.which(tool, path=env["PATH"])
        if not path:
            continue
        if platform.system() == "Darwin":
            probe = subprocess.run([path, "--version"], env=env, capture_output=True, text=True, timeout=120)
            if probe.returncode != 0 and "xcode-select" in probe.stdout + probe.stderr:
                continue
        found[tool] = path
    return found


# --- watching what a build starts and reads -------------------------------


def parse_strace(text: str) -> dict:
    """Programs started, programs looked for and not found, and link inputs
    opened, from `strace -f -e trace=execve,execveat,open,openat`."""
    trace = {"executed": set(), "attempted": set(), "opened": set()}
    pending = {}

    def record(call, path, failed):
        if call.startswith("exec"):
            trace["attempted" if failed else "executed"].add(path)
        elif not failed and LINK_INPUT.search(path):
            trace["opened"].add(path)

    for line in text.splitlines():
        pid, _, rest = line.partition(" ")
        rest = rest.strip()
        resumed = re.match(r"<\.\.\. (\w+) resumed>", rest)
        if resumed:
            started = pending.pop((pid, resumed.group(1)), None)
            if started:
                record(resumed.group(1), started, " = -1 " in rest)
            continue
        call = re.match(r'(execve|execveat|open|openat)\((?:\w+, )?"((?:[^"\\]|\\.)*)"', rest)
        if not call:
            continue
        if rest.endswith("<unfinished ...>"):
            pending[(pid, call.group(1))] = call.group(2)
        else:
            record(call.group(1), call.group(2), " = -1 " in rest)
    # A call that never came back is held against the build.
    for (_, call), path in pending.items():
        record(call, path, False)
    return {name: sorted(paths) for name, paths in trace.items()}


def descendants(events: list, root: int) -> list:
    """Every program started below process `root`, from Windows process
    creation events in the order they happened."""
    family = {root}
    programs = set()
    for event in events:
        if event["parent"] in family:
            family.add(event["pid"])
            programs.add(event["program"])
        elif event["pid"] == root:
            programs.add(event["program"])
    return sorted(programs)


def outside(paths: list, allowed: list) -> list:
    """The absolute paths that are under none of the allowed directories."""

    def normal(path):
        path = str(path).replace("\\", "/")
        return path.lower() if os.name == "nt" else path

    roots = [normal(root).rstrip("/") + "/" for root in allowed]
    strays = []
    for path in paths:
        name = normal(path)
        if name.endswith("/windows/system32/conhost.exe"):  # Windows starts it for any console program.
            continue
        absolute = name.startswith("/") or name[1:2] == ":"
        if absolute and not any(name.startswith(root) for root in roots):
            strays.append(path)
    return strays


def dos_devices() -> dict:
    """The kernel's name for each Windows drive, such as \\Device\\HarddiskVolume5 for D:."""
    import ctypes

    devices = {}
    name = ctypes.create_unicode_buffer(1024)
    for letter in "ABCDEFGHIJKLMNOPQRSTUVWXYZ":
        if ctypes.windll.kernel32.QueryDosDeviceW(f"{letter}:", name, len(name)):
            devices[name.value] = f"{letter}:"
    return devices


def drive_path(path: str, devices: dict) -> str:
    """Process creation events name some programs by device instead of drive."""
    for device, drive in devices.items():
        if path.lower().startswith(device.lower() + "\\"):
            return drive + path[len(device) :]
    return path


class LinuxWatch:
    method = "strace: every program started and every link input opened"

    def __init__(self, work, toolchain, env):
        self.log = work / "strace.log"
        self.env = env

    def run(self, command, cwd, timeout):
        self.log.unlink(missing_ok=True)
        calls = "trace=execve,execveat,open,openat"
        traced = ["strace", "-f", "-qq", "-s", "4096", "-e", "signal=none", "-e", calls, "-o", self.log, *command]
        result = capture(traced, cwd, self.env, timeout)
        return result, parse_strace(self.log.read_text(errors="replace"))

    def sees_strays(self, cwd):
        _, trace = self.run(["/bin/sh", "-c", "exit 0"], cwd, 60)
        return any(path.endswith("/sh") for path in trace["executed"])


class MacWatch:
    method = "sandbox-exec: the kernel refuses to start any program outside BAML_HOME and to read Xcode or SDK files"

    def __init__(self, work, toolchain, env):
        self.env = env
        self.profile = (
            "(version 1)(allow default)"
            f"(deny process-exec*)(allow process-exec* (subpath {json.dumps(str(toolchain))}))"
            '(deny file-read* (subpath "/Applications") (subpath "/Library/Developer"))'
        )

    def run(self, command, cwd, timeout):
        result = capture(["/usr/bin/sandbox-exec", "-p", self.profile, *command], cwd, self.env, timeout)
        return result, {"executed": [], "attempted": [], "opened": []}

    def sees_strays(self, cwd):
        result, _ = self.run(["/usr/bin/true"], cwd, 60)
        return result["exit"] != 0 and "not permitted" in result["output"]


class WindowsWatch:
    method = "Security event 4688: every program started below the build"

    def __init__(self, work, toolchain, env):
        self.env = env
        # The subcategory GUID, because its name is translated.
        enable = ["auditpol", "/set", "/subcategory:{0CCE922B-69AE-11D9-BED3-505054503030}", "/success:enable"]
        subprocess.run(enable, check=True, capture_output=True)
        self.drives = dos_devices()

    def events(self, since):
        script = (
            "$ErrorActionPreference='Stop';"
            f"$since=[DateTimeOffset]::FromUnixTimeMilliseconds({since}).LocalDateTime;"
            "try{$all=Get-WinEvent -FilterHashtable @{LogName='Security';Id=4688;StartTime=$since} -Oldest}"
            "catch{if($_.FullyQualifiedErrorId -notlike 'NoMatchingEventsFound*'){throw};$all=@()};"
            "ConvertTo-Json -Compress @($all | ForEach-Object { $d=@{};"
            "([xml]$_.ToXml()).Event.EventData.Data | ForEach-Object { $d[$_.Name]=$_.'#text' };"
            "@{pid=$d.NewProcessId;parent=$d.ProcessId;program=$d.NewProcessName} })"
        )
        shell = ["powershell", "-NoProfile", "-NonInteractive", "-Command", script]
        done = subprocess.run(shell, capture_output=True, text=True, timeout=300)
        if done.returncode != 0:
            raise SystemExit(f"cannot read process creation events: {done.stderr}")
        events = json.loads(done.stdout or "[]")
        return [
            {
                "pid": int(e["pid"], 16),
                "parent": int(e["parent"], 16),
                "program": drive_path(e["program"], self.drives),
            }
            for e in events
        ]

    def run(self, command, cwd, timeout):
        since = int(time.time() * 1000) - 1000
        result = capture(command, cwd, self.env, timeout)
        # Events are written late: wait for one from a program started after the build.
        marker = subprocess.Popen(["cmd", "/c", "exit"])
        marker.wait()
        for _ in range(20):
            events = self.events(since)
            if any(event["pid"] == marker.pid for event in events):
                executed = descendants(events, result["pid"])
                if not executed:
                    raise SystemExit("the build left no process creation event")
                return result, {"executed": executed, "attempted": [], "opened": []}
            time.sleep(1)
        raise SystemExit("process creation events never arrived")

    def sees_strays(self, cwd):
        _, trace = self.run(["cmd", "/c", "where", "cmd"], cwd, 60)
        return any(path.lower().endswith("where.exe") for path in trace["executed"])


def watch_for(work, toolchain, env):
    kinds = {"Linux": LinuxWatch, "Darwin": MacWatch, "Windows": WindowsWatch}
    return kinds[platform.system()](work, toolchain, env)


def capture(command, cwd, env, timeout) -> dict:
    command = [str(part) for part in command]
    started = time.monotonic()
    pid = None
    try:
        process = subprocess.Popen(command, cwd=cwd, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        pid = process.pid
        try:
            output, _ = process.communicate(timeout=timeout)
            code = process.returncode
        except subprocess.TimeoutExpired:
            process.kill()
            output, _ = process.communicate()
            output += f"\ntimed out after {timeout}s".encode()
            code = None
    except OSError as error:
        output, code = f"could not start: {error}".encode(), None
    text = output.decode(errors="replace")
    seconds = round(time.monotonic() - started, 1)
    return {"exit": code, "seconds": seconds, "output": text[-20000:], "pid": pid}


# --- phases ---------------------------------------------------------------


def build(baml: Path, home: Path, work: Path, env: dict, out: Path, about: dict, hidden: list) -> dict:
    host = about["host"]
    out.mkdir(parents=True, exist_ok=True)
    toolchain = home.resolve()
    watch = watch_for(work, toolchain, env)
    tools = reachable_tools(env)
    watching = watch.sees_strays(work)
    report = {
        "schema": 1,
        **about,
        "system": platform.platform(),
        "clean_host": {
            "hidden": hidden,
            "reachable_tools": tools,
            "watch": watch.method,
            "watch_catches_a_stray_program": watching,
        },
        "builds": [],
    }
    for target in TARGETS:
        for program in PROGRAMS:
            project = work / "projects" / f"{program}-{target}"
            shutil.copytree(FIXTURES / program, project)
            binary = out / target / binary_name(program, target)
            binary.parent.mkdir(exist_ok=True)
            print(f"::group::{host} -> {target}: {program}", flush=True)
            result, trace = watch.run([baml, "build", "--target", target, "-o", binary], project, 900)
            print(result["output"], flush=True)
            strays = outside(trace["executed"], [toolchain]) + outside(trace["opened"], [work, out.resolve()])
            entry = {
                "target": target,
                "program": program,
                "exit": result["exit"],
                "seconds": result["seconds"],
                "output": result["output"],
                "programs_started": trace["executed"],
                "programs_not_found": trace["attempted"],
                "outside_toolchain": strays,
                "clean": watching and not tools and not strays,
                "built": False,
            }
            if result["exit"] == 0 and binary.is_file():
                data = binary.read_bytes()
                entry.update(
                    built=binary_target(data) == target,
                    binary_target=binary_target(data),
                    bytes=len(data),
                    sha256=hashlib.sha256(data).hexdigest(),
                    needs_redistributable=redistributables(data) if "windows" in target else [],
                )
            print("::endgroup::", flush=True)
            print(f"{'built' if entry['built'] else 'BUILD FAILED'}: {host} -> {target} {program}", flush=True)
            report["builds"].append(entry)
    write_json(out / "cross-link-build.json", report)
    return report


def output_problem(program: str, target: str, result: dict) -> str:
    lines = [line.rstrip() for line in result["output"].splitlines()]
    missing = [line for line in expected_output(program, target) if line not in lines]
    if result["exit"] != 0:
        return f"exit {result['exit']}"
    return f"output lacks {missing}" if missing else ""


def signature_problem(binary: Path, target: str) -> str:
    """CI Macs have System Integrity Protection off and run arm64 programs that
    a user's Mac would kill, so running one says nothing about its signature."""
    if "apple" not in target:
        return ""
    check = ["/usr/bin/codesign", "-v", "--strict", str(binary)]
    done = subprocess.run(check, check=False, capture_output=True, text=True)
    detail = (done.stderr or done.stdout).strip().replace(f"{binary}: ", "")
    if done.returncode == 0 or (target.startswith("x86_64") and detail.startswith("code object is not signed at all")):
        return ""
    return f"codesign: {detail}"


def container_command(image: str, binary: Path, args: list) -> list:
    # Old images carry expired root certificates, so every image gets this machine's.
    certificates = "/etc/ssl/certs/ca-certificates.crt"
    return [
        "docker", "run", "--rm", "-v", f"{binary.parent}:/cross:ro", "-v", f"{certificates}:/ca.crt:ro",
        "-e", "SSL_CERT_FILE=/ca.crt", image, f"/cross/{binary.name}", *args,
    ]  # fmt: skip


def environment_description(name: str) -> str:
    if name == "native":
        return platform.platform()
    done = subprocess.run(["docker", "run", "--rm", name, "ldd", "--version"], capture_output=True, text=True)
    if done.returncode != 0:
        raise SystemExit(f"cannot use {name}: {done.stderr}")
    return f"{name}, {done.stdout.splitlines()[0]}"


def run(binaries: Path, target: str, work: Path, result_file: Path) -> dict:
    arch = machine_arch()
    if arch != target.split("-")[0]:
        raise SystemExit(f"this machine is {arch}: running {target} here would be emulation, not proof")
    reports = [(path.parent, read_json(path)) for path in sorted(binaries.rglob("cross-link-build.json"))]
    if not reports:
        raise SystemExit(f"no cross-link-build.json under {binaries}")
    environments = RUN_ENVIRONMENTS[target]
    report = {
        "schema": 1,
        "target": target,
        "machine": arch,
        "environments": {name: environment_description(name) for name in environments},
        "runs": [],
    }
    work.mkdir(parents=True, exist_ok=True)
    for directory, built in reports:
        for entry in built["builds"]:
            if entry["target"] != target or not entry["built"]:
                continue
            binary = (directory / target / binary_name(entry["program"], target)).resolve()
            if hashlib.sha256(binary.read_bytes()).hexdigest() != entry["sha256"]:
                raise SystemExit(f"{binary} is not the binary {built['host']} built")
            binary.chmod(0o755)
            unsigned = signature_problem(binary, target)
            for name in environments:
                if name == "native":
                    command = [binary, *program_args(entry["program"], str(work))]
                else:
                    command = container_command(name, binary, program_args(entry["program"], "/tmp"))
                # Only the HTTPS request leaves the machine, so only it earns a retry.
                for attempt in range(1, 4):
                    result = capture(command, work, None, 300)
                    problem = output_problem(entry["program"], target, result)
                    if not problem.startswith("output lacks ['https=ok']"):
                        break
                problem = problem or unsigned
                print(f"{problem or 'ok'}: {built['host']} -> {target} {entry['program']} on {name}", flush=True)
                if problem:
                    print(result["output"], flush=True)
                report["runs"].append(
                    {
                        "host": built["host"],
                        "program": entry["program"],
                        "sha256": entry["sha256"],
                        "environment": name,
                        "ok": not problem,
                        "problem": problem,
                        "attempts": attempt,
                        "exit": result["exit"],
                        "seconds": result["seconds"],
                        "output": result["output"],
                    }
                )
    write_json(result_file, report)
    return report


def program_result(build_entry, runs: list, target: str) -> dict:
    if build_entry is None:
        return {"status": "missing", "reason": "the host reported no build"}
    if not build_entry["built"]:
        return {"status": "build_failed", "reason": failure_line(build_entry), "build": build_entry}
    result = {"build": build_entry, "runs": runs}
    if not build_entry["clean"]:
        strays = build_entry["outside_toolchain"]
        return {"status": "not_clean", "reason": f"used {strays}" if strays else "host has a compiler", **result}
    ran = {run["environment"]: run for run in runs if run["sha256"] == build_entry["sha256"]}
    absent = [name for name in RUN_ENVIRONMENTS[target] if name not in ran]
    failed = [f"{name}: {run['problem']}" for name, run in ran.items() if not run["ok"]]
    if failed:
        return {"status": "run_failed", "reason": "; ".join(failed), **result}
    if absent:
        return {"status": "not_executed", "reason": f"never ran on {', '.join(absent)}", **result}
    return {"status": "pass", "reason": "", **result}


def failure_line(entry: dict) -> str:
    if entry["exit"] == 0:
        return f"wrote a binary for {entry.get('binary_target', 'nothing')}"
    lines = [line.strip() for line in entry["output"].splitlines() if line.strip()]
    for index, line in enumerate(lines):
        if line.startswith("error"):
            return line
        if " panicked at " in line:
            # The number is this run's thread, which would keep equal crashes apart.
            return re.sub(r"^(thread '[^']*') \(\d+\)", r"\1", " ".join(lines[index : index + 2]))
    return lines[-1] if lines else f"exit {entry['exit']}"


def summarize(directory: Path) -> dict:
    builds = {}
    runs = {}
    environments = {}
    hosts = {}
    for path in sorted(directory.rglob("cross-link-build.json")):
        report = read_json(path)
        hosts[report["host"]] = {key: report[key] for key in ("version", "wrapper", "install", "system", "clean_host")}
        for entry in report["builds"]:
            builds[(report["host"], entry["target"], entry["program"])] = entry
    for path in sorted(directory.rglob("cross-link-run-*.json")):
        report = read_json(path)
        environments[report["target"]] = report["environments"]
        for entry in report["runs"]:
            runs.setdefault((entry["host"], report["target"], entry["program"]), []).append(entry)
    pairs = []
    for host in HOSTS.values():
        for target in TARGETS:
            programs = {}
            for program in PROGRAMS:
                key = (host, target, program)
                programs[program] = program_result(builds.get(key), runs.get(key, []), target)
            status = max((p["status"] for p in programs.values()), key=STATUSES.index)
            if status == "pass" and not hosts[host]["install"]["ok"]:
                status = "install_failed"
            pairs.append({"host": host, "target": target, "status": status, "programs": programs})
    return {
        "schema": 1,
        "passed": sum(pair["status"] == "pass" for pair in pairs),
        "total": len(pairs),
        "hosts": hosts,
        "environments": environments,
        "pairs": pairs,
    }


def markdown(summary: dict) -> str:
    by_pair = {(pair["host"], pair["target"]): pair for pair in summary["pairs"]}
    lines = [
        f"## Cross-link matrix: {summary['passed']} of {summary['total']} pairs pass",
        "",
        "A pair passes when a pure-BAML program and a stdlib program build on a host with no compiler, linker or SDK "
        "and then run correctly on the target. Linked but not run is never a pass.",
        "",
        "| target | " + " | ".join(f"from {system}" for system in HOSTS) + " | runs on |",
        "|---|" + "---|" * (len(HOSTS) + 1),
    ]
    for target in TARGETS:
        cells = [LABELS[by_pair[(host, target)]["status"]] for host in HOSTS.values()]
        where = "; ".join(summary["environments"].get(target, {}).values()) or "nothing ran"
        lines.append(f"| `{target}` | " + " | ".join(cells) + f" | {where} |")
    for host, about in summary["hosts"].items():
        lines += [
            "",
            f"`{host}`: toolchain {about['version']}, wrapper {about['wrapper']}. {about['clean_host']['watch']}.",
        ]
    broken = {
        host: about["install"]["output"] for host, about in summary["hosts"].items() if not about["install"]["ok"]
    }
    if broken:
        lines += [
            "",
            "### The installer failed",
            "",
            "No pair from these hosts can pass. Their builds used the unpacked archive.",
        ]
        for host, output in broken.items():
            lines += ["", f"`{host}`:", "", "```", *output.strip().splitlines()[:4], "```"]
    failures = []
    notes = {}
    for pair in summary["pairs"]:
        reasons = {}
        for program, result in pair["programs"].items():
            if result["status"] != "pass":
                reasons.setdefault(result["reason"].replace("\n", " ")[:300], []).append(program)
            for name in result.get("build", {}).get("needs_redistributable", []):
                notes.setdefault(name, set()).add(pair["target"])
        for reason, programs in reasons.items():
            failures.append(f"- `{pair['host']}` -> `{pair['target']}` ({', '.join(programs)}): {reason}")
    if failures:
        lines += ["", "### Not passing", "", *failures]
    if notes:
        lines += ["", "### Needs the Visual C++ Redistributable on the target", ""]
        lines += [f"- `{name}`: {', '.join(sorted(targets))}" for name, targets in sorted(notes.items())]
    return "\n".join(lines) + "\n"


def read_json(path: Path):
    return json.loads(path.read_text(encoding="utf-8"))


def write_json(path: Path, value) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, indent=2) + "\n", encoding="utf-8")
