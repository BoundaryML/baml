#!/usr/bin/env python3
"""Drive the test-selection evaluation: apply each edit to a worktree of the
subject repo, measure it, append one record per edit to results/edits.jsonl.

    run_edits.py baseline  [--runs 3]
    run_edits.py coverage
    run_edits.py run EDITS.jsonl [--workers 3] [--timed IDS_FILE] [--full IDS_FILE]

The subject is a BAML project inside a git repo (default: baml-in-baml's
bib/compiler); `--repo` / `--project` override. Results go to `--results`
(default: ./results next to this script). Everything resumes: an edit whose id
is already in edits.jsonl is skipped.

An edit (one JSON line) is {id, kind, ...}:
  S   {"site": <mutate.py site>}                 base = the pinned HEAD
  R1  {"commit": C}  production hunks of C reversed onto HEAD
  R2  {"commit": C}  base = C^, C's whole diff applied
  X   {"patch": <git diff text>}                 base = HEAD

Per edit: `baml check`; the incremental selection and the priorities from
`--list` (cheap, every edit); the kill row (tests whose dynamic coverage
reaches the edited declaration, or every test for R/X edits and `--full`
ids); and, for `--timed` ids, the nine configurations of the plan.
"""
import argparse
import concurrent.futures as cf
import fcntl
import json
import os
import platform
import shutil
import subprocess
import sys
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import mutate  # noqa: E402
import analyze  # noqa: E402

DEFAULT_REPO = os.path.expanduser("~/views/baml-in-baml")
DEFAULT_BAML = os.path.join(HERE, "results", "bin", "baml-cli")  # pinned copy
CONFIGS = {
    "B0": [], "B1": ["--fail-fast=immediate"],
    "P": ["@since"], "P0": ["@since", "--no-prioritization"],
    "I": ["@since", "--incremental"], "I0": ["@since", "--incremental", "--no-prioritization"],
    "FT": ["@since", "--fail-fast"], "FI": ["@since", "--fail-fast=immediate"],
    "IFT": ["@since", "--incremental", "--fail-fast"],
}
# A full kill run takes ~480 s on Modal, ~210 s locally.
KILL_FROM = "edits_v1.jsonl"
TOML_APPEND = os.environ.get("TEST_EVAL_TOML_APPEND")
KILL_CAP_S = int(os.environ.get("TEST_EVAL_KILL_CAP_S", "1800"))
PRODUCTION = [":(glob)bib/compiler/baml_src/**", ":(exclude,glob)**/*_test.baml",
              ":(exclude,glob)**/ns_oracle/**"]


class Ctx:
    def __init__(self, a):
        self.repo = os.path.abspath(a.repo)
        self.project_rel = a.project
        self.baml = os.path.abspath(a.baml)
        self.results = os.path.abspath(a.results)
        self.concurrency = a.max_concurrency
        self.timeout = a.test_timeout
        os.makedirs(self.results, exist_ok=True)
        self.head = git(self.repo, "rev-parse", "HEAD").strip()
        self.binary_sha = sha256(self.baml)
        self.platform = a.platform or f"{platform.system()}-{platform.machine()}"
        self.cores = os.cpu_count()
        self.lock = threading.Lock()

    def path(self, name):
        return os.path.join(self.results, name)


def sha256(path):
    import hashlib
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()[:16]


def git(cwd, *args, input=None):
    return subprocess.run(["git", *args], cwd=cwd, check=True, capture_output=True,
                          text=True, input=input).stdout


def baml(ctx, project, *args, telemetry=False, timeout=None):
    """Run baml-cli; returns (exit code, stdout, stderr, wall seconds)."""
    env = dict(os.environ, BAML_TELEMETRY="on" if telemetry else "off")
    cmd = [ctx.baml, *args, "--agent-skill-check", "off"]
    what = " ".join(a for a in args if not a.startswith("root"))[:120]
    print(f"{time.strftime('%H:%M:%S')} -> baml {what}", flush=True)
    t0 = time.monotonic()
    p = subprocess.run(cmd, cwd=project, env=env, capture_output=True, text=True,
                       timeout=timeout)
    wall = time.monotonic() - t0
    print(f"{time.strftime('%H:%M:%S')} <- exit {p.returncode} in {wall:.0f}s", flush=True)
    return p.returncode, p.stdout, p.stderr, wall


def test_args(ctx):
    a = ["--output-format", "json", "--max-concurrency", str(ctx.concurrency)]
    if ctx.timeout:
        a += ["--test-timeout", ctx.timeout]
    return a


def parse_report(out):
    try:
        return json.loads(out)
    except json.JSONDecodeError:
        return {"tests": [], "unparsed": out[-2000:]}


