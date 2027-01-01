//! End-to-end Bridge3 Rust SDK conformance test (S1–S10 + edge cases +
//! `baml bridge build` `*Ref` collision hard-error checks).
#![cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
#![allow(clippy::print_stdout, clippy::print_stderr)]

mod common;

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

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
class CacheEntry {
  key: string
  hits: int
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
function make_roster(a: Person, b: Person) -> map<string, Person?> {
  let m: map<string, Person?> = { "lead": a, "backup": null };
  m["member"] = b;
  m
}

@baml.bridge.Export
function make_cycle(a: Team, b: Team) -> Team {
  a.parent = b;
  b.parent = a;
  a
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
  (n: int) -> int { c.inc(n) }
}

@baml.bridge.Export
function make_async_team(name: string) -> baml.future.Future<Team, never> {
  spawn {
    Team { name: name, tags: ["async"], parent: null }
  }
}

@baml.bridge.Export
function force_gc() -> null {
  baml.sys.collect_garbage();
  null
}

@baml.bridge.Export
function echo_doc(d: Document) -> Document {
  d
}

@baml.bridge.Export
function set_adult_age(p: Person, age: int) -> null throws InvalidAge {
  if (age < 18) {
    throw InvalidAge { age: age, reason: "must be >= 18" };
  }
  p.age = age;
  null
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
function inspect_cache(e: CacheEntry) -> CacheEntry {
  e.hits = e.hits + 1;
  e
}

@baml.bridge.Export
class Boxed<T> {
  value: T
}

type IntOrStrList = int[] | string[]
type IntOrStrMap = map<string, int> | map<string, string>
type IntOrStrPair = (int, int) | (string, string)
type BoxedUnion = Boxed<int> | Boxed<string>
type LitOrStr = "alpha" | "beta" | string

@baml.bridge.Export
function make_int_or_str_list(kind: int) -> IntOrStrList {
  if (kind == 0) {
    let xs: int[] = [];
    xs
  } else if (kind == 1) {
    let xs: string[] = [];
    xs
  } else if (kind == 2) {
    [10, 20]
  } else {
    ["hello", "world"]
  }
}

@baml.bridge.Export
function make_int_or_str_map(kind: int) -> IntOrStrMap {
  if (kind == 0) {
    let m: map<string, int> = {};
    m
  } else if (kind == 1) {
    let m: map<string, string> = {};
    m
  } else if (kind == 2) {
    { "x": 42 }
  } else {
    { "k": "v" }
  }
}

@baml.bridge.Export
function make_int_or_str_pair(kind: int) -> IntOrStrPair {
  if (kind == 0) {
    (1, 2)
  } else {
    ("left", "right")
  }
}

@baml.bridge.Export
function make_boxed_union(kind: int) -> BoxedUnion {
  if (kind == 0) {
    Boxed { value: 99 }
  } else {
    Boxed { value: "wrapped" }
  }
}

@baml.bridge.Export
function echo_lit_or_str(s: LitOrStr) -> LitOrStr {
  s
}

@baml.bridge.Export
function return_as_unknown(kind: int) -> unknown {
  if (kind == 0) {
    let xs: int[] = [1, 2, 3];
    xs
  } else if (kind == 1) {
    let m: map<string, string> = { "a": "b" };
    m
  } else {
    Boxed { value: 7 }
  }
}
"#;

const RUST_HARNESS_MAIN: &str = r#"
use std::collections::HashSet;
use baml_sdk::*;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Verify abi_info()
    let info = abi_info()?;
    assert_eq!(info.format, 7);
    assert!(info.handles, "expected handles capability: {:?}", info.capabilities);
    assert_eq!(info.interface_digest.len(), 64);

    // S1: Single handle-backed class types, direct allocation, identity, inline string leaves
    let initial_tags = ListRef::<String>::new(["rust"])?;
    let live_team = Team::new("Core", &initial_tags, None)?;
    let ada = Person::new("Ada", 36, &live_team)?;
    let returned = rename_team(&live_team, "Bridge3")?;
    assert_eq!(returned, live_team);
    assert_eq!(ada.team()?.name()?, "Bridge3");

    // S2: Shared-reference aliasing & in-place mutation
    let shared_tags = ListRef::<String>::new(["v1"])?;
    let shared_team = Team::new("Core", &shared_tags, None)?;
    let ada2 = Person::new("Ada", 36, &shared_team)?;
    let bob = Person::new("Bob", 29, &shared_team)?;
    bob.team()?.set_name("Platform")?;
    assert_eq!(ada2.team()?.name()?, "Platform");
    assert_eq!(add_tag(&shared_team, "bridge3")?, 2);
    assert_eq!(
        ada2.team()?.tags()?.slice(0, 10)?,
        vec!["v1".to_string(), "bridge3".to_string()]
    );

    // S3: ListRef & MapRef with Option<T> (missing key vs present null) + explicit constructors
    let tags = shared_team.tags()?;
    tags.push("extra")?;
    assert_eq!(tags.len()?, 3);
    assert_eq!(tags.get(2)?, "extra");
    tags.set(1, "updated")?;
    assert_eq!(tags.get(1)?, "updated");
    tags.insert(0, "first")?;
    assert_eq!(tags.len()?, 4);
    assert_eq!(tags.pop()?, Some("extra".to_string()));
    assert_eq!(tags.remove(0)?, "first");
    let sliced = tags.slice(0, 2)?;
    assert_eq!(sliced, vec!["v1".to_string(), "updated".to_string()]);
    tags.clear()?;
    assert_eq!(tags.len()?, 0);
    assert_eq!(tags.pop()?, None);

    let roster = make_roster(&ada2, &bob)?;
    assert_eq!(roster.len()?, 3);
    assert!(roster.contains_key("lead")?);
    assert!(roster.contains_key("backup")?);
    assert!(!roster.contains_key("missing")?);
    // Missing key -> Ok(None); present null -> Ok(Some(None)); present person -> Ok(Some(Some(Person)))
    assert_eq!(roster.get("missing")?, None);
    assert_eq!(roster.get("backup")?, Some(None));
    assert_eq!(roster.get("lead")?, Some(Some(ada2.clone())));
    let keys = roster.keys()?;
    assert_eq!(keys, vec!["lead".to_string(), "backup".to_string(), "member".to_string()]);
    let entries = roster.entries()?;
    assert_eq!(entries.len(), 3);
    roster.set("backup", Some(&bob))?;
    assert_eq!(roster.get("backup")?, Some(Some(bob.clone())));
    let removed = roster.delete("member")?;
    assert_eq!(removed, Some(Some(bob.clone())));
    assert!(!roster.contains_key("member")?);
    roster.clear()?;
    assert_eq!(roster.len()?, 0);

    let explicit_map = MapRef::<String, i64>::new([("a", 1), ("b", 2)])?;
    assert_eq!(explicit_map.len()?, 2);
    assert_eq!(explicit_map.get("a")?, Some(1));
    assert_eq!(explicit_map.get("b")?, Some(2));
    let empty_map = MapRef::<String, i64>::empty()?;
    assert_eq!(empty_map.len()?, 0);

    // S4: Unions (single Billing enum), narrow + mutate, setter without Option wrapper + clear_*
    let pro = ProPlan::new(10, None)?;
    assert_eq!(pro.coupon()?, None);
    pro.set_coupon("LAUNCH")?;
    assert_eq!(pro.coupon()?.as_deref(), Some("LAUNCH"));
    pro.clear_coupon()?;
    assert_eq!(pro.coupon()?, None);

    let acct = Account::new(&ada2, &pro)?;
    match acct.billing()? {
        Billing::ProPlan(p) => {
            p.set_seats(25)?;
            p.set_coupon("SAVE20")?;
        }
        Billing::FreePlan(_) => panic!("expected ProPlan"),
    }
    assert_eq!(pro.seats()?, 25);
    assert_eq!(pro.coupon()?.as_deref(), Some("SAVE20"));
    let free = FreePlan::new(3)?;
    acct.set_billing(&free)?;
    match acct.billing()? {
        Billing::FreePlan(f) => assert_eq!(f.max_teams()?, 3),
        Billing::ProPlan(_) => panic!("expected FreePlan"),
    }

    // S5: Cyclic graphs and cycle-safe Debug/repr
    let a = Team::new("A", &ListRef::<String>::empty()?, None)?;
    let b = Team::new("B", &ListRef::<String>::empty()?, None)?;
    let cyc = make_cycle(&a, &b)?;
    assert_eq!(cyc, a);
    assert_eq!(a.parent()?.unwrap(), b);
    assert_eq!(b.parent()?.unwrap(), a);
    let debug_str = format!("{a:?}");
    assert!(!debug_str.is_empty(), "cycle debug should succeed");
    let repr_str = a.repr()?;
    assert!(!repr_str.is_empty(), "cycle repr should succeed");

    // S6: Identity Hash/Eq + WeakRef downgrade/upgrade
    let entry = CacheEntry::new("k1", 0)?;
    let same_entry = inspect_cache(&entry)?;
    assert_eq!(entry, same_entry);
    assert_eq!(entry.hits()?, 1);
    let mut set = HashSet::new();
    set.insert(entry.clone());
    assert!(set.contains(&same_entry));
    let weak: WeakRef<CacheEntry> = entry.downgrade()?;
    assert_eq!(weak.upgrade()?, Some(entry.clone()));
    drop(same_entry);
    drop(set);
    drop(entry);
    force_gc()?;
    force_gc()?;
    assert_eq!(weak.upgrade()?, None);

    // S7: Mutating callback receiving live Progress handle
    let prog = Progress::new(0, "init")?;
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen_cb = std::sync::Arc::clone(&seen);
    let final_label = process_steps(&prog, move |p: Progress| {
        let step = p.step().unwrap();
        let lbl = p.label().unwrap();
        seen_cb.lock().unwrap().push((step, lbl));
        p.set_label("annotated-by-rust").unwrap();
    })?;
    assert_eq!(*seen.lock().unwrap(), vec![(1, "fetch".to_string())]);
    assert_eq!(final_label, "annotated-by-rust");
    assert_eq!(prog.step()?, 2);

    // S8: Closures (FnRef) + FutureRef
    let counter = Counter::new(10)?;
    let inc = make_incrementer(&counter)?;
    assert_eq!(inc.call_sync((5,))?, 15);
    assert_eq!(counter.value()?, 15);
    assert_eq!(counter.inc(7)?, 22);
    assert_eq!(counter.value()?, 22);

    let fut: FutureRef<Team> = make_async_team("AsyncTeam")?;
    let async_team = fut.await_sync()?;
    assert_eq!(async_team.name()?, "AsyncTeam");

    // S9: Inline Vec<u8> bytes (uint8array)
    let mut raw = vec![0u8; 4096];
    raw[100..105].copy_from_slice(b"HELLO");
    let doc = Document::new("report.pdf", &raw)?;
    let echoed_doc = echo_doc(&doc)?;
    assert_eq!(echoed_doc, doc);
    let payload = doc.payload()?;
    assert_eq!(payload.len(), 4096);
    assert_eq!(&payload[100..105], b"HELLO");
    doc.set_payload(b"updated-bytes")?;
    assert_eq!(doc.payload()?, b"updated-bytes");

    // S10: Thrown InvalidAge handle + OOB HandleError
    match set_adult_age(&ada2, 12) {
        Err(BamlError::Thrown { value, thrown, .. }) => {
            assert_eq!(value.age()?, 12);
            assert_eq!(value.reason()?, "must be >= 18");
            let downcasted = thrown.downcast::<InvalidAge>().expect("downcast InvalidAge");
            assert_eq!(downcasted, *value);
        }
        other => panic!("expected Thrown InvalidAge, got: {other:?}"),
    }
    let oob = shared_team.tags()?.get(999).unwrap_err();
    assert!(matches!(oob, BamlError::Handle(HandleError::IndexOutOfBounds { .. })), "got {oob:?}");

    // Inline String, inline BigInt, and TupleRef (including TupleRef::new)
    assert_eq!(echo_string("hi")?, "hi");
    let long_input = "a".repeat(200);
    assert_eq!(echo_string(&long_input)?, long_input);

    let big_val: baml_bridge::BigInt = "123456789012345678901234567890".parse()?;
    let neg_big_val = -&big_val;
    assert_eq!(echo_bigint(&big_val)?, big_val);
    assert_eq!(echo_bigint(&neg_big_val)?, neg_big_val);

    let pair = make_pair(42, "answer")?;
    assert_eq!(pair.len()?, 2);
    assert_eq!(pair.get_0()?, 42);
    assert_eq!(pair.get_1()?, "answer");

    let explicit_pair = TupleRef::<(i64, String)>::new((7, "seven"))?;
    assert_eq!(explicit_pair.len()?, 2);
    assert_eq!(explicit_pair.get_0()?, 7);
    assert_eq!(explicit_pair.get_1()?, "seven");

    // Deterministic RealizedTy decoding:
    // 1. int[] | string[] union disambiguation (including EMPTY lists!)
    match make_int_or_str_list(0)? {
        IntOrStrList::IntList(xs) => {
            assert_eq!(xs.len()?, 0);
            assert_eq!(
                *xs.object_handle().realized_ty()?,
                baml_bridge::RealizedTy::List(Box::new(baml_bridge::RealizedTy::Int))
            );
        }
        other => panic!("expected empty IntList, got {other:?}"),
    }
    match make_int_or_str_list(1)? {
        IntOrStrList::StringList(xs) => {
            assert_eq!(xs.len()?, 0);
            assert_eq!(
                *xs.object_handle().realized_ty()?,
                baml_bridge::RealizedTy::List(Box::new(baml_bridge::RealizedTy::String))
            );
        }
        other => panic!("expected empty StringList, got {other:?}"),
    }
    match make_int_or_str_list(2)? {
        IntOrStrList::IntList(xs) => assert_eq!(xs.slice(0, 10)?, vec![10, 20]),
        other => panic!("expected populated IntList, got {other:?}"),
    }
    match make_int_or_str_list(3)? {
        IntOrStrList::StringList(xs) => {
            assert_eq!(xs.slice(0, 10)?, vec!["hello".to_string(), "world".to_string()])
        }
        other => panic!("expected populated StringList, got {other:?}"),
    }

    // 2. map<string, int> | map<string, string> union disambiguation (including EMPTY maps!)
    match make_int_or_str_map(0)? {
        IntOrStrMap::StringToIntMap(m) => {
            assert_eq!(m.len()?, 0);
            assert_eq!(
                *m.object_handle().realized_ty()?,
                baml_bridge::RealizedTy::Map {
                    key: Box::new(baml_bridge::RealizedTy::String),
                    value: Box::new(baml_bridge::RealizedTy::Int),
                }
            );
        }
        other => panic!("expected empty StringToIntMap, got {other:?}"),
    }
    match make_int_or_str_map(1)? {
        IntOrStrMap::StringToStringMap(m) => {
            assert_eq!(m.len()?, 0);
            assert_eq!(
                *m.object_handle().realized_ty()?,
                baml_bridge::RealizedTy::Map {
                    key: Box::new(baml_bridge::RealizedTy::String),
                    value: Box::new(baml_bridge::RealizedTy::String),
                }
            );
        }
        other => panic!("expected empty StringToStringMap, got {other:?}"),
    }
    match make_int_or_str_map(2)? {
        IntOrStrMap::StringToIntMap(m) => assert_eq!(m.get("x")?, Some(42)),
        other => panic!("expected populated StringToIntMap, got {other:?}"),
    }
    match make_int_or_str_map(3)? {
        IntOrStrMap::StringToStringMap(m) => assert_eq!(m.get("k")?, Some("v".to_string())),
        other => panic!("expected populated StringToStringMap, got {other:?}"),
    }

    // 3. (int, int) | (string, string) union disambiguation
    match make_int_or_str_pair(0)? {
        IntOrStrPair::IntIntTuple(p) => {
            assert_eq!(p.get_0()?, 1);
            assert_eq!(p.get_1()?, 2);
            assert_eq!(
                *p.object_handle().realized_ty()?,
                baml_bridge::RealizedTy::Tuple(Box::new([
                    baml_bridge::RealizedTy::Int,
                    baml_bridge::RealizedTy::Int,
                ]))
            );
        }
        other => panic!("expected IntIntTuple, got {other:?}"),
    }
    match make_int_or_str_pair(1)? {
        IntOrStrPair::StringStringTuple(p) => {
            assert_eq!(p.get_0()?, "left");
            assert_eq!(p.get_1()?, "right");
        }
        other => panic!("expected StringStringTuple, got {other:?}"),
    }

    // 4. Boxed<int> | Boxed<string> generic class union disambiguation
    match make_boxed_union(0)? {
        BoxedUnion::IntBoxed(b) => {
            assert_eq!(b.value()?, 99);
            let rty = b.object_handle().realized_ty()?;
            match rty.as_ref() {
                baml_bridge::RealizedTy::Class(head, args) => {
                    assert_eq!(head.qualified_name, "Boxed");
                    assert_eq!(args.as_ref(), &[baml_bridge::RealizedTy::Int]);
                }
                other => panic!("expected Class(Boxed, [Int]), got {other:?}"),
            }
        }
        other => panic!("expected IntBoxed, got {other:?}"),
    }
    match make_boxed_union(1)? {
        BoxedUnion::StringBoxed(b) => {
            assert_eq!(b.value()?, "wrapped");
            let rty = b.object_handle().realized_ty()?;
            match rty.as_ref() {
                baml_bridge::RealizedTy::Class(head, args) => {
                    assert_eq!(head.qualified_name, "Boxed");
                    assert_eq!(args.as_ref(), &[baml_bridge::RealizedTy::String]);
                }
                other => panic!("expected Class(Boxed, [String]), got {other:?}"),
            }
        }
        other => panic!("expected StringBoxed, got {other:?}"),
    }

    // 5. String literal union zero-alloc dispatch
    assert_eq!(echo_lit_or_str(LitOrStr::Alpha)?, LitOrStr::Alpha);
    assert_eq!(echo_lit_or_str(LitOrStr::Beta)?, LitOrStr::Beta);
    assert_eq!(echo_lit_or_str("gamma")?, LitOrStr::String("gamma".to_string()));

    // 6. unknown / dynamic handle preserves its exact RealizedTy
    let unk_list = return_as_unknown(0)?;
    assert_eq!(
        unk_list.realized_ty(),
        Some(&baml_bridge::RealizedTy::List(Box::new(baml_bridge::RealizedTy::Int)))
    );
    let unk_map = return_as_unknown(1)?;
    assert_eq!(
        unk_map.realized_ty(),
        Some(&baml_bridge::RealizedTy::Map {
            key: Box::new(baml_bridge::RealizedTy::String),
            value: Box::new(baml_bridge::RealizedTy::String),
        })
    );
    let unk_box = return_as_unknown(2)?;
    match unk_box.realized_ty() {
        Some(baml_bridge::RealizedTy::Class(head, args)) => {
            assert_eq!(head.qualified_name, "Boxed");
            assert_eq!(args.as_ref(), &[baml_bridge::RealizedTy::Int]);
            assert_eq!(unk_box.class_name(), Some("Boxed"));
        }
        other => panic!("expected unknown Boxed<int> to preserve RealizedTy, got {other:?}"),
    }

    println!("ALL_RUST_BRIDGE3_SCENARIOS_OK");
    Ok(())
}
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
        .expect("run baml-cli")
}

