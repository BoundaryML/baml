//! End-to-end integration test for the Bridge3 TypeScript SDK (Format v6).
//!
//! Exercises:
//! - `tsc --noEmit` static typechecking of the generated TS SDK and harness
//! - `abiInfo()` (JSON-safe, `format === 6`, `handles === true`, 64-char hex `interfaceDigest`)
//! - S1–S10 live handle scenarios (`FooRef`, `ListRef`, `MapRef` `getEntry`, `BytesRef`,
//!   `StringRef`, `BigIntRef`, `TupleRef`, `FutureRef.toPromise()` non-thenable,
//!   `BamlWeakRef` after GC, S7 mutating callback, S10 thrown `*Ref` + `RangeError` OOB)
//! - Stale handle `rc == 5` (`ReleasedHandleError`)
//! - H1 1,000-call interning leak test (`nativeStats().handles === 0`)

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
  AccountRef,
  BamlCycleError,
  BamlError,
  BamlWeakRef,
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
  assert.equal(info.format, 6);
  assert.equal(info.handles, true);
  assert.equal(info.interfaceDigest.length, 64);
  assert.equal(typeof JSON.stringify(info), "string");

  // S1: Native value vs live FooRef + .snapshot()
  const teamVal = new Team({ name: "Core", tags: ["ts"], parent: null });
  const updatedVal: TeamRef = await rename_team(teamVal, "Bridge3");
  assert.equal(teamVal.name, "Core");
  assert.ok(updatedVal instanceof TeamRef);
  assert.equal(updatedVal.name.snapshot(), "Bridge3");

  const liveTeam = new TeamRef({ name: "Core", tags: ["ts"], parent: null });
  const ada = new PersonRef({ name: "Ada", age: 36, team: liveTeam });
  const returned = await rename_team(liveTeam, "Bridge3");
  assert.equal(returned, liveTeam); // H1 interned identity!
  assert.equal(ada.team.name.snapshot(), "Bridge3");
  const adaSnap: Person = ada.snapshot();
  assert.equal(adaSnap.team.name, "Bridge3");

  // S2: Shared-reference aliasing & in-place mutation
  const sharedTeam = new TeamRef({ name: "Core", tags: ["v1"], parent: null });
  const ada2 = new PersonRef({ name: "Ada", age: 36, team: sharedTeam });
  const bob = new PersonRef({ name: "Bob", age: 29, team: sharedTeam });
  bob.team.name = "Platform";
  assert.equal(ada2.team.name.snapshot(), "Platform");
  assert.equal(await add_tag(sharedTeam, "bridge3"), 2);
  assert.deepEqual(ada2.team.tags.snapshot(), ["v1", "bridge3"]);

  // S3: ListRef & MapRef (missing key vs present null)
  const tags: ListRef<StringRef> = sharedTeam.tags;
  assert.ok(tags instanceof ListRef);
  tags.push("extra");
  assert.equal(tags.length, 3);
  assert.equal(tags.get(2).snapshot(), "extra");
  tags.set(1, "updated");
  assert.equal(tags.get(1).snapshot(), "updated");
  tags.insert(0, "first");
  assert.equal(tags.length, 4);
  assert.equal(tags.pop()?.snapshot(), "extra");
  assert.equal(tags.remove(0).snapshot(), "first");
  assert.deepEqual(tags.slice(0, 2).map((s) => s.snapshot()), ["v1", "updated"]);
  assert.deepEqual([...tags].map((s) => s.snapshot()), ["v1", "updated"]);
  tags.clear();
  assert.equal(tags.length, 0);
  assert.equal(tags.pop(), undefined);

  const roster: MapRef<string, PersonRef | null> = await make_roster(ada2, bob);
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
  assert.equal(Object.keys(roster.snapshot()).length, 2);
  roster.clear();
  assert.equal(roster.size, 0);

  // S4: Unions, narrow + mutate, optional clear with null
  const pro = new ProPlanRef({ seats: 10, coupon: null });
  assert.equal(pro.coupon, null);
  pro.coupon = "LAUNCH";
  assert.equal(pro.snapshot().coupon, "LAUNCH");
  const readCoupon = (p: ProPlanRef): StringRef | null => p.coupon;
  assert.equal(readCoupon(pro)?.snapshot(), "LAUNCH");
  pro.coupon = null;
  assert.equal(readCoupon(pro), null);

  const acct = new AccountRef({ owner: ada2, billing: pro });
  const b = acct.billing;
  if (!(b instanceof ProPlanRef)) throw new Error("expected ProPlanRef");
  assert.equal(b, pro);
  b.seats = 25;
  b.coupon = "SAVE20";
  assert.equal(pro.seats, 25);
  assert.equal(readCoupon(pro)?.snapshot(), "SAVE20");
  acct.billing = new FreePlan({ max_teams: 3 });
  const b2 = acct.billing;
  if (!(b2 instanceof FreePlanRef)) throw new Error("expected FreePlanRef");
  assert.equal(b2.max_teams, 3);

  // S5: Cyclic graphs, cycle-safe repr, and BamlCycleError on snapshot()
  const a = new TeamRef({ name: "A", tags: [], parent: null });
  const bTeam = new TeamRef({ name: "B", tags: [], parent: null });
  const cyc = await make_cycle(a, bTeam);
  assert.equal(cyc, a);
  assert.equal(a.parent, bTeam);
  assert.equal(bTeam.parent, a);
  assert.ok(a.repr().length > 0);
  assert.throws(
    () => a.snapshot(),
    (err: unknown) => err instanceof BamlCycleError && err.isCycleError === true,
  );

  // S6: Identity === + BamlWeakRef downgrade/upgrade + GC
  const entry = new CacheEntryRef({ key: "k1", hits: 0 });
  const sameEntry = await inspect_cache(entry);
  assert.equal(sameEntry, entry);
  assert.equal(entry.hits, 1);
  const weak: BamlWeakRef<CacheEntryRef> = entry.downgrade();
  assert.ok(weak instanceof BamlWeakRef);
  assert.equal(weak.upgrade(), entry);
  entry.release();
  await force_gc();
  await force_gc();
  assert.equal(weak.upgrade(), null);
  weak.release();

  // S7: Mutating callback receiving live ProgressRef
  const prog = new ProgressRef({ step: 0, label: "init" });
  const seen: [number, string][] = [];
  const finalLabel = await process_steps(prog, (p: ProgressRef) => {
    assert.ok(p instanceof ProgressRef);
    assert.equal(p, prog);
    seen.push([p.step, p.label.snapshot()]);
    p.label = "annotated-by-ts";
    return null;
  });
  assert.deepEqual(seen, [[1, "fetch"]]);
  assert.equal(finalLabel.snapshot(), "annotated-by-ts");
  assert.equal(prog.step, 2);

  // S8: Closures + FutureRef (NOT a JS thenable — does not auto-unwrap!)
  const counter = new CounterRef({ value: 10 });
  const inc = await make_incrementer(counter);
  assert.equal(await inc(5), 15);
  assert.equal(counter.value, 15);
  assert.equal(await counter.inc(7), 22);
  assert.equal(counter.value, 22);

  const fut: FutureRef<TeamRef> = await make_async_team("AsyncTeam");
  assert.ok(fut instanceof FutureRef);
  assert.equal((fut as any).then, undefined); // MUST NOT be a thenable!
  const asyncTeam: TeamRef = await fut.toPromise();
  assert.ok(asyncTeam instanceof TeamRef);
  assert.equal(asyncTeam.name.snapshot(), "AsyncTeam");

  // S9: BytesRef readAt / writeAt / snapshot
  const doc = new DocumentRef({ title: "report.pdf", payload: new Uint8Array(4096) });
  const echoedDoc = await echo_doc(doc);
  assert.equal(echoedDoc, doc);
  const payload: BytesRef = doc.payload;
  assert.ok(payload instanceof BytesRef);
  assert.equal(payload.length, 4096);
  payload.writeAt(100, new TextEncoder().encode("HELLO"));
  assert.equal(new TextDecoder().decode(payload.readAt(100, 5)), "HELLO");
  const snapBytes: Uint8Array = payload.snapshot();
  assert.ok(snapBytes instanceof Uint8Array);
  assert.equal(new TextDecoder().decode(snapBytes.subarray(100, 105)), "HELLO");

  // S10: Thrown *Ref class + RangeError OOB
  await assert.rejects(
    async () => set_adult_age(ada2, 12),
    (err: unknown) => {
      if (!(err instanceof BamlError)) throw new Error("expected BamlError");
      if (!(err.value instanceof InvalidAgeRef)) throw new Error("expected InvalidAgeRef");
      assert.equal(err.value.age, 12);
      assert.equal(err.value.reason.snapshot(), "must be >= 18");
      return true;
    },
  );
  assert.throws(() => sharedTeam.tags.get(999), RangeError);

  // StringRef (small + long), BigIntRef, TupleRef
  const smallS: StringRef = await echo_string("hi");
  assert.ok(smallS instanceof StringRef);
  assert.equal(smallS.length, 2);
  assert.equal(smallS.snapshot(), "hi");
  const longIn = "a".repeat(200);
  const longS = await echo_string(longIn);
  assert.equal(longS.length, 200);
  assert.equal(longS.snapshot(), longIn);
  assert.equal(await echo_string(longS), longS);

  const bigIn = 123456789012345678901234567890n;
  const bigRef: BigIntRef = await echo_bigint(bigIn);
  assert.ok(bigRef instanceof BigIntRef);
  assert.equal(bigRef.snapshot(), bigIn);
  assert.equal(await echo_bigint(bigRef), bigRef);

  const pair: TupleRef<[number, StringRef]> = await make_pair(42, "answer");
  assert.ok(pair instanceof TupleRef);
  assert.equal(pair.length, 2);
  assert.equal(pair.get(0), 42);
  assert.equal(pair.get(1).snapshot(), "answer");
  assert.deepEqual(pair.snapshot(), [42, "answer"]);

  // Stale handle (rc == 5 -> ReleasedHandleError)
  const stale = new TeamRef({ name: "Stale", tags: [], parent: null });
  const rawHid = stale._hid;
  const st = stale._st;
  const tid = (TeamRef as any).$bamlTypeId;
  stale.release();
  assert.throws(() => stale.name, ReleasedHandleError);
  const outBuf = Buffer.alloc(64);
  const outLen = Buffer.alloc(8);
  const outTake = Buffer.alloc(8);
  const rc = st.lib.fieldGet!(rawHid, tid, 0, outBuf, 64, outLen, outTake);
  assert.equal(rc, 5);

  // H1 1,000-call interning leak test: handle_counts must NOT grow with call count!
  const tLeak = new TeamRef({ name: "LeakCheck", tags: ["ok"], parent: null });
  const beforeCounts = nativeStats().handle_counts;
  for (let i = 0; i < 1000; i++) {
    const got = await rename_team(tLeak, "LeakCheck");
    assert.equal(got, tLeak);
  }
  const afterCounts = nativeStats().handle_counts;
  assert.equal(afterCounts, beforeCounts, `H1 interning leak: before=${beforeCounts}, after=${afterCounts}`);
  tLeak.release();
  const afterRelease = nativeStats().handle_counts;
  assert.equal(afterRelease, beforeCounts - 1, `expected release to drop count by 1`);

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

