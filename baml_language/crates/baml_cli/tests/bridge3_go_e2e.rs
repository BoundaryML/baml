//! End-to-end integration test for the Bridge3 Go SDK (Format v7).
//!
//! Exercises:
//! - `go vet ./...` on the entire generated Go SDK + harness
//! - `go test -race ./...` (purego default loader) and `go test -tags bamllib_cgo ./...`
//! - `AbiInfo()` (`Format == 7`, `Handles == true`, 64-char hex `InterfaceDigest`)
//! - S1–S10 live handle scenarios (`*Team`, `*Person`, `*ListRef`, `*MapRef`
//!   comma-ok `Get`, `*Tuple2Ref`, `*FutureRef.Await`, `*WeakRef` after GC,
//!   inline `string`/`[]byte`/`*big.Int`, explicit `NewListRef`/`NewMapRef`/
//!   `NewTuple2Ref`, S7 plain Go `*Progress` callback, S10
//!   `*ThrownError[*InvalidAge]` + `ErrIndexOutOfBounds`)
//! - Stale handle `rc == 5` (`errors.Is(err, ErrStaleHandle)`)
//! - H1 1,000-call interning leak test (`handle_counts` constant across 1,000 calls)

#![cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
#![allow(clippy::print_stderr)]

mod common;

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const GO_SDK: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../sdks/go/baml_go");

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
function make_incrementer(c: Counter) -> (by: int) -> int throws never {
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

@baml.bridge.Export
class Box<T> {
  value: T
}

@baml.bridge.Export
function pick_list(kind: string) -> int[] | string[] {
  if (kind == "int") {
    let xs: int[] = [1, 2, 3];
    xs
  } else if (kind == "empty_int") {
    let xs: int[] = [];
    xs
  } else if (kind == "empty_str") {
    let xs: string[] = [];
    xs
  } else {
    let xs: string[] = ["a", "b"];
    xs
  }
}

@baml.bridge.Export
function pick_map(kind: string) -> map<string, int> | map<string, string> {
  if (kind == "int") {
    let m: map<string, int> = { "x": 10 };
    m
  } else if (kind == "empty_int") {
    let m: map<string, int> = {};
    m
  } else if (kind == "empty_str") {
    let m: map<string, string> = {};
    m
  } else {
    let m: map<string, string> = { "k": "v" };
    m
  }
}

@baml.bridge.Export
function pick_tuple(want_int: bool) -> (int, int) | (string, string) {
  if (want_int) {
    (10, 20)
  } else {
    ("hello", "world")
  }
}

@baml.bridge.Export
function pick_box(want_int: bool) -> Box<int> | Box<string> {
  if (want_int) {
    Box { value: 42 }
  } else {
    Box { value: "boxed" }
  }
}

@baml.bridge.Export
function identity<T>(x: T) -> T {
  x
}

@baml.bridge.Export
function pick_either<L, R>(use_left: bool, l: L, r: R) -> L | R {
  if (use_left) {
    l
  } else {
    r
  }
}
"#;

const GO_TEST: &str = r#"package bridge3test

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"math/big"
	"strings"
	"testing"

	sdk "baml.local/bridge3/baml_sdk"
	baml_go "baml.local/bridge3/baml_sdk/baml_go"
	bamllib "baml.local/bridge3/baml_sdk/baml_go/bamllib"
)

func readHandleCounts(t *testing.T) int64 {
	t.Helper()
	var stats struct {
		HandleCounts int64 `json:"handle_counts"`
		Handles      int64 `json:"handles"`
	}
	if err := json.Unmarshal(sdk.NativeStatsJSON(), &stats); err != nil {
		t.Fatalf("unmarshal stats: %v", err)
	}
	return stats.HandleCounts
}

