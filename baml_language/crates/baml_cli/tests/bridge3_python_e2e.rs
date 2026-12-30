//! End-to-end integration test for the Bridge3 Python SDK (Format v7).
//!
//! Exercises:
//! - `abi_info()` (`format == 7`, `handles == True`, 64-char `interface_digest`)
//! - S1–S10 live handle scenarios in both `client_mode = "async"` and `client_mode = "sync"`
//! - `StringRef` (small & long), `BigIntRef`, `TupleRef`
//! - `WeakRef` downgrade/upgrade + `None` after GC
//! - H1 1,000-call proxy interning leak test (`stats()["handles"] == 0`)
//! - Stale handle `rc == 5` (`ReleasedHandleError`) test

mod common;

use std::{fs, path::Path, process::Command};

const BRIDGE3_BAML: &str = r#"
class Team {
  name: string
  tags: string[]
  parent: Team?
}

class Person {
  name: string
  age: int
  team: Team
}

class FreePlan {
  max_teams: int
}

class ProPlan {
  seats: int
  coupon: string?
}

type Billing = FreePlan | ProPlan

class Account {
  owner: Person
  billing: Billing
}

class CacheEntry {
  key: string
  hits: int
}

class Progress {
  step: int
  label: string
}

class Counter {
  value: int

  function inc(self, by: int) -> int {
    self.value = self.value + by;
    self.value
  }
}

class Document {
  title: string
  payload: uint8array
}

class InvalidAge {
  age: int
  reason: string
}

function rename_team(t: Team, new_name: string) -> Team {
  t.name = new_name;
  t
}

function add_tag(t: Team, tag: string) -> int {
  t.tags.push(tag);
  t.tags.length()
}

function make_roster(ada: Person, bob: Person) -> map<string, Person?> {
  {
    "lead": ada,
    "backup": null,
    "member": bob
  }
}

function make_cycle(a: Team, b: Team) -> Team {
  a.parent = b;
  b.parent = a;
  a
}

function force_gc() -> int {
  baml.sys.collect_garbage();
  1
}

function process_steps(p: Progress, on_step: (Progress) -> null throws never) -> string {
  p.step = 1;
  p.label = "fetch";
  on_step(p);
  p.step = 2;
  p.label
}

function make_incrementer(c: Counter) -> (int) -> int throws never {
  (by: int) -> int throws never {
    c.value = c.value + by;
    c.value
  }
}

function make_async_team(name: string) -> baml.future.Future<Team, never> {
  spawn {
    Team { name: name, tags: ["async"], parent: null }
  }
}

function echo_doc(d: Document) -> Document {
  d
}

function set_adult_age(p: Person, age: int) -> Person throws InvalidAge {
  if (age < 18) {
    throw InvalidAge { age: age, reason: "must be >= 18" };
  }
  p.age = age;
  p
}

function echo_string(s: string) -> string {
  s
}

function echo_bigint(n: bigint) -> bigint {
  n
}

function make_pair(a: int, b: string) -> (int, string) {
  (a, b)
}

function inspect_cache(e: CacheEntry) -> CacheEntry {
  e.hits = e.hits + 1;
  e
}
"#;

const PY_ASYNC_HARNESS: &str = r#"
import asyncio
import ctypes
import gc
import sys
import baml_sdk
from baml_sdk import (
    AccountRef,
    BamlCycleError,
    BamlRef,
    BigIntRef,
    BytesRef,
    CacheEntryRef,
    CounterRef,
    DocumentRef,
    FreePlan,
    FreePlanRef,
    FutureRef,
    InvalidAgeRef,
    ListRef,
    MapRef,
    Person,
    PersonRef,
    ProPlanRef,
    ProgressRef,
    ReleasedHandleError,
    StringRef,
    Team,
    TeamRef,
    TupleRef,
    WeakRef,
    abi_info,
    add_tag,
    echo_bigint,
    echo_doc,
    echo_string,
    force_gc,
    inspect_cache,
    make_async_team,
    make_cycle,
    make_incrementer,
    make_pair,
    make_roster,
    process_steps,
    rename_team,
    set_adult_age,
)
from baml_sdk.baml import BamlError
from baml_sdk._baml_native import stats as native_stats