#[test]
fn bridge3_rust_sdk_s1_through_s10_e2e() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("baml_src")).unwrap();
    fs::write(
        root.join("baml.toml"),
        r#"[package]
name = "bridge3_rust_e2e"
version = "0.1.0"

[bridge.rust]
language = "rust"
destination = "gen"
naming_convention = "preserve-case"
client_mode = "sync"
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

    let sdk_dir = root.join("gen/baml_sdk");
    assert!(sdk_dir.join("Cargo.toml").is_file());
    assert!(sdk_dir.join("src/baml_bridge/handles.rs").is_file());

    // Build a tiny consumer crate that depends on the generated self-contained Rust SDK.
    let app_dir = root.join("app");
    fs::create_dir_all(app_dir.join("src")).unwrap();
    fs::write(
        app_dir.join("Cargo.toml"),
        format!(
            r#"[package]
name = "bridge3_rust_app"
version = "0.1.0"
edition = "2024"

[dependencies]
baml_sdk = {{ path = "{}" }}
"#,
            sdk_dir.display()
        ),
    )
    .unwrap();
    fs::write(app_dir.join("src/main.rs"), RUST_HARNESS_MAIN).unwrap();

    // Reuse workspace target dir for fast dependency compilation.
    let cargo_target = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("target/bridge3_rust_e2e_target");

    let run = Command::new("cargo")
        .current_dir(&app_dir)
        .args(["run", "--quiet"])
        .env("CARGO_TARGET_DIR", &cargo_target)
        .output()
        .expect("run cargo run on generated Rust SDK");
    assert!(
        run.status.success(),
        "generated Rust SDK E2E failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains("ALL_RUST_BRIDGE3_SCENARIOS_OK"),
        "missing success marker:\n{stdout}"
    );
}