# --- worktrees and edits ----------------------------------------------------

def worktree(ctx, n):
    path = os.path.join(ctx.results, "worktrees", f"w{n}")
    if not os.path.exists(path):
        git(ctx.repo, "worktree", "add", "--detach", path, ctx.head)
    return path


def reset(wt, rev):
    git(wt, "checkout", "-q", "-f", "--detach", rev)
    git(wt, "clean", "-q", "-fd", "--", "bib")


def with_config(ctx, wt, base, edit):
    """The edit's `toml_append` text (else the TOML_APPEND file), if any, is appended to the project's baml.toml and
    committed (detached, unsigned, no branch moves) on top of `base`: the
    `--since` base must already have it, or the baml.toml change itself
    makes selection fall back to every test. Returns the new base."""
    text = edit.get("toml_append") or (open(TOML_APPEND).read() if TOML_APPEND else None)
    if not text:
        return base
    with open(os.path.join(wt, ctx.project_rel, "baml.toml"), "a") as f:
        f.write("\n" + text)
    git(wt, "-c", "user.name=test-eval", "-c", "user.email=test-eval@localhost",
        "-c", "commit.gpgsign=false", "commit", "-q", "-a", "-m", "test-eval: baml.toml")
    return git(wt, "rev-parse", "HEAD").strip()


def prepare(ctx, wt, edit):
    """Put `wt` at the edit's base with the edit applied; return the base."""
    kind = edit["kind"]
    if kind == "R2":
        base = git(ctx.repo, "rev-parse", f"{edit['commit']}^").strip()
        reset(wt, base)
        base = with_config(ctx, wt, base, edit)
        git(wt, "apply", "--index", input=git(ctx.repo, "diff", f"{edit['commit']}^", edit["commit"]))
        git(wt, "reset", "-q")  # keep the edit in the working tree only
        return base
    reset(wt, ctx.head)
    base = with_config(ctx, wt, ctx.head, edit)
    if kind == "S":
        site = edit["site"]
        p = os.path.join(wt, ctx.project_rel, site["file"])
        data = open(p, "rb").read()
        open(p, "wb").write(mutate.apply(data, site))
    elif kind == "R1":
        c = edit["commit"]
        diff = git(ctx.repo, "diff", f"{c}^", c, "--", *PRODUCTION)
        git(wt, "apply", "-R", input=diff)
    elif kind == "X":
        git(wt, "apply", input=edit["patch"])
    else:
        raise ValueError(f"unknown edit kind {kind}")
    return base


# --- measurements -----------------------------------------------------------

def list_ids(ctx, project, *flags):
    code, out, err, wall = baml(ctx, project, "test", "--list", "--output-format", "json", *flags)
    rep = parse_report(out)
    return {
        "exit": code, "wall_s": round(wall, 2),
        "tests": [[t["id"], t.get("priority")] for t in rep.get("tests", [])],
        # `Selection::All` prints a warning naming why it runs everything.
        "fallback": "running every test" in err.lower() or "runs every test" in err.lower(),
        "stderr": err[-1500:],
    }


def run_tests(ctx, project, *flags, cap_s=None):
    """One `baml test`; `cap_s` caps its wall time (a runaway mutant can make
    every test hang for --test-timeout each): exit "cap" when it hits it."""
    try:
        code, out, err, wall = baml(ctx, project, "test", *test_args(ctx), *flags,
                                    timeout=cap_s)
    except subprocess.TimeoutExpired:
        print(f"{time.strftime('%H:%M:%S')} <- killed at the {cap_s}s cap", flush=True)
        return {"exit": "cap", "wall_s": cap_s, "results": [], "summary": None, "stderr": ""}
    rep = parse_report(out)
    return {
        "exit": code, "wall_s": round(wall, 2),
        "results": [[t["id"], t.get("status"), t.get("duration_ms"), t.get("priority")]
                    for t in rep.get("tests", [])],
        "summary": rep.get("summary"),
        "stderr": "" if rep.get("tests") else err[-3000:],
    }


def coverage_tests(ctx, decl):
    cov = load_coverage(ctx)
    return sorted(t for t, decls in cov.items() if decl in decls)


_coverage = None


def load_coverage(ctx):
    global _coverage
    if _coverage is None:
        _coverage = json.load(open(ctx.path("coverage.json")))["tests"]
    return _coverage


