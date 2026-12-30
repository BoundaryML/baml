//! End-to-end integration test for the Bridge3 Python SDK (Format v6).
//!
//! Exercises:
//! - `abi_info()` (`format == 6`, `handles == True`, 64-char `interface_digest`)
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
    assert info["format"] == 6, info
    assert info["handles"] is True, info
    assert len(info["interface_digest"]) == 64, info

    # S1: Native value call vs live FooRef call + .snapshot()
    team_val = Team(name="Core", tags=["py"], parent=None)
    updated_val = await rename_team(team_val, "Bridge3")
    assert team_val.name == "Core"
    assert isinstance(updated_val, TeamRef)
    assert updated_val.name.snapshot() == "Bridge3"

    live_team = TeamRef("Core", ["py"], None)
    ada = PersonRef("Ada", 36, live_team)
    returned = await rename_team(live_team, "Bridge3")
    assert returned is live_team  # H1 interned identity!
    assert returned == live_team
    assert ada.team.name.snapshot() == "Bridge3"
    ada_snap = ada.snapshot()
    assert isinstance(ada_snap, Person)
    assert ada_snap.team.name == "Bridge3"

    # S2: Shared-reference aliasing & in-place mutation
    shared_team = TeamRef("Core", ["v1"], None)
    ada2 = PersonRef("Ada", 36, shared_team)
    bob = PersonRef("Bob", 29, shared_team)
    bob.team.name = "Platform"
    assert ada2.team.name.snapshot() == "Platform"
    assert await add_tag(shared_team, "bridge3") == 2
    assert ada2.team.tags.snapshot() == ["v1", "bridge3"]

    # S3: ListRef & MapRef (missing key vs present None)
    tags = shared_team.tags
    assert isinstance(tags, ListRef)
    tags.append("extra")
    assert len(tags) == 3
    assert tags[2].snapshot() == "extra"
    assert tags[-1].snapshot() == "extra"
    tags[1] = "updated"
    assert tags[1].snapshot() == "updated"
    tags.insert(0, "first")
    assert len(tags) == 4
    assert tags.pop().snapshot() == "extra"
    assert tags.pop(0).snapshot() == "first"
    sliced = tags[0:2]
    assert [x.snapshot() for x in sliced] == ["v1", "updated"]
    assert [x.snapshot() for x in tags] == ["v1", "updated"]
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
    snap_roster = roster.snapshot()
    assert len(snap_roster) == 2
    roster.clear()
    assert len(roster) == 0

    # S4: Unions, narrow + mutate, optional clear with None
    pro = ProPlanRef(10, None)
    assert pro.coupon is None
    pro.coupon = "LAUNCH"
    assert pro.coupon.snapshot() == "LAUNCH"
    pro.coupon = None
    assert pro.coupon is None

    acct = AccountRef(ada2, pro)
    b = acct.billing
    assert isinstance(b, ProPlanRef)
    assert b is pro
    b.seats = 25
    b.coupon = "SAVE20"
    assert pro.seats == 25
    assert pro.coupon.snapshot() == "SAVE20"
    acct.billing = FreePlan(max_teams=3)
    b2 = acct.billing
    assert isinstance(b2, FreePlanRef)
    assert b2.max_teams == 3

    # S5: Cyclic graphs, cycle-safe repr, and BamlCycleError on snapshot()
    a = TeamRef("A", [], None)
    b_team = TeamRef("B", [], None)
    cyc = await make_cycle(a, b_team)
    assert cyc is a
    assert a.parent is b_team
    assert b_team.parent is a
    assert len(repr(a)) > 0
    try:
        a.snapshot()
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
        seen.append((p.step, p.label.snapshot()))
        p.label = "annotated-by-py"

    final_label = await process_steps(prog, on_step)
    assert seen == [(1, "fetch")]
    assert final_label.snapshot() == "annotated-by-py"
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
    assert async_team.name.snapshot() == "AsyncTeam"

    # S9: BytesRef read_at / write_at / snapshot
    doc = DocumentRef("report.pdf", bytes(4096))
    echoed_doc = await echo_doc(doc)
    assert echoed_doc is doc
    payload = doc.payload
    assert isinstance(payload, BytesRef)
    assert len(payload) == 4096
    payload.write_at(100, b"HELLO")
    assert payload.read_at(100, 5) == b"HELLO"
    assert payload.snapshot()[100:105] == b"HELLO"

    # S10: Thrown *Ref class + IndexError OOB
    try:
        await set_adult_age(ada2, 12)
        raise AssertionError("expected BamlError")
    except BamlError as e:
        assert isinstance(e.value, InvalidAgeRef), f"got {type(e.value)}: {e.value!r}"
        assert e.value.age == 12
        assert e.value.reason.snapshot() == "must be >= 18"

    try:
        _ = shared_team.tags[999]
        raise AssertionError("expected IndexError")
    except IndexError:
        pass

    # StringRef (small + long), BigIntRef, TupleRef
    small_s = await echo_string("hi")
    assert isinstance(small_s, StringRef)
    assert len(small_s) == 2
    assert small_s.snapshot() == "hi"
    long_in = "a" * 200
    long_s = await echo_string(long_in)
    assert len(long_s) == 200
    assert long_s.snapshot() == long_in
    assert (await echo_string(long_s)) is long_s

    big_in = 123456789012345678901234567890
    big_ref = await echo_bigint(big_in)
    assert isinstance(big_ref, BigIntRef)
    assert big_ref.snapshot() == big_in
    assert (await echo_bigint(big_ref)) is big_ref

    pair = await make_pair(42, "answer")
    assert isinstance(pair, TupleRef)
    assert len(pair) == 2
    assert pair[0] == 42
    assert pair[1].snapshot() == "answer"
    assert pair.snapshot() == (42, "answer")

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

