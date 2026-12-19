
import functools
import os
import shutil
import subprocess
from dataclasses import dataclass
from pathlib import Path

DRIVERS = Path(__file__).resolve().parent / "drivers"
TELEMETRY_LEVELS = ("off", "low", "medium", "high")


@dataclass(frozen=True)
class Row:
    key: str
    label: str
    family: str
    kind: str
    telemetry: str | None = None

    @property
    def is_baml(self):
        return self.kind == "baml"

    @property
    def is_compiled(self):
        return self.kind in ("baml", "go")

    def command(self, workload, artifact, jobs, warmup):
        if self.is_baml:
            return [str(artifact), "--jobs", str(jobs), "--warmup", str(warmup), "--output-format", "json"]
        if self.kind == "go":
            return [str(artifact), str(jobs), str(warmup)]
        if self.kind == "python":
            return ["python3", "-S", str(DRIVERS / "driver.py"), str(workload["files"]["python"]), str(jobs), str(warmup)]
        return [self.kind, str(DRIVERS / "driver.js"), str(workload["files"]["js"]), str(jobs), str(warmup)]

    def env(self, base, baml_home):
        env = dict(base)
        if self.is_baml:
            env["BAML_TELEMETRY"] = self.telemetry
            env["BAML_HOME"] = str(baml_home)
        return env


ROWS = [Row(f"vm-{lvl}", f"VM({lvl})", "BAML VM", "baml", lvl)
        for lvl in TELEMETRY_LEVELS] + [
    Row("go", "Go", "references", "go"),
    Row("node", "Node", "references", "node"),
    Row("bun", "Bun", "references", "bun"),
    Row("python", "Python", "references", "python"),
]
BY_KEY = {r.key: r for r in ROWS}
DEFAULT = ["vm-off", "go", "node", "bun", "python"]
PRIMARY = "vm-off"


@functools.cache
def go_env():
    if not shutil.which("go"):
        return None
    r = subprocess.run(["go", "env", "GOROOT"], capture_output=True, text=True,
                       env={k: v for k, v in os.environ.items() if k != "GOROOT"})
    root = r.stdout.strip()
    if r.returncode != 0 or not root:
        return None
    return {**os.environ, "GOROOT": root, "PATH": f"{root}/bin{os.pathsep}{os.environ.get('PATH', '')}",
            "GOTOOLCHAIN": "local", "GOFLAGS": "-mod=mod"}


def toolchain_version(kind):
    if kind == "go":
        env = go_env()
        r = subprocess.run(["go", "version"], capture_output=True, text=True, env=env) if env else None
        return r.stdout.strip() if r and r.returncode == 0 else None
    exe = {"python": "python3"}.get(kind, kind)
    if not shutil.which(exe):
        return None
    r = subprocess.run([exe, "--version"], capture_output=True, text=True)
    return (r.stdout or r.stderr).strip().splitlines()[0] if r.returncode == 0 else None


def resolve(keys, telemetry=False):
    keys = list(keys or DEFAULT)
    if telemetry:
        keys = [r.key for r in ROWS if r.is_baml] + [k for k in keys if not BY_KEY.get(k, ROWS[0]).is_baml]
    unknown = [k for k in keys if k not in BY_KEY]
    if unknown:
        raise SystemExit(f"unknown rows: {', '.join(unknown)} (known: {', '.join(BY_KEY)})")
    return [r for r in ROWS if r.key in keys]
