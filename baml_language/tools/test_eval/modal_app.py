"""Run the test-selection evaluation's edits on Modal.

    uv run --with modal modal run modal_app.py::upload           # once: repo bundle + coverage
    uv run --with modal modal run modal_app.py::baseline         # per-platform baseline (3 runs)
    uv run --with modal modal run modal_app.py::run --edits EDITS.jsonl [--timed IDS] [--full IDS]
    uv run --with modal modal run --detach modal_app.py::run --edits E --tag T  # disconnect-safe
    uv run --with modal modal run modal_app.py::collect --edits E --tag T       # after a disconnect

Each call runs one edit in its own container, through the same
`run_edits.run_edit` the local backend uses; records stream back to
results/edits.jsonl here, tagged platform=modal-..., so the two backends mix
freely and a rerun resumes. Batches of BATCH edits are submitted at a time,
so a tripwire pause stops new work within one batch.
"""
import json
import os
import subprocess
import sys
import time
import types

import modal

HERE = os.path.dirname(os.path.abspath(__file__))
BAML_LANGUAGE = os.path.abspath(os.path.join(HERE, "..", ".."))
REPO = os.path.expanduser("~/views/baml-in-baml")
CPU, MEMORY_MIB = 4, 8 * 1024  # pilot peak RSS 3.9 GB
# Edits submitted at once; a pause tripwire stops new work at a batch boundary,
# and each batch waits for its slowest edit. Kill-only runs have no pause
# tripwire, so they can go as one batch.
BATCH = int(os.environ.get("TEST_EVAL_BATCH", "50"))
# `s15 sweep baml src` needs ~8 min on Modal (bib/compiler README: 15m).
TEST_TIMEOUT = os.environ.get("TEST_EVAL_TIMEOUT", "15m")

app = modal.App("baml-test-eval")
vol = modal.Volume.from_name("baml-test-eval", create_if_missing=True)

BAML_ROOT = os.path.abspath(os.path.join(BAML_LANGUAGE, ".."))
SRC_TGZ = os.path.join(HERE, "results", "baml-src.tgz")


def _source_tarball():
    """The baml repo's tracked and untracked-not-ignored files (crates include
    files from outside baml_language, so the whole repo, ~250 MB), rebuilt
    only when missing; delete it to pick up source changes."""
    if not os.path.exists(SRC_TGZ):
        os.makedirs(os.path.dirname(SRC_TGZ), exist_ok=True)
        files = subprocess.run(["git", "-C", BAML_ROOT, "ls-files", "-co", "--exclude-standard", "-z"],
                               check=True, capture_output=True).stdout
        # COPYFILE_DISABLE: no macOS `._*` AppleDouble files (protoc reads them).
        subprocess.run(["tar", "--null", "-T", "-", "-czf", SRC_TGZ], cwd=BAML_ROOT,
                       input=files, check=True, env=dict(os.environ, COPYFILE_DISABLE="1"))
    return SRC_TGZ


def _baml_sha():
    """The baml commit being built (the tarball has no .git); remote
    containers never rebuild the image, so they don't need the real value."""
    try:
        return subprocess.run(["git", "-C", BAML_ROOT, "rev-parse", "HEAD"], check=True,
                              capture_output=True, text=True).stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        return "unknown"


# The toolchain comes from baml_language/rust-toolchain.toml (rustup reads it).
image = (
    modal.Image.debian_slim(python_version="3.12")
    .apt_install("git", "curl", "build-essential", "pkg-config", "libssl-dev", "clang",
                 "protobuf-compiler", "cmake")
    .run_commands("curl -sSf https://sh.rustup.rs | sh -s -- -y --default-toolchain none")
    .env({"PATH": "/root/.cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"})
    .add_local_file(_source_tarball() if modal.is_local() else SRC_TGZ, "/tmp/baml-src.tgz", copy=True)
    .run_commands(
        "mkdir -p /src/baml && tar -xzf /tmp/baml-src.tgz -C /src/baml && rm /tmp/baml-src.tgz",
        f"cd /src/baml/baml_language && BAML_GIT_SHA={_baml_sha()} cargo build --release -p baml_cli"
        " && cp target/release/baml-cli /usr/local/bin/baml-cli && rm -rf target",
    )
)
# The eval scripts are mounted last, outside the build, so editing them
# never rebuilds Rust; test_order_sim.py sits one level up, as in the repo.
image = image.add_local_dir(
    HERE, "/eval/test_eval",
    ignore=["results", "lex_dump/target", "__pycache__"],
).add_local_file(os.path.join(HERE, "..", "test_order_sim.py"), "/eval/test_order_sim.py")
EVAL_DIR = "/eval/test_eval"


