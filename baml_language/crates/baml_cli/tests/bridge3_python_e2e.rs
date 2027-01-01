//! End-to-end integration test for the Bridge3 Python SDK (Format v7, single-type handle-only).
//!
//! Exercises:
//! - Zero third-party dependencies (runs under plain `python3` with NO `pydantic`)
//! - `abi_info()` (`format == 7`, `handles == True`, 64-char `interface_digest`)
//! - S1–S10 live handle scenarios with single generated class types (`Team`, `Person`, ...)
//! - Strict handle inputs (plain Python `list`/`dict` rejected where `ListRef`/`MapRef` expected)
//! - Explicit `ListRef[T]`, `MapRef[K, V]`, `TupleRef[T1, T2]` constructors (including unions & empty)
//! - Inline `str`, `bytes`, `bigint` (`int`) in both directions
//! - `WeakRef` downgrade/upgrade + `None` after GC
//! - H1 1,000-call proxy interning leak test (`stats()["handles"] == 0`)
//! - Stale handle `rc == 5` (`ReleasedHandleError`) test

mod common;

use std::{fs, path::Path, process::Command};

const BRIDGE3_BAML: &str = r#"
@baml.bridge.Export
class Team {
  name: string
  tags: string[]
  parent: Team?
}

@baml.bridge.Export
class Person {
  name: string
  age: int
  team: Team
}

@baml.bridge.Export
class FreePlan {
  max_teams: int
}

@baml.bridge.Export
class ProPlan {
  seats: int
  coupon: string?
}

type Billing = FreePlan | ProPlan

@baml.bridge.Export
class Account {
  owner: Person
  billing: Billing
}

@baml.bridge.Export
class CacheEntry {
  key: string
  hits: int
}

@baml.bridge.Export
class Progress {
  step: int
  label: string
}

@baml.bridge.Export
class Counter {
  value: int

  @baml.bridge.Export
  function inc(self, by: int) -> int {
    self.value = self.value + by;
    self.value
  }
}

@baml.bridge.Export
class Document {
  title: string
  payload: uint8array
}

@baml.bridge.Export
class InvalidAge {
  age: int
  reason: string
}

@baml.bridge.Export
function rename_team(t: Team, new_name: string) -> Team {
  t.name = new_name;
  t
}

@baml.bridge.Export
function add_tag(t: Team, tag: string) -> int {
  t.tags.push(tag);
  t.tags.length()
}

@baml.bridge.Export
function count_tags(tags: string[]) -> int {
  tags.length()
}

@baml.bridge.Export
function make_roster(ada: Person, bob: Person) -> map<string, Person?> {
  {
    "lead": ada,
    "backup": null,
    "member": bob
  }
}

@baml.bridge.Export
function roster_size(r: map<string, Person?>) -> int {
  r.length()
}

@baml.bridge.Export
function make_cycle(a: Team, b: Team) -> Team {
  a.parent = b;
  b.parent = a;
  a
}

@baml.bridge.Export
function force_gc() -> int {
  baml.sys.collect_garbage();
  1
}

@baml.bridge.Export
function process_steps(p: Progress, on_step: (Progress) -> null throws never) -> string {
  p.step = 1;
  p.label = "fetch";
  on_step(p);
  p.step = 2;
  p.label
}

@baml.bridge.Export
function make_incrementer(c: Counter) -> (int) -> int throws never {
  (by: int) -> int throws never {
    c.value = c.value + by;
    c.value
  }
}

@baml.bridge.Export
function make_async_team(name: string) -> baml.future.Future<Team, never> {
  spawn {
    Team { name: name, tags: ["async"], parent: null }
  }
}

@baml.bridge.Export
function echo_doc(d: Document) -> Document {
  d
}

@baml.bridge.Export
function set_adult_age(p: Person, age: int) -> Person throws InvalidAge {
  if (age < 18) {
    throw InvalidAge { age: age, reason: "must be >= 18" };
  }
  p.age = age;
  p
}

@baml.bridge.Export
function echo_string(s: string) -> string {
  s
}

@baml.bridge.Export
function echo_bigint(n: bigint) -> bigint {
  n
}

@baml.bridge.Export
function make_pair(a: int, b: string) -> (int, string) {
  (a, b)
}

@baml.bridge.Export
function swap_pair(p: (int, string)) -> (string, int) {
  (p.1, p.0)
}

@baml.bridge.Export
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
    Account,
    BamlRef,
    CacheEntry,
    Counter,
    Document,
    FreePlan,
    FutureRef,
    InvalidAge,
    ListRef,
    MapRef,
    Person,
    ProPlan,
    Progress,
    ReleasedHandleError,
    Team,
    TupleRef,
    WeakRef,
    abi_info,
    add_tag,
    count_tags,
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
    roster_size,
    set_adult_age,
    swap_pair,
)
from baml_sdk.baml import BamlError
from baml_sdk._baml_native import stats as native_stats