func TestBridge3GoScenarios(t *testing.T) {
	ctx := context.Background()

	// AbiInfo()
	info, err := sdk.AbiInfo()
	if err != nil {
		t.Fatalf("AbiInfo: %v", err)
	}
	if info.Format != 7 || !info.Handles || len(info.InterfaceDigest) != 64 {
		t.Fatalf("unexpected AbiInfo: %+v", info)
	}

	// S1: Single live handle type (*Team, *Person) + H1 interning
	initTags, err := sdk.NewListRef[string](ctx, "go")
	if err != nil {
		t.Fatalf("S1 NewListRef: %v", err)
	}
	defer initTags.Close()
	liveTeam, err := sdk.NewTeam(ctx, "Core", initTags, nil)
	if err != nil {
		t.Fatalf("NewTeam: %v", err)
	}
	defer liveTeam.Close()
	ada, err := sdk.NewPerson(ctx, "Ada", 36, liveTeam)
	if err != nil {
		t.Fatalf("NewPerson: %v", err)
	}
	defer ada.Close()
	returned, err := sdk.RenameTeam(ctx, liveTeam, "Bridge3")
	if err != nil {
		t.Fatalf("RenameTeam(live): %v", err)
	}
	if returned != liveTeam || !returned.Equal(liveTeam) {
		t.Fatalf("H1 interning failed: returned != liveTeam")
	}
	adaTeam, err := ada.Team(ctx)
	if err != nil {
		t.Fatalf("ada.Team: %v", err)
	}
	if adaTeam != liveTeam {
		t.Fatalf("ada.Team != liveTeam")
	}
	if upName, err := adaTeam.Name(ctx); err != nil || upName != "Bridge3" {
		t.Fatalf("adaTeam.Name: %q, %v", upName, err)
	}

	// S2: Shared-reference aliasing & in-place mutation
	sharedTags, err := sdk.NewListRef[string](ctx, "v1")
	if err != nil {
		t.Fatalf("sharedTags: %v", err)
	}
	defer sharedTags.Close()
	sharedTeam, err := sdk.NewTeam(ctx, "Core", sharedTags, nil)
	if err != nil {
		t.Fatalf("sharedTeam: %v", err)
	}
	defer sharedTeam.Close()
	ada2, err := sdk.NewPerson(ctx, "Ada", 36, sharedTeam)
	if err != nil {
		t.Fatalf("ada2: %v", err)
	}
	defer ada2.Close()
	bob, err := sdk.NewPerson(ctx, "Bob", 29, sharedTeam)
	if err != nil {
		t.Fatalf("bob: %v", err)
	}
	defer bob.Close()

	bobTeam, err := bob.Team(ctx)
	if err != nil {
		t.Fatalf("bob.Team: %v", err)
	}
	if err := bobTeam.SetName(ctx, "Platform"); err != nil {
		t.Fatalf("SetName: %v", err)
	}
	ada2Team, _ := ada2.Team(ctx)
	if got, err := ada2Team.Name(ctx); err != nil || got != "Platform" {
		t.Fatalf("aliasing failed: got %q, %v", got, err)
	}
	newLen, err := sdk.AddTag(ctx, sharedTeam, "bridge3")
	if err != nil || newLen != 2 {
		t.Fatalf("AddTag: %d, %v", newLen, err)
	}
	ada2Tags, _ := ada2Team.Tags(ctx)
	snapTags, err := ada2Tags.Slice(ctx, 0, 2)
	if err != nil || len(snapTags) != 2 || snapTags[0] != "v1" || snapTags[1] != "bridge3" {
		t.Fatalf("tags Slice: %v, %v", snapTags, err)
	}

	// S3: *ListRef[string] & *MapRef[string, *Person] (comma-ok missing vs present null)
	tags, err := sharedTeam.Tags(ctx)
	if err != nil {
		t.Fatalf("Tags: %v", err)
	}
	if err := tags.Push(ctx, "extra"); err != nil {
		t.Fatalf("Push: %v", err)
	}
	if n, err := tags.Len(ctx); err != nil || n != 3 {
		t.Fatalf("Len: %d, %v", n, err)
	}
	if s, err := tags.Get(ctx, 2); err != nil || s != "extra" {
		t.Fatalf("Get(2) = %q, %v", s, err)
	}
	if err := tags.Set(ctx, 1, "updated"); err != nil {
		t.Fatalf("Set(1): %v", err)
	}
	if err := tags.Insert(ctx, 0, "first"); err != nil {
		t.Fatalf("Insert(0): %v", err)
	}
	popped, ok, err := tags.Pop(ctx)
	if err != nil || !ok || popped != "extra" {
		t.Fatalf("Pop: %q, ok=%v, err=%v", popped, ok, err)
	}
	rem, err := tags.Remove(ctx, 0)
	if err != nil || rem != "first" {
		t.Fatalf("Remove(0): %q, %v", rem, err)
	}
	sl, err := tags.Slice(ctx, 0, 2)
	if err != nil || len(sl) != 2 {
		t.Fatalf("Slice: %d, %v", len(sl), err)
	}
	if err := tags.Clear(ctx); err != nil {
		t.Fatalf("Clear: %v", err)
	}
	if _, ok, err := tags.Pop(ctx); err != nil || ok {
		t.Fatalf("Pop on empty: ok=%v, err=%v", ok, err)
	}

	roster, err := sdk.MakeRoster(ctx, ada2, bob)
	if err != nil {
		t.Fatalf("MakeRoster: %v", err)
	}
	defer roster.Close()
	if n, err := roster.Len(ctx); err != nil || n != 3 {
		t.Fatalf("roster.Len: %d, %v", n, err)
	}
	if has, _ := roster.Has(ctx, "backup"); !has {
		t.Fatalf("expected backup key")
	}
	if has, _ := roster.Has(ctx, "missing"); has {
		t.Fatalf("unexpected missing key")
	}
	backupVal, backupOk, err := roster.Get(ctx, "backup")
	if err != nil || !backupOk || backupVal != nil {
		t.Fatalf("backup: val=%v ok=%v err=%v", backupVal, backupOk, err)
	}
	missingVal, missingOk, err := roster.Get(ctx, "missing")
	if err != nil || missingOk || missingVal != nil {
		t.Fatalf("missing: val=%v ok=%v err=%v", missingVal, missingOk, err)
	}
	leadVal, leadOk, err := roster.Get(ctx, "lead")
	if err != nil || !leadOk || leadVal != ada2 {
		t.Fatalf("lead: val=%v ok=%v err=%v", leadVal, leadOk, err)
	}
	keys, err := roster.Keys(ctx)
	if err != nil || len(keys) != 3 {
		t.Fatalf("Keys: %v, %v", keys, err)
	}
	entries, err := roster.Entries(ctx)
	if err != nil || len(entries) != 3 {
		t.Fatalf("Entries: %d, %v", len(entries), err)
	}
	if err := roster.Set(ctx, "backup", bob); err != nil {
		t.Fatalf("roster.Set: %v", err)
	}
	delVal, delOk, err := roster.Delete(ctx, "member")
	if err != nil || !delOk || delVal != bob {
		t.Fatalf("roster.Delete: val=%v ok=%v err=%v", delVal, delOk, err)
	}
	if n, err := roster.Len(ctx); err != nil || n != 2 {
		t.Fatalf("roster.Len after delete: %d, %v", n, err)
	}
	if err := roster.Clear(ctx); err != nil {
		t.Fatalf("roster.Clear: %v", err)
	}

	// Explicit NewMapRef & NewTuple2Ref constructors
	explicitMap, err := sdk.NewMapRef[string, *sdk.Person](ctx,
		sdk.MapEntry[string, *sdk.Person]{Key: "lead", Value: ada2},
	)
	if err != nil {
		t.Fatalf("NewMapRef: %v", err)
	}
	defer explicitMap.Close()
	if got, ok, err := explicitMap.Get(ctx, "lead"); err != nil || !ok || got != ada2 {
		t.Fatalf("explicitMap.Get(lead): %v, ok=%v, err=%v", got, ok, err)
	}

	explicitPair, err := sdk.NewTuple2Ref[int64, string](ctx, 7, "seven")
	if err != nil {
		t.Fatalf("NewTuple2Ref: %v", err)
	}
	defer explicitPair.Close()
	if i0, err := explicitPair.Item0(ctx); err != nil || i0 != 7 {
		t.Fatalf("explicitPair.Item0 = %d, %v", i0, err)
	}
	if i1, err := explicitPair.Item1(ctx); err != nil || i1 != "seven" {
		t.Fatalf("explicitPair.Item1 = %q, %v", i1, err)
	}

	// S4: Unions (direct *ProPlan / *FreePlan implements Billing), narrowing + mutation, optional clear with nil
	pro, err := sdk.NewProPlan(ctx, 10, nil)
	if err != nil {
		t.Fatalf("NewProPlan: %v", err)
	}
	defer pro.Close()
	if c, err := pro.Coupon(ctx); err != nil || c != nil {
		t.Fatalf("initial coupon: %v, %v", c, err)
	}
	coupon := "LAUNCH"
	if err := pro.SetCoupon(ctx, &coupon); err != nil {
		t.Fatalf("SetCoupon: %v", err)
	}
	if c, err := pro.Coupon(ctx); err != nil || c == nil || *c != "LAUNCH" {
		t.Fatalf("coupon after set: %v, %v", c, err)
	}
	if err := pro.SetCoupon(ctx, nil); err != nil {
		t.Fatalf("clear coupon: %v", err)
	}
	if c, err := pro.Coupon(ctx); err != nil || c != nil {
		t.Fatalf("coupon after clear: %v, %v", c, err)
	}

	acct, err := sdk.NewAccount(ctx, ada2, pro)
	if err != nil {
		t.Fatalf("NewAccount: %v", err)
	}
	defer acct.Close()
	billing, err := acct.Billing(ctx)
	if err != nil {
		t.Fatalf("acct.Billing: %v", err)
	}
	plan, ok := billing.(*sdk.ProPlan)
	if !ok || plan != pro {
		t.Fatalf("expected *ProPlan == pro, got %T", billing)
	}
	if err := plan.SetSeats(ctx, 25); err != nil {
		t.Fatalf("SetSeats: %v", err)
	}
	if seats, _ := pro.Seats(ctx); seats != 25 {
		t.Fatalf("pro.Seats = %d", seats)
	}
	freePlan, err := sdk.NewFreePlan(ctx, 3)
	if err != nil {
		t.Fatalf("NewFreePlan: %v", err)
	}
	defer freePlan.Close()
	if err := acct.SetBilling(ctx, freePlan); err != nil {
		t.Fatalf("SetBilling(FreePlan): %v", err)
	}
	billing2, err := acct.Billing(ctx)
	if err != nil {
		t.Fatalf("acct.Billing 2: %v", err)
	}
	free, ok := billing2.(*sdk.FreePlan)
	if !ok || free != freePlan {
		t.Fatalf("expected *FreePlan == freePlan, got %T", billing2)
	}
	if mt, _ := free.MaxTeams(ctx); mt != 3 {
		t.Fatalf("free.MaxTeams = %d", mt)
	}

	// S5: Cyclic graphs + cycle-safe Repr
	emptyTagsA, _ := sdk.NewListRef[string](ctx)
	emptyTagsB, _ := sdk.NewListRef[string](ctx)
	defer emptyTagsA.Close()
	defer emptyTagsB.Close()
	a, _ := sdk.NewTeam(ctx, "A", emptyTagsA, nil)
	bTeam, _ := sdk.NewTeam(ctx, "B", emptyTagsB, nil)
	defer a.Close()
	defer bTeam.Close()
	cyc, err := sdk.MakeCycle(ctx, a, bTeam)
	if err != nil || cyc != a {
		t.Fatalf("MakeCycle: %v, %v", cyc, err)
	}
	if p, _ := a.Parent(ctx); p != bTeam {
		t.Fatalf("a.Parent != bTeam")
	}
	if p, _ := bTeam.Parent(ctx); p != a {
		t.Fatalf("bTeam.Parent != a")
	}
	if rep, err := a.Repr(ctx); err != nil || len(rep) == 0 {
		t.Fatalf("a.Repr: %q, %v", rep, err)
	}

	// S6: Identity + WeakRef Downgrade/Upgrade + GC
	entry, err := sdk.NewCacheEntry(ctx, "k1", 0)
	if err != nil {
		t.Fatalf("NewCacheEntry: %v", err)
	}
	sameEntry, err := sdk.InspectCache(ctx, entry)
	if err != nil || sameEntry != entry {
		t.Fatalf("InspectCache identity: %v", err)
	}
	if hits, _ := entry.Hits(ctx); hits != 1 {
		t.Fatalf("entry.Hits = %d", hits)
	}
	weak, err := entry.Downgrade(ctx)
	if err != nil {
		t.Fatalf("Downgrade: %v", err)
	}
	defer weak.Close()
	if up, ok, err := weak.Upgrade(ctx); err != nil || !ok || up != entry {
		t.Fatalf("Upgrade live: up=%v ok=%v err=%v", up, ok, err)
	}
	entry.Release()
	_, _ = sdk.ForceGc(ctx)
	_, _ = sdk.ForceGc(ctx)
	if up, ok, err := weak.Upgrade(ctx); err != nil || ok || up != nil {
		t.Fatalf("Upgrade after GC: up=%v ok=%v err=%v", up, ok, err)
	}

	// S7: Plain Go callback receiving live *Progress and mutating it mid-call
	prog, err := sdk.NewProgress(ctx, 0, "init")
	if err != nil {
		t.Fatalf("NewProgress: %v", err)
	}
	defer prog.Close()
	var seenStep int64
	var seenLabel string
	finalLabel, err := sdk.ProcessSteps(ctx, prog, func(cbCtx context.Context, p *sdk.Progress) {
		if p != prog {
			t.Errorf("callback p != prog")
		}
		seenStep, _ = p.Step(cbCtx)
		seenLabel, _ = p.Label(cbCtx)
		_ = p.SetLabel(cbCtx, "annotated-by-go")
	})
	if err != nil {
		t.Fatalf("ProcessSteps: %v", err)
	}
	if seenStep != 1 || seenLabel != "fetch" {
		t.Fatalf("callback saw step=%d label=%q", seenStep, seenLabel)
	}
	if finalLabel != "annotated-by-go" {
		t.Fatalf("finalLabel = %q", finalLabel)
	}
	if step, _ := prog.Step(ctx); step != 2 {
		t.Fatalf("prog.Step = %d", step)
	}

	// S8: Closures + *Counter.Inc + *FutureRef.Await
	counter, err := sdk.NewCounter(ctx, 10)
	if err != nil {
		t.Fatalf("NewCounter: %v", err)
	}
	defer counter.Close()
	inc, err := sdk.MakeIncrementer(ctx, counter)
	if err != nil {
		t.Fatalf("MakeIncrementer: %v", err)
	}
	if v, err := inc(ctx, 5); err != nil || v != 15 {
		t.Fatalf("inc(5): %d, %v", v, err)
	}
	if v, err := counter.Inc(ctx, 7); err != nil || v != 22 {
		t.Fatalf("counter.Inc(7): %d, %v", v, err)
	}
	if v, _ := counter.Value(ctx); v != 22 {
		t.Fatalf("counter.Value = %d", v)
	}

	fut, err := sdk.MakeAsyncTeam(ctx, "AsyncTeam")
	if err != nil {
		t.Fatalf("MakeAsyncTeam: %v", err)
	}
	defer fut.Close()
	asyncTeam, err := fut.Await(ctx)
	if err != nil {
		t.Fatalf("fut.Await: %v", err)
	}
	defer asyncTeam.Close()
	if s, err := asyncTeam.Name(ctx); err != nil || s != "AsyncTeam" {
		t.Fatalf("asyncTeam.Name = %q, %v", s, err)
	}

	// S9: Inline []byte on Document (echo + getter + setter)
	initialPayload := make([]byte, 4096)
	copy(initialPayload[100:], []byte("HELLO"))
	doc, err := sdk.NewDocument(ctx, "report.pdf", initialPayload)
	if err != nil {
		t.Fatalf("NewDocument: %v", err)
	}
	defer doc.Close()
	echoedDoc, err := sdk.EchoDoc(ctx, doc)
	if err != nil || echoedDoc != doc {
		t.Fatalf("EchoDoc: %v", err)
	}
	payload, err := doc.Payload(ctx)
	if err != nil || len(payload) != 4096 || !bytes.Equal(payload[100:105], []byte("HELLO")) {
		t.Fatalf("doc.Payload mismatch: len=%d err=%v", len(payload), err)
	}
	updatedPayload := []byte("UPDATED-BYTES")
	if err := doc.SetPayload(ctx, updatedPayload); err != nil {
		t.Fatalf("doc.SetPayload: %v", err)
	}
	if got, err := doc.Payload(ctx); err != nil || !bytes.Equal(got, updatedPayload) {
		t.Fatalf("doc.Payload after set: %q, %v", got, err)
	}

	// S10: Thrown *InvalidAge via *ThrownError[*InvalidAge] + *BamlError + ErrIndexOutOfBounds
	_, err = sdk.SetAdultAge(ctx, ada2, 12)
	if err == nil {
		t.Fatalf("expected InvalidAge error")
	}
	var thrown *sdk.ThrownError[*sdk.InvalidAge]
	if !errors.As(err, &thrown) {
		t.Fatalf("expected *ThrownError[*InvalidAge], got %T: %v", err, err)
	}
	if age, _ := thrown.Value.Age(ctx); age != 12 {
		t.Fatalf("thrown.Value.Age = %d", age)
	}
	if reason, _ := thrown.Value.Reason(ctx); reason != "must be >= 18" {
		t.Fatalf("thrown.Value.Reason = %q", reason)
	}
	var bamlErr *baml_go.BamlError
	if !errors.As(err, &bamlErr) {
		t.Fatalf("expected *ThrownError to also unwrap to *baml_go.BamlError")
	}
	if _, err := tags.Get(ctx, 999); !errors.Is(err, sdk.ErrIndexOutOfBounds) {
		t.Fatalf("expected ErrIndexOutOfBounds, got %v", err)
	}

	// Inline string (small + long), inline *big.Int (pos + neg), and *Tuple2Ref[int64, string]
	if s, err := sdk.EchoString(ctx, "hi"); err != nil || s != "hi" {
		t.Fatalf("EchoString small = %q, %v", s, err)
	}
	longIn := strings.Repeat("a", 200)
	if s, err := sdk.EchoString(ctx, longIn); err != nil || s != longIn {
		t.Fatalf("EchoString long len=%d, err=%v", len(s), err)
	}

	bigIn, _ := new(big.Int).SetString("123456789012345678901234567890", 10)
	negBigIn := new(big.Int).Neg(bigIn)
	if got, err := sdk.EchoBigint(ctx, bigIn); err != nil || got.Cmp(bigIn) != 0 {
		t.Fatalf("EchoBigint pos = %v, %v", got, err)
	}
	if got, err := sdk.EchoBigint(ctx, negBigIn); err != nil || got.Cmp(negBigIn) != 0 {
		t.Fatalf("EchoBigint neg = %v, %v", got, err)
	}

	pair, err := sdk.MakePair(ctx, 42, "answer")
	if err != nil {
		t.Fatalf("MakePair: %v", err)
	}
	defer pair.Close()
	if n, _ := pair.Len(ctx); n != 2 {
		t.Fatalf("pair.Len = %d", n)
	}
	if i0, err := pair.Item0(ctx); err != nil || i0 != 42 {
		t.Fatalf("pair.Item0 = %d, %v", i0, err)
	}
	if i1, err := pair.Item1(ctx); err != nil || i1 != "answer" {
		t.Fatalf("pair.Item1 = %q, %v", i1, err)
	}

	// Stale handle (rc == 5 -> ErrStaleHandle)
	staleTags, _ := sdk.NewListRef[string](ctx)
	defer staleTags.Close()
	stale, err := sdk.NewTeam(ctx, "Stale", staleTags, nil)
	if err != nil {
		t.Fatalf("NewTeam stale: %v", err)
	}
	rawID := stale.Handle().ID()
	tid := stale.BAMLTypeID()
	lib := stale.Program().Library()
	stale.Release()
	if _, err := stale.Name(ctx); !errors.Is(err, sdk.ErrStaleHandle) {
		t.Fatalf("expected ErrStaleHandle, got %v", err)
	}
	if rc := lib.RawFieldGet(rawID, tid, 0); rc != 5 {
		t.Fatalf("expected raw baml_lib_field_get rc == 5, got %d", rc)
	}

	// H1 1,000-call interning leak test: handle_counts MUST NOT grow!
	leakTags, err := sdk.NewListRef[string](ctx, "ok")
	if err != nil {
		t.Fatalf("NewListRef leak: %v", err)
	}
	defer leakTags.Close()
	tLeak, err := sdk.NewTeam(ctx, "LeakCheck", leakTags, nil)
	if err != nil {
		t.Fatalf("NewTeam leak: %v", err)
	}
	beforeCounts := readHandleCounts(t)
	for i := 0; i < 1000; i++ {
		got, err := sdk.RenameTeam(ctx, tLeak, "LeakCheck")
		if err != nil {
			t.Fatalf("RenameTeam iter %d: %v", i, err)
		}
		if got != tLeak {
			t.Fatalf("iter %d: interning returned different pointer", i)
		}
	}
	afterCounts := readHandleCounts(t)
	if afterCounts != beforeCounts {
		t.Fatalf("H1 interning leak: before=%d after=%d", beforeCounts, afterCounts)
	}
	tLeak.Release()
	afterRelease := readHandleCounts(t)
	if afterRelease != beforeCounts-1 {
		t.Fatalf("expected Release to drop handle_counts by 1: before=%d afterRelease=%d", beforeCounts, afterRelease)
	}
}