def _ctx(results="/tmp/results"):
    """A run_edits.Ctx for the container's clone of the repo."""
    sys.path.insert(0, EVAL_DIR)
    import run_edits
    repo = "/tmp/repo"
    if not os.path.exists(repo):
        subprocess.run(["git", "clone", "-q", "/data/repo.bundle", repo], check=True)
        head = open("/data/head").read().strip()
        subprocess.run(["git", "-C", repo, "checkout", "-q", "--detach", head], check=True)
    os.makedirs(results, exist_ok=True)
    if os.path.exists("/data/coverage.json"):
        subprocess.run(["cp", "/data/coverage.json", os.path.join(results, "coverage.json")], check=True)
    a = types.SimpleNamespace(
        repo=repo, project="bib/compiler", baml="/usr/local/bin/baml-cli", results=results,
        max_concurrency=CPU, test_timeout=TEST_TIMEOUT,
        platform=f"modal-{os.uname().machine}")
    return run_edits, run_edits.Ctx(a)


# memory=(request, limit): a runaway mutant is killed at 2x the request instead
# of growing to 60+ GB (billed); normal Linux runs can pass 16 GB. One retry
# covers preemption.
@app.function(image=image, volumes={"/data": vol}, cpu=CPU, memory=(MEMORY_MIB, 4 * MEMORY_MIB),
              timeout=2 * 3600, retries=1, max_containers=50)
def run_edit_remote(edit, timed, full, kill_only=False, since_only=False, tag=""):
    """Each record also lands on the volume under records/TAG/, so a detached
    run survives the local driver going away; `collect` fetches them."""
    run_edits, ctx = _ctx()
    try:
        wt = run_edits.worktree(ctx, 1)
        rec = run_edits.run_edit(ctx, wt, edit, timed, full, kill_only, since_only)
    except Exception as e:  # noqa: BLE001 - recorded, not lost
        rec = {"id": edit["id"], "kind": edit["kind"], "status": "crash",
               "platform": ctx.platform, "error": repr(e)[-1000:]}
    if tag:
        os.makedirs(f"/data/records/{tag}", exist_ok=True)
        with open(f"/data/records/{tag}/{edit['id']}.json", "w") as f:
            json.dump(rec, f)
        vol.commit()
    return rec


@app.function(image=image, volumes={"/data": vol}, cpu=CPU, memory=MEMORY_MIB, timeout=3 * 3600)
def baseline_remote(runs):
    run_edits, ctx = _ctx()
    wt = run_edits.worktree(ctx, 0)
    run_edits.reset(wt, ctx.head)
    project = os.path.join(wt, ctx.project_rel)
    out = []
    for _ in range(runs):
        r = run_edits.run_tests(ctx, project)
        r.update(platform=ctx.platform, binary_sha=ctx.binary_sha, head=ctx.head)
        out.append(r)
    return out


@app.local_entrypoint()
def upload():
    """Bundle the repo and send it, its pinned HEAD and coverage.json, to the volume."""
    head = subprocess.run(["git", "-C", REPO, "rev-parse", "HEAD"], check=True,
                          capture_output=True, text=True).stdout.strip()
    bundle = os.path.join(HERE, "results", "repo.bundle")
    os.makedirs(os.path.dirname(bundle), exist_ok=True)
    subprocess.run(["git", "-C", REPO, "bundle", "create", bundle, "--all"], check=True)
    with open(os.path.join(HERE, "results", "head"), "w") as f:
        f.write(head)
    with vol.batch_upload(force=True) as b:
        b.put_file(bundle, "/repo.bundle")
        b.put_file(os.path.join(HERE, "results", "head"), "/head")
        cov = os.path.join(HERE, "results", "coverage.json")
        if os.path.exists(cov):
            b.put_file(cov, "/coverage.json")
    print(f"uploaded bundle at {head}")


