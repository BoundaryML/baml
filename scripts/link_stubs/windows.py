"""Generate the files that link BAML programs for `*-pc-windows-msvc` without
Visual Studio or a Windows SDK.

`stage` writes to `out_dir`:

- `baml_crt.lib`: our own startup and support code (`windows_crt/*.rs`), compiled
  with the pinned rustc. It stands in for the parts of Microsoft's C runtime that
  are linked into the image rather than loaded from a DLL.
- `<dll>.lib`: one import library per system DLL, naming only the functions our
  archives import.
- `PROVENANCE.txt`: where all of it came from.

Provenance: the functions come from the undefined symbols of our own archives. The
DLL behind each comes from Microsoft's public API reference and is checked by
running linked programs on Windows. No Microsoft file is read or copied. Every DLL
is part of Windows 10 and later; in particular C++ exception handling comes from
`ucrtbase.dll`, not from the separately installed `vcruntime140.dll`.
"""

import os
import struct
import subprocess
import tempfile
from pathlib import Path
from typing import Dict, Iterable, Iterator, List, Set, Tuple

CRT_SOURCES = Path(__file__).resolve().parent / "windows_crt"
# rustup picks the pinned toolchain from the directory rustc runs in.
RUST_WORKSPACE = CRT_SOURCES.parents[2] / "baml_language"
CRT_PARTS = ["common", "exe", "dll"]
CRT_LIB = "baml_crt.lib"
RUNTIME_LIB = "bex2_runtime.lib"

# COFF machine number and `lld-link /machine:` name.
MACHINES = {
    "x86_64-pc-windows-msvc": (0x8664, "x64"),
    "aarch64-pc-windows-msvc": (0xAA64, "arm64"),
}

# Symbols the compiled BAML module defines, and one the linker defines.
MODULE_PREFIX = "__baml_"
MODULE_SYMBOLS = {
    "baml_boundary_manifest",
    "baml_boundary_manifest_len",
    "baml_export_table",
    "baml_global_count",
    "baml_program_init",
    "baml_stack_maps",
    "baml_unwind_table",
    "main",
}
LINKER_SYMBOLS = {"__ImageBase"}