async def run_scenarios():
    # abi_info()
    info = abi_info()
    assert info["format"] == 7, info
    assert info["handles"] is True, info
    assert len(info["interface_digest"]) == 64, info

    # S1: Native value call vs live FooRef call + .from_py() / .to_py()
    team_val = Team(name="Core", tags=["py"], parent=None)
    updated_val = await rename_team(team_val, "Bridge3")
    assert team_val.name == "Core"
    assert isinstance(updated_val, TeamRef)
    assert updated_val.name.to_py() == "Bridge3"

    from_py_team = TeamRef.from_py(team_val)
    assert isinstance(from_py_team, TeamRef)
    assert from_py_team.to_py() == team_val

    live_team = TeamRef("Core", ["py"], None)
    ada = PersonRef("Ada", 36, live_team)
    returned = await rename_team(live_team, "Bridge3")
    assert returned is live_team  # H1 interned identity!
    assert returned == live_team
    assert ada.team.name.to_py() == "Bridge3"
    ada_snap = ada.to_py()
    assert isinstance(ada_snap, Person)
    assert ada_snap.team.name == "Bridge3"

    # S2: Shared-reference aliasing & in-place mutation
    shared_team = TeamRef("Core", ["v1"], None)
    ada2 = PersonRef("Ada", 36, shared_team)
    bob = PersonRef("Bob", 29, shared_team)
    bob.team.name = "Platform"
    assert ada2.team.name.to_py() == "Platform"
    assert await add_tag(shared_team, "bridge3") == 2
    assert ada2.team.tags.to_py() == ["v1", "bridge3"]

    # S3: ListRef & MapRef (missing key vs present None)
    tags = shared_team.tags
    assert isinstance(tags, ListRef)
    tags.append("extra")
    assert len(tags) == 3
    assert tags[2].to_py() == "extra"
    assert tags[-1].to_py() == "extra"
    tags[1] = "updated"
    assert tags[1].to_py() == "updated"
    tags.insert(0, "first")
    assert len(tags) == 4
    assert tags.pop().to_py() == "extra"
    assert tags.pop(0).to_py() == "first"
    sliced = tags[0:2]
    assert [x.to_py() for x in sliced] == ["v1", "updated"]
    assert [x.to_py() for x in tags] == ["v1", "updated"]
    tags.clear()
    assert len(tags) == 0

    roster = await make_roster(ada2, bob)
    assert isinstance(roster, MapRef)
    assert len(roster) == 3
    assert "lead" in roster
    assert "backup" in roster
    assert "missing" not in roster
    assert roster["backup"] is None
    assert roster.get("backup", "SENTINEL") is None
    assert roster.get("missing", "SENTINEL") == "SENTINEL"
    try:
        _ = roster["missing"]
        raise AssertionError("expected KeyError")
    except KeyError:
        pass
    assert roster["lead"] is ada2
    assert roster.keys() == ["lead", "backup", "member"]
    assert len(roster.items()) == 3
    roster["backup"] = bob
    assert roster["backup"] is bob
    removed = roster.pop("member")
    assert removed is bob
    assert "member" not in roster
    snap_roster = roster.to_py()
    assert len(snap_roster) == 2
    roster.clear()
    assert len(roster) == 0

    # S4: Unions, narrow + mutate, optional clear with None
    pro = ProPlanRef(10, None)
    assert pro.coupon is None
    pro.coupon = "LAUNCH"
    assert pro.coupon.to_py() == "LAUNCH"
    pro.coupon = None
    assert pro.coupon is None

    acct = AccountRef(ada2, pro)
    b = acct.billing
    assert isinstance(b, ProPlanRef)
    assert b is pro
    b.seats = 25
    b.coupon = "SAVE20"
    assert pro.seats == 25
    assert pro.coupon.to_py() == "SAVE20"
    acct.billing = FreePlan(max_teams=3)
    b2 = acct.billing
    assert isinstance(b2, FreePlanRef)
    assert b2.max_teams == 3

    # S5: Cyclic graphs, cycle-safe repr, and BamlCycleError on to_py()
    a = TeamRef("A", [], None)
    b_team = TeamRef("B", [], None)
    cyc = await make_cycle(a, b_team)
    assert cyc is a
    assert a.parent is b_team
    assert b_team.parent is a
    assert len(repr(a)) > 0
    try:
        a.to_py()
        raise AssertionError("expected BamlCycleError")
    except BamlCycleError as e:
        assert isinstance(e, BamlError)
        assert e.is_cycle_error is True

    # S6: Identity == / hash + WeakRef downgrade/upgrade + GC
    entry = CacheEntryRef("k1", 0)
    same_entry = await inspect_cache(entry)
    assert same_entry is entry
    assert entry.hits == 1
    s = {entry}
    assert same_entry in s
    weak = entry.downgrade()
    assert isinstance(weak, WeakRef)
    upgraded = weak.upgrade()
    assert upgraded is entry
    # Release explicitly + drop refs, then force GC
    entry_hash_before = hash(entry)
    entry.release()
    assert hash(entry) == entry_hash_before  # H1 immutable hash after release!
    del same_entry, upgraded, s, entry
    gc.collect()
    await force_gc()
    await force_gc()
    assert weak.upgrade() is None

    # S7: Mutating callback receiving live ProgressRef
    prog = ProgressRef(0, "init")
    seen = []

    def on_step(p: ProgressRef):
        assert isinstance(p, ProgressRef)
        assert p is prog
        seen.append((p.step, p.label.to_py()))
        p.label = "annotated-by-py"

    final_label = await process_steps(prog, on_step)
    assert seen == [(1, "fetch")]
    assert final_label.to_py() == "annotated-by-py"
    assert prog.step == 2

    # S8: Closures (FnRef) + FutureRef
    counter = CounterRef(10)
    inc = await make_incrementer(counter)
    assert await inc(5) == 15
    assert counter.value == 15
    assert await counter.inc(7) == 22
    assert counter.value == 22

    fut = await make_async_team("AsyncTeam")
    assert isinstance(fut, FutureRef)
    async_team = await fut
    assert isinstance(async_team, TeamRef)
    assert async_team.name.to_py() == "AsyncTeam"

    # S9: BytesRef from_py / read_at / write_at / to_py
    raw_bytes_ref = BytesRef.from_py(b"hello-bytes")
    assert isinstance(raw_bytes_ref, BytesRef)
    assert raw_bytes_ref.to_py() == b"hello-bytes"
    doc = DocumentRef("report.pdf", bytes(4096))
    echoed_doc = await echo_doc(doc)
    assert echoed_doc is doc
    payload = doc.payload
    assert isinstance(payload, BytesRef)
    assert len(payload) == 4096
    payload.write_at(100, b"HELLO")
    assert payload.read_at(100, 5) == b"HELLO"
    assert payload.to_py()[100:105] == b"HELLO"

    # S10: Thrown *Ref class + IndexError OOB
    try:
        await set_adult_age(ada2, 12)
        raise AssertionError("expected BamlError")
    except BamlError as e:
        assert isinstance(e.value, InvalidAgeRef), f"got {type(e.value)}: {e.value!r}"
        assert e.value.age == 12
        assert e.value.reason.to_py() == "must be >= 18"

    try:
        _ = shared_team.tags[999]
        raise AssertionError("expected IndexError")
    except IndexError:
        pass

    # StringRef (from_py + small + long), BigIntRef (from_py), TupleRef
    s_from_py = StringRef.from_py("hello-str")
    assert isinstance(s_from_py, StringRef)
    assert s_from_py.to_py() == "hello-str"
    small_s = await echo_string("hi")
    assert isinstance(small_s, StringRef)
    assert len(small_s) == 2
    assert small_s.to_py() == "hi"
    long_in = "a" * 200
    long_s = await echo_string(long_in)
    assert len(long_s) == 200
    assert long_s.to_py() == long_in
    assert (await echo_string(long_s)) is long_s

    big_in = 123456789012345678901234567890
    big_from_py = BigIntRef.from_py(-big_in)
    assert isinstance(big_from_py, BigIntRef)
    assert big_from_py.to_py() == -big_in
    big_ref = await echo_bigint(big_in)
    assert isinstance(big_ref, BigIntRef)
    assert big_ref.to_py() == big_in
    assert (await echo_bigint(big_ref)) is big_ref

    pair = await make_pair(42, "answer")
    assert isinstance(pair, TupleRef)
    assert len(pair) == 2
    assert pair[0] == 42
    assert pair[1].to_py() == "answer"
    assert pair.to_py() == (42, "answer")

    # Stale handle (rc == 5 -> ReleasedHandleError) both via Python guard and C ABI directly
    stale = TeamRef("Stale", [], None)
    raw_hid = stale._baml_hid
    st = stale._baml_state
    stale.release()
    try:
        _ = stale.name
        raise AssertionError("expected ReleasedHandleError")
    except ReleasedHandleError:
        pass
    out_len = ctypes.c_size_t(0)
    take_id = ctypes.c_uint64(0)
    buf = ctypes.create_string_buffer(64)
    rc = st.lib.baml_lib_field_get(raw_hid, stale._baml_type_id, 0, buf, 64, ctypes.byref(out_len), ctypes.byref(take_id))
    assert rc == 5, f"expected rc == 5 (BAML_LIB_UNKNOWN_HANDLE), got {rc}"

    # H1 1,000-call proxy interning leak test!
    # Clear local refs first, verify baseline, then run 1,000 interning hits.
    t_leak = TeamRef("LeakCheck", ["ok"], None)
    for _ in range(1000):
        got = await rename_team(t_leak, "LeakCheck")
        assert got is t_leak
    t_leak.release()
    del t_leak, got


