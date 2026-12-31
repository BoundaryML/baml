//! End-to-end integration test for the Bridge3 TypeScript SDK (Format v7,
//! single-type handle-only architecture).
//!
//! Exercises:
//! - `tsc --noEmit` static typechecking of the generated TS SDK and harness
//! - `abiInfo()` (JSON-safe, `format === 7`, `handles === true`, 64-char hex `interfaceDigest`)
//! - S1–S10 live handle scenarios (`Team`/`Person`/etc. extending `BamlRef`,
//!   explicit `ListRef`/`MapRef`/`TupleRef` constructors, strict handle inputs
//!   rejecting plain JS arrays at runtime, inline `string`/`Uint8Array`/`bigint`,
//!   `FutureRef.toPromise()` non-thenable, `BamlWeakRef` after GC, S7 mutating
//!   callback, S10 thrown `InvalidAge` handle + `RangeError` OOB)
//! - Stale handle `rc == 5` (`ReleasedHandleError`)
//! - H1 1,000-call interning leak test (`nativeStats().handle_counts`)

#![allow(clippy::print_stderr)]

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

const TS_HARNESS: &str = r#"
import assert from "node:assert/strict";
import {
  Account,
  BamlError,
  BamlWeakRef,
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
  abiInfo,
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
} from "./gen/ts/baml_sdk/index.js";
import { nativeStats } from "./gen/ts/baml_sdk/_baml_native.js";