# Everything our archives' own objects import, also where an archive happens to carry
# its own import library for it: which ones do varies from build to build.
DLL_EXPORTS: Dict[str, str] = {
    "advapi32": """
        CryptAcquireContextW CryptDestroyKey CryptImportKey CryptReleaseContext
        SystemFunction036
    """,
    "api-ms-win-core-synch-l1-2-0": "WaitOnAddress WakeByAddressAll WakeByAddressSingle",
    "bcrypt": "BCryptGenRandom",
    "bcryptprimitives": "ProcessPrng",
    "crypt32": """
        CertAddCertificateContextToStore CertAddEncodedCTLToStore
        CertAddEncodedCertificateToStore CertCloseStore
        CertCreateCTLEntryFromCertificateContextProperties CertCreateCertificateContext
        CertDeleteCertificateFromStore CertDuplicateCertificateChain
        CertDuplicateCertificateContext CertDuplicateStore CertEnumCertificatesInStore
        CertFreeCTLContext CertFreeCertificateChain CertFreeCertificateContext
        CertGetCertificateContextProperty CertGetEnhancedKeyUsage CertOpenStore
        CertSetCertificateContextProperty CertVerifyTimeValidity
        CryptAcquireCertificatePrivateKey CryptBinaryToStringA CryptDecodeObjectEx
        CryptEncodeObjectEx CryptHashCertificate CryptMsgEncodeAndSignCTL CryptStringToBinaryA
        PFXExportCertStore PFXImportCertStore
    """,
    "kernel32": """
        AcquireSRWLockExclusive AcquireSRWLockShared AddVectoredExceptionHandler CancelIo
        CancelIoEx CloseHandle CompareStringOrdinal ConnectNamedPipe CopyFileExW
        CreateDirectoryW CreateEventW CreateFileW CreateHardLinkW CreateIoCompletionPort
        CreateMutexA CreatePipe CreateProcessW CreateSymbolicLinkW CreateThread
        CreateWaitableTimerExW DeleteFileW DeleteProcThreadAttributeList DeviceIoControl
        DisconnectNamedPipe DuplicateHandle ExitProcess FindClose FindFirstFileExW FindNextFileW
        FlsAlloc FlsFree FlsSetValue FlushFileBuffers FlushInstructionCache FormatMessageA
        FormatMessageW FreeEnvironmentStringsW GetCommandLineW GetComputerNameExW GetConsoleMode
        GetConsoleOutputCP GetConsoleScreenBufferInfo GetCurrentDirectoryW GetCurrentProcess
        GetCurrentProcessId GetCurrentThread GetCurrentThreadId GetDynamicTimeZoneInformation
        GetEnvironmentStringsW GetEnvironmentVariableW GetExitCodeProcess GetFileAttributesW
        GetFileInformationByHandle GetFileInformationByHandleEx GetFileSizeEx GetFileType
        GetFinalPathNameByHandleW GetFullPathNameW GetLastError GetLogicalDrives
        GetModuleFileNameW GetModuleHandleA GetModuleHandleExW GetModuleHandleW GetNamedPipeInfo
        GetOverlappedResult GetProcAddress GetProcessHeap GetProcessId
        GetQueuedCompletionStatusEx GetStdHandle GetSystemDirectoryW GetSystemInfo
        GetSystemTimePreciseAsFileTime GetTempPathW GetWindowsDirectoryW HeapAlloc HeapFree
        HeapReAlloc InitOnceExecuteOnce InitializeProcThreadAttributeList InitializeSRWLock
        IsProcessorFeaturePresent IsThreadAFiber LoadLibraryA LoadLibraryW LocalFree LockFileEx
        MoveFileExW MultiByteToWideChar PostQueuedCompletionStatus QueryDosDeviceW
        QueryPerformanceCounter QueryPerformanceFrequency ReOpenFile ReadConsoleW ReadFile
        ReadFileEx ReleaseMutex ReleaseSRWLockExclusive ReleaseSRWLockShared RemoveDirectoryW
        RtlCaptureContext RtlLookupFunctionEntry RtlVirtualUnwind SetConsoleMode
        SetConsoleTextAttribute SetCurrentDirectoryW SetEnvironmentVariableW SetFileAttributesW
        SetFileCompletionNotificationModes SetFileInformationByHandle SetFilePointerEx
        SetFileTime SetHandleInformation SetLastError SetStdHandle SetThreadStackGuarantee
        SetWaitableTimer Sleep SleepEx SwitchToThread TerminateProcess TlsAlloc TlsGetValue
        TlsSetValue TryAcquireSRWLockShared UnlockFile UpdateProcThreadAttribute VirtualAlloc
        VirtualFree VirtualProtect WaitForMultipleObjects WaitForSingleObject
        WaitForSingleObjectEx WideCharToMultiByte WriteConsoleW WriteFile WriteFileEx lstrlenW
    """,
    "ncrypt": "NCryptFreeObject",
    "ntdll": """
        NtCancelIoFileEx NtCreateFile NtCreateNamedPipeFile NtDeviceIoControlFile NtOpenFile
        NtReadFile NtSetInformationFile NtWriteFile RtlNtStatusToDosError
    """,
    "secur32": """
        AcquireCredentialsHandleA DeleteSecurityContext FreeContextBuffer FreeCredentialsHandle
        InitializeSecurityContextW QueryContextAttributesW
    """,
    "ucrtbase": """
        _CxxThrowException __CxxFrameHandler3 __acrt_iob_func __p___argc __p___argv
        __stdio_common_vfprintf __stdio_common_vsprintf __stdio_common_vsscanf _close
        _configure_narrow_argv _crt_atexit _errno _execute_onexit_table _exit _fileno
        _get_initial_narrow_environment _hypot _initialize_narrow_environment
        _initialize_onexit_table _initterm _initterm_e _lseek _read _register_onexit_function
        _set_app_type _setmode _time64 _wassert _write abort acos acosh asin asinh atan atan2
        atanh bsearch calloc cbrt ceil ceilf clearerr cos cosh exit exp expm1 fclose feof ferror
        fflush fgets floor floorf fma fmaf fmod fmodf fopen fputc fputs fread free fseek ftell
        fwrite getenv log log10 log1p log2 malloc memchr memcmp memcpy memmove memset nearbyint
        nearbyintf pow powf qsort qsort_s realloc rint round roundf signal sin sinh strchr
        strcmp strerror strlen strncmp strtol strtoul tan tanh trunc truncf wcslen
    """,
    "userenv": "GetUserProfileDirectoryW",
    "ws2_32": """
        GetHostNameW WSADuplicateSocketW WSAGetLastError WSAIoctl WSAPoll WSARecv WSARecvFrom
        WSASend WSASendMsg WSASendTo WSASocketW WSAStartup accept bind closesocket connect
        freeaddrinfo getaddrinfo getpeername getsockname getsockopt ioctlsocket listen recv
        recvfrom select send sendto setsockopt shutdown socket
    """,
}