func TestBridge3DeterministicRealizedTyDecoding(t *testing.T) {
	ctx := context.Background()

	// 1. int[] | string[] (including empty lists — exact structural invariance!)
	{
		u, err := sdk.PickList(ctx, "int")
		if err != nil {
			t.Fatalf("PickList(int): %v", err)
		}
		arm, ok := u.(sdk.IntListOrStringListIntList)
		if !ok {
			t.Fatalf("PickList(int): got %T", u)
		}
		defer arm.Value.Close()
		if v, err := arm.Value.Get(ctx, 1); err != nil || v != 2 {
			t.Fatalf("PickList(int)[1] = %d, %v", v, err)
		}
		rt, err := arm.Value.RealizedType()
		if err != nil || !rt.Equal(bamllib.RTList(bamllib.RTInt())) {
			t.Fatalf("PickList(int).RealizedType() = %v, %v", rt, err)
		}

		uEmptyInt, err := sdk.PickList(ctx, "empty_int")
		if err != nil {
			t.Fatalf("PickList(empty_int): %v", err)
		}
		armEI, ok := uEmptyInt.(sdk.IntListOrStringListIntList)
		if !ok {
			t.Fatalf("PickList(empty_int): expected IntList, got %T", uEmptyInt)
		}
		defer armEI.Value.Close()
		if rt, err := armEI.Value.RealizedType(); err != nil || !rt.Equal(bamllib.RTList(bamllib.RTInt())) {
			t.Fatalf("empty_int RealizedType = %v, %v", rt, err)
		}

		uEmptyStr, err := sdk.PickList(ctx, "empty_str")
		if err != nil {
			t.Fatalf("PickList(empty_str): %v", err)
		}
		armES, ok := uEmptyStr.(sdk.IntListOrStringListStringList)
		if !ok {
			t.Fatalf("PickList(empty_str): expected StringList, got %T", uEmptyStr)
		}
		defer armES.Value.Close()
		if rt, err := armES.Value.RealizedType(); err != nil || !rt.Equal(bamllib.RTList(bamllib.RTString())) {
			t.Fatalf("empty_str RealizedType = %v, %v", rt, err)
		}

		uStr, err := sdk.PickList(ctx, "str")
		if err != nil {
			t.Fatalf("PickList(str): %v", err)
		}
		armS, ok := uStr.(sdk.IntListOrStringListStringList)
		if !ok {
			t.Fatalf("PickList(str): got %T", uStr)
		}
		defer armS.Value.Close()
		if s, err := armS.Value.Get(ctx, 0); err != nil || s != "a" {
			t.Fatalf("PickList(str)[0] = %q, %v", s, err)
		}
	}

	// 2. map<string, int> | map<string, string> (including empty maps!)
	{
		uInt, err := sdk.PickMap(ctx, "int")
		if err != nil {
			t.Fatalf("PickMap(int): %v", err)
		}
		armI, ok := uInt.(sdk.StringToIntMapOrStringToStringMapStringToIntMap)
		if !ok {
			t.Fatalf("PickMap(int): got %T", uInt)
		}
		defer armI.Value.Close()
		if v, ok, err := armI.Value.Get(ctx, "x"); err != nil || !ok || v != 10 {
			t.Fatalf("PickMap(int)[x] = %d, ok=%v, err=%v", v, ok, err)
		}
		if rt, err := armI.Value.RealizedType(); err != nil || !rt.Equal(bamllib.RTMap(bamllib.RTString(), bamllib.RTInt())) {
			t.Fatalf("PickMap(int).RealizedType() = %v, %v", rt, err)
		}

		uEI, err := sdk.PickMap(ctx, "empty_int")
		if err != nil {
			t.Fatalf("PickMap(empty_int): %v", err)
		}
		armEI, ok := uEI.(sdk.StringToIntMapOrStringToStringMapStringToIntMap)
		if !ok {
			t.Fatalf("PickMap(empty_int): got %T", uEI)
		}
		defer armEI.Value.Close()

		uES, err := sdk.PickMap(ctx, "empty_str")
		if err != nil {
			t.Fatalf("PickMap(empty_str): %v", err)
		}
		armES, ok := uES.(sdk.StringToIntMapOrStringToStringMapStringToStringMap)
		if !ok {
			t.Fatalf("PickMap(empty_str): got %T", uES)
		}
		defer armES.Value.Close()

		uStr, err := sdk.PickMap(ctx, "str")
		if err != nil {
			t.Fatalf("PickMap(str): %v", err)
		}
		armS, ok := uStr.(sdk.StringToIntMapOrStringToStringMapStringToStringMap)
		if !ok {
			t.Fatalf("PickMap(str): got %T", uStr)
		}
		defer armS.Value.Close()
		if v, ok, err := armS.Value.Get(ctx, "k"); err != nil || !ok || v != "v" {
			t.Fatalf("PickMap(str)[k] = %q, ok=%v, err=%v", v, ok, err)
		}
	}

	// 3. (int, int) | (string, string)
	{
		uInt, err := sdk.PickTuple(ctx, true)
		if err != nil {
			t.Fatalf("PickTuple(true): %v", err)
		}
		armI, ok := uInt.(sdk.IntIntTupleOrStringStringTupleIntIntTuple)
		if !ok {
			t.Fatalf("PickTuple(true): got %T", uInt)
		}
		defer armI.Value.Close()
		if a, err := armI.Value.Item0(ctx); err != nil || a != 10 {
			t.Fatalf("PickTuple(true).Item0 = %d, %v", a, err)
		}
		if b, err := armI.Value.Item1(ctx); err != nil || b != 20 {
			t.Fatalf("PickTuple(true).Item1 = %d, %v", b, err)
		}
		if rt, err := armI.Value.RealizedType(); err != nil || !rt.Equal(bamllib.RTTuple(bamllib.RTInt(), bamllib.RTInt())) {
			t.Fatalf("PickTuple(true).RealizedType() = %v, %v", rt, err)
		}

		uStr, err := sdk.PickTuple(ctx, false)
		if err != nil {
			t.Fatalf("PickTuple(false): %v", err)
		}
		armS, ok := uStr.(sdk.IntIntTupleOrStringStringTupleStringStringTuple)
		if !ok {
			t.Fatalf("PickTuple(false): got %T", uStr)
		}
		defer armS.Value.Close()
		if a, err := armS.Value.Item0(ctx); err != nil || a != "hello" {
			t.Fatalf("PickTuple(false).Item0 = %q, %v", a, err)
		}
		if b, err := armS.Value.Item1(ctx); err != nil || b != "world" {
			t.Fatalf("PickTuple(false).Item1 = %q, %v", b, err)
		}
	}

	// 4. Box<int> | Box<string> (generic class union + field mutation + RealizedType)
	{
		uInt, err := sdk.PickBox(ctx, true)
		if err != nil {
			t.Fatalf("PickBox(true): %v", err)
		}
		armI, ok := uInt.(sdk.IntBoxOrStringBoxIntBox)
		if !ok {
			t.Fatalf("PickBox(true): got %T", uInt)
		}
		defer armI.Value.Close()
		if v, err := armI.Value.Value(ctx); err != nil || v != 42 {
			t.Fatalf("Box<int>.Value = %d, %v", v, err)
		}
		if err := armI.Value.SetValue(ctx, 100); err != nil {
			t.Fatalf("Box<int>.SetValue: %v", err)
		}
		if v, err := armI.Value.Value(ctx); err != nil || v != 100 {
			t.Fatalf("Box<int>.Value after set = %d, %v", v, err)
		}
		rtI, err := armI.Value.RealizedType()
		if err != nil || rtI.Kind != bamllib.RealizedTyClass || len(rtI.TypeArgs) != 1 || !rtI.TypeArgs[0].Equal(bamllib.RTInt()) {
			t.Fatalf("Box<int>.RealizedType() = %v, %v", rtI, err)
		}

		uStr, err := sdk.PickBox(ctx, false)
		if err != nil {
			t.Fatalf("PickBox(false): %v", err)
		}
		armS, ok := uStr.(sdk.IntBoxOrStringBoxStringBox)
		if !ok {
			t.Fatalf("PickBox(false): got %T", uStr)
		}
		defer armS.Value.Close()
		if v, err := armS.Value.Value(ctx); err != nil || v != "boxed" {
			t.Fatalf("Box<string>.Value = %q, %v", v, err)
		}
		rtS, err := armS.Value.RealizedType()
		if err != nil || rtS.Kind != bamllib.RealizedTyClass || len(rtS.TypeArgs) != 1 || !rtS.TypeArgs[0].Equal(bamllib.RTString()) {
			t.Fatalf("Box<string>.RealizedType() = %v, %v", rtS, err)
		}
	}

	// 5. Generic union PickEither<L, R> (UnionOf deterministic handle dispatch without rewind!)
	{
		intList, err := sdk.NewListRef[int64](ctx, 11, 22)
		if err != nil {
			t.Fatalf("NewListRef[int64]: %v", err)
		}
		defer intList.Close()
		strList, err := sdk.NewListRef[string](ctx, "aa", "bb")
		if err != nil {
			t.Fatalf("NewListRef[string]: %v", err)
		}
		defer strList.Close()

		gotLeft, err := sdk.PickEither[*sdk.ListRef[int64], *sdk.ListRef[string]](ctx, true, intList, strList)
		if err != nil {
			t.Fatalf("PickEither(left): %v", err)
		}
		if gl, ok := gotLeft.(*sdk.ListRef[int64]); !ok || gl != intList {
			t.Fatalf("PickEither(left) = %T (%v), want intList", gotLeft, gotLeft)
		}

		gotRight, err := sdk.PickEither[*sdk.ListRef[int64], *sdk.ListRef[string]](ctx, false, intList, strList)
		if err != nil {
			t.Fatalf("PickEither(right): %v", err)
		}
		if gr, ok := gotRight.(*sdk.ListRef[string]); !ok || gr != strList {
			t.Fatalf("PickEither(right) = %T (%v), want strList", gotRight, gotRight)
		}
	}

	// 6. unknown (any) decoding preserves *RealizedTy on dynamic *ListRef[any], *MapRef[any, any], *TupleRef, and *ObjectHandle!
	{
		intList, err := sdk.NewListRef[int64](ctx, 7, 8)
		if err != nil {
			t.Fatalf("NewListRef: %v", err)
		}
		defer intList.Close()
		dynListVal, err := sdk.Identity[any](ctx, intList, baml_go.WithTypeArg("T", baml_go.UnknownBAMLType()))
		if err != nil {
			t.Fatalf("Identity[any](list): %v", err)
		}
		dynList, ok := dynListVal.(*sdk.ListRef[any])
		if !ok {
			t.Fatalf("expected *ListRef[any] from unknown list, got %T", dynListVal)
		}
		if rt, err := dynList.RealizedType(); err != nil || !rt.Equal(bamllib.RTList(bamllib.RTInt())) {
			t.Fatalf("dynamic *ListRef[any].RealizedType() = %v, %v", rt, err)
		}
		if v0, err := dynList.Get(ctx, 0); err != nil || v0 != int64(7) {
			t.Fatalf("dynList.Get(0) = %v, %v", v0, err)
		}

		strIntMap, err := sdk.NewMapRef[string, int64](ctx, sdk.MapEntry[string, int64]{Key: "n", Value: 9})
		if err != nil {
			t.Fatalf("NewMapRef: %v", err)
		}
		defer strIntMap.Close()
		dynMapVal, err := sdk.Identity[any](ctx, strIntMap, baml_go.WithTypeArg("T", baml_go.UnknownBAMLType()))
		if err != nil {
			t.Fatalf("Identity[any](map): %v", err)
		}
		dynMap, ok := dynMapVal.(*sdk.MapRef[any, any])
		if !ok {
			t.Fatalf("expected *MapRef[any, any] from unknown map, got %T", dynMapVal)
		}
		if rt, err := dynMap.RealizedType(); err != nil || !rt.Equal(bamllib.RTMap(bamllib.RTString(), bamllib.RTInt())) {
			t.Fatalf("dynamic *MapRef[any, any].RealizedType() = %v, %v", rt, err)
		}
		if v, ok, err := dynMap.Get(ctx, "n"); err != nil || !ok || v != int64(9) {
			t.Fatalf("dynMap.Get(n) = %v, ok=%v, err=%v", v, ok, err)
		}

		pair, err := sdk.NewTuple2Ref[int64, string](ctx, 1, "two")
		if err != nil {
			t.Fatalf("NewTuple2Ref: %v", err)
		}
		defer pair.Close()
		dynTupVal, err := sdk.Identity[any](ctx, pair, baml_go.WithTypeArg("T", baml_go.UnknownBAMLType()))
		if err != nil {
			t.Fatalf("Identity[any](tuple): %v", err)
		}
		dynTup, ok := dynTupVal.(*sdk.TupleRef)
		if !ok {
			t.Fatalf("expected *TupleRef from unknown tuple, got %T", dynTupVal)
		}
		if rt, err := dynTup.RealizedType(); err != nil || !rt.Equal(bamllib.RTTuple(bamllib.RTInt(), bamllib.RTString())) {
			t.Fatalf("dynamic *TupleRef.RealizedType() = %v, %v", rt, err)
		}
		if v1, err := dynTup.Get(ctx, 1); err != nil || v1 != "two" {
			t.Fatalf("dynTup.Get(1) = %v, %v", v1, err)
		}

		boxInt, err := sdk.NewBox[int64](ctx, 99)
		if err != nil {
			t.Fatalf("NewBox[int64]: %v", err)
		}
		defer boxInt.Close()
		dynBoxVal, err := sdk.Identity[any](ctx, boxInt, baml_go.WithTypeArg("T", baml_go.UnknownBAMLType()))
		if err != nil {
			t.Fatalf("Identity[any](box): %v", err)
		}
		dynBox, ok := dynBoxVal.(*bamllib.ObjectHandle)
		if !ok {
			t.Fatalf("expected *bamllib.ObjectHandle from unknown generic Box<int>, got %T", dynBoxVal)
		}
		if rt, err := dynBox.RealizedType(); err != nil || rt.Kind != bamllib.RealizedTyClass || len(rt.TypeArgs) != 1 || !rt.TypeArgs[0].Equal(bamllib.RTInt()) {
			t.Fatalf("dynamic *ObjectHandle.RealizedType() = %v, %v", rt, err)
		}

		// Concrete class through unknown preserves exact *Team wrapper & RealizedType()
		tags, _ := sdk.NewListRef[string](ctx, "t")
		defer tags.Close()
		team, err := sdk.NewTeam(ctx, "Core", tags, nil)
		if err != nil {
			t.Fatalf("NewTeam: %v", err)
		}
		defer team.Close()
		dynTeamVal, err := sdk.Identity[any](ctx, team, baml_go.WithTypeArg("T", baml_go.UnknownBAMLType()))
		if err != nil {
			t.Fatalf("Identity[any](team): %v", err)
		}
		dynTeam, ok := dynTeamVal.(*sdk.Team)
		if !ok || dynTeam != team {
			t.Fatalf("expected *sdk.Team == team from unknown, got %T (%v)", dynTeamVal, dynTeamVal)
		}
		if rt, err := team.RealizedType(); err != nil || rt.Kind != bamllib.RealizedTyClass || rt.Head.DescribeTypeID == nil || *rt.Head.DescribeTypeID != team.BAMLTypeID() {
			t.Fatalf("team.RealizedType() = %v, %v", rt, err)
		}
	}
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
        .expect("spawn baml-cli")
}