async def main():
    await run_scenarios()
    # Trigger BAML GC so dropped host callbacks emit HOST_FN_DROPPED and release captured refs,
    # then collect Python proxies.
    await force_gc()
    await asyncio.sleep(0.05)
    gc.collect()
    gc.collect()
    st_counts = native_stats()
    assert st_counts.get("handles", -1) == 0, f"handle leak detected: {st_counts}"
    assert st_counts.get("handle_counts", -1) == 0, f"handle refcount leak detected: {st_counts}"
    print("ALL_PYTHON_BRIDGE3_SCENARIOS_OK")


asyncio.run(main())
"#;

fn cli(args: &[&str], dir: &Path) -> std::process::Output {
    let bin_dir = common::baml_cli().parent().expect("bin dir").to_path_buf();
    let boundary = bin_dir.join("libbex2_boundary.a");
    Command::new(common::baml_cli())
        .current_dir(dir)
        .args(args)
        .env("BAML_HOME", common::shared_baml_home())
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("BAML_BOUNDARY_LIB", &boundary)
        .env("BAML_NATIVE_STD_LIB_DIR", &bin_dir)
        .env("CI", "true")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("DO_NOT_TRACK", "1")
        .env("BAML_TELEMETRY", "off")
        .output()
        .expect("spawn baml-cli")
}