PROVENANCE = """\
Every .lib file here was generated by scripts/link_stubs/windows.py in
https://github.com/BoundaryML/baml. None was copied from Microsoft's SDK or
Visual C++.

baml_crt.lib is compiled from scripts/link_stubs/windows_crt/*.rs, which was
written for BAML and has BAML's license (Apache-2.0).

The other files hold names only, no code. The names are the undefined symbols of
the static archives in the parent directory and of baml_crt.lib. The DLL of each
comes from Microsoft's public API reference. Windows provides the DLLs at run time.
"""

DLL_OF = {name: dll for dll, names in DLL_EXPORTS.items() for name in names.split()}

IMAGE_SYM_CLASS_EXTERNAL = 2
IMAGE_SYM_CLASS_WEAK_EXTERNAL = 105


def archive_members(data: bytes) -> Iterator[bytes]:
    if data[:8] != b"!<arch>\n":
        raise SystemExit("not a static archive")
    offset = 8
    while offset + 60 <= len(data):
        name = data[offset : offset + 16].rstrip()
        size = int(data[offset + 48 : offset + 58])
        start = offset + 60
        # `/` and `//` are the archive's symbol index and its long member names.
        if name not in (b"/", b"//"):
            yield data[start : start + size]
        offset = start + size + (size & 1)


def object_symbols(obj: bytes, machine: int) -> Tuple[Set[str], Set[str]]:
    """The external symbols a COFF object or import member (defines, needs)."""
    if obj[:4] == b"\x00\x00\xff\xff" and struct.unpack_from("<H", obj, 4)[0] == 0:
        name = obj[20 : obj.index(b"\0", 20)].decode()
        return {name, f"__imp_{name}"}, set()
    if obj[:4] == b"\x00\x00\xff\xff":  # /bigobj
        found = struct.unpack_from("<H", obj, 6)[0]
        table, count = struct.unpack_from("<II", obj, 48)
        entry = struct.Struct("<8sIiHBB")
    else:
        found = struct.unpack_from("<H", obj, 0)[0]
        table, count = struct.unpack_from("<II", obj, 8)
        entry = struct.Struct("<8sIhHBB")
    if found != machine:
        raise SystemExit(f"archive member has machine {found:#x}, expected {machine:#x}")
    strings = table + count * entry.size
    defined: Set[str] = set()
    needed: Set[str] = set()
    index = 0
    while index < count:
        raw, value, section, _, storage, aux = entry.unpack_from(obj, table + index * entry.size)
        index += 1 + aux
        if storage not in (IMAGE_SYM_CLASS_EXTERNAL, IMAGE_SYM_CLASS_WEAK_EXTERNAL):
            continue
        if raw[:4] == b"\0\0\0\0":
            start = strings + struct.unpack_from("<I", raw, 4)[0]
            name = obj[start : obj.index(b"\0", start)].decode()
        else:
            name = raw.rstrip(b"\0").decode()
        # A weak external has a fallback; a common symbol has a size as its value.
        undefined = section == 0 and value == 0 and storage == IMAGE_SYM_CLASS_EXTERNAL
        (needed if undefined else defined).add(name)
    return defined, needed


def link_symbols(objects: Iterable[bytes], machine: int) -> Tuple[Set[str], Set[str]]:
    """The symbols a set of objects defines, and those it needs from elsewhere."""
    defined: Set[str] = set()
    needed: Set[str] = set()
    for obj in objects:
        more_defined, more_needed = object_symbols(obj, machine)
        defined |= more_defined
        needed |= more_needed
    return defined, needed - defined


def place(needed_by: Dict[str, Set[str]], crt_defined: Set[str]) -> Dict[str, List[str]]:
    """Map every needed symbol to its DLL. `needed_by` is symbol -> its users."""
    imports: Dict[str, Set[str]] = {}
    unplaced = []
    for symbol, users in sorted(needed_by.items()):
        if symbol in crt_defined | LINKER_SYMBOLS | MODULE_SYMBOLS or symbol.startswith(MODULE_PREFIX):
            continue
        name = symbol[len("__imp_") :] if symbol.startswith("__imp_") else symbol
        dll = DLL_OF.get(name)
        if dll is None:
            unplaced.append(f"  {symbol} (needed by {', '.join(sorted(users))})")
        else:
            imports.setdefault(dll, set()).add(name)
    if unplaced:
        raise SystemExit(
            "no Windows system DLL is recorded for these symbols:\n"
            + "\n".join(unplaced)
            + "\nAdd each to DLL_EXPORTS in scripts/link_stubs/windows.py under the DLL that "
            "Microsoft's API reference names, or implement it in windows_crt/."
        )
    return {dll: sorted(names) for dll, names in sorted(imports.items())}