async function runScenarios(): Promise<void> {
  // abiInfo() is JSON-safe (no raw bigint)
  const info = abiInfo();
  assert.equal(info.format, 7);
  assert.equal(info.handles, true);
  assert.equal(info.interfaceDigest.length, 64);
  assert.equal(typeof JSON.stringify(info), "string");

  // S1: Single-type live class handles + explicit ListRef + strict runtime check
  const initTags = new ListRef<string>("string", ["ts"]);
  const liveTeam = new Team({ name: "Core", tags: initTags, parent: null });
  assert.ok(liveTeam instanceof Team);
  assert.equal(liveTeam.tags, initTags); // H1 interned identity on field read
  const ada = new Person({ name: "Ada", age: 36, team: liveTeam });
  const returned: Team = await rename_team(liveTeam, "Bridge3");
  assert.equal(returned, liveTeam); // H1 interned identity!
  assert.equal(ada.team.name, "Bridge3");
  assert.equal(ada.name, "Ada");
  assert.equal(ada.age, 36);

  // Strict handle input: passing a plain JS array where ListRef<string> is expected MUST throw!
  assert.throws(
    () => new Team({ name: "Bad", tags: ["ts"] as unknown as ListRef<string>, parent: null }),
    TypeError,
  );

  // S2: Shared-reference aliasing & in-place mutation
  const sharedTeam = new Team({
    name: "Core",
    tags: new ListRef<string>("string", ["v1"]),
    parent: null,
  });
  const ada2 = new Person({ name: "Ada", age: 36, team: sharedTeam });
  const bob = new Person({ name: "Bob", age: 29, team: sharedTeam });
  bob.team.name = "Platform";
  assert.equal(ada2.team.name, "Platform");
  assert.equal(await add_tag(sharedTeam, "bridge3"), 2);
  assert.deepEqual([...ada2.team.tags], ["v1", "bridge3"]);

  // S3: ListRef & MapRef (explicit constructors + missing key vs present null)
  const tags: ListRef<string> = sharedTeam.tags;
  assert.ok(tags instanceof ListRef);
  tags.push("extra");
  assert.equal(tags.length, 3);
  assert.equal(tags.get(2), "extra");
  tags.set(1, "updated");
  assert.equal(tags.get(1), "updated");
  tags.insert(0, "first");
  assert.equal(tags.length, 4);
  assert.equal(tags.pop(), "extra");
  assert.equal(tags.remove(0), "first");
  assert.deepEqual(tags.slice(0, 2), ["v1", "updated"]);
  assert.deepEqual([...tags], ["v1", "updated"]);
  tags.clear();
  assert.equal(tags.length, 0);
  assert.equal(tags.pop(), undefined);

  // Explicit ListRef constructors (default empty + class element token)
  const emptyList = new ListRef<string>("string");
  assert.equal(emptyList.length, 0);
  emptyList.push("one");
  assert.deepEqual([...emptyList], ["one"]);
  const teamList = new ListRef<Team>(Team, [sharedTeam]);
  assert.equal(teamList.length, 1);
  assert.equal(teamList.get(0), sharedTeam);

  // Explicit MapRef constructors (class + optional token, entries + empty)
  const explicitMap = new MapRef<string, Person | null>("string", { optional: Person }, [
    ["lead", ada2],
    ["backup", null],
  ]);
  assert.equal(explicitMap.size, 2);
  assert.equal(explicitMap.get("lead"), ada2);
  const expBackup = explicitMap.getEntry("backup");
  assert.equal(expBackup.found, true);
  if (expBackup.found) assert.equal(expBackup.value, null);
  const emptyMap = new MapRef<string, Person>("string", Person);
  assert.equal(emptyMap.size, 0);
  emptyMap.set("ada", ada2);
  assert.equal(emptyMap.get("ada"), ada2);

  const roster: MapRef<string, Person | null> = await make_roster(ada2, bob);
  assert.ok(roster instanceof MapRef);
  assert.equal(roster.size, 3);
  assert.equal(roster.has("lead"), true);
  assert.equal(roster.has("backup"), true);
  assert.equal(roster.has("missing"), false);
  const backupEntry = roster.getEntry("backup");
  assert.equal(backupEntry.found, true);
  if (backupEntry.found) assert.equal(backupEntry.value, null);
  const missingEntry = roster.getEntry("missing");
  assert.equal(missingEntry.found, false);
  assert.equal(roster.get("lead"), ada2);
  assert.deepEqual(roster.keys(), ["lead", "backup", "member"]);
  assert.equal(roster.entries().length, 3);
  roster.set("backup", bob);
  assert.equal(roster.get("backup"), bob);
  const removed = roster.delete("member");
  assert.equal(removed, bob);
  assert.equal(roster.has("member"), false);
  roster.clear();
  assert.equal(roster.size, 0);

  // S4: Unions, narrow + mutate, optional clear with null
  const pro = new ProPlan({ seats: 10, coupon: null });
  assert.equal(pro.coupon, null);
  pro.coupon = "LAUNCH";
  const readCoupon = (p: ProPlan): string | null => p.coupon;
  assert.equal(readCoupon(pro), "LAUNCH");
  pro.coupon = null;
  assert.equal(readCoupon(pro), null);

  const acct = new Account({ owner: ada2, billing: pro });
  const b = acct.billing;
  if (!(b instanceof ProPlan)) throw new Error("expected ProPlan");
  assert.equal(b, pro);
  b.seats = 25;
  b.coupon = "SAVE20";
  assert.equal(pro.seats, 25);
  assert.equal(readCoupon(pro), "SAVE20");
  acct.billing = new FreePlan({ max_teams: 3 });
  const b2 = acct.billing;
  if (!(b2 instanceof FreePlan)) throw new Error("expected FreePlan");
  assert.equal(b2.max_teams, 3);

  // S5: Cyclic graphs + cycle-safe repr()
  const a = new Team({ name: "A", tags: new ListRef<string>("string"), parent: null });
  const bTeam = new Team({ name: "B", tags: new ListRef<string>("string"), parent: null });
  const cyc = await make_cycle(a, bTeam);
  assert.equal(cyc, a);
  assert.equal(a.parent, bTeam);
  assert.equal(bTeam.parent, a);
  assert.ok(a.repr().length > 0);

  // S6: Identity === + BamlWeakRef downgrade/upgrade + GC
  const entry = new CacheEntry({ key: "k1", hits: 0 });
  const sameEntry = await inspect_cache(entry);
  assert.equal(sameEntry, entry);
  assert.equal(entry.hits, 1);
  const weak: BamlWeakRef<CacheEntry> = entry.downgrade();
  assert.ok(weak instanceof BamlWeakRef);
  assert.equal(weak.upgrade(), entry);
  entry.release();
  await force_gc();
  await force_gc();
  assert.equal(weak.upgrade(), null);
  weak.release();

  // S7: Mutating callback receiving live Progress handle
  const prog = new Progress({ step: 0, label: "init" });
  const seen: [number, string][] = [];
  const finalLabel: string = await process_steps(prog, (p: Progress) => {
    assert.ok(p instanceof Progress);
    assert.equal(p, prog);
    seen.push([p.step, p.label]);
    p.label = "annotated-by-ts";
    return null;
  });
  assert.deepEqual(seen, [[1, "fetch"]]);
  assert.equal(finalLabel, "annotated-by-ts");
  assert.equal(prog.step, 2);

  // S8: Closures + FutureRef (NOT a JS thenable — does not auto-unwrap!)
  const counter = new Counter({ value: 10 });
  const inc = await make_incrementer(counter);
  assert.equal(await inc(5), 15);
  assert.equal(counter.value, 15);
  assert.equal(await counter.inc(7), 22);
  assert.equal(counter.value, 22);

  const fut: FutureRef<Team> = await make_async_team("AsyncTeam");
  assert.ok(fut instanceof FutureRef);
  assert.equal((fut as any).then, undefined); // MUST NOT be a thenable!
  const asyncTeam: Team = await fut.toPromise();
  assert.ok(asyncTeam instanceof Team);
  assert.equal(asyncTeam.name, "AsyncTeam");

  // S9: Inline Uint8Array echo on Document
  const rawPayload = new Uint8Array(4096);
  rawPayload.set(new TextEncoder().encode("HELLO"), 100);
  const doc = new Document({ title: "report.pdf", payload: rawPayload });
  const echoedDoc = await echo_doc(doc);
  assert.equal(echoedDoc, doc);
  const payload: Uint8Array = doc.payload;
  assert.ok(payload instanceof Uint8Array);
  assert.equal(payload.length, 4096);
  assert.equal(new TextDecoder().decode(payload.subarray(100, 105)), "HELLO");
  const updatedPayload = new Uint8Array(payload);
  updatedPayload.set(new TextEncoder().encode("WORLD"), 100);
  doc.payload = updatedPayload;
  assert.equal(new TextDecoder().decode(doc.payload.subarray(100, 105)), "WORLD");

  // S10: Thrown InvalidAge handle + RangeError OOB
  await assert.rejects(
    async () => set_adult_age(ada2, 12),
    (err: unknown) => {
      if (!(err instanceof BamlError)) throw new Error("expected BamlError");
      if (!(err.value instanceof InvalidAge)) throw new Error("expected InvalidAge");
      assert.equal(err.value.age, 12);
      assert.equal(err.value.reason, "must be >= 18");
      return true;
    },
  );
  assert.throws(() => sharedTeam.tags.get(999), RangeError);

  // Inline string, bigint, and TupleRef (returned + explicit constructor)
  const smallS: string = await echo_string("hi");
  assert.equal(smallS, "hi");
  const longIn = "a".repeat(200);
  const longS: string = await echo_string(longIn);
  assert.equal(longS, longIn);

  const bigIn = 123456789012345678901234567890n;
  const bigOut: bigint = await echo_bigint(bigIn);
  assert.equal(bigOut, bigIn);
  const negBigOut: bigint = await echo_bigint(-bigIn);
  assert.equal(negBigOut, -bigIn);

  const pair: TupleRef<[number, string]> = await make_pair(42, "answer");
  assert.ok(pair instanceof TupleRef);
  assert.equal(pair.length, 2);
  assert.equal(pair.get(0), 42);
  assert.equal(pair.get(1), "answer");

  const constructedPair = new TupleRef<[number, string]>(["int", "string"], [42, "answer"]);
  assert.ok(constructedPair instanceof TupleRef);
  assert.equal(constructedPair.length, 2);
  assert.equal(constructedPair.get(0), 42);
  assert.equal(constructedPair.get(1), "answer");

  // Stale handle (rc == 5 -> ReleasedHandleError)
  const stale = new Team({ name: "Stale", tags: new ListRef<string>("string"), parent: null });
  const rawHid = stale._hid;
  const st = stale._st;
  const tid = (Team as any).$bamlTypeId;
  stale.release();
  assert.throws(() => stale.name, ReleasedHandleError);
  const outBuf = Buffer.alloc(64);
  const outLen = Buffer.alloc(8);
  const outTake = Buffer.alloc(8);
  const rc = st.lib.fieldGet!(rawHid, tid, 0, outBuf, 64, outLen, outTake);
  assert.equal(rc, 5);

  // H1 1,000-call interning leak test: handle_counts must NOT grow with call count!
  const tLeak = new Team({
    name: "LeakCheck",
    tags: new ListRef<string>("string", ["ok"]),
    parent: null,
  });
  const beforeCounts = nativeStats().handle_counts;
  for (let i = 0; i < 1000; i++) {
    const got = await rename_team(tLeak, "LeakCheck");
    assert.equal(got, tLeak);
  }
  const afterCounts = nativeStats().handle_counts;
  assert.ok(
    afterCounts <= beforeCounts,
    `H1 interning leak: before=${beforeCounts}, after=${afterCounts}`,
  );
  const beforeRelease = nativeStats().handle_counts;
  tLeak.release();
  const afterRelease = nativeStats().handle_counts;
  assert.ok(
    afterRelease <= beforeRelease - 1,
    `expected release to drop count by at least 1: before=${beforeRelease}, after=${afterRelease}`,
  );

  console.log("ALL_TS_BRIDGE3_SCENARIOS_OK");
}