def run_edit(ctx, wt, edit, timed=False, full=False, kill_only=False, since_only=False):
    """kill_only: the kill row alone, against every test (plain `baml test`,
    which the `--since` analysis never touches); no `--list` runs, no timing.
    since_only: the reverse, for a new `--since` binary: no kill row (Sink
    copies it from KILL_FROM), everything else."""
    full = full or kill_only
    timed = timed and not kill_only
    print(f"=== {edit['id']} ({edit['kind']}{', timed' if timed else ''}"
          f"{', full' if full else ''}{', kill-only' if kill_only else ''})", flush=True)
    t0 = time.monotonic()
    rec = {"id": edit["id"], "kind": edit["kind"], "platform": ctx.platform,
           "binary_sha": ctx.binary_sha, "cores": ctx.cores, "head": ctx.head,
           "test_timeout": ctx.timeout}
    project = os.path.join(wt, ctx.project_rel)
    try:
        base = prepare(ctx, wt, edit)
    except (subprocess.CalledProcessError, ValueError) as e:
        rec.update(status="noapply", error=str(e)[-1000:])
        return rec
    rec["base"] = base
    code, _, err, wall = baml(ctx, project, "check")
    rec["check_s"] = round(wall, 2)
    if code != 0:
        rec.update(status="nocheck", error=err[-1000:])
        return rec
    since = ["--since", base]
    if not kill_only:
        rec["selection"] = list_ids(ctx, project, *since, "--incremental")
        rec["priorities"] = list_ids(ctx, project, *since)

    if since_only:
        pass
    elif edit["kind"] == "S" and not full:
        ids = coverage_tests(ctx, edit["site"]["decl"])
        rec["kill_mode"] = "coverage"
        rec["kill"] = (run_tests(ctx, project, *[x for i in ids for x in ("-i", i)])
                       if ids else {"exit": 0, "wall_s": 0, "results": []})
    else:
        rec["kill_mode"] = "full"
        rec["kill"] = run_tests(ctx, project, cap_s=KILL_CAP_S)
        if rec["kill"]["exit"] == "cap":
            # Some test runs away: harmful, but which tests kill it is unknown.
            rec.update(status="hang", edit_s=round(time.monotonic() - t0, 1))
            return rec

    if timed:
        rec["timing"] = {}
        for name, flags in CONFIGS.items():
            if edit.get("configs") and name not in edit["configs"]:
                continue
            args = [x for f in flags for x in (since if f == "@since" else [f])]
            rec["timing"][name] = run_tests(ctx, project, *args)
    rec["status"] = "ok"
    rec["edit_s"] = round(time.monotonic() - t0, 1)
    return rec


# --- commands ---------------------------------------------------------------

def cmd_baseline(ctx, a):
    wt = worktree(ctx, 0)
    reset(wt, ctx.head)
    project = os.path.join(wt, ctx.project_rel)
    with open(ctx.path("baseline.jsonl"), "a") as f:
        for i in range(a.runs):
            r = run_tests(ctx, project)
            r.update(platform=ctx.platform, binary_sha=ctx.binary_sha, head=ctx.head)
            f.write(json.dumps(r) + "\n")
            f.flush()
            print(f"baseline {i + 1}/{a.runs}: {r['wall_s']}s, "
                  f"{sum(1 for x in r['results'] if x[1] == 'pass')} passed", flush=True)


def cmd_coverage(ctx, a):
    """One telemetry run, then test id -> executed declaration keys."""
    wt = worktree(ctx, 0)
    reset(wt, ctx.head)
    project = os.path.join(wt, ctx.project_rel)
    shutil.rmtree(os.path.join(project, ".baml", "btel"), ignore_errors=True)
    code, out, err, wall = baml(ctx, project, "test", *test_args(ctx), telemetry=True)
    print(f"coverage run: exit {code}, {wall:.0f}s", flush=True)
    graph = ctx.path("graph.json")
    baml(ctx, project, "testquality", "--all", "--dump-graph", graph)
    executed = ctx.path("executed.json")
    script = os.path.join(HERE, "..", "..", "crates", "baml_test_impact", "scripts",
                          "dump_executed.py")
    subprocess.run([sys.executable, script,
                    os.path.join(project, ".baml", "btel", "query.sqlite"), executed],
                   check=True)
    tests, unmatched = analyze.coverage_map(json.load(open(graph)),
                                            json.load(open(executed)), project)
    json.dump({"head": ctx.head, "tests": tests, "unmatched_lambdas": unmatched},
              open(ctx.path("coverage.json"), "w"))
    # A recorded full run is ~9 GB; executed.json keeps all we use of it.
    shutil.rmtree(os.path.join(project, ".baml", "btel"), ignore_errors=True)
    print(f"coverage: {len(tests)} tests mapped, {len(unmatched)} lambdas unmatched")


def notify(msg):
    print(f"\n!!! {msg}\n", flush=True)
    if sys.platform == "darwin":
        subprocess.run(["osascript", "-e",
                        f"display notification {json.dumps(msg)} with title \"test eval\""],
                       check=False)