def rust_lld() -> Path:
    def rustc(*args: str) -> str:
        return subprocess.run(
            ["rustc", *args], cwd=RUST_WORKSPACE, check=True, stdout=subprocess.PIPE, text=True
        ).stdout

    host = next(line[6:] for line in rustc("-vV").splitlines() if line.startswith("host: "))
    exe = ".exe" if "windows" in host else ""
    lld = Path(rustc("--print", "sysroot").strip()) / "lib" / "rustlib" / host / "bin" / f"rust-lld{exe}"
    if not lld.is_file():
        raise SystemExit(f"rustc has no {lld}")
    return lld


def lib_command(work: Path, out: Path, machine: str, *inputs: str) -> None:
    """Run LLVM's `lib.exe` work-alike, which is built into lld."""
    lld = rust_lld()
    # On macOS rust-lld does not find the libLLVM in `<sysroot>/lib` by itself.
    env = {"DYLD_FALLBACK_LIBRARY_PATH": str(lld.parents[3]), **os.environ}
    subprocess.run(
        [str(lld), "-flavor", "link", "/lib", "/nologo", f"/machine:{machine}", f"/out:{out}", *inputs],
        cwd=work,
        env=env,
        check=True,
    )


def compile_crt(target: str, work: Path) -> List[Path]:
    objects = []
    for part in CRT_PARTS:
        obj = work / f"{part}.obj"
        subprocess.run(
            [
                "rustc", "--edition=2024", "--crate-type=lib", f"--crate-name=baml_crt_{part}",
                "--emit=obj", "-Dwarnings", "-Copt-level=2", "-Cpanic=abort", "-Ccodegen-units=1",
                "-Cdebuginfo=0", f"--target={target}", "-o", str(obj), str(CRT_SOURCES / f"{part}.rs"),
            ],
            cwd=RUST_WORKSPACE,
            check=True,
        )  # fmt: skip
        objects.append(obj)
    return objects


def stage(target: str, lib_dir: Path, out_dir: Path) -> None:
    if target not in MACHINES:
        raise SystemExit(f"no Windows link stubs for target {target!r}")
    machine, machine_name = MACHINES[target]
    runtime = lib_dir / RUNTIME_LIB
    if not runtime.is_file():
        raise SystemExit(f"{lib_dir} has no {RUNTIME_LIB}")
    out_dir.mkdir(parents=True, exist_ok=True)

    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        crt_objects = compile_crt(target, work)
        crt_defined, crt_needed = link_symbols((o.read_bytes() for o in crt_objects), machine)
        needed_by: Dict[str, Set[str]] = {}
        # Every program links the runtime, but only some of the other archives. So an
        # archive may rely on the runtime's symbols, never on another archive's.
        runtime_defined, runtime_needed = link_symbols(archive_members(runtime.read_bytes()), machine)
        for name, needed in [(CRT_LIB, crt_needed), (RUNTIME_LIB, runtime_needed)]:
            for symbol in needed:
                needed_by.setdefault(symbol, set()).add(name)
        for archive in sorted(lib_dir.glob("*.lib")):
            if archive == runtime:
                continue
            _, needed = link_symbols(archive_members(archive.read_bytes()), machine)
            for symbol in needed - runtime_defined:
                needed_by.setdefault(symbol, set()).add(archive.name)

        imports = place(needed_by, crt_defined)
        lib_command(work, out_dir.resolve() / CRT_LIB, machine_name, *(o.name for o in crt_objects))
        for dll, names in imports.items():
            definition = work / f"{dll}.def"
            definition.write_text(
                f"LIBRARY {dll}.dll\nEXPORTS\n" + "".join(f"  {name}\n" for name in names), encoding="ascii"
            )
            lib_command(work, out_dir.resolve() / f"{dll}.lib", machine_name, f"/def:{definition.name}")
    (out_dir / "PROVENANCE.txt").write_text(PROVENANCE, encoding="ascii", newline="\n")
