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

class CacheEntry {
  key: string
  hits: int
}

function rename_team(t: Team, new_name: string) -> Team {
  t.name = new_name;
  t
}

function add_tag(t: Team, tag: string) -> int {
  t.tags.push(tag);
  t.tags.length()
}

function make_roster(a: Person, b: Person) -> map<string, Person?> {
  let m: map<string, Person?> = { "lead": a, "backup": null };
  m["member"] = b;
  m
}

function make_cycle(a: Team, b: Team) -> Team {
  a.parent = b;
  b.parent = a;
  a
}

function process_steps(p: Progress, on_step: (Progress) -> null throws never) -> string {
  p.step = 1;
  p.label = "fetch";
  on_step(p);
  p.step = 2;
  p.label
}

function make_incrementer(c: Counter) -> (int) -> int throws never {
  (n: int) -> int { c.inc(n) }
}

function make_async_team(name: string) -> baml.future.Future<Team, never> {
  spawn {
    Team { name: name, tags: ["async"], parent: null }
  }
}

function force_gc() -> null {
  baml.sys.collect_garbage();
  null
}

function echo_doc(d: Document) -> Document {
  d
}

function set_adult_age(p: Person, age: int) -> null throws InvalidAge {
  if (age < 18) {
    throw InvalidAge { age: age, reason: "must be >= 18" };
  }
  p.age = age;
  null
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

const RUST_HARNESS_MAIN: &str = r#"
use std::collections::{BTreeMap, HashMap, HashSet};
use baml_sdk::*;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Verify abi_info()
    let info = abi_info()?;
    assert_eq!(info.format, 6);
    assert!(info.handles, "expected handles capability: {:?}", info.capabilities);
    assert_eq!(info.interface_digest.len(), 64);

    // S1: Native value call vs live FooRef call + .snapshot()
    let team_val = Team {
        name: "Core".into(),
        tags: vec!["rust".into()],
        parent: None,
    };
    let updated_val = rename_team(&team_val, "Bridge3")?;
    assert_eq!(team_val.name, "Core"); // native value untouched
    assert_eq!(updated_val.name()?.snapshot()?, "Bridge3");

    let live_team = TeamRef::new("Core", &["rust"][..], None)?;
    let ada = PersonRef::new("Ada", 36, &live_team)?;
    let returned = rename_team(&live_team, "Bridge3")?;
    assert_eq!(returned, live_team);
    assert_eq!(ada.team()?.name()?.snapshot()?, "Bridge3");
    let ada_snap: Person = ada.snapshot()?;
    assert_eq!(ada_snap.team.name, "Bridge3");

    // S2: Shared-reference aliasing & in-place mutation
    let shared_team = TeamRef::new("Core", &["v1"][..], None)?;
    let ada2 = PersonRef::new("Ada", 36, &shared_team)?;
    let bob = PersonRef::new("Bob", 29, &shared_team)?;
    bob.team()?.set_name("Platform")?;
    assert_eq!(ada2.team()?.name()?.snapshot()?, "Platform");
    assert_eq!(add_tag(&shared_team, "bridge3")?, 2);
    assert_eq!(ada2.team()?.tags()?.snapshot()?, vec!["v1".to_string(), "bridge3".to_string()]);

    // S3: ListRef & MapRef with Option<T> (missing key vs present null)
    let tags = shared_team.tags()?;
    tags.push("extra")?;
    assert_eq!(tags.len()?, 3);
    assert_eq!(tags.get(2)?.snapshot()?, "extra");
    tags.set(1, "updated")?;
    assert_eq!(tags.get(1)?.snapshot()?, "updated");
    tags.insert(0, "first")?;
    assert_eq!(tags.len()?, 4);
    assert_eq!(tags.pop()?.unwrap().snapshot()?, "extra");
    assert_eq!(tags.remove(0)?.snapshot()?, "first");
    let sliced = tags.slice(0, 2)?;
    assert_eq!(sliced.len(), 2);
    assert_eq!(sliced[0].snapshot()?, "v1");
    assert_eq!(sliced[1].snapshot()?, "updated");
    tags.clear()?;
    assert_eq!(tags.len()?, 0);
    assert_eq!(tags.pop()?, None);

    let roster = make_roster(&ada2, &bob)?;
    assert_eq!(roster.len()?, 3);
    assert!(roster.contains_key("lead")?);
    assert!(roster.contains_key("backup")?);
    assert!(!roster.contains_key("missing")?);
    // Missing key -> Ok(None); present null -> Ok(Some(None)); present person -> Ok(Some(Some(PersonRef)))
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
    let roster_snap = roster.snapshot()?;
    assert_eq!(roster_snap.len(), 2);
    roster.clear()?;
    assert_eq!(roster.len()?, 0);

    // S4: Unions, narrow + mutate, setter without Option wrapper + clear_*
    let pro = ProPlanRef::new(10, None)?;
    assert_eq!(pro.coupon()?, None);
    pro.set_coupon("LAUNCH")?;
    assert_eq!(pro.coupon()?.unwrap().snapshot()?, "LAUNCH");
    pro.clear_coupon()?;
    assert_eq!(pro.coupon()?, None);

    let acct = AccountRef::new(&ada2, &pro)?;
    match acct.billing()? {
        BillingRef::ProPlan(p) => {
            p.set_seats(25)?;
            p.set_coupon("SAVE20")?;
        }
        BillingRef::FreePlan(_) => panic!("expected ProPlan"),
    }
    assert_eq!(pro.seats()?, 25);
    assert_eq!(pro.coupon()?.unwrap().snapshot()?, "SAVE20");
    acct.set_billing(&FreePlan { max_teams: 3 })?;
    match acct.billing()? {
        BillingRef::FreePlan(f) => assert_eq!(f.max_teams()?, 3),
        BillingRef::ProPlan(_) => panic!("expected FreePlan"),
    }

    // S5: Cyclic graphs, cycle-safe Debug/repr, and cycle error on .snapshot()
    let a = TeamRef::new("A", &[] as &[&str], None)?;
    let b = TeamRef::new("B", &[] as &[&str], None)?;
    let cyc = make_cycle(&a, &b)?;
    assert_eq!(cyc, a);
    assert_eq!(a.parent()?.unwrap(), b);
    assert_eq!(b.parent()?.unwrap(), a);
    let debug_str = format!("{a:?}");
    assert!(!debug_str.is_empty(), "cycle repr should succeed");
    let snap_err = a.snapshot().unwrap_err();
    assert!(snap_err.is_cycle_error(), "expected cycle error, got: {snap_err}");

    // S6: Identity Hash/Eq + WeakRef downgrade/upgrade
    let entry = CacheEntryRef::new("k1", 0)?;
    let same_entry = inspect_cache(&entry)?;
    assert_eq!(entry, same_entry);
    assert_eq!(entry.hits()?, 1);
    let mut set = HashSet::new();
    set.insert(entry.clone());
    assert!(set.contains(&same_entry));
    let weak: WeakRef<CacheEntryRef> = entry.downgrade()?;
    assert_eq!(weak.upgrade()?, Some(entry.clone()));
    drop(same_entry);
    drop(set);
    drop(entry);
    force_gc()?;
    force_gc()?;
    assert_eq!(weak.upgrade()?, None);

    // S7: Mutating callback receiving live *Ref
    let prog = ProgressRef::new(0, "init")?;
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen_cb = std::sync::Arc::clone(&seen);
    let final_label = process_steps(&prog, move |p: ProgressRef| {
        let step = p.step().unwrap();
        let lbl = p.label().unwrap().snapshot().unwrap();
        seen_cb.lock().unwrap().push((step, lbl));
        p.set_label("annotated-by-rust").unwrap();
    })?;
    assert_eq!(*seen.lock().unwrap(), vec![(1, "fetch".to_string())]);
    assert_eq!(final_label.snapshot()?, "annotated-by-rust");
    assert_eq!(prog.step()?, 2);

    // S8: Closures (FnRef) + FutureRef
    let counter = CounterRef::new(10)?;
    let inc = make_incrementer(&counter)?;
    assert_eq!(inc.call_ref_sync((5,))?, 15);
    assert_eq!(counter.value()?, 15);
    assert_eq!(counter.inc(7)?, 22);
    assert_eq!(counter.value()?, 22);

    let fut: FutureRef<TeamRef> = make_async_team("AsyncTeam")?;
    let async_team = fut.await_sync()?;
    assert_eq!(async_team.name()?.snapshot()?, "AsyncTeam");

    // S9: BytesRef read_at / write_at / snapshot
    let doc = DocumentRef::new("report.pdf", &vec![0u8; 4096])?;
    let echoed_doc = echo_doc(&doc)?;
    assert_eq!(echoed_doc, doc);
    let payload = doc.payload()?;
    assert_eq!(payload.len()?, 4096);
    payload.write_at(100, b"HELLO")?;
    assert_eq!(payload.read_at(100, 5)?, b"HELLO");
    let snap_bytes = payload.snapshot()?;
    assert_eq!(&snap_bytes[100..105], b"HELLO");

    // S10: Thrown *Ref class + OOB HandleError
    match set_adult_age(&ada2, 12) {
        Err(BamlError::Thrown { value, thrown, .. }) => {
            assert_eq!(value.age()?, 12);
            assert_eq!(value.reason()?.snapshot()?, "must be >= 18");
            let downcasted = thrown.downcast::<InvalidAgeRef>().expect("downcast InvalidAgeRef");
            assert_eq!(downcasted, *value);
        }
        other => panic!("expected Thrown InvalidAgeRef, got: {other:?}"),
    }
    let oob = shared_team.tags()?.get(999).unwrap_err();
    assert!(matches!(oob, BamlError::Handle(HandleError::IndexOutOfBounds { .. })), "got {oob:?}");

    // StringRef (small + long), BigIntRef, TupleRef
    let small_s = echo_string("hi")?;
    assert_eq!(small_s.len()?, 2);
    assert_eq!(small_s.snapshot()?, "hi");
    let long_input = "a".repeat(200);
    let long_s = echo_string(&long_input)?;
    assert_eq!(long_s.len()?, 200);
    assert_eq!(long_s.snapshot()?, long_input);
    let echoed_ref = echo_string(&long_s)?;
    assert_eq!(echoed_ref, long_s);

    let big_val: baml_bridge::BigInt = "123456789012345678901234567890".parse()?;
    let big_ref = echo_bigint(&big_val)?;
    assert_eq!(big_ref.snapshot()?, big_val);
    let big_ref2 = echo_bigint(&big_ref)?;
    assert_eq!(big_ref2, big_ref);

    let pair = make_pair(42, "answer")?;
    assert_eq!(pair.len()?, 2);
    assert_eq!(pair.get_0()?, 42);
    assert_eq!(pair.get_1()?.snapshot()?, "answer");
    assert_eq!(pair.snapshot()?, (42, "answer".to_string()));

    // Ensure HashMap and BTreeMap inputs compile with IntoMapArg if needed
    let _hm: HashMap<String, i64> = HashMap::new();
    let _bm: BTreeMap<String, i64> = BTreeMap::new();

    println!("ALL_RUST_BRIDGE3_SCENARIOS_OK");
    Ok(())
}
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
fn bridge_build_rejects_ref_suffix_collisions_across_all_targets() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("baml_src")).unwrap();
    fs::write(
        root.join("baml.toml"),
        r#"[package]
name = "collision_check"
version = "0.1.0"
"#,
    )
    .unwrap();
    fs::write(
        root.join("baml_src/main.baml"),
        r#"
class Foo {
  x: int
}

class FooRef {
  y: int
}
"#,
    )
    .unwrap();

    for (lang, extra) in [
        ("rust", vec!["--sdk-only"]),
        ("python", vec!["--sdk-only"]),
        ("typescript", vec!["--sdk-only"]),
        (
            "go",
            vec![
                "--sdk-only",
                "--sdk-import-path",
                "example.com/test/baml_sdk",
            ],
        ),
    ] {
        let mut args = vec!["bridge", "build", "--language", lang];
        args.extend(extra);
        let out = cli(&args, root);
        assert!(
            !out.status.success(),
            "expected hard error for Foo/FooRef collision on {lang}, got success"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("FooRef") && stderr.contains("collides"),
            "unexpected error for {lang}:\n{stderr}"
        );
    }
}