class Sink:
    """Where finished records go, for either backend: edits.jsonl, the status
    line, tripwires, and the report every 10 records."""

    def __init__(self, ctx, total):
        self.ctx, self.total = ctx, total
        self.out_path = ctx.path("edits.jsonl")
        self.paused = threading.Event()

    def kill_rows(self):
        """Records of an earlier binary whose kill rows a since_only run reuses."""
        if not hasattr(self, "_kill"):
            self._kill = {r["id"]: r for r in analyze.load_edits(self.ctx.path(KILL_FROM))
                          if r.get("kill")}
        return self._kill

    def done(self):
        if not os.path.exists(self.out_path):
            return set()
        return {json.loads(l)["id"] for l in open(self.out_path) if l.strip()}

    def add(self, rec):
        if rec.get("status") == "ok" and "kill" not in rec:
            prev = self.kill_rows().get(rec["id"])
            if prev:
                rec.update(kill=prev["kill"], kill_mode=prev["kill_mode"],
                           kill_binary_sha=prev["binary_sha"])
        with self.ctx.lock:
            # Locked: a second driver (pilot and bulk at once) may append too.
            with open(self.out_path, "a") as out:
                fcntl.flock(out, fcntl.LOCK_EX)
                out.write(json.dumps(rec) + "\n")
                out.flush()
                fcntl.flock(out, fcntl.LOCK_UN)
            records = analyze.load_edits(self.out_path)
            line = analyze.status_line(records, self.total, self.ctx.results)
            print(line, flush=True)
            with open(self.ctx.path("status.log"), "a") as s:
                s.write(time.strftime("%H:%M:%S ") + line + "\n")
            for level, msg in analyze.tripwires(rec, records):
                notify(msg)
                if level == "pause":
                    self.paused.set()
            if len(records) % 10 == 0:
                analyze.write_report(self.ctx.results)

    def close(self):
        analyze.write_report(self.ctx.results)
        if self.paused.is_set():
            print("Paused on a tripwire; fix or acknowledge, then rerun to resume.")


def load_todo(a, sink):
    edits = [json.loads(l) for l in open(a.edits) if l.strip()]
    timed = set(open(a.timed).read().split()) if a.timed else set()
    full = set(open(a.full).read().split()) if a.full else set()
    done = sink.done()
    todo = [e for e in edits if e["id"] not in done]
    print(f"{len(done)} done, {len(todo)} to go", flush=True)
    return edits, todo, timed, full


def cmd_run(ctx, a):
    sink = Sink(ctx, 0)
    edits, todo, timed, full = load_todo(a, sink)
    sink.total = len(edits)
    free = [worktree(ctx, n + 1) for n in range(a.workers)]

    def one(edit):
        with ctx.lock:
            wt = free.pop()
        try:
            return run_edit(ctx, wt, edit, edit["id"] in timed, edit["id"] in full,
                            kill_only=a.kill_only, since_only=a.since_only)
        finally:
            with ctx.lock:
                free.append(wt)

    with cf.ThreadPoolExecutor(a.workers) as pool:
        pending, queue = set(), iter(todo)
        while True:
            while not sink.paused.is_set() and len(pending) < a.workers:
                e = next(queue, None)
                if e is None:
                    break
                pending.add(pool.submit(one, e))
            if not pending:
                break
            finished, pending = cf.wait(pending, return_when=cf.FIRST_COMPLETED)
            for f in finished:
                sink.add(f.result())
    sink.close()


def main():
    p = argparse.ArgumentParser(description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--repo", default=DEFAULT_REPO)
    p.add_argument("--project", default="bib/compiler")
    p.add_argument("--baml", default=DEFAULT_BAML)
    p.add_argument("--results", default=os.path.join(HERE, "results"))
    p.add_argument("--max-concurrency", type=int, default=4)
    p.add_argument("--test-timeout", default=None)
    p.add_argument("--platform", default=None)
    sub = p.add_subparsers(dest="cmd", required=True)
    b = sub.add_parser("baseline")
    b.add_argument("--runs", type=int, default=3)
    sub.add_parser("coverage")
    r = sub.add_parser("run")
    r.add_argument("edits")
    r.add_argument("--workers", type=int, default=3)
    r.add_argument("--timed")
    r.add_argument("--full")
    r.add_argument("--kill-only", action="store_true",
                   help="kill rows only, every test; no --list runs, no timing")
    r.add_argument("--since-only", action="store_true",
                   help="everything but the kill row, which comes from KILL_FROM")
    a = p.parse_args()
    ctx = Ctx(a)
    {"baseline": cmd_baseline, "coverage": cmd_coverage, "run": cmd_run}[a.cmd](ctx, a)


if __name__ == "__main__":
    main()