@app.local_entrypoint()
def baseline(runs: int = 3):
    out = baseline_remote.remote(runs)
    with open(os.path.join(HERE, "results", "baseline.jsonl"), "a") as f:
        for r in out:
            f.write(json.dumps(r) + "\n")
            print(f"baseline ({r['platform']}): {r['wall_s']}s")


def _local(edits, timed="", full="", results=""):
    sys.path.insert(0, HERE)
    import run_edits
    a = types.SimpleNamespace(
        repo=REPO, project="bib/compiler",
        baml=os.path.join(HERE, "results", "bin", "baml-cli"),
        results=os.path.abspath(results) if results else os.path.join(HERE, "results"),
        max_concurrency=CPU, test_timeout=TEST_TIMEOUT, platform=None, edits=edits,
        timed=timed or None, full=full or None)
    ctx = run_edits.Ctx(a)
    sink = run_edits.Sink(ctx, 0)
    return run_edits, a, sink


def _fetch(sink, tag, ids):
    """Add every record on the volume for these ids not yet in edits.jsonl."""
    done = sink.done()
    try:
        names = [e.path for e in vol.listdir(f"records/{tag}")]
    except Exception:  # noqa: BLE001 - nothing written yet
        names = []
    for name in names:
        eid = os.path.basename(name)[:-len(".json")]
        if eid in ids and eid not in done:
            sink.add(json.loads(b"".join(vol.read_file(name))))
    return ids - sink.done()


@app.local_entrypoint()
def run(edits: str, timed: str = "", full: str = "", kill_only: bool = False,
        since_only: bool = False, tag: str = "", poll_s: int = 60, results: str = ""):
    """With --tag, inputs are spawned all at once and records go to the volume:
    run with `modal run --detach`, and if this driver dies, `collect` later.
    Without --tag, the old batched starmap (records only stream back here)."""
    run_edits, a, sink = _local(edits, timed, full, results)
    all_edits, todo, timed_ids, full_ids = run_edits.load_todo(a, sink)
    sink.total = len(all_edits)
    args = [(e, e["id"] in timed_ids, e["id"] in full_ids, kill_only, since_only, tag)
            for e in todo]
    if tag:
        run_edit_remote.spawn_map(*zip(*args))  # map-style: one iterable per parameter
        print(f"spawned {len(args)} edits; records go to volume records/{tag}", flush=True)
        left, last = {e["id"] for e in todo}, time.monotonic()
        # An input that fails before writing its record (OOM kill, bad call)
        # never shows up; give up once nothing has landed for longer than a
        # retried input can take.
        while left and time.monotonic() - last < 2 * 2 * 3600:
            time.sleep(poll_s)
            n = len(left)
            left = _fetch(sink, tag, left)
            if len(left) < n:
                last = time.monotonic()
            print(f"{len(left)} edits still running", flush=True)
        if left:
            print(f"gave up on {len(left)} edits with no record: {sorted(left)[:20]}", flush=True)
        sink.close()
        return
    for i in range(0, len(args), BATCH):
        if sink.paused.is_set():
            break
        batch = args[i:i + BATCH]
        errors = []
        for rec in run_edit_remote.starmap(batch, order_outputs=False, return_exceptions=True):
            if isinstance(rec, Exception):
                print(f"remote error: {rec!r}", flush=True)
                errors.append(repr(rec)[-500:])
                continue
            sink.add(rec)
        # Inputs that failed remotely (OOM kills, timeouts) come back without
        # their edit; every edit of the batch still missing is one of them.
        done = sink.done()
        for e, *_ in batch:
            if e["id"] not in done:
                sink.add({"id": e["id"], "kind": e["kind"], "status": "crash",
                          "platform": "modal", "error": "; ".join(errors)[-1000:]})
    sink.close()


@app.local_entrypoint()
def collect(edits: str, tag: str, results: str = ""):
    """Fetch a detached run's records from the volume into edits.jsonl."""
    run_edits, a, sink = _local(edits, results=results)
    all_edits, todo, _, _ = run_edits.load_todo(a, sink)
    sink.total = len(all_edits)
    left = _fetch(sink, tag, {e["id"] for e in todo})
    sink.close()
    print(f"{len(left)} edits not on the volume yet (still running, or lost to an OOM kill)")
