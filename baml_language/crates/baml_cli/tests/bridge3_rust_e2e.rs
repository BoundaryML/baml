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
    let targets = [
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
    ];

    // Under the single-type handle-only architecture, `Foo` and `FooRef` are
    // unrelated user classes and MUST coexist without collision.
    let ok_tmp = tempfile::tempdir().unwrap();
    let ok_root = ok_tmp.path();
    fs::create_dir_all(ok_root.join("baml_src")).unwrap();
    fs::write(
        ok_root.join("baml.toml"),
        r#"[package]
name = "coexistence_check"
version = "0.1.0"
"#,
    )
    .unwrap();
    fs::write(
        ok_root.join("baml_src/main.baml"),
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

    for (lang, extra) in &targets {
        let mut args = vec!["bridge", "build", "--language", lang];
        args.extend(extra.iter().copied());
        let out = cli(&args, ok_root);
        assert!(
            out.status.success(),
            "expected Foo + FooRef to succeed on {lang}, got failure:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // Root `class ListRef` collides with the built-in SDK root handle `ListRef`.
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
class ListRef {
  x: int
}
"#,
    )
    .unwrap();

    for (lang, extra) in &targets {
        let mut args = vec!["bridge", "build", "--language", lang];
        args.extend(extra.iter().copied());
        let out = cli(&args, root);
        assert!(
            !out.status.success(),
            "expected hard error for root ListRef collision on {lang}, got success"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("ListRef") && stderr.contains("collides"),
            "unexpected error for {lang}:\n{stderr}"
        );
    }
}