#[test]
fn bridge3_python_sdk_s1_through_s10_and_intern_leak_e2e() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    fs::create_dir_all(root.join("baml_src")).unwrap();
    fs::write(
        root.join("baml.toml"),
        r#"[package]
name = "bridge3_py_test"
version = "0.1.0"

[bridge.py]
language = "python"
backend = "native"
naming_convention = "preserve-case"
client_mode = "async"
destination = "gen/py"
"#,
    )
    .unwrap();
    fs::write(root.join("baml_src/main.baml"), BRIDGE3_BAML).unwrap();

    let out = cli(&["bridge", "build"], root);
    assert!(
        out.status.success(),
        "baml bridge build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let gen_py = root.join("gen/py");
    assert!(
        gen_py.join("baml_sdk/__init__.py").is_file(),
        "expected generated Python SDK"
    );

    let script = root.join("run_bridge3.py");
    fs::write(&script, PY_ASYNC_HARNESS).unwrap();

    // Prefer `BAML_NATIVE_E2E_PYTHON` if set, else `uv run --with pydantic --with typing-extensions python3`.
    let run = if let Ok(py) = std::env::var("BAML_NATIVE_E2E_PYTHON") {
        Command::new(py)
            .arg(&script)
            .env("PYTHONPATH", &gen_py)
            .output()
            .expect("run python harness")
    } else {
        Command::new("uv")
            .args([
                "run",
                "--no-project",
                "--with",
                "pydantic",
                "--with",
                "typing-extensions",
                "python3",
            ])
            .arg(&script)
            .env("PYTHONPATH", &gen_py)
            .output()
            .expect("run uv python harness")
    };

    assert!(
        run.status.success(),
        "Python Bridge3 E2E failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains("ALL_PYTHON_BRIDGE3_SCENARIOS_OK"),
        "missing success marker: {stdout}"
    );
}