runScenarios().catch((err) => {
  console.error(err);
  process.exit(1);
});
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

fn find_node_modules() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("BAML_NATIVE_E2E_NODE_MODULES") {
        let pb = PathBuf::from(p);
        if pb.join("koffi").exists() {
            return Some(pb);
        }
    }
    None
}

#[test]
fn bridge3_ts_sdk_s1_through_s10_typecheck_and_e2e() {
    let Some(node_modules) = find_node_modules() else {
        eprintln!(
            "skipped: set BAML_NATIVE_E2E_NODE_MODULES to a node_modules with koffi, typescript, tsx"
        );
        return;
    };

    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    fs::create_dir_all(root.join("baml_src")).unwrap();
    fs::write(
        root.join("baml.toml"),
        r#"[package]
name = "bridge3_ts_test"
version = "0.1.0"

[bridge.ts]
language = "typescript"
backend = "native"
naming_convention = "preserve-case"
client_mode = "async"
destination = "gen/ts"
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

    fs::write(
        root.join("package.json"),
        r#"{"name":"bridge3-ts-e2e","type":"module"}"#,
    )
    .unwrap();
    fs::write(
        root.join("tsconfig.json"),
        r#"{
  "compilerOptions": {
    "target": "ES2022",
    "module": "NodeNext",
    "moduleResolution": "NodeNext",
    "strict": true,
    "noEmit": true,
    "skipLibCheck": true,
    "lib": ["ES2022", "DOM", "ESNext.Disposable"],
    "types": ["node"]
  },
  "include": ["run_bridge3.ts", "gen/ts/**/*.ts"]
}"#,
    )
    .unwrap();
    fs::write(root.join("run_bridge3.ts"), TS_HARNESS).unwrap();

    #[cfg(unix)]
    std::os::unix::fs::symlink(&node_modules, root.join("node_modules")).unwrap();

    // 1. Static typecheck (`tsc --noEmit`)
    let tsc = node_modules.join(".bin/tsc");
    let tc = Command::new(&tsc)
        .current_dir(root)
        .arg("--noEmit")
        .output()
        .expect("run tsc");
    assert!(
        tc.status.success(),
        "tsc --noEmit failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&tc.stdout),
        String::from_utf8_lossy(&tc.stderr)
    );

    // 2. Run S1–S10 + stale handle + H1 1,000-call interning leak test
    let tsx = node_modules.join(".bin/tsx");
    let run = Command::new(&tsx)
        .current_dir(root)
        .arg("run_bridge3.ts")
        .output()
        .expect("run tsx");
    assert!(
        run.status.success(),
        "TypeScript Bridge3 E2E failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains("ALL_TS_BRIDGE3_SCENARIOS_OK"),
        "missing success marker: {stdout}"
    );
}