async def run_scenarios():
    # Zero pydantic dependency check!
    assert "pydantic" not in sys.modules, "native SDK must not import pydantic"
    assert not hasattr(baml_sdk, "TeamRef")
    assert not hasattr(baml_sdk, "StringRef")
    assert not hasattr(baml_sdk, "BytesRef")
    assert not hasattr(baml_sdk, "BigIntRef")
    assert not hasattr(Team, "from_py")
    assert not hasattr(Team, "to_py")

    # abi_info()
    info = abi_info()
    assert info["format"] == 7, info
    assert info["handles"] is True, info
    assert len(info["interface_digest"]) == 64, info

    # S1: Single-type handle construction + interned identity + inline str
    live_team = Team("Core", ListRef[str](["py"]), None)
    assert isinstance(live_team, Team)
    assert isinstance(live_team, BamlRef)
    ada = Person("Ada", 36, live_team)
    returned = await rename_team(live_team, "Bridge3")
    assert returned is live_team  # H1 interned identity!
    assert returned == live_team
    assert isinstance(ada.team.name, str)
    assert ada.team.name == "Bridge3"

    # Strict handle rejection: plain Python list/dict must be rejected!
    try:
        Team("Bad", ["py"], None)
        raise AssertionError("expected TypeError for plain list in Team constructor")
    except TypeError:
        pass
    try:
        await count_tags(["py"])
        raise AssertionError("expected TypeError for plain list passed to count_tags")
    except TypeError:
        pass
    try:
        await roster_size({"lead": ada})
        raise AssertionError("expected TypeError for plain dict passed to roster_size")
    except TypeError:
        pass

    # Explicit ListRef / MapRef / TupleRef constructors (empty, typed, unions)
    empty_tags = ListRef[str]()
    assert isinstance(empty_tags, ListRef)
    assert len(empty_tags) == 0
    assert await count_tags(empty_tags) == 0
    assert await count_tags(ListRef[str](["a", "b"])) == 2

    team_list = ListRef[Team]([live_team])
    assert team_list[0] is live_team

    mixed_list = ListRef[Team | Person | str]([live_team, ada, "hi"])
    assert len(mixed_list) == 3
    assert mixed_list[0] is live_team
    assert mixed_list[1] is ada
    assert mixed_list[2] == "hi"

    empty_map = MapRef[str, Person]()
    assert isinstance(empty_map, MapRef)
    assert len(empty_map) == 0

    explicit_roster = MapRef[str, Person | None]({"lead": ada, "backup": None})
    assert await roster_size(explicit_roster) == 2
    assert explicit_roster["lead"] is ada
    assert explicit_roster["backup"] is None

    explicit_pair = TupleRef[int, str]((7, "seven"))
    assert isinstance(explicit_pair, TupleRef)
    swapped = await swap_pair(explicit_pair)
    assert isinstance(swapped, TupleRef)
    assert swapped[0] == "seven"
    assert swapped[1] == 7
    assert tuple(swapped) == ("seven", 7)

    # S2: Shared-reference aliasing & in-place mutation
    shared_team = Team("Core", ListRef[str](["v1"]), None)
    ada2 = Person("Ada", 36, shared_team)
    bob = Person("Bob", 29, shared_team)
    bob.team.name = "Platform"
    assert ada2.team.name == "Platform"
    assert await add_tag(shared_team, "bridge3") == 2
    assert list(ada2.team.tags) == ["v1", "bridge3"]

    # S3: ListRef & MapRef (missing key vs present None)
    tags = shared_team.tags
    assert isinstance(tags, ListRef)
    tags.append("extra")
    assert len(tags) == 3
    assert tags[2] == "extra"
    assert tags[-1] == "extra"
    tags[1] = "updated"
    assert tags[1] == "updated"
    tags.insert(0, "first")
    assert len(tags) == 4
    assert tags.pop() == "extra"
    assert tags.pop(0) == "first"
    sliced = tags[0:2]
    assert sliced == ["v1", "updated"]
    assert list(tags) == ["v1", "updated"]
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
    roster.clear()
    assert len(roster) == 0

    # S4: Unions, narrow + mutate, optional clear with None
    pro = ProPlan(10, None)
    assert pro.coupon is None
    pro.coupon = "LAUNCH"
    assert pro.coupon == "LAUNCH"
    pro.coupon = None
    assert pro.coupon is None

    acct = Account(ada2, pro)
    b = acct.billing
    assert isinstance(b, ProPlan)
    assert b is pro
    b.seats = 25
    b.coupon = "SAVE20"
    assert pro.seats == 25
    assert pro.coupon == "SAVE20"
    free = FreePlan(3)
    acct.billing = free
    b2 = acct.billing
    assert isinstance(b2, FreePlan)
    assert b2 is free
    assert b2.max_teams == 3

    # S5: Cyclic graphs and cycle-safe repr
    a = Team("A", ListRef[str](), None)
    b_team = Team("B", ListRef[str](), None)
    cyc = await make_cycle(a, b_team)
    assert cyc is a
    assert a.parent is b_team
    assert b_team.parent is a
    rep = repr(a)
    assert len(rep) > 0 and "<cycle>" in rep, rep

    # S6: Identity == / hash + WeakRef downgrade/upgrade + GC
    entry = CacheEntry("k1", 0)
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

    # S7: Mutating callback receiving live Progress handle
    prog = Progress(0, "init")
    seen = []

    def on_step(p: Progress):
        assert isinstance(p, Progress)
        assert p is prog
        seen.append((p.step, p.label))
        p.label = "annotated-by-py"

    final_label = await process_steps(prog, on_step)
    assert seen == [(1, "fetch")]
    assert final_label == "annotated-by-py"
    assert prog.step == 2

    # S8: Closures (FnRef) + FutureRef
    counter = Counter(10)
    inc = await make_incrementer(counter)
    assert await inc(5) == 15
    assert counter.value == 15
    assert await counter.inc(7) == 22
    assert counter.value == 22

    fut = await make_async_team("AsyncTeam")
    assert isinstance(fut, FutureRef)
    async_team = await fut
    assert isinstance(async_team, Team)
    assert async_team.name == "AsyncTeam"

    # S9: Inline bytes (uint8array) echo & field get/set
    initial_payload = b"HELLO" + bytes(4091)
    doc = Document("report.pdf", initial_payload)
    echoed_doc = await echo_doc(doc)
    assert echoed_doc is doc
    payload = doc.payload
    assert isinstance(payload, bytes)
    assert len(payload) == 4096
    assert payload[:5] == b"HELLO"
    doc.payload = b"UPDATED"
    assert doc.payload == b"UPDATED"

    # S10: Thrown InvalidAge handle + IndexError OOB
    try:
        await set_adult_age(ada2, 12)
        raise AssertionError("expected BamlError")
    except BamlError as e:
        assert isinstance(e.value, InvalidAge), f"got {type(e.value)}: {e.value!r}"
        assert e.value.age == 12
        assert e.value.reason == "must be >= 18"

    try:
        _ = shared_team.tags[999]
        raise AssertionError("expected IndexError")
    except IndexError:
        pass

    # Inline string (small + long), inline bigint (int), TupleRef
    small_s = await echo_string("hi")
    assert type(small_s) is str and small_s == "hi"
    long_in = "a" * 200
    long_s = await echo_string(long_in)
    assert type(long_s) is str and long_s == long_in

    big_in = 123456789012345678901234567890
    big_out = await echo_bigint(big_in)
    assert type(big_out) is int and big_out == big_in
    neg_big_out = await echo_bigint(-big_in)
    assert type(neg_big_out) is int and neg_big_out == -big_in

    pair = await make_pair(42, "answer")
    assert isinstance(pair, TupleRef)
    assert len(pair) == 2
    assert pair[0] == 42
    assert pair[1] == "answer"
    assert tuple(pair) == (42, "answer")

    # Stale handle (rc == 5 -> ReleasedHandleError) both via Python guard and C ABI directly
    stale = Team("Stale", ListRef[str](), None)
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
    t_leak = Team("LeakCheck", ListRef[str](["ok"]), None)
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
    assert "pydantic" not in sys.modules
    print("ALL_PYTHON_BRIDGE3_SCENARIOS_OK")