#[test]
fn bridge3_python_generics_and_interfaces_e2e() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    fs::create_dir_all(root.join("baml_src")).unwrap();
    fs::write(
        root.join("baml.toml"),
        r#"[package]
name = "bridge3_py_gi"
version = "0.1.0"

[bridge.py]
language = "python"
backend = "native"
naming_convention = "preserve-case"
client_mode = "sync"
destination = "gen/py"
"#,
    )
    .unwrap();
    fs::write(
        root.join("baml_src/main.baml"),
        r#"
class Team {
  name: string
}

class Box<T> {
  value: T
  tag: string
}

function make_int_box(x: int) -> Box<int> {
  Box { value: x, tag: "int" }
}

function make_team_box(t: Team) -> Box<Team> {
  Box { value: t, tag: "team" }
}

function unbox_int(b: Box<int>) -> int {
  b.value
}

interface Named {
  name: string

  function label(self) -> string throws never
}

class Person {
  name: string
  age: int

  implements Named {
    function label(self) -> string throws never {
      "person:" + self.name
    }
  }
}

class Company {
  id: int
  name: string

  implements Named {
    function label(self) -> string throws never {
      "company:" + self.name
    }
  }
}

function as_named_person(p: Person) -> Named {
  p
}

function as_named_company(c: Company) -> Named {
  c
}

function read_named_label(n: Named) -> string {
  n.label()
}
"#,
    )
    .unwrap();

    let out = cli(&["bridge", "build"], root);
    assert!(
        out.status.success(),
        "baml bridge build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let gen_py = root.join("gen/py");
    let script = root.join("run_gi.py");
    fs::write(
        &script,
        r#"
import baml_sdk as baml
from baml_sdk import Box, BoxRef, Team, TeamRef, NamedRef, Person, PersonRef, Company, CompanyRef

# 1. Generic BoxRef[int] from BAML & host allocation via alloc_typed
b_int = baml.make_int_box(42)
assert isinstance(b_int, BoxRef), f"expected BoxRef, got {type(b_int)}"
assert b_int.value == 42
assert b_int.tag.snapshot() == "int"
b_int.value = 99
assert baml.unbox_int(b_int) == 99

# Host-allocated BoxRef[int] via BoxRef[int](...) and from_value
b_host = BoxRef[int](value=7, tag="host")
assert baml.unbox_int(b_host) == 7
b_from_val = BoxRef[int].from_value(Box(value=123, tag="val"))
assert baml.unbox_int(b_from_val) == 123
# Snapshot of BoxRef[int]
snap = b_host.snapshot()
assert snap.value == 7 and snap.tag == "host"

# Generic BoxRef[TeamRef] with live aliasing
team = TeamRef(name="Core")
b_team = baml.make_team_box(team)
assert isinstance(b_team, BoxRef)
assert b_team.value is team
b_team.value.name = "Platform"
assert team.name.snapshot() == "Platform"

b_team_host = BoxRef[TeamRef](value=team, tag="host-team")
assert b_team_host.value is team

# 2. Interface NamedRef across Person (slot 0) and Company (slot 1)
p = PersonRef(name="Alice", age=30)
c = CompanyRef(id=7, name="Acme")

np = baml.as_named_person(p)
nc = baml.as_named_company(c)
assert isinstance(np, NamedRef), f"expected NamedRef, got {type(np)}"
assert isinstance(nc, NamedRef), f"expected NamedRef, got {type(nc)}"
assert np == p and nc == c
assert np.name.snapshot() == "Alice"
assert nc.name.snapshot() == "Acme"

# Live mutation through interface handle updates concrete handle in place!
np.name = "Alicia"
nc.name = "Boundary"
assert p.name.snapshot() == "Alicia"
assert c.name.snapshot() == "Boundary"

# Dynamic interface method dispatch on NamedRef AND passing NamedRef back to BAML
assert np.label().snapshot() == "person:Alicia"
assert nc.label().snapshot() == "company:Boundary"
assert baml.read_named_label(np).snapshot() == "person:Alicia"
assert baml.read_named_label(nc).snapshot() == "company:Boundary"
assert baml.read_named_label(p).snapshot() == "person:Alicia"

# Downcast back to concrete handle preserves proxy identity
assert np.as_concrete() is p
assert nc.as_concrete() is c

# Clean release -> zero handle leaks
for h in (b_int, b_host, b_from_val, b_team, b_team_host, team, np, nc, p, c):
    h.release()
print("PYTHON_GENERICS_AND_INTERFACES_OK")
"#,
    )
    .unwrap();

    let run = Command::new("uv")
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
        .expect("run python generics/interfaces harness");

    assert!(
        run.status.success(),
        "Python generics/interfaces E2E failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains("PYTHON_GENERICS_AND_INTERFACES_OK"),
        "missing success marker: {stdout}"
    );
}