#[test]
fn bridge3_ts_generics_and_interfaces_e2e() {
    let Some(node_modules) = find_node_modules() else {
        eprintln!("skipping TS generics/interfaces E2E: set BAML_NATIVE_E2E_NODE_MODULES");
        return;
    };
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    fs::create_dir_all(root.join("baml_src")).unwrap();
    fs::write(
        root.join("baml.toml"),
        r#"[package]
name = "bridge3_ts_gi"
version = "0.1.0"

[bridge.ts]
language = "typescript"
backend = "native"
naming_convention = "preserve-case"
client_mode = "sync"
destination = "gen/ts"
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
  "include": ["run_gi.ts"]
}
"#,
    )
    .unwrap();
    fs::write(
        root.join("run_gi.ts"),
        r#"import assert from "node:assert/strict";
import {
  bamlType,
  Box,
  BoxRef,
  TeamRef,
  NamedRef,
  PersonRef,
  CompanyRef,
  make_int_box,
  make_team_box,
  unbox_int,
  as_named_person,
  as_named_company,
  read_named_label,
} from "./gen/ts/baml_sdk/index.js";

// 1. Generic BoxRef<number> from BAML & host allocation via baml_lib_alloc_typed
const bInt = make_int_box(42);
assert(bInt instanceof BoxRef);
assert.equal(bInt.value, 42);
assert.equal(bInt.tag.snapshot(), "int");
bInt.value = 99;
assert.equal(unbox_int(bInt), 99);

const bHost = BoxRef.create<number>([bamlType.int()], { value: 7, tag: "host" });
assert.equal(unbox_int(bHost), 7);
const bFromVal = BoxRef.fromValue<number>([bamlType.int()], new Box({ value: 123, tag: "val" }));
assert.equal(unbox_int(bFromVal), 123);
const snap = bHost.snapshot();
assert.equal(snap.value, 7);
assert.equal(snap.tag, "host");

// Generic BoxRef<TeamRef> with live aliasing
const team = new TeamRef({ name: "Core" });
const bTeam = make_team_box(team);
assert(bTeam instanceof BoxRef);
assert.equal(bTeam.value, team);
bTeam.value.name = "Platform";
assert.equal(team.name.snapshot(), "Platform");

const bTeamHost = BoxRef.create<TeamRef>([bamlType.of(TeamRef)], { value: team, tag: "host-team" });
assert.equal(bTeamHost.value, team);

// 2. Interface NamedRef across Person (slot 0) and Company (slot 1)
const p = new PersonRef({ name: "Alice", age: 30 });
const c = new CompanyRef({ id: 7, name: "Acme" });
const np = as_named_person(p);
const nc = as_named_company(c);
assert(np instanceof NamedRef);
assert(nc instanceof NamedRef);
assert(np.equals(p));
assert(nc.equals(c));
assert.equal(np.name.snapshot(), "Alice");
assert.equal(nc.name.snapshot(), "Acme");

// Live mutation through interface handle updates concrete handle in place!
np.name = "Alicia";
nc.name = "Boundary";
assert.equal(p.name.snapshot(), "Alicia");
assert.equal(c.name.snapshot(), "Boundary");

// Dynamic interface method dispatch on NamedRef AND passing NamedRef back to BAML
assert.equal(np.label().snapshot(), "person:Alicia");
assert.equal(nc.label().snapshot(), "company:Boundary");
assert.equal(read_named_label(np).snapshot(), "person:Alicia");
assert.equal(read_named_label(nc).snapshot(), "company:Boundary");
assert.equal(read_named_label(p).snapshot(), "person:Alicia");

// Downcast back to concrete handle preserves proxy identity
assert.equal(np.asConcrete(), p);
assert.equal(nc.asConcrete(), c);

for (const h of [bInt, bHost, bFromVal, bTeam, bTeamHost, team, np, nc, p, c]) {
  h.release();
}
console.log("TS_GENERICS_AND_INTERFACES_OK");
"#,
    )
    .unwrap();
    std::os::unix::fs::symlink(&node_modules, root.join("node_modules")).unwrap();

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

    let tsx = node_modules.join(".bin/tsx");
    let run = Command::new(&tsx)
        .current_dir(root)
        .arg("run_gi.ts")
        .output()
        .expect("run tsx");
    assert!(
        run.status.success(),
        "TS generics/interfaces E2E failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains("TS_GENERICS_AND_INTERFACES_OK"),
        "missing success marker: {stdout}"
    );
}
