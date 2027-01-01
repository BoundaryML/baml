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
function make_roster(ada: Person, bob: Person) -> map<string, Person?> {
  {
    "lead": ada,
    "backup": null,
    "member": bob
  }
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

const DETERMINISTIC_BAML: &str = r#"
interface Named {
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
function as_named(n: Named) -> Named {
  n
}

@baml.bridge.Export
function throw_generic_error(retry: int) -> int throws ApiError<RateLimit> {
  throw ApiError<RateLimit> {
    code: 429,
    detail: RateLimit { retry_after: retry }
  };
}
"#;

const DETERMINISTIC_TS_HARNESS: &str = r#"
import assert from "node:assert/strict";
import {
  ApiError,
  BamlError,
  BamlRef,
  Box,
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
  call_first_str_fn,
  echo_team_concrete,
  echo_team_union,
  echo_team_unknown,
  pick_box,
  pick_list,
  pick_map,
  pick_pair,
  throw_generic_error,
} from "./gen/ts/baml_sdk/index.js";

async function runDeterministicTests(): Promise<void> {
  // 1. `int[] | string[]` union disambiguation + fail-fast push validation
  const intList = await pick_list(false);
  const strList = await pick_list(true);
  assert.ok(intList instanceof ListRef);
  assert.ok(strList instanceof ListRef);
  assert.deepEqual([...intList], [1, 2]);
  assert.deepEqual([...strList], ["a", "b"]);
  assert.equal(intList.realizedType().kind, "list");
  assert.deepEqual(intList.realizedType(), { kind: "list", elem: { kind: "int" } });
  assert.deepEqual(strList.realizedType(), { kind: "list", elem: { kind: "string" } });
  (intList as ListRef<number>).push(3);
  assert.deepEqual([...intList], [1, 2, 3]);
  assert.throws(() => (intList as ListRef<any>).push("wrong"), TypeError);
  (strList as ListRef<string>).push("c");
  assert.deepEqual([...strList], ["a", "b", "c"]);
  assert.throws(() => (strList as ListRef<any>).push(999), TypeError);

  // 2. `map<string, int> | map<string, string>` union disambiguation
  const intMap = await pick_map(false);
  const strMap = await pick_map(true);
  assert.ok(intMap instanceof MapRef);
  assert.ok(strMap instanceof MapRef);
  assert.equal(intMap.get("k"), 42);
  assert.equal(strMap.get("k"), "hello");
  assert.deepEqual(intMap.realizedType(), {
    kind: "map",
    key: { kind: "string" },
    value: { kind: "int" },
  });
  assert.deepEqual(strMap.realizedType(), {
    kind: "map",
    key: { kind: "string" },
    value: { kind: "string" },
  });
  (intMap as MapRef<string, number>).set("n", 100);
  assert.equal(intMap.get("n"), 100);
  assert.throws(() => (intMap as MapRef<string, any>).set("bad", "nope"), TypeError);
  (strMap as MapRef<string, string>).set("s", "world");
  assert.equal(strMap.get("s"), "world");
  assert.throws(() => (strMap as MapRef<string, any>).set("bad", 123), TypeError);

  // 3. `(int, int) | (string, string)` union disambiguation
  const intPair = await pick_pair(false);
  const strPair = await pick_pair(true);
  assert.ok(intPair instanceof TupleRef);
  assert.ok(strPair instanceof TupleRef);
  assert.equal(intPair.get(0), 10);
  assert.equal(intPair.get(1), 20);
  assert.equal(strPair.get(0), "left");
  assert.equal(strPair.get(1), "right");
  assert.deepEqual(intPair.realizedType(), {
    kind: "tuple",
    elements: [{ kind: "int" }, { kind: "int" }],
  });
  assert.deepEqual(strPair.realizedType(), {
    kind: "tuple",
    elements: [{ kind: "string" }, { kind: "string" }],
  });

  // 4. `Box<int> | Box<string>` generic class union disambiguation + reading/writing `.value`
  const intBox = await pick_box(false);
  const strBox = await pick_box(true);
  assert.ok(intBox instanceof Box);
  assert.ok(strBox instanceof Box);
  assert.equal(intBox.value, 7);
  assert.equal(strBox.value, "boxed");
  const intBoxRt = intBox.realizedType();
  assert.equal(intBoxRt.kind, "class");
  if (intBoxRt.kind === "class") {
    assert.deepEqual(intBoxRt.typeArgs, [{ kind: "int" }]);
  }
  const strBoxRt = strBox.realizedType();
  assert.equal(strBoxRt.kind, "class");
  if (strBoxRt.kind === "class") {
    assert.deepEqual(strBoxRt.typeArgs, [{ kind: "string" }]);
  }
  (intBox as Box<number>).value = 42;
  assert.equal(intBox.value, 42);
  assert.throws(() => {
    (intBox as Box<any>).value = "wrong";
  }, TypeError);
  (strBox as Box<string>).value = "updated";
  assert.equal(strBox.value, "updated");
  assert.throws(() => {
    (strBox as Box<any>).value = 123;
  }, TypeError);

  // 5. `unknown` returning typed `(int | "foo")[]`, `map`, `tuple`, `Box<int>`, closure, future, callback list
  const dynUnionList = await as_unknown_union_list();
  assert.ok(dynUnionList instanceof ListRef);
  assert.deepEqual([...dynUnionList], [3]);
  dynUnionList.push(42);
  dynUnionList.push("foo");
  assert.deepEqual([...dynUnionList], [3, 42, "foo"]);
  // Fail-fast host validation: `"bar"` is rejected before crossing FFI!
  assert.throws(() => dynUnionList.push("bar"), TypeError);
  assert.deepEqual([...dynUnionList], [3, 42, "foo"]);

  const dynMap = await as_unknown_map();
  assert.ok(dynMap instanceof MapRef);
  assert.equal(dynMap.get("count"), 5);
  dynMap.set("next", 8);
  assert.equal(dynMap.get("next"), 8);
  assert.throws(() => dynMap.set("bad", "nope"), TypeError);

  const dynTuple = await as_unknown_tuple();
  assert.ok(dynTuple instanceof TupleRef);
  assert.equal(dynTuple.length, 2);
  assert.equal(dynTuple.get(0), 99);
  assert.equal(dynTuple.get(1), "tuple-ok");
  assert.deepEqual(dynTuple.realizedType(), {
    kind: "tuple",
    elements: [{ kind: "int" }, { kind: "string" }],
  });

  const dynBox = await as_unknown_box();
  assert.ok(dynBox instanceof Box);
  assert.equal(dynBox.value, 123);
  dynBox.value = 456;
  assert.equal(dynBox.value, 456);
  assert.throws(() => {
    (dynBox as Box<any>).value = "nope";
  }, TypeError);

  // Closure returned through `unknown` is callable AND passable back into BAML!
  const dynFn = await as_unknown_closure(10);
  assert.equal(typeof dynFn, "function");
  const callable = dynFn as ((x: number) => Promise<number>) & { realizedType(): any };
  assert.equal(await callable(5), 15);
  assert.equal(callable.realizedType().kind, "function");
  assert.equal(await apply_int_fn(callable, 25), 35);

  // Future returned through `unknown` is awaitable and yields typed concrete `Team`!
  const dynFut = await as_unknown_future("FromUnknownFuture");
  assert.ok(dynFut instanceof FutureRef);
  assert.equal(dynFut.realizedType().kind, "future");
  const futTeam = await dynFut.toPromise();
  assert.ok(futTeam instanceof Team);
  assert.equal(futTeam.name, "FromUnknownFuture");

  // Callback pushed into a `((int) -> string)[]` received through `unknown`!
  const dynFnList = await as_unknown_fn_list();
  assert.ok(dynFnList instanceof ListRef);
  dynFnList.push((n: number) => `ts:${n * 2}`);
  assert.equal(await call_first_str_fn(dynFnList as ListRef<(x: number) => string>, 21), "ts:42");

  // 6. True 1:1 wrapper identity (`a === b`) across concrete, union, and `unknown`!
  const team = new Team({ name: "Identity", tags: new ListRef<string>("string", ["t1"]) });
  const fromConcrete = await echo_team_concrete(team);
  const fromUnion = await echo_team_union(team);
  const fromUnknown = await echo_team_unknown(team);
  assert.equal(fromConcrete, team);
  assert.equal(fromUnion, team);
  assert.equal(fromUnknown, team);

  // Also test when the object is allocated inside BAML (first seen via `unknown`, then union, then concrete)
  const bamlTeam = futTeam;
  assert.equal(await echo_team_unknown(bamlTeam), bamlTeam);
  assert.equal(await echo_team_union(bamlTeam), bamlTeam);
  assert.equal(await echo_team_concrete(bamlTeam), bamlTeam);

  // 7. Zero-FFI `asConcrete()`, `realizedType()`, `$bamlRealizedTy`, and `upcast(Named)` view!
  const st = (bamlTeam as BamlRef)._st;
  const origRealizedType = st.lib.realizedType;
  const origHandleType = st.lib.handleType;
  const origHandleTypeId = st.lib.handleTypeId;
  let ffiCalls = 0;
  st.lib.realizedType = (...args: any[]) => {
    ffiCalls++;
    return origRealizedType!.apply(st.lib, args as any);
  };
  st.lib.handleType = (...args: any[]) => {
    ffiCalls++;
    return origHandleType!.apply(st.lib, args as any);
  };
  st.lib.handleTypeId = (...args: any[]) => {
    ffiCalls++;
    return origHandleTypeId!.apply(st.lib, args as any);
  };
  try {
    const rt1 = bamlTeam.realizedType();
    const rt2 = bamlTeam.$bamlRealizedTy;
    assert.equal(rt1, rt2);
    assert.equal(rt1.kind, "class");
    if (rt1.kind === "class") {
      assert.equal(rt1.head.qualifiedName, "Team");
      assert.equal(rt1.typeArgs.length, 0);
    }
    assert.equal(bamlTeam.asConcrete(), bamlTeam);
    assert.equal(bamlTeam.asConcrete(Team), bamlTeam);
    assert.equal(bamlTeam.asConcrete(Person), null);

    const view = bamlTeam.upcast(Named);
    assert.equal(view.realizedType(), rt1);
    assert.equal(view.$bamlRealizedTy, rt1);
    assert.equal(view.asConcrete(), bamlTeam);
    assert.equal(view.asConcrete(Team), bamlTeam);
    assert.equal(view.asConcrete(Person), null);
    assert.equal(ffiCalls, 0, `expected 0 FFI calls for realizedType/asConcrete, got ${ffiCalls}`);
  } finally {
    st.lib.realizedType = origRealizedType;
    st.lib.handleType = origHandleType;
    st.lib.handleTypeId = origHandleTypeId;
  }
  const viewAfter = bamlTeam.upcast(Named);
  assert.equal(await viewAfter.display_name(), "team:FromUnknownFuture");

  // 8. Losslessly typed thrown generic error (`ApiError<RateLimit>`)
  await assert.rejects(
    async () => throw_generic_error(60),
    (err: unknown) => {
      if (!(err instanceof BamlError)) throw new Error("expected BamlError");
      if (!(err.value instanceof ApiError)) throw new Error("expected ApiError");
      assert.equal(err.value.code, 429);
      const detail = err.value.detail;
      assert.ok(detail instanceof RateLimit);
      assert.equal(detail.retry_after, 60);
      const errRt = err.value.realizedType();
      assert.equal(errRt.kind, "class");
      if (errRt.kind === "class") {
        assert.equal(errRt.typeArgs.length, 1);
        assert.equal(errRt.typeArgs[0].kind, "class");
      }
      return true;
    },
  );

  console.log("ALL_TS_DETERMINISTIC_REALIZED_TY_OK");
}

runDeterministicTests().catch((err) => {
  console.error(err);
  process.exit(1);
});
"#;

#[test]
fn bridge3_ts_deterministic_realized_ty_and_downstream_e2e() {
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
name = "bridge3_ts_det_test"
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
    fs::write(root.join("baml_src/main.baml"), DETERMINISTIC_BAML).unwrap();

    let out = cli(&["bridge", "build"], root);
    assert!(
        out.status.success(),
        "baml bridge build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    fs::write(
        root.join("package.json"),
        r#"{"name":"bridge3-ts-det-e2e","type":"module"}"#,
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
  "include": ["run_det.ts", "gen/ts/**/*.ts"]
}"#,
    )
    .unwrap();
    fs::write(root.join("run_det.ts"), DETERMINISTIC_TS_HARNESS).unwrap();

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

    // 2. Run deterministic RealizedTy & downstream simplification tests
    let tsx = node_modules.join(".bin/tsx");
    let run = Command::new(&tsx)
        .current_dir(root)
        .arg("run_det.ts")
        .output()
        .expect("run tsx");
    assert!(
        run.status.success(),
        "TypeScript deterministic RealizedTy E2E failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains("ALL_TS_DETERMINISTIC_REALIZED_TY_OK"),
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
"#;

const GENERICS_INTERFACES_TS_HARNESS: &str = r#"
import assert from "node:assert/strict";
import {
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
} from "./gen/ts/baml_sdk/index.js";

async function runGenericsAndInterfacesTests() {
  // 1. Generic classes, nested generics, non-generic Holder with generic fields
  assert.throws(
    () => new Box<number>({ value: 10 }),
    /\$types/,
    "constructing generic class without $types must throw",
  );
  const bInt = new Box<number>({ value: 10, $types: { T: "int" } });
  const bStr = new Box<string>({ value: "hi", $types: { T: "string" } });
  assert.equal(bInt.value, 10);
  assert.equal(await bInt.get_value(), 10);
  assert.equal(await bInt.set_value(25), 25);
  assert.equal(bInt.value, 25);
  assert.equal(bInt.asConcrete(Box, "int"), bInt);
  assert.equal(bInt.asConcrete(Box, "string"), null);

  const mapped = await bInt.map_to<string>((x) => `v=${x}`, { $types: { U: "string" } });
  assert.ok(mapped instanceof Box);
  assert.equal(mapped.asConcrete(Box, "string"), mapped);
  assert.equal(mapped.value, "v=25");

  const nested = new Box<Box<string>>({
    value: bStr,
    $types: { T: { class: Box, args: ["string"] } },
  });
  assert.equal(nested.value, bStr);
  assert.equal(nested.value.value, "hi");

  const p = await make_pair<string, number>("age", 30, { $types: { A: "string", B: "int" } });
  assert.ok(p instanceof Pair);
  assert.equal(p.first, "age");
  assert.equal(p.second, 30);
  const swapped = await swap_generic_pair(p);
  assert.equal(swapped.first, 30);
  assert.equal(swapped.second, "age");

  const holder = new Holder({ int_box: bInt, str_int_pair: p });
  assert.equal(holder.int_box, bInt);
  assert.equal(holder.str_int_pair, p);

  // 2. Generic free function + union & containers of generics
  assert.equal(await identity<number>(99, { $types: { T: "int" } }), 99);
  assert.equal(await identity(bInt), bInt);

  const u1 = await box_union(true);
  const u2 = await box_union(false);
  assert.equal(u1.asConcrete(Box, "int"), u1);
  assert.equal(u2.asConcrete(Box, "string"), u2);
  assert.equal(await unwrap_box_union(u1), "int:42");
  assert.equal(await unwrap_box_union(u2), "str:hello");

  const boxList = new ListRef<Box<number>>({ class: Box, args: ["int"] }, [bInt, u1 as Box<number>]);
  assert.equal(boxList.length, 2);
  assert.equal(boxList.get(0), bInt);
  assert.equal(boxList.get(1), u1);

  const boxMap = new MapRef<string, Box<number>>("string", { class: Box, args: ["int"] }, [
    ["a", bInt],
    ["b", u1 as Box<number>],
  ]);
  assert.equal(boxMap.get("a"), bInt);
  assert.equal(boxMap.get("b"), u1);

  // 3. Non-generic interfaces (Named, Labeled requires Named)
  const dog = new Dog({ name: "Buddy", tag: "VIP", breed: "Beagle" });
  const cat = new Cat({ name: "Mittens", indoor: true });
  const rock = new Rock({ weight: 50 });

  assert.equal(Named.is(dog), true);
  assert.equal(Labeled.is(dog), true);
  assert.equal(Named.is(cat), true);
  assert.equal(Labeled.is(cat), false);
  assert.equal(Named.is(rock), false);
  assert.equal(Labeled.is(rock), false);

  assert.equal(await read_name(dog), "Buddy");
  assert.equal(await read_name(cat), "Mittens");
  assert.equal(await call_label(dog), "dog:Buddy");
  assert.equal(await call_label(cat), "cat:Mittens");
  assert.equal(await read_badge(dog), "[VIP] Buddy");

  // Dynamic virtual dispatch through interface companion objects
  assert.equal(await Named.label(dog), "dog:Buddy");
  assert.equal(await Named.label(cat), "cat:Mittens");
  assert.equal(await Labeled.badge(dog), "[VIP] Buddy");
  assert.equal(await Labeled.label(dog), "dog:Buddy");

  // Interface mutation + 1:1 identity preservation on return
  const renamed = await rename_named(dog, "Rex");
  assert.equal(renamed, dog);
  assert.equal(dog.name, "Rex");

  // Returning Named preserves concrete subclass + asConcrete narrowing
  const pickedDog = await pick_named(true);
  const pickedCat = await pick_named(false);
  assert.ok(pickedDog instanceof Dog);
  assert.ok(Named.is(pickedDog));
  assert.ok(pickedCat instanceof Cat);
  assert.ok(Named.is(pickedCat));
  assert.equal(pickedDog.asConcrete(Dog), pickedDog);
  assert.equal(pickedDog.asConcrete(Cat), null);
  assert.equal(pickedCat.asConcrete(Cat), pickedCat);

  // upcast(Interface) view with BOTH interface fields and methods
  const dogView = dog.upcast(Named);
  assert.equal(dogView.name, "Rex");
  dogView.name = "Max";
  assert.equal(dog.name, "Max");
  assert.equal(await dogView.label(), "dog:Max");
  assert.equal(dogView.asConcrete(Dog), dog);
  assert.equal(Named.is(dogView), true);
  assert.equal(await call_label(dogView), "dog:Max");

  // Non-implementor rejected cleanly
  await assert.rejects(async () => read_name(rock as unknown as Named));

  // 4. Generic interface Container<T> (implemented by Box<T> and Pair<A, B> as Container<B>)
  const intContainer = Container.of<number>("int");
  const strContainer = Container.of<string>("string");
  assert.equal(intContainer.is(bInt), true);
  assert.equal(strContainer.is(bInt), false);
  assert.equal(intContainer.is(p), true);
  assert.equal(strContainer.is(p), false);
  assert.equal(intContainer.is(bStr), false);
  assert.equal(strContainer.is(bStr), true);

  assert.equal(await peek_int(bInt), 25);
  assert.equal(await peek_int(p), 30);
  assert.equal(await echo_int_container(bInt), bInt);
  assert.equal(await echo_int_container(p), p);

  // Dynamic virtual dispatch on generic interface
  assert.equal(await intContainer.peek(bInt), 25);
  assert.equal(await Container.peek(bInt), 25);
  assert.equal(await intContainer.peek(p), 30);
  assert.equal(await strContainer.peek(bStr), "hi");

  // Wrong generic interface instantiation rejected
  await assert.rejects(async () => peek_int(bStr as unknown as Container<number>));

  // 5. Containers and unions of interfaces
  const namedList = new ListRef<Named>(Named, [dog, cat]);
  assert.equal(namedList.get(0), dog);
  assert.equal(namedList.get(1), cat);
  const labels = await collect_labels(namedList);
  assert.deepEqual([...labels], ["dog:Max", "cat:Mittens"]);

  const namedMap = new MapRef<string, Named>("string", Named, [
    ["d", dog],
    ["c", cat],
  ]);
  assert.equal(await count_named_map(namedMap), 2);
  assert.equal(namedMap.get("d"), dog);
  assert.equal(namedMap.get("c"), cat);

  const namedBox = new Box<Named>({ value: dog, $types: { T: Named } });
  assert.equal(namedBox.value, dog);
  assert.equal(await unwrap_named_box(namedBox), "dog:Max");

  assert.equal(await describe_named_or_int(dog), "dog:Max");
  assert.equal(await describe_named_or_int(7), "num");
  assert.equal(await describe_dog_or_named(dog), "concrete-dog:Beagle");
  assert.equal(await describe_dog_or_named(cat), "iface:cat:Mittens");

  // Reject non-implementor in ListRef<Named>
  assert.throws(() => new ListRef<Named>(Named, [rock as unknown as Named]));

  console.log("ALL_TS_GENERICS_INTERFACES_OK");
}

runGenericsAndInterfacesTests().catch((err) => {
  console.error(err);
  process.exit(1);
});
"#;

#[test]
fn bridge3_ts_generics_and_interfaces_e2e() {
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
name = "bridge3_ts_gen_iface_test"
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
    fs::write(root.join("baml_src/main.baml"), GENERICS_INTERFACES_BAML).unwrap();

    let out = cli(&["bridge", "build"], root);
    assert!(
        out.status.success(),
        "baml bridge build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    fs::write(
        root.join("package.json"),
        r#"{"name":"bridge3-ts-gen-iface-e2e","type":"module"}"#,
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
  "include": ["run_gi.ts", "gen/ts/**/*.ts"]
}"#,
    )
    .unwrap();
    fs::write(root.join("run_gi.ts"), GENERICS_INTERFACES_TS_HARNESS).unwrap();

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

    // 2. Run generics & interfaces E2E harness
    let tsx = node_modules.join(".bin/tsx");
    let run = Command::new(&tsx)
        .current_dir(root)
        .arg("run_gi.ts")
        .output()
        .expect("run tsx");
    assert!(
        run.status.success(),
        "TypeScript generics & interfaces E2E failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    assert!(
        stdout.contains("ALL_TS_GENERICS_INTERFACES_OK"),
        "missing success marker: {stdout}"
    );
}