asyncio.run(main())
"#;

fn cli(args: &[&str], dir: &Path) -> std::process::Output {
    let bin_dir = common::baml_cli().parent().expect("bin dir").to_path_buf();
    let boundary_name = if cfg!(all(windows, target_env = "msvc")) {
        "bex2_boundary.lib"
    } else {
        "libbex2_boundary.a"
    };
    let boundary = bin_dir.join(boundary_name);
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

    // Run with plain `python3` (zero pydantic / typing-extensions dependency!).
    let py = std::env::var("BAML_NATIVE_E2E_PYTHON").unwrap_or_else(|_| "python3".to_string());
    let run = Command::new(py)
        .arg(&script)
        .env("PYTHONPATH", &gen_py)
        .output()
        .expect("run python harness");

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

const DETERMINISTIC_BAML: &str = r#"
interface Named {
  function display_name(self) -> string throws never
}

interface Labeled {
  function display_name(self) -> string throws never
}

@baml.bridge.Export
class Team {
  name: string
  tags: string[]
  implements Named {
    function display_name(self) -> string throws never {
      "team:" + self.name
    }
  }
  implements Labeled {
    function display_name(self) -> string throws never {
      "label:" + self.name
    }
  }
}

@baml.bridge.Export
class Person {
  name: string
  age: int
  implements Named {
    function display_name(self) -> string throws never {
      "person:" + self.name
    }
  }
}

@baml.bridge.Export
class Box<T> {
  value: T
}

@baml.bridge.Export
class RateLimit {
  retry_after: int
}

@baml.bridge.Export
class ApiError<E> {
  code: int
  detail: E
}

type IntOrStrList = int[] | string[]
type IntOrStrMap = map<string, int> | map<string, string>
type IntOrStrPair = (int, int) | (string, string)
type IntOrStrBox = Box<int> | Box<string>
type TeamOrPerson = Team | Person

@baml.bridge.Export
function pick_list(as_str: bool) -> IntOrStrList {
  if (as_str) {
    let xs: string[] = ["a", "b"];
    xs
  } else {
    let ns: int[] = [1, 2];
    ns
  }
}

@baml.bridge.Export
function pick_map(as_str: bool) -> IntOrStrMap {
  if (as_str) {
    let m: map<string, string> = { "k": "hello" };
    m
  } else {
    let m: map<string, int> = { "k": 42 };
    m
  }
}

@baml.bridge.Export
function pick_pair(as_str: bool) -> IntOrStrPair {
  if (as_str) {
    ("left", "right")
  } else {
    (10, 20)
  }
}

@baml.bridge.Export
function pick_box(as_str: bool) -> IntOrStrBox {
  if (as_str) {
    Box<string> { value: "boxed" }
  } else {
    Box<int> { value: 7 }
  }
}

@baml.bridge.Export
function echo_int_box(b: Box<int>) -> Box<int> {
  b
}

@baml.bridge.Export
function as_unknown_union_list() -> unknown {
  let xs: (int | "foo")[] = [3];
  xs
}

@baml.bridge.Export
function as_unknown_map() -> unknown {
  let m: map<string, int> = { "count": 5 };
  m
}

@baml.bridge.Export
function as_unknown_tuple() -> unknown {
  (99, "tuple-ok")
}

@baml.bridge.Export
function as_unknown_box() -> unknown {
  Box<int> { value: 123 }
}

@baml.bridge.Export
function as_unknown_closure(offset: int) -> unknown {
  (x: int) -> int throws never {
    x + offset
  }
}

@baml.bridge.Export
function apply_int_fn(f: (int) -> int throws never, x: int) -> int {
  f(x)
}

@baml.bridge.Export
function as_unknown_future(name: string) -> unknown {
  spawn {
    Team { name: name, tags: ["fut"] }
  }
}

@baml.bridge.Export
function await_team_future(f: baml.future.Future<Team, never>) -> string {
  let t = await f;
  t.name
}

@baml.bridge.Export
function as_unknown_fn_list() -> unknown {
  let fns: ((int) -> string throws never)[] = [];
  fns
}

@baml.bridge.Export
function call_first_str_fn(fns: ((int) -> string throws never)[], x: int) -> string {
  let f = fns[0];
  f(x)
}

@baml.bridge.Export
function echo_team_concrete(t: Team) -> Team {
  t
}

@baml.bridge.Export
function echo_team_union(t: Team) -> TeamOrPerson {
  t
}

@baml.bridge.Export
function echo_team_unknown(t: Team) -> unknown {
  t
}

@baml.bridge.Export
function echo_as_unknown(v: unknown) -> unknown {
  v
}

@baml.bridge.Export
function throw_generic_error(retry: int) -> int throws ApiError<RateLimit> {
  throw ApiError<RateLimit> {
    code: 429,
    detail: RateLimit { retry_after: retry }
  };
}

@baml.bridge.Export
function as_named(n: Named) -> Named {
  n
}

@baml.bridge.Export
function force_gc() -> int {
  baml.sys.collect_garbage();
  1
}
"#;

const PY_DETERMINISTIC_HARNESS: &str = r#"
import asyncio
import gc
import sys
import baml_sdk
from baml_sdk import (
    ApiError,
    BamlRef,
    Box,
    FnRef,
    FutureRef,
    ListRef,
    MapRef,
    Named,
    Person,
    RateLimit,
    Team,
    TupleRef,
    apply_int_fn,
    as_unknown_box,
    as_unknown_closure,
    as_unknown_fn_list,
    as_unknown_future,
    as_unknown_map,
    as_unknown_tuple,
    as_unknown_union_list,
    await_team_future,
    call_first_str_fn,
    echo_as_unknown,
    echo_int_box,
    echo_team_concrete,
    echo_team_union,
    echo_team_unknown,
    force_gc,
    pick_box,
    pick_list,
    pick_map,
    pick_pair,
    throw_generic_error,
)
from baml_sdk.baml import BamlError
from baml_sdk._baml_native import stats as native_stats


def assert_raises(exc_type, fn):
    try:
        fn()
    except exc_type:
        return
    raise AssertionError(f"expected {exc_type.__name__}")


async def run_deterministic_scenarios():
    assert "pydantic" not in sys.modules

    # 1. `int[] | string[]` union disambiguation + fail-fast push validation
    int_list = await pick_list(False)
    str_list = await pick_list(True)
    assert isinstance(int_list, ListRef)
    assert isinstance(str_list, ListRef)
    assert list(int_list) == [1, 2]
    assert list(str_list) == ["a", "b"]
    assert int_list.realized_type() == {"kind": "list", "element": {"kind": "int"}}
    assert str_list.realized_type() == {"kind": "list", "element": {"kind": "string"}}
    int_list.append(3)
    assert list(int_list) == [1, 2, 3]
    assert_raises(TypeError, lambda: int_list.append("wrong"))
    str_list.append("c")
    assert list(str_list) == ["a", "b", "c"]
    assert_raises(TypeError, lambda: str_list.append(999))

    # 2. `map<string, int> | map<string, string>` union disambiguation
    int_map = await pick_map(False)
    str_map = await pick_map(True)
    assert isinstance(int_map, MapRef)
    assert isinstance(str_map, MapRef)
    assert int_map["k"] == 42
    assert str_map["k"] == "hello"
    assert int_map.realized_type() == {
        "kind": "map",
        "key": {"kind": "string"},
        "value": {"kind": "int"},
    }
    assert str_map.realized_type() == {
        "kind": "map",
        "key": {"kind": "string"},
        "value": {"kind": "string"},
    }
    int_map["n"] = 100
    assert int_map["n"] == 100
    assert_raises(TypeError, lambda: int_map.__setitem__("bad", "nope"))
    str_map["s"] = "world"
    assert str_map["s"] == "world"
    assert_raises(TypeError, lambda: str_map.__setitem__("bad", 123))

    # 3. `(int, int) | (string, string)` union disambiguation
    int_pair = await pick_pair(False)
    str_pair = await pick_pair(True)
    assert isinstance(int_pair, TupleRef)
    assert isinstance(str_pair, TupleRef)
    assert tuple(int_pair) == (10, 20)
    assert tuple(str_pair) == ("left", "right")
    assert int_pair.realized_type() == {
        "kind": "tuple",
        "elements": [{"kind": "int"}, {"kind": "int"}],
    }
    assert str_pair.realized_type() == {
        "kind": "tuple",
        "elements": [{"kind": "string"}, {"kind": "string"}],
    }

    # 4. `Box<int> | Box<string>` generic class union disambiguation + reading/writing `.value`
    int_box = await pick_box(False)
    str_box = await pick_box(True)
    assert isinstance(int_box, Box)
    assert isinstance(str_box, Box)
    assert int_box.value == 7
    assert str_box.value == "boxed"
    assert int_box.realized_type()["kind"] == "class"
    assert int_box.realized_type()["head"]["qualified_name"] == "Box"
    assert int_box.realized_type()["type_args"] == [{"kind": "int"}]
    assert str_box.realized_type()["type_args"] == [{"kind": "string"}]
    int_box.value = 77
    assert int_box.value == 77
    assert_raises(TypeError, lambda: setattr(int_box, "value", "wrong"))
    str_box.value = "updated"
    assert str_box.value == "updated"
    assert_raises(TypeError, lambda: setattr(str_box, "value", 999))
    # Exact generic invariance when passing back to BAML
    assert await echo_int_box(int_box) is int_box
    try:
        await echo_int_box(str_box)
        raise AssertionError("expected TypeError passing Box<string> to Box<int>")
    except TypeError:
        pass
    # Direct Python generic construction `Box[int](...)`
    py_int_box = Box[int](555)
    assert isinstance(py_int_box, Box)
    assert py_int_box.value == 555
    assert await echo_int_box(py_int_box) is py_int_box
    assert py_int_box.realized_type()["type_args"] == [{"kind": "int"}]

    # 5. `unknown` returning typed `(int | "foo")[]`, map, tuple, Box<int>, closure, future, fn[]
    dyn_list = await as_unknown_union_list()
    assert isinstance(dyn_list, ListRef)
    assert list(dyn_list) == [3]
    dyn_list.append(42)
    dyn_list.append("foo")
    assert_raises(TypeError, lambda: dyn_list.append("bar"))
    assert list(dyn_list) == [3, 42, "foo"]

    dyn_map = await as_unknown_map()
    assert isinstance(dyn_map, MapRef)
    assert dyn_map["count"] == 5
    dyn_map["more"] = 10
    assert dyn_map["more"] == 10
    assert_raises(TypeError, lambda: dyn_map.__setitem__("bad", "nope"))

    dyn_tuple = await as_unknown_tuple()
    assert isinstance(dyn_tuple, TupleRef)
    assert tuple(dyn_tuple) == (99, "tuple-ok")

    dyn_box = await as_unknown_box()
    assert isinstance(dyn_box, Box)
    assert dyn_box.value == 123
    dyn_box.value = 456
    assert dyn_box.value == 456
    assert_raises(TypeError, lambda: setattr(dyn_box, "value", "bad"))

    dyn_fn = await as_unknown_closure(10)
    assert isinstance(dyn_fn, FnRef)
    assert await dyn_fn(32) == 42
    assert await apply_int_fn(dyn_fn, 5) == 15
    assert dyn_fn.realized_type()["kind"] == "function"
    assert dyn_fn.as_concrete() is dyn_fn

    dyn_fut = await as_unknown_future("FromUnknownFut")
    assert isinstance(dyn_fut, FutureRef)
    assert dyn_fut.realized_type()["kind"] == "future"
    fut_team = await dyn_fut
    assert isinstance(fut_team, Team)
    assert fut_team.name == "FromUnknownFut"

    dyn_fut2 = await as_unknown_future("PassBackFut")
    assert await await_team_future(dyn_fut2) == "PassBackFut"

    # Self-driving callback insertion into `((int) -> string)[]` received through `unknown`!
    dyn_fns = await as_unknown_fn_list()
    assert isinstance(dyn_fns, ListRef)
    dyn_fns.append(lambda x: f"py:{x}")
    assert await call_first_str_fn(dyn_fns, 7) == "py:7"

    # 6. True 1:1 wrapper identity (`a is b`) across concrete class, union, and `unknown`
    team = Team("Core", ListRef[str](["v7"]))
    t_concrete = await echo_team_concrete(team)
    t_union = await echo_team_union(team)
    t_unknown = await echo_team_unknown(team)
    assert t_concrete is team
    assert t_union is team
    assert t_unknown is team

    # 1:1 identity also holds for containers, generic classes, and closures across `unknown`
    assert await echo_as_unknown(int_list) is int_list
    assert await echo_as_unknown(int_box) is int_box
    assert await echo_as_unknown(dyn_fn) is dyn_fn

    # 7. Zero-FFI `as_concrete()` and `realized_type()` inspection on BamlRef & View
    assert team.as_concrete() is team
    team_rt = team.realized_type()
    assert team_rt["kind"] == "class"
    assert team_rt["head"]["qualified_name"] == "Team"
    assert team._baml_realized_ty is team_rt
    view = team.upcast(Named)
    assert await view.display_name() == "team:Core"
    assert view.as_concrete() is team
    assert view.realized_type() is team_rt

    # 8. Losslessly typed thrown generic error (`ApiError<RateLimit>`)
    try:
        await throw_generic_error(60)
        raise AssertionError("expected BamlError")
    except BamlError as e:
        assert isinstance(e.value, ApiError), f"got {type(e.value)}: {e.value!r}"
        assert e.value.code == 429
        detail = e.value.detail
        assert isinstance(detail, RateLimit), f"got {type(detail)}: {detail!r}"
        assert detail.retry_after == 60
        err_rt = e.value.realized_type()
        assert err_rt["kind"] == "class"
        assert err_rt["head"]["qualified_name"] == "ApiError"
        assert len(err_rt["type_args"]) == 1
        assert err_rt["type_args"][0]["head"]["qualified_name"] == "RateLimit"


async def main():
    await run_deterministic_scenarios()
    await force_gc()
    await asyncio.sleep(0.05)
    gc.collect()
    gc.collect()
    st_counts = native_stats()
    assert st_counts.get("handles", -1) == 0, f"handle leak detected: {st_counts}"
    assert st_counts.get("handle_counts", -1) == 0, f"handle refcount leak detected: {st_counts}"
    assert "pydantic" not in sys.modules
    print("ALL_PYTHON_DETERMINISTIC_OK")


asyncio.run(main())
"#;

#[test]
fn bridge3_python_sdk_deterministic_realized_ty_decoding_e2e() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    fs::create_dir_all(root.join("baml_src")).unwrap();
    fs::write(
        root.join("baml.toml"),
        r#"[package]
name = "bridge3_py_det_test"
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
    fs::write(root.join("baml_src/main.baml"), DETERMINISTIC_BAML).unwrap();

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

    let script = root.join("run_deterministic.py");
    fs::write(&script, PY_DETERMINISTIC_HARNESS).unwrap();

    let py = std::env::var("BAML_NATIVE_E2E_PYTHON").unwrap_or_else(|_| "python3".to_string());
    let run = Command::new(py)
        .arg(&script)
        .env("PYTHONPATH", &gen_py)
        .output()
        .expect("run python deterministic harness");

    assert!(
        run.status.success(),
        "Python Bridge3 deterministic E2E failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains("ALL_PYTHON_DETERMINISTIC_OK"),
        "missing success marker: {stdout}"
    );
}

const GENERICS_INTERFACES_BAML: &str = r#"
interface Named {
  name: string
  function label(self) -> string throws never
}

interface Labeled requires Named {
  tag: string
  function badge(self) -> string throws never
}

interface Container<T> {
  function peek(self) -> T throws never
}

@baml.bridge.Export
class Box<T> {
  value: T

  implements Container<T> {
    function peek(self) -> T throws never {
      self.value
    }
  }

  @baml.bridge.Export
  function get_value(self) -> T {
    self.value
  }

  @baml.bridge.Export
  function set_value(self, v: T) -> T {
    self.value = v;
    self.value
  }

  @baml.bridge.Export
  function map_to<U>(self, f: (T) -> U throws never) -> Box<U> {
    Box<U> { value: f(self.value) }
  }
}

@baml.bridge.Export
class Pair<A, B> {
  first: A
  second: B

  implements Container<B> {
    function peek(self) -> B throws never {
      self.second
    }
  }
}

@baml.bridge.Export
class Holder {
  int_box: Box<int>
  str_int_pair: Pair<string, int>
}

@baml.bridge.Export
class Dog {
  name: string
  tag: string
  breed: string

  implements Named {
    function label(self) -> string throws never {
      "dog:" + self.name
    }
  }

  implements Labeled {
    function badge(self) -> string throws never {
      "[" + self.tag + "] " + self.name
    }
  }
}

@baml.bridge.Export
class Cat {
  name: string
  indoor: bool

  implements Named {
    function label(self) -> string throws never {
      "cat:" + self.name
    }
  }
}

@baml.bridge.Export
class Rock {
  weight: int
}

@baml.bridge.Export
function identity<T>(x: T) -> T {
  x
}

@baml.bridge.Export
function make_pair<A, B>(a: A, b: B) -> Pair<A, B> {
  Pair<A, B> { first: a, second: b }
}

@baml.bridge.Export
function swap_generic_pair<A, B>(p: Pair<A, B>) -> Pair<B, A> {
  Pair<B, A> { first: p.second, second: p.first }
}

@baml.bridge.Export
function box_union(which: bool) -> Box<int> | Box<string> {
  if (which) {
    Box<int> { value: 42 }
  } else {
    Box<string> { value: "hello" }
  }
}

@baml.bridge.Export
function unwrap_box_union(u: Box<int> | Box<string>) -> string {
  if (u is Box<int>) {
    "int:42"
  } else {
    "str:" + u.value
  }
}

@baml.bridge.Export
function read_name(n: Named) -> string {
  n.name
}

@baml.bridge.Export
function call_label(n: Named) -> string {
  n.label()
}

@baml.bridge.Export
function rename_named(n: Named, next_name: string) -> Named {
  n.name = next_name;
  n
}

@baml.bridge.Export
function read_badge(l: Labeled) -> string {
  l.badge()
}

@baml.bridge.Export
function pick_named(dog: bool) -> Named {
  if (dog) {
    Dog { name: "Fido", tag: "K9", breed: "Corgi" }
  } else {
    Cat { name: "Whiskers", indoor: true }
  }
}

@baml.bridge.Export
function peek_int(c: Container<int>) -> int {
  c.peek()
}

@baml.bridge.Export
function echo_int_container(c: Container<int>) -> Container<int> {
  c
}

@baml.bridge.Export
function collect_labels(items: Named[]) -> string[] {
  let out: string[] = [];
  for (let item in items) {
    out.push(item.label());
  }
  out
}

@baml.bridge.Export
function count_named_map(m: map<string, Named>) -> int {
  m.length()
}

@baml.bridge.Export
function unwrap_named_box(b: Box<Named>) -> string {
  b.value.label()
}

@baml.bridge.Export
function describe_named_or_int(v: Named | int) -> string {
  if (v is Named) {
    v.label()
  } else {
    "num"
  }
}

@baml.bridge.Export
function describe_dog_or_named(v: Dog | Named) -> string {
  if (v is Dog) {
    "concrete-dog:" + v.breed
  } else {
    "iface:" + v.label()
  }
}

@baml.bridge.Export
function force_gc() -> int {
  baml.sys.collect_garbage();
  1
}
"#;

const PY_GENERICS_INTERFACES_HARNESS: &str = r#"
import asyncio
import gc
import sys
import baml_sdk
from baml_sdk import (
    BamlInterface,
    BamlRef,
    Box,
    Cat,
    Container,
    Dog,
    Holder,
    Labeled,
    ListRef,
    MapRef,
    Named,
    Pair,
    Rock,
    box_union,
    call_label,
    collect_labels,
    count_named_map,
    describe_dog_or_named,
    describe_named_or_int,
    echo_int_container,
    force_gc,
    identity,
    make_pair,
    peek_int,
    pick_named,
    read_badge,
    read_name,
    rename_named,
    swap_generic_pair,
    unwrap_box_union,
    unwrap_named_box,
)
from baml_sdk._baml_native import stats as native_stats


async def run_scenarios():
    assert "pydantic" not in sys.modules
    assert issubclass(Named, BamlInterface)
    assert issubclass(Labeled, BamlInterface)
    assert issubclass(Container, BamlInterface)

    # 1. Generic classes, nested generics, non-generic Holder with generic fields
    b_int = Box[int](10)
    b_str = Box[str]("hi")
    assert isinstance(b_int, Box)
    assert isinstance(b_int, Box[int])
    assert not isinstance(b_int, Box[str])
    assert b_int.as_concrete(Box[int]) is b_int
    assert b_int.as_concrete(Box[str]) is None
    assert b_int.value == 10
    assert await b_int.get_value() == 10
    assert await b_int.set_value(25) == 25
    assert b_int.value == 25

    mapped = await b_int.map_to[str](lambda x: f"v={x}")
    assert isinstance(mapped, Box[str])
    assert mapped.value == "v=25"

    nested = Box[Box[str]](b_str)
    assert isinstance(nested, Box[Box[str]])
    assert nested.value is b_str
    assert nested.value.value == "hi"

    p = await make_pair[str, int]("age", 30)
    assert isinstance(p, Pair[str, int])
    assert p.first == "age" and p.second == 30
    swapped = await swap_generic_pair(p)
    assert isinstance(swapped, Pair[int, str])
    assert swapped.first == 30 and swapped.second == "age"

    holder = Holder(b_int, p)
    assert holder.int_box is b_int
    assert holder.str_int_pair is p

    # 2. Generic free function + union & containers of generics
    assert await identity[int](99) == 99
    assert await identity(b_int) is b_int

    u1 = await box_union(True)
    u2 = await box_union(False)
    assert isinstance(u1, Box[int]) and u1.value == 42
    assert isinstance(u2, Box[str]) and u2.value == "hello"
    assert await unwrap_box_union(u1) == "int:42"
    assert await unwrap_box_union(u2) == "str:hello"

    box_list = ListRef[Box[int]]([b_int, u1])
    assert len(box_list) == 2
    assert box_list[0] is b_int and box_list[1] is u1

    box_map = MapRef[str, Box[int]]({"a": b_int, "b": u1})
    assert box_map["a"] is b_int and box_map["b"] is u1

    # 3. Non-generic interfaces (Named, Labeled requires Named)
    dog = Dog("Buddy", "VIP", "Beagle")
    cat = Cat("Mittens", True)
    rock = Rock(50)

    assert isinstance(dog, Named)
    assert isinstance(dog, Labeled)
    assert isinstance(cat, Named)
    assert not isinstance(cat, Labeled)
    assert not isinstance(rock, Named)
    assert not isinstance(rock, Labeled)

    assert await read_name(dog) == "Buddy"
    assert await read_name(cat) == "Mittens"
    assert await call_label(dog) == "dog:Buddy"
    assert await call_label(cat) == "cat:Mittens"
    assert await read_badge(dog) == "[VIP] Buddy"

    # Dynamic virtual dispatch through BamlInterface classes
    assert await Named.label(dog) == "dog:Buddy"
    assert await Named.label(cat) == "cat:Mittens"
    assert await Labeled.badge(dog) == "[VIP] Buddy"
    assert await Labeled.label(dog) == "dog:Buddy"

    # Interface mutation + 1:1 identity preservation on return
    renamed = await rename_named(dog, "Rex")
    assert renamed is dog
    assert dog.name == "Rex"

    # Returning Named preserves concrete subclass + as_concrete narrowing
    picked_dog = await pick_named(True)
    picked_cat = await pick_named(False)
    assert isinstance(picked_dog, Dog) and isinstance(picked_dog, Named)
    assert isinstance(picked_cat, Cat) and isinstance(picked_cat, Named)
    assert picked_dog.as_concrete(Dog) is picked_dog
    assert picked_dog.as_concrete(Cat) is None
    assert picked_cat.as_concrete(Cat) is picked_cat

    # upcast(Interface) view with BOTH interface fields and methods
    dog_view = dog.upcast(Named)
    assert dog_view.name == "Rex"
    dog_view.name = "Max"
    assert dog.name == "Max"
    assert await dog_view.label() == "dog:Max"
    assert dog_view.as_concrete(Dog) is dog
    assert isinstance(dog_view, Named)
    assert await call_label(dog_view) == "dog:Max"

    # Non-implementor rejected cleanly
    try:
        await read_name(rock)
        raise AssertionError("expected TypeError for Rock passed to Named")
    except TypeError:
        pass

    # 4. Generic interface Container<T> (implemented by Box<T> and Pair<A, B> as Container<B>)
    assert isinstance(b_int, Container[int])
    assert not isinstance(b_int, Container[str])
    assert isinstance(p, Container[int])
    assert not isinstance(p, Container[str])
    assert not isinstance(b_str, Container[int])
    assert isinstance(b_str, Container[str])

    assert await peek_int(b_int) == 25
    assert await peek_int(p) == 30
    assert await echo_int_container(b_int) is b_int
    assert await echo_int_container(p) is p

    # Dynamic virtual dispatch on generic interface
    assert await Container[int].peek(b_int) == 25
    assert await Container.peek(b_int) == 25
    assert await Container[int].peek(p) == 30
    assert await Container[str].peek(b_str) == "hi"

    # Wrong generic interface instantiation rejected
    try:
        await peek_int(b_str)
        raise AssertionError("expected TypeError for Box[str] passed to Container[int]")
    except TypeError:
        pass

    # 5. Containers and unions of interfaces
    named_list = ListRef[Named]([dog, cat])
    assert named_list[0] is dog and named_list[1] is cat
    labels = await collect_labels(named_list)
    assert list(labels) == ["dog:Max", "cat:Mittens"]

    named_map = MapRef[str, Named]({"d": dog, "c": cat})
    assert await count_named_map(named_map) == 2
    assert named_map["d"] is dog and named_map["c"] is cat

    named_box = Box[Named](dog)
    assert named_box.value is dog
    assert await unwrap_named_box(named_box) == "dog:Max"

    assert await describe_named_or_int(dog) == "dog:Max"
    assert await describe_named_or_int(7) == "num"
    assert await describe_dog_or_named(dog) == "concrete-dog:Beagle"
    assert await describe_dog_or_named(cat) == "iface:cat:Mittens"

    # Reject non-implementor in ListRef[Named]
    try:
        ListRef[Named]([rock])
        raise AssertionError("expected TypeError for Rock in ListRef[Named]")
    except TypeError:
        pass


async def main():
    await run_scenarios()
    await force_gc()
    await asyncio.sleep(0.05)
    gc.collect()
    gc.collect()
    st_counts = native_stats()
    assert st_counts.get("handles", -1) == 0, f"handle leak detected: {st_counts}"
    assert st_counts.get("handle_counts", -1) == 0, f"handle refcount leak detected: {st_counts}"
    assert "pydantic" not in sys.modules
    print("ALL_PYTHON_GENERICS_INTERFACES_OK")


asyncio.run(main())
"#;

#[test]
fn bridge3_python_generics_and_interfaces_e2e() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    fs::create_dir_all(root.join("baml_src")).unwrap();
    fs::write(
        root.join("baml.toml"),
        r#"[package]
name = "bridge3_py_gen_iface_test"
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
    fs::write(root.join("baml_src/main.baml"), GENERICS_INTERFACES_BAML).unwrap();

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

    let script = root.join("run_generics_interfaces.py");
    fs::write(&script, PY_GENERICS_INTERFACES_HARNESS).unwrap();

    let py = std::env::var("BAML_NATIVE_E2E_PYTHON").unwrap_or_else(|_| "python3".to_string());
    let run = Command::new(py)
        .arg(&script)
        .env("PYTHONPATH", &gen_py)
        .output()
        .expect("run python generics & interfaces harness");

    assert!(
        run.status.success(),
        "Python Bridge3 generics & interfaces E2E failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains("ALL_PYTHON_GENERICS_INTERFACES_OK"),
        "missing success marker: {stdout}"
    );
}