#[test]
fn bridge3_rust_generics_and_interfaces_e2e() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    fs::create_dir_all(root.join("baml_src")).unwrap();
    fs::write(
        root.join("baml.toml"),
        r#"[package]
name = "bridge3_rust_gi"
version = "0.1.0"

[bridge.rust]
language = "rust"
backend = "native"
client_mode = "sync"
naming_convention = "language"
destination = "gen"
"#,
    )
    .unwrap();
    fs::write(
        root.join("baml_src/main.baml"),
        r#"
interface Container<T> {
  value: T

  function get(self) -> T throws never
}

@baml.bridge.Export
class Box<T> {
  value: T
  tag: string

  implements Container<T> {
    function get(self) -> T throws never {
      self.value
    }
  }

  @baml.bridge.Export
  function pair_with<U>(self, other: U) -> (T, U) {
    (self.value, other)
  }
}

@baml.bridge.Export
class Team {
  name: string
}

interface Named {
  name: string

  function label(self) -> string throws never

  function greeting(self, prefix: string) -> string throws never {
    prefix + ":" + self.label()
  }
}

interface DetailedNamed requires Named {
  function summary(self) -> string throws never
}

@baml.bridge.Export
class Person {
  name: string
  age: int

  implements Named {
    function label(self) -> string throws never {
      "person:" + self.name
    }
  }

  implements DetailedNamed {
    function summary(self) -> string throws never {
      self.name + "(" + self.age.to_string() + ")"
    }
  }
}

@baml.bridge.Export
class Company {
  id: int
  name: string

  implements Named {
    function label(self) -> string throws never {
      "company:" + self.name
    }
  }
}

@baml.bridge.Export
class Holder {
  item: Named
  int_box: Box<int>
}

@baml.bridge.Export
function identity<T>(x: T) -> T {
  x
}

@baml.bridge.Export
function make_int_box(v: int) -> Box<int> {
  Box { value: v, tag: "int" }
}

@baml.bridge.Export
function unbox_int(b: Box<int>) -> int {
  b.value
}

@baml.bridge.Export
function make_nested_box(v: int) -> Box<Box<int>> {
  Box { value: Box { value: v, tag: "inner" }, tag: "outer" }
}

@baml.bridge.Export
function describe_box_union(b: Box<int> | Box<string>) -> string {
  if (b is Box<int>) {
    "int:" + b.value.to_string()
  } else {
    "str:" + b.value
  }
}

@baml.bridge.Export
function as_named_person(p: Person) -> Named {
  p
}

@baml.bridge.Export
function as_named_company(c: Company) -> Named {
  c
}

@baml.bridge.Export
function as_detailed_person(p: Person) -> DetailedNamed {
  p
}

@baml.bridge.Export
function read_named_label(n: Named) -> string {
  n.label()
}

@baml.bridge.Export
function count_named(xs: Named[]) -> int {
  xs.length()
}

@baml.bridge.Export
function named_or_int(flag: bool, p: Person) -> Named | int {
  if (flag) {
    p
  } else {
    42
  }
}

@baml.bridge.Export
function as_int_container(b: Box<int>) -> Container<int> {
  b
}

@baml.bridge.Export
function read_int_container(c: Container<int>) -> int {
  c.get()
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

    let sdk_dir = root.join("gen/baml_sdk");
    let app_dir = root.join("app");
    fs::create_dir_all(app_dir.join("src")).unwrap();
    fs::write(
        app_dir.join("Cargo.toml"),
        format!(
            r#"[package]
name = "bridge3_rust_gi_app"
version = "0.1.0"
edition = "2024"

[dependencies]
baml_sdk = {{ path = "{}" }}
"#,
            sdk_dir.display()
        ),
    )
    .unwrap();
    fs::write(
        app_dir.join("src/main.rs"),
        r#"
use baml_sdk::*;

fn main() {
    // 1. Generic classes, nested generics, generic functions, generic methods, unions of generics
    let b_int = make_int_box(42).unwrap();
    assert_eq!(b_int.value().unwrap(), 42);
    assert_eq!(b_int.tag().unwrap(), "int");
    b_int.set_value(99).unwrap();
    assert_eq!(unbox_int(&b_int).unwrap(), 99);

    let b_host: Box<i64> = Box::new(7, "host").unwrap();
    assert_eq!(unbox_int(&b_host).unwrap(), 7);

    let nested = make_nested_box(123).unwrap();
    assert_eq!(nested.value().unwrap().value().unwrap(), 123);

    let id_box = identity::<Box<i64>>(b_host.clone()).unwrap();
    assert_eq!(id_box, b_host);

    let pair = b_int.pair_with::<String>("hello".to_string()).unwrap();
    assert_eq!(pair.get_0().unwrap(), 99);
    assert_eq!(pair.get_1().unwrap(), "hello");

    let b_str: Box<String> = Box::new("abc".to_string(), "str").unwrap();
    assert_eq!(describe_box_union(b_int.clone()).unwrap(), "int:99");
    assert_eq!(describe_box_union(b_str.clone()).unwrap(), "str:abc");

    // 2. Non-generic interfaces: fields across different slot layouts, live mutation,
    //    dynamic virtual dispatch (required + default), upcasting, zero-FFI downcasting.
    let p = Person::new("Alice", 30).unwrap();
    let c = Company::new(7, "Acme").unwrap();
    let np: DynNamed = as_named_person(&p).unwrap();
    let nc: DynNamed = as_named_company(&c).unwrap();

    assert_eq!(np.name().unwrap(), "Alice");
    assert_eq!(nc.name().unwrap(), "Acme");
    np.set_name("Alicia").unwrap();
    nc.set_name("Boundary").unwrap();
    assert_eq!(p.name().unwrap(), "Alicia");
    assert_eq!(c.name().unwrap(), "Boundary");

    assert_eq!(np.label().unwrap(), "person:Alicia");
    assert_eq!(nc.label().unwrap(), "company:Boundary");
    assert_eq!(np.greeting("hi").unwrap(), "hi:person:Alicia");
    assert_eq!(nc.greeting("yo").unwrap(), "yo:company:Boundary");

    assert_eq!(read_named_label(&np).unwrap(), "person:Alicia");
    assert_eq!(read_named_label(&nc).unwrap(), "company:Boundary");
    assert_eq!(read_named_label(&p).unwrap(), "person:Alicia");
    assert_eq!(read_named_label(&c).unwrap(), "company:Boundary");

    // Zero-FFI downcasting via RealizedTy!
    let p_down = np.downcast::<Person>().expect("np should downcast to Person");
    assert_eq!(p_down, p);
    assert!(np.downcast::<Company>().is_none());
    let c_down = nc.downcast::<Company>().expect("nc should downcast to Company");
    assert_eq!(c_down, c);
    assert!(nc.downcast::<Person>().is_none());

    // Superinterface `requires` upcasting: DynDetailedNamed -> DynNamed
    let dp: DynDetailedNamed = as_detailed_person(&p).unwrap();
    assert_eq!(dp.summary().unwrap(), "Alicia(30)");
    let dp_as_named: DynNamed = DynNamed::from(&dp);
    assert_eq!(dp_as_named.label().unwrap(), "person:Alicia");
    assert_eq!(read_named_label(&dp_as_named).unwrap(), "person:Alicia");

    // Containers, class fields, and unions of interfaces
    let named_list = ListRef::<DynNamed>::new([np.clone(), nc.clone()]).unwrap();
    assert_eq!(count_named(&named_list).unwrap(), 2);
    assert_eq!(named_list.get(0).unwrap().label().unwrap(), "person:Alicia");
    assert_eq!(named_list.get(1).unwrap().label().unwrap(), "company:Boundary");

    let holder = Holder::new(&p, &b_int).unwrap();
    assert_eq!(holder.item().unwrap().label().unwrap(), "person:Alicia");
    assert_eq!(holder.int_box().unwrap().value().unwrap(), 99);

    match named_or_int(true, &p).unwrap() {
        IntOrNamed::Named(n) => assert_eq!(n.label().unwrap(), "person:Alicia"),
        other => panic!("expected Named, got {other:?}"),
    }
    match named_or_int(false, &p).unwrap() {
        IntOrNamed::Int(42) => {}
        other => panic!("expected Int(42), got {other:?}"),
    }

    // 3. Generic interfaces: `Container<int>` backed by `Box<int>`
    let ic: DynContainer<i64> = as_int_container(&b_int).unwrap();
    assert_eq!(ic.value().unwrap(), 99);
    assert_eq!(ic.get().unwrap(), 99);
    ic.set_value(555).unwrap();
    assert_eq!(b_int.value().unwrap(), 555);
    assert_eq!(ic.get().unwrap(), 555);
    assert_eq!(read_int_container(&ic).unwrap(), 555);
    assert_eq!(read_int_container(&b_int).unwrap(), 555);

    let b_down = ic.downcast::<Box<i64>>().expect("ic should downcast to Box<i64>");
    assert_eq!(b_down, b_int);
    assert!(ic.downcast::<Box<String>>().is_none());

    println!("ALL_RUST_BRIDGE3_GI_OK");
}
"#,
    )
    .unwrap();

    let cargo_target = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("target/bridge3_rust_e2e_target");

    let run = Command::new("cargo")
        .current_dir(&app_dir)
        .args(["run", "--quiet"])
        .env("CARGO_TARGET_DIR", &cargo_target)
        .output()
        .expect("run cargo run on generated Rust SDK");
    assert!(
        run.status.success(),
        "generated Rust SDK GI E2E failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains("ALL_RUST_BRIDGE3_GI_OK"),
        "missing success marker:\n{stdout}"
    );
}