fn find_go_binary() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("BAML_NATIVE_E2E_GO") {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Some(pb);
        }
    }
    if let Ok(out) = Command::new("which").arg("go").output()
        && out.status.success()
    {
        let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !s.is_empty() {
            return Some(PathBuf::from(s));
        }
    }
    None
}

#[test]
fn bridge3_go_sdk_s1_through_s10_vet_purego_race_and_cgo() {
    let Some(go) = find_go_binary() else {
        eprintln!("skipped: set BAML_NATIVE_E2E_GO or put `go` on PATH");
        return;
    };

    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    fs::create_dir_all(root.join("baml_src")).unwrap();
    fs::write(
        root.join("baml.toml"),
        r#"[package]
name = "bridge3_go_test"
version = "0.1.0"

[bridge.go]
language = "go"
backend = "native"
naming_convention = "language"
sdk_import_path = "baml.local/bridge3/baml_sdk"
destination = "gen"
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

    let mod_dir = root.join("gen");
    fs::write(
        mod_dir.join("go.mod"),
        "module baml.local/bridge3\n\ngo 1.25.0\n\nrequire github.com/ebitengine/purego v0.11.3\n",
    )
    .unwrap();
    let sdk = fs::canonicalize(GO_SDK).expect("sdks/go/baml_go");
    let sum = fs::read_to_string(sdk.join("bamllib/go.sum")).unwrap();
    fs::write(mod_dir.join("go.sum"), sum).unwrap();
    fs::write(mod_dir.join("bridge3_test.go"), GO_TEST).unwrap();

    // 1. go vet ./... across the entire generated SDK and test suite
    let vet = Command::new(&go)
        .current_dir(&mod_dir)
        .args(["vet", "./..."])
        .env("GOFLAGS", "-mod=mod")
        .env("GOTOOLCHAIN", "local")
        .output()
        .expect("run go vet");
    assert!(
        vet.status.success(),
        "go vet ./... failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&vet.stdout),
        String::from_utf8_lossy(&vet.stderr)
    );

    // 2. go test -race -v (purego)
    let race = Command::new(&go)
        .current_dir(&mod_dir)
        .args(["test", "-race", "-count=1", "-v", "."])
        .env("GOFLAGS", "-mod=mod")
        .env("GOTOOLCHAIN", "local")
        .output()
        .expect("run go test -race");
    assert!(
        race.status.success(),
        "go test -race (purego) failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&race.stdout),
        String::from_utf8_lossy(&race.stderr)
    );

    // 3. go test -tags bamllib_cgo -v (cgo)
    let cgo = Command::new(&go)
        .current_dir(&mod_dir)
        .args(["test", "-tags", "bamllib_cgo", "-count=1", "-v", "."])
        .env("GOFLAGS", "-mod=mod")
        .env("GOTOOLCHAIN", "local")
        .output()
        .expect("run go test -tags bamllib_cgo");
    assert!(
        cgo.status.success(),
        "go test (cgo) failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&cgo.stdout),
        String::from_utf8_lossy(&cgo.stderr)
    );
}

const GENERICS_INTERFACES_BAML: &str = r#"
interface Named {
  name: string
  function label(self) -> string throws never
}

interface Labeled requires Named {
  tag: string
  function full_label(self) -> string throws never
}

interface Container<T> {
  function peek(self) -> T throws never
}

@baml.bridge.Export
class Box<T> {
  value: T

  @baml.bridge.Export
  function get(self) -> T {
    self.value
  }

  @baml.bridge.Export
  function set(self, v: T) -> null {
    self.value = v;
    null
  }

  implements Container<T> {
    function peek(self) -> T {
      self.value
    }
  }
}

@baml.bridge.Export
class Pair<A, B> {
  first: A
  second: B
}

@baml.bridge.Export
class Holder {
  int_box: Box<int>
  nested: Box<Box<string>>
}

@baml.bridge.Export
class Dog {
  name: string
  breed: string

  implements Named {
    function label(self) -> string {
      self.name + " (" + self.breed + ")"
    }
  }
}

@baml.bridge.Export
class Cat {
  name: string
  tag: string

  implements Named {
    function label(self) -> string {
      "cat:" + self.name
    }
  }

  implements Labeled {
    function full_label(self) -> string {
      "[" + self.tag + "] " + self.name
    }
  }
}

@baml.bridge.Export
function identity<T>(x: T) -> T {
  x
}

@baml.bridge.Export
function swap_pair<A, B>(p: Pair<A, B>) -> Pair<B, A> {
  Pair { first: p.second, second: p.first }
}

@baml.bridge.Export
function describe_box_union(b: Box<int> | Box<string>) -> string {
  if (b is Box<int>) {
    "int"
  } else {
    "string:" + b.value
  }
}

@baml.bridge.Export
function make_named(is_dog: bool) -> Named {
  if (is_dog) {
    Dog { name: "Rex", breed: "Corgi" }
  } else {
    Cat { name: "Misty", tag: "tabby" }
  }
}

@baml.bridge.Export
function make_labeled() -> Labeled {
  Cat { name: "Luna", tag: "calico" }
}

@baml.bridge.Export
function call_named_label(n: Named) -> string {
  n.label()
}

@baml.bridge.Export
function rename_named(n: Named, new_name: string) -> Named {
  n.name = new_name;
  n
}

@baml.bridge.Export
function make_container_int(v: int) -> Container<int> {
  Box { value: v }
}

@baml.bridge.Export
function peek_container<T>(c: Container<T>) -> T {
  c.peek()
}

@baml.bridge.Export
function named_list(a: Named, b: Named) -> Named[] {
  [a, b]
}

@baml.bridge.Export
function named_or_int(flag: bool) -> Named | int {
  if (flag) {
    Dog { name: "Bolt", breed: "Husky" }
  } else {
    42
  }
}

@baml.bridge.Export
function echo_named_or_int(v: Named | int) -> Named | int {
  v
}

@baml.bridge.Export
function dog_or_named(is_dog: bool) -> Dog | Named {
  if (is_dog) {
    Dog { name: "Rex", breed: "Pug" }
  } else {
    Cat { name: "Mimi", tag: "siamese" }
  }
}
"#;

const GO_GENERICS_INTERFACES_TEST: &str = r#"package bridge3_gi_test

import (
	"context"
	"testing"

	sdk "baml.local/bridge3_gi/baml_sdk"
)

func TestGenericsAndInterfaces(t *testing.T) {
	ctx := context.Background()

	// 1. Generic classes: Box<T>, Pair<A, B>, nested Box<Box<string>>, non-generic Holder with generic fields
	bi, err := sdk.NewBox[int64](ctx, 7)
	if err != nil {
		t.Fatalf("NewBox[int64]: %v", err)
	}
	v, err := bi.Get(ctx)
	if err != nil || v != 7 {
		t.Fatalf("bi.Get = %d, %v", v, err)
	}
	if err := bi.Set(ctx, 99); err != nil {
		t.Fatalf("bi.Set: %v", err)
	}
	v2, err := bi.Value(ctx)
	if err != nil || v2 != 99 {
		t.Fatalf("bi.Value = %d, %v", v2, err)
	}

	bs, err := sdk.NewBox[string](ctx, "hello")
	if err != nil {
		t.Fatalf("NewBox[string]: %v", err)
	}
	nested, err := sdk.NewBox[*sdk.Box[string]](ctx, bs)
	if err != nil {
		t.Fatalf("NewBox[*Box[string]]: %v", err)
	}
	holder, err := sdk.NewHolder(ctx, bi, nested)
	if err != nil {
		t.Fatalf("NewHolder: %v", err)
	}
	gotInnerBox, err := holder.Nested(ctx)
	if err != nil {
		t.Fatalf("holder.Nested: %v", err)
	}
	gotInner, err := gotInnerBox.Value(ctx)
	if err != nil {
		t.Fatalf("gotInnerBox.Value: %v", err)
	}
	gotStr, err := gotInner.Value(ctx)
	if err != nil || gotStr != "hello" {
		t.Fatalf("nested string = %q, %v", gotStr, err)
	}

	// 2. Generic functions: Identity<T>, SwapPair<A, B>
	idBox, err := sdk.Identity[*sdk.Box[int64]](ctx, bi)
	if err != nil || !idBox.Equal(bi) {
		t.Fatalf("Identity[*Box[int64]] = %v, %v", idBox, err)
	}
	pair, err := sdk.NewPair[int64, string](ctx, 10, "ten")
	if err != nil {
		t.Fatalf("NewPair: %v", err)
	}
	swapped, err := sdk.SwapPair[int64, string](ctx, pair)
	if err != nil {
		t.Fatalf("SwapPair: %v", err)
	}
	sf, err := swapped.First(ctx)
	ss, err := swapped.Second(ctx)
	if err != nil || sf != "ten" || ss != 10 {
		t.Fatalf("swapped = (%q, %d), err=%v", sf, ss, err)
	}

	// 3. Unions & containers of generic classes
	descI, err := sdk.DescribeBoxUnion(ctx, sdk.NewIntBoxOrStringBoxFromIntBox(bi))
	if err != nil || descI != "int" {
		t.Fatalf("DescribeBoxUnion(int) = %q, %v", descI, err)
	}
	descS, err := sdk.DescribeBoxUnion(ctx, sdk.NewIntBoxOrStringBoxFromStringBox(bs))
	if err != nil || descS != "string:hello" {
		t.Fatalf("DescribeBoxUnion(string) = %q, %v", descS, err)
	}
	boxList, err := sdk.NewListRef[*sdk.Box[int64]](ctx, bi)
	if err != nil {
		t.Fatalf("NewListRef[*Box[int64]]: %v", err)
	}
	b0, err := boxList.Get(ctx, 0)
	if err != nil || !b0.Equal(bi) {
		t.Fatalf("boxList[0] = %v, %v", b0, err)
	}

	// 4. Non-generic interfaces: dynamic dispatch, fields, upcasting, downcasting
	namedDog, err := sdk.MakeNamed(ctx, true)
	if err != nil {
		t.Fatalf("MakeNamed(true): %v", err)
	}
	lbl, err := namedDog.Label(ctx)
	if err != nil || lbl != "Rex (Corgi)" {
		t.Fatalf("namedDog.Label = %q, %v", lbl, err)
	}
	nm, err := namedDog.Name(ctx)
	if err != nil || nm != "Rex" {
		t.Fatalf("namedDog.Name = %q, %v", nm, err)
	}
	if err := namedDog.SetName(ctx, "Max"); err != nil {
		t.Fatalf("namedDog.SetName: %v", err)
	}
	lbl2, err := sdk.CallNamedLabel(ctx, namedDog)
	if err != nil || lbl2 != "Max (Corgi)" {
		t.Fatalf("CallNamedLabel = %q, %v", lbl2, err)
	}

	// Downcast Named -> *Dog (succeeds) and *Cat (fails)
	dog, ok := sdk.Downcast[*sdk.Dog](namedDog)
	if !ok || dog == nil {
		t.Fatalf("Downcast[*Dog](namedDog) failed")
	}
	breed, err := dog.Breed(ctx)
	if err != nil || breed != "Corgi" {
		t.Fatalf("dog.Breed = %q, %v", breed, err)
	}
	if _, ok := sdk.Downcast[*sdk.Cat](namedDog); ok {
		t.Fatalf("expected Downcast[*Cat](namedDog) to fail")
	}
	// Upcast Dog -> Named (zero FFI) preserves identity
	upNamed := dog.ToNamed()
	if !upNamed.Equal(namedDog) {
		t.Fatalf("dog.ToNamed() did not preserve handle identity")
	}

	// 5. Superinterface `requires` (Labeled requires Named)
	labeled, err := sdk.MakeLabeled(ctx)
	if err != nil {
		t.Fatalf("MakeLabeled: %v", err)
	}
	fl, err := labeled.FullLabel(ctx)
	if err != nil || fl != "[calico] Luna" {
		t.Fatalf("labeled.FullLabel = %q, %v", fl, err)
	}
	tag, err := labeled.Tag(ctx)
	if err != nil || tag != "calico" {
		t.Fatalf("labeled.Tag = %q, %v", tag, err)
	}
	superNamed := labeled.ToNamed()
	sl, err := superNamed.Label(ctx)
	if err != nil || sl != "cat:Luna" {
		t.Fatalf("superNamed.Label = %q, %v", sl, err)
	}
	// Interface-to-interface downcast Named -> Labeled
	downLabeled, ok := sdk.Downcast[*sdk.Labeled](superNamed)
	if !ok || downLabeled == nil || !downLabeled.Equal(labeled) {
		t.Fatalf("Downcast[*Labeled](superNamed) failed")
	}
	if _, ok := sdk.Downcast[*sdk.Labeled](namedDog); ok {
		t.Fatalf("expected Downcast[*Labeled](namedDog) to fail")
	}

	// 6. Generic interface Container<T>
	cInt, err := sdk.MakeContainerInt(ctx, 123)
	if err != nil {
		t.Fatalf("MakeContainerInt: %v", err)
	}
	peeked, err := cInt.Peek(ctx)
	if err != nil || peeked != 123 {
		t.Fatalf("cInt.Peek = %d, %v", peeked, err)
	}
	peeked2, err := sdk.PeekContainer[int64](ctx, bi.ToContainer())
	if err != nil || peeked2 != 99 {
		t.Fatalf("PeekContainer(bi.ToContainer()) = %d, %v", peeked2, err)
	}
	downBox, ok := sdk.Downcast[*sdk.Box[int64]](cInt)
	if !ok || downBox == nil {
		t.Fatalf("Downcast[*Box[int64]](cInt) failed")
	}
	if _, ok := sdk.Downcast[*sdk.Box[string]](cInt); ok {
		t.Fatalf("expected Downcast[*Box[string]](cInt) to fail")
	}

	// 7. Containers and unions of interfaces
	nlist, err := sdk.NamedList(ctx, namedDog, superNamed)
	if err != nil {
		t.Fatalf("NamedList: %v", err)
	}
	n0, err := nlist.Get(ctx, 0)
	if err != nil || !n0.Equal(namedDog) {
		t.Fatalf("nlist[0] mismatch: %v, %v", n0, err)
	}
	n1, err := nlist.Get(ctx, 1)
	if err != nil || !n1.Equal(superNamed) {
		t.Fatalf("nlist[1] mismatch: %v, %v", n1, err)
	}

	uNamed, err := sdk.NamedOrInt(ctx, true)
	if err != nil {
		t.Fatalf("NamedOrInt(true): %v", err)
	}
	if gotN, ok := uNamed.(*sdk.Named); !ok {
		t.Fatalf("expected *sdk.Named, got %T", uNamed)
	} else {
		gl, err := gotN.Label(ctx)
		if err != nil || gl != "Bolt (Husky)" {
			t.Fatalf("uNamed.Label = %q, %v", gl, err)
		}
		echoed, err := sdk.EchoNamedOrInt(ctx, gotN)
		if err != nil {
			t.Fatalf("EchoNamedOrInt: %v", err)
		}
		if en, ok := echoed.(*sdk.Named); !ok || !en.Equal(gotN) {
			t.Fatalf("EchoNamedOrInt mismatch: %T", echoed)
		}
	}
	uInt, err := sdk.NamedOrInt(ctx, false)
	if err != nil {
		t.Fatalf("NamedOrInt(false): %v", err)
	}
	if gi, ok := uInt.(sdk.IntOrNamedInt); !ok || gi.Value != 42 {
		t.Fatalf("expected IntOrNamedInt(42), got %T (%v)", uInt, uInt)
	}

	// Concrete Dog arm must win over Named interface arm in Dog | Named!
	dnDog, err := sdk.DogOrNamed(ctx, true)
	if err != nil {
		t.Fatalf("DogOrNamed(true): %v", err)
	}
	if _, ok := dnDog.(*sdk.Dog); !ok {
		t.Fatalf("expected concrete *sdk.Dog arm in Dog | Named, got %T", dnDog)
	}
	dnCat, err := sdk.DogOrNamed(ctx, false)
	if err != nil {
		t.Fatalf("DogOrNamed(false): %v", err)
	}
	if nCat, ok := dnCat.(*sdk.Named); !ok {
		t.Fatalf("expected *sdk.Named arm for Cat in Dog | Named, got %T", dnCat)
	} else if _, ok := sdk.Downcast[*sdk.Cat](nCat); !ok {
		t.Fatalf("expected *sdk.Named arm to downcast to *sdk.Cat")
	}
}
"#;

#[test]
fn bridge3_go_generics_and_interfaces_e2e() {
    let Some(go) = find_go_binary() else {
        eprintln!("skipped: set BAML_NATIVE_E2E_GO or put `go` on PATH");
        return;
    };

    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    fs::create_dir_all(root.join("baml_src")).unwrap();
    fs::write(
        root.join("baml.toml"),
        r#"[package]
name = "bridge3_gi_test"
version = "0.1.0"

[bridge.go]
language = "go"
backend = "native"
naming_convention = "language"
sdk_import_path = "baml.local/bridge3_gi/baml_sdk"
destination = "gen"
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

    let mod_dir = root.join("gen");
    fs::write(
        mod_dir.join("go.mod"),
        "module baml.local/bridge3_gi\n\ngo 1.25.0\n\nrequire github.com/ebitengine/purego v0.11.3\n",
    )
    .unwrap();
    let sdk = fs::canonicalize(GO_SDK).expect("sdks/go/baml_go");
    let sum = fs::read_to_string(sdk.join("bamllib/go.sum")).unwrap();
    fs::write(mod_dir.join("go.sum"), sum).unwrap();
    fs::write(
        mod_dir.join("bridge3_gi_test.go"),
        GO_GENERICS_INTERFACES_TEST,
    )
    .unwrap();

    let vet = Command::new(&go)
        .current_dir(&mod_dir)
        .args(["vet", "./..."])
        .env("GOFLAGS", "-mod=mod")
        .env("GOTOOLCHAIN", "local")
        .output()
        .expect("run go vet");
    assert!(
        vet.status.success(),
        "go vet ./... failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&vet.stdout),
        String::from_utf8_lossy(&vet.stderr)
    );

    let race = Command::new(&go)
        .current_dir(&mod_dir)
        .args(["test", "-race", "-count=1", "-v", "."])
        .env("GOFLAGS", "-mod=mod")
        .env("GOTOOLCHAIN", "local")
        .output()
        .expect("run go test -race");
    assert!(
        race.status.success(),
        "go test -race (purego) failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&race.stdout),
        String::from_utf8_lossy(&race.stderr)
    );

    let cgo = Command::new(&go)
        .current_dir(&mod_dir)
        .args(["test", "-tags", "bamllib_cgo", "-count=1", "-v", "."])
        .env("GOFLAGS", "-mod=mod")
        .env("GOTOOLCHAIN", "local")
        .output()
        .expect("run go test -tags bamllib_cgo");
    assert!(
        cgo.status.success(),
        "go test (cgo) failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&cgo.stdout),
        String::from_utf8_lossy(&cgo.stderr)
    );
}