#[test]
fn bridge3_rust_generics_and_interfaces_e2e() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("baml_src")).unwrap();
    fs::write(
        root.join("baml.toml"),
        r#"[package]
name = "bridge3_rs_gi"
version = "0.1.0"

[bridge.rs]
language = "rust"
backend = "native"
naming_convention = "language"
client_mode = "sync"
destination = "gen"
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

    let sdk_dir = root.join("gen/baml_sdk");
    let app_dir = root.join("app");
    fs::create_dir_all(app_dir.join("src")).unwrap();
    fs::write(
        app_dir.join("Cargo.toml"),
        format!(
            r#"[package]
name = "bridge3_rs_gi_app"
version = "0.1.0"
edition = "2024"

[dependencies]
baml_sdk = {{ path = {:?} }}
"#,
            sdk_dir.display()
        ),
    )
    .unwrap();
    fs::write(
        app_dir.join("src/main.rs"),
        r#"use baml_sdk::{
    Box as BamlBox, BoxRef, CompanyRef, NamedRef, PersonRef, TeamRef,
    as_named_company, as_named_person, make_int_box, make_team_box, read_named_label, unbox_int,
};

fn main() {
    // 1. Generic BoxRef<i64> from BAML & host allocation via alloc_typed
    let b_int: BoxRef<i64> = make_int_box(42).unwrap();
    assert_eq!(b_int.value().unwrap(), 42);
    assert_eq!(b_int.tag().unwrap().snapshot().unwrap(), "int");
    b_int.set_value(99i64).unwrap();
    assert_eq!(unbox_int(&b_int).unwrap(), 99);

    let b_host = BoxRef::<i64>::new(7i64, "host").unwrap();
    assert_eq!(unbox_int(&b_host).unwrap(), 7);
    let b_from_val = BoxRef::<i64>::from_value(&BamlBox { value: 123, tag: "val".into() }).unwrap();
    assert_eq!(unbox_int(&b_from_val).unwrap(), 123);
    let snap = b_host.snapshot().unwrap();
    assert_eq!(snap.value, 7);
    assert_eq!(snap.tag, "host");

    // Generic BoxRef<TeamRef> with live aliasing
    let team = TeamRef::new("Core").unwrap();
    let b_team: BoxRef<TeamRef> = make_team_box(&team).unwrap();
    assert_eq!(b_team.value().unwrap(), team);
    b_team.value().unwrap().set_name("Platform").unwrap();
    assert_eq!(team.name().unwrap().snapshot().unwrap(), "Platform");

    let b_team_host = BoxRef::<TeamRef>::new(&team, "host-team").unwrap();
    assert_eq!(b_team_host.value().unwrap(), team);

    // 2. Interface NamedRef across Person (slot 0) and Company (slot 1)
    let p = PersonRef::new("Alice", 30).unwrap();
    let c = CompanyRef::new(7, "Acme").unwrap();
    let np: NamedRef = as_named_person(&p).unwrap();
    let nc: NamedRef = as_named_company(&c).unwrap();
    assert_eq!(np.name().unwrap().snapshot().unwrap(), "Alice");
    assert_eq!(nc.name().unwrap().snapshot().unwrap(), "Acme");

    // Live mutation through interface handle updates concrete handle in place!
    np.set_name("Alicia").unwrap();
    nc.set_name("Boundary").unwrap();
    assert_eq!(p.name().unwrap().snapshot().unwrap(), "Alicia");
    assert_eq!(c.name().unwrap().snapshot().unwrap(), "Boundary");

    // Dynamic interface method dispatch on NamedRef AND passing NamedRef back to BAML
    assert_eq!(np.label().unwrap().snapshot().unwrap(), "person:Alicia");
    assert_eq!(nc.label().unwrap().snapshot().unwrap(), "company:Boundary");
    assert_eq!(read_named_label(&np).unwrap().snapshot().unwrap(), "person:Alicia");
    assert_eq!(read_named_label(&nc).unwrap().snapshot().unwrap(), "company:Boundary");
    assert_eq!(read_named_label(&p).unwrap().snapshot().unwrap(), "person:Alicia");

    // Checked downcast back to concrete handle
    let dp: PersonRef = np.downcast::<PersonRef>().unwrap().expect("expected PersonRef");
    assert_eq!(dp, p);
    assert!(np.downcast::<CompanyRef>().unwrap().is_none());
    let dc: CompanyRef = nc.downcast::<CompanyRef>().unwrap().expect("expected CompanyRef");
    assert_eq!(dc, c);

    println!("RUST_GENERICS_AND_INTERFACES_OK");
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
        .expect("run cargo run on Rust generics/interfaces SDK");
    assert!(
        run.status.success(),
        "Rust generics/interfaces E2E failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains("RUST_GENERICS_AND_INTERFACES_OK"),
        "missing success marker:\n{stdout}"
    );
}
