//! End-to-end integration test for the Bridge3 Go SDK (Format v6).
//!
//! Exercises:
//! - `go vet ./...` on the entire generated Go SDK + harness
//! - `go test -race ./...` (purego default loader) and `go test -tags bamllib_cgo ./...`
//! - `AbiInfo()` (`Format == 6`, `Handles == true`, 64-char hex `InterfaceDigest`)
//! - S1–S10 live handle scenarios (`*FooRef`, `*ListRef`, `*MapRef` comma-ok `Get`,
//!   `*BytesRef`, `*StringRef`, `*BigIntRef`, `*Tuple2Ref`, `*FutureRef.Await`,
//!   `*WeakRef` after GC, S7 plain Go `*Ref` callback, S10 `*ThrownError[*InvalidAgeRef]`
//!   + `ErrIndexOutOfBounds`)
//! - Stale handle `rc == 5` (`errors.Is(err, ErrStaleHandle)`)
//! - H1 1,000-call interning leak test (`handle_counts` constant across 1,000 calls)

#![cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]

mod common;

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const GO_SDK: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../sdks/go/baml_go");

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

function make_incrementer(c: Counter) -> (by: int) -> int throws never {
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
	if info.Format != 6 || !info.Handles || len(info.InterfaceDigest) != 64 {
		t.Fatalf("unexpected AbiInfo: %+v", info)
	}

	// S1: Native struct vs live *TeamRef + Snapshot
	teamVal := sdk.Team{Name: "Core", Tags: []string{"go"}}
	updatedVal, err := sdk.RenameTeam(ctx, teamVal, sdk.Str("Bridge3"))
	if err != nil {
		t.Fatalf("S1 RenameTeam(val): %v", err)
	}
	defer updatedVal.Close()
	if teamVal.Name != "Core" {
		t.Fatalf("native struct mutated: %q", teamVal.Name)
	}
	upNameRef, err := updatedVal.Name(ctx)
	if err != nil {
		t.Fatalf("updatedVal.Name: %v", err)
	}
	upName, err := upNameRef.Snapshot(ctx)
	if err != nil || upName != "Bridge3" {
		t.Fatalf("updatedVal.Name.Snapshot: %q, %v", upName, err)
	}

	liveTeam, err := sdk.NewTeamRef(ctx, sdk.Str("Core"), sdk.Strings("go"), nil)
	if err != nil {
		t.Fatalf("NewTeamRef: %v", err)
	}
	defer liveTeam.Close()
	ada, err := sdk.NewPersonRef(ctx, sdk.Str("Ada"), 36, liveTeam)
	if err != nil {
		t.Fatalf("NewPersonRef: %v", err)
	}
	defer ada.Close()
	returned, err := sdk.RenameTeam(ctx, liveTeam, sdk.Str("Bridge3"))
	if err != nil {
		t.Fatalf("RenameTeam(live): %v", err)
	}
	if returned != liveTeam || !returned.Equal(liveTeam) {
		t.Fatalf("H1 interning failed: returned != liveTeam")
	}
	adaSnap, err := ada.Snapshot(ctx)
	if err != nil || adaSnap.Team.Name != "Bridge3" {
		t.Fatalf("ada.Snapshot: %+v, %v", adaSnap, err)
	}

	// S2: Shared-reference aliasing & in-place mutation
	sharedTeam, err := sdk.NewTeamRef(ctx, sdk.Str("Core"), sdk.Strings("v1"), nil)
	if err != nil {
		t.Fatalf("sharedTeam: %v", err)
	}
	defer sharedTeam.Close()
	ada2, err := sdk.NewPersonRef(ctx, sdk.Str("Ada"), 36, sharedTeam)
	if err != nil {
		t.Fatalf("ada2: %v", err)
	}
	defer ada2.Close()
	bob, err := sdk.NewPersonRef(ctx, sdk.Str("Bob"), 29, sharedTeam)
	if err != nil {
		t.Fatalf("bob: %v", err)
	}
	defer bob.Close()

	bobTeam, err := bob.Team(ctx)
	if err != nil {
		t.Fatalf("bob.Team: %v", err)
	}
	if err := bobTeam.SetName(ctx, sdk.Str("Platform")); err != nil {
		t.Fatalf("SetName: %v", err)
	}
	ada2Team, _ := ada2.Team(ctx)
	ada2TeamNameRef, _ := ada2Team.Name(ctx)
	if got, _ := ada2TeamNameRef.Snapshot(ctx); got != "Platform" {
		t.Fatalf("aliasing failed: got %q", got)
	}
	newLen, err := sdk.AddTag(ctx, sharedTeam, sdk.Str("bridge3"))
	if err != nil || newLen != 2 {
		t.Fatalf("AddTag: %d, %v", newLen, err)
	}
	ada2Tags, _ := ada2Team.Tags(ctx)
	snapTags, err := ada2Tags.Snapshot(ctx)
	if err != nil || len(snapTags) != 2 || snapTags[0] != "v1" || snapTags[1] != "bridge3" {
		t.Fatalf("tags snapshot: %v, %v", snapTags, err)
	}

	// S3: *ListRef & *MapRef (comma-ok missing vs present null)
	tags, err := sharedTeam.Tags(ctx)
	if err != nil {
		t.Fatalf("Tags: %v", err)
	}
	if err := tags.Push(ctx, sdk.Str("extra")); err != nil {
		t.Fatalf("Push: %v", err)
	}
	if n, err := tags.Len(ctx); err != nil || n != 3 {
		t.Fatalf("Len: %d, %v", n, err)
	}
	el2, err := tags.Get(ctx, 2)
	if err != nil {
		t.Fatalf("Get(2): %v", err)
	}
	if s, _ := el2.Snapshot(ctx); s != "extra" {
		t.Fatalf("Get(2) = %q", s)
	}
	if err := tags.Set(ctx, 1, sdk.Str("updated")); err != nil {
		t.Fatalf("Set(1): %v", err)
	}
	if err := tags.Insert(ctx, 0, sdk.Str("first")); err != nil {
		t.Fatalf("Insert(0): %v", err)
	}
	popped, ok, err := tags.Pop(ctx)
	if err != nil || !ok {
		t.Fatalf("Pop: %v, %v", ok, err)
	}
	if s, _ := popped.Snapshot(ctx); s != "extra" {
		t.Fatalf("Pop = %q", s)
	}
	rem, err := tags.Remove(ctx, 0)
	if err != nil {
		t.Fatalf("Remove(0): %v", err)
	}
	if s, _ := rem.Snapshot(ctx); s != "first" {
		t.Fatalf("Remove(0) = %q", s)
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
	rosterSnap, err := roster.Snapshot(ctx)
	if err != nil || len(rosterSnap) != 2 {
		t.Fatalf("roster.Snapshot: %v, %v", rosterSnap, err)
	}
	if err := roster.Clear(ctx); err != nil {
		t.Fatalf("roster.Clear: %v", err)
	}

	// S4: Unions, type-assertion narrowing + mutation, optional clear with nil
	pro, err := sdk.NewProPlanRef(ctx, 10, nil)
	if err != nil {
		t.Fatalf("NewProPlanRef: %v", err)
	}
	defer pro.Close()
	if c, err := pro.Coupon(ctx); err != nil || c != nil {
		t.Fatalf("initial coupon: %v, %v", c, err)
	}
	if err := pro.SetCoupon(ctx, sdk.Str("LAUNCH")); err != nil {
		t.Fatalf("SetCoupon: %v", err)
	}
	if c, err := pro.Coupon(ctx); err != nil || c == nil {
		t.Fatalf("coupon after set: %v, %v", c, err)
	} else if s, _ := c.Snapshot(ctx); s != "LAUNCH" {
		t.Fatalf("coupon value = %q", s)
	}
	if err := pro.SetCoupon(ctx, nil); err != nil {
		t.Fatalf("clear coupon: %v", err)
	}
	if c, err := pro.Coupon(ctx); err != nil || c != nil {
		t.Fatalf("coupon after clear: %v, %v", c, err)
	}

	acct, err := sdk.NewAccountRef(ctx, ada2, sdk.BillingInputNewProPlan(pro))
	if err != nil {
		t.Fatalf("NewAccountRef: %v", err)
	}
	defer acct.Close()
	billing, err := acct.Billing(ctx)
	if err != nil {
		t.Fatalf("acct.Billing: %v", err)
	}
	plan, ok := billing.(*sdk.ProPlanRef)
	if !ok || plan != pro {
		t.Fatalf("expected *ProPlanRef == pro, got %T", billing)
	}
	if err := plan.SetSeats(ctx, 25); err != nil {
		t.Fatalf("SetSeats: %v", err)
	}
	if seats, _ := pro.Seats(ctx); seats != 25 {
		t.Fatalf("pro.Seats = %d", seats)
	}
	if err := acct.SetBilling(ctx, sdk.BillingInputNewFreePlan(sdk.FreePlan{MaxTeams: 3})); err != nil {
		t.Fatalf("SetBilling(FreePlan): %v", err)
	}
	billing2, err := acct.Billing(ctx)
	if err != nil {
		t.Fatalf("acct.Billing 2: %v", err)
	}
	free, ok := billing2.(*sdk.FreePlanRef)
	if !ok {
		t.Fatalf("expected *FreePlanRef, got %T", billing2)
	}
	if mt, _ := free.MaxTeams(ctx); mt != 3 {
		t.Fatalf("free.MaxTeams = %d", mt)
	}

	// S5: Cyclic graphs, cycle-safe Repr, ErrCycle on Snapshot
	a, _ := sdk.NewTeamRef(ctx, sdk.Str("A"), sdk.Strings(), nil)
	bTeam, _ := sdk.NewTeamRef(ctx, sdk.Str("B"), sdk.Strings(), nil)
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
	if _, err := a.Snapshot(ctx); !errors.Is(err, sdk.ErrCycle) {
		t.Fatalf("expected ErrCycle, got %v", err)
	}

	// S6: Identity + WeakRef Downgrade/Upgrade + GC
	entry, err := sdk.NewCacheEntryRef(ctx, sdk.Str("k1"), 0)
	if err != nil {
		t.Fatalf("NewCacheEntryRef: %v", err)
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

	// S7: Plain Go callback receiving live *ProgressRef and mutating it mid-call
	prog, err := sdk.NewProgressRef(ctx, 0, sdk.Str("init"))
	if err != nil {
		t.Fatalf("NewProgressRef: %v", err)
	}
	defer prog.Close()
	var seenStep int64
	var seenLabel string
	finalLabelRef, err := sdk.ProcessSteps(ctx, prog, func(cbCtx context.Context, p *sdk.ProgressRef) {
		if p != prog {
			t.Errorf("callback p != prog")
		}
		seenStep, _ = p.Step(cbCtx)
		lbl, _ := p.Label(cbCtx)
		seenLabel, _ = lbl.Snapshot(cbCtx)
		_ = p.SetLabel(cbCtx, sdk.Str("annotated-by-go"))
	})
	if err != nil {
		t.Fatalf("ProcessSteps: %v", err)
	}
	defer finalLabelRef.Close()
	if seenStep != 1 || seenLabel != "fetch" {
		t.Fatalf("callback saw step=%d label=%q", seenStep, seenLabel)
	}
	if s, _ := finalLabelRef.Snapshot(ctx); s != "annotated-by-go" {
		t.Fatalf("finalLabel = %q", s)
	}
	if step, _ := prog.Step(ctx); step != 2 {
		t.Fatalf("prog.Step = %d", step)
	}

	// S8: Closures + *CounterRef.Inc + *FutureRef.Await
	counter, err := sdk.NewCounterRef(ctx, 10)
	if err != nil {
		t.Fatalf("NewCounterRef: %v", err)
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

	fut, err := sdk.MakeAsyncTeam(ctx, sdk.Str("AsyncTeam"))
	if err != nil {
		t.Fatalf("MakeAsyncTeam: %v", err)
	}
	defer fut.Close()
	asyncTeam, err := fut.Await(ctx)
	if err != nil {
		t.Fatalf("fut.Await: %v", err)
	}
	defer asyncTeam.Close()
	asyncName, _ := asyncTeam.Name(ctx)
	if s, _ := asyncName.Snapshot(ctx); s != "AsyncTeam" {
		t.Fatalf("asyncTeam.Name = %q", s)
	}

	// S9: *BytesRef ReadAt / WriteAt / Snapshot
	doc, err := sdk.NewDocumentRef(ctx, sdk.Str("report.pdf"), sdk.Bytes(make([]byte, 4096)))
	if err != nil {
		t.Fatalf("NewDocumentRef: %v", err)
	}
	defer doc.Close()
	echoedDoc, err := sdk.EchoDoc(ctx, doc)
	if err != nil || echoedDoc != doc {
		t.Fatalf("EchoDoc: %v", err)
	}
	payload, err := doc.Payload(ctx)
	if err != nil {
		t.Fatalf("doc.Payload: %v", err)
	}
	if n, _ := payload.Len(ctx); n != 4096 {
		t.Fatalf("payload.Len = %d", n)
	}
	if err := payload.WriteAt(ctx, 100, []byte("HELLO")); err != nil {
		t.Fatalf("WriteAt: %v", err)
	}
	chunk, err := payload.ReadAt(ctx, 100, 5)
	if err != nil || !bytes.Equal(chunk, []byte("HELLO")) {
		t.Fatalf("ReadAt: %q, %v", chunk, err)
	}
	snapBytes, err := payload.Snapshot(ctx)
	if err != nil || len(snapBytes) != 4096 || !bytes.Equal(snapBytes[100:105], []byte("HELLO")) {
		t.Fatalf("payload.Snapshot mismatch: len=%d err=%v", len(snapBytes), err)
	}

	// S10: Thrown *InvalidAgeRef via *ThrownError[*InvalidAgeRef] + *BamlError + ErrIndexOutOfBounds
	_, err = sdk.SetAdultAge(ctx, ada2, 12)
	if err == nil {
		t.Fatalf("expected InvalidAge error")
	}
	var thrown *sdk.ThrownError[*sdk.InvalidAgeRef]
	if !errors.As(err, &thrown) {
		t.Fatalf("expected *ThrownError[*InvalidAgeRef], got %T: %v", err, err)
	}
	if age, _ := thrown.Value.Age(ctx); age != 12 {
		t.Fatalf("thrown.Value.Age = %d", age)
	}
	reasonRef, _ := thrown.Value.Reason(ctx)
	if reason, _ := reasonRef.Snapshot(ctx); reason != "must be >= 18" {
		t.Fatalf("thrown.Value.Reason = %q", reason)
	}
	var bamlErr *baml_go.BamlError
	if !errors.As(err, &bamlErr) {
		t.Fatalf("expected *ThrownError to also unwrap to *baml_go.BamlError")
	}
	if _, err := tags.Get(ctx, 999); !errors.Is(err, sdk.ErrIndexOutOfBounds) {
		t.Fatalf("expected ErrIndexOutOfBounds, got %v", err)
	}

	// StringRef (small + long), BigIntRef, Tuple2Ref
	smallS, err := sdk.EchoString(ctx, sdk.Str("hi"))
	if err != nil {
		t.Fatalf("EchoString small: %v", err)
	}
	defer smallS.Close()
	if s, _ := smallS.Snapshot(ctx); s != "hi" {
		t.Fatalf("smallS = %q", s)
	}
	longIn := strings.Repeat("a", 200)
	longS, err := sdk.EchoString(ctx, sdk.Str(longIn))
	if err != nil {
		t.Fatalf("EchoString long: %v", err)
	}
	defer longS.Close()
	if n, _ := longS.Len(ctx); n != 200 {
		t.Fatalf("longS.Len = %d", n)
	}
	if echoedLong, err := sdk.EchoString(ctx, longS); err != nil || echoedLong != longS {
		t.Fatalf("EchoString(longS) identity failed: %v", err)
	}

	bigIn, _ := new(big.Int).SetString("123456789012345678901234567890", 10)
	bigRef, err := sdk.EchoBigint(ctx, sdk.BigIntArg(bigIn))
	if err != nil {
		t.Fatalf("EchoBigint: %v", err)
	}
	defer bigRef.Close()
	if bigOut, err := bigRef.Snapshot(ctx); err != nil || bigOut.Cmp(bigIn) != 0 {
		t.Fatalf("bigRef.Snapshot = %v, %v", bigOut, err)
	}
	if echoedBig, err := sdk.EchoBigint(ctx, bigRef); err != nil || echoedBig != bigRef {
		t.Fatalf("EchoBigint(bigRef) identity failed: %v", err)
	}

	pair, err := sdk.MakePair(ctx, 42, sdk.Str("answer"))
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
	if i1, err := pair.Item1(ctx); err != nil {
		t.Fatalf("pair.Item1: %v", err)
	} else if s, _ := i1.Snapshot(ctx); s != "answer" {
		t.Fatalf("pair.Item1 = %q", s)
	}
	if s0, s1, err := pair.Snapshot(ctx); err != nil || s0 != 42 || s1 != "answer" {
		t.Fatalf("pair.Snapshot = (%d, %q), %v", s0, s1, err)
	}

	// Stale handle (rc == 5 -> ErrStaleHandle)
	stale, err := sdk.NewTeamRef(ctx, sdk.Str("Stale"), sdk.Strings(), nil)
	if err != nil {
		t.Fatalf("NewTeamRef stale: %v", err)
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
	tLeak, err := sdk.NewTeamRef(ctx, sdk.Str("LeakCheck"), sdk.Strings("ok"), nil)
	if err != nil {
		t.Fatalf("NewTeamRef leak: %v", err)
	}
	beforeCounts := readHandleCounts(t)
	for i := 0; i < 1000; i++ {
		got, err := sdk.RenameTeam(ctx, tLeak, sdk.Str("LeakCheck"))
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
        "module baml.local/bridge3\n\ngo 1.25.0\n\nrequire (\n\
         \tgithub.com/ebitengine/purego v0.11.3\n\
         \tgoogle.golang.org/protobuf v1.36.6\n)\n",
    )
    .unwrap();
    let sdk = fs::canonicalize(GO_SDK).expect("sdks/go/baml_go");
    let mut sum = fs::read_to_string(sdk.join("go.sum")).unwrap();
    sum.push_str(&fs::read_to_string(sdk.join("bamllib/go.sum")).unwrap());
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

#[test]
fn bridge3_go_generics_and_interfaces_e2e() {
    let Some(go) = find_go_binary() else {
        eprintln!("skipping bridge3_go_generics_and_interfaces_e2e: Go >= 1.25 not found");
        return;
    };

    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    fs::create_dir_all(root.join("baml_src")).unwrap();
    fs::write(
        root.join("baml.toml"),
        r#"[package]
name = "bridge3_go_gi"
version = "0.1.0"

[bridge.go]
language = "go"
backend = "native"
naming_convention = "language"
sdk_import_path = "baml.local/bridge3gi/baml_sdk"
destination = "gen"
"#,
    )
    .unwrap();
    fs::write(
        root.join("baml_src/main.baml"),
        r#"
class Box<T> {
  value: T
  tag: string
}

class Team {
  name: string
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

function make_int_box(v: int) -> Box<int> {
  Box { value: v, tag: "int" }
}

function unbox_int(b: Box<int>) -> int {
  b.value
}

function make_team_box(t: Team) -> Box<Team> {
  Box { value: t, tag: "team" }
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

    let mod_dir = root.join("gen");
    fs::write(
        mod_dir.join("go.mod"),
        "module baml.local/bridge3gi\n\ngo 1.25.0\n\nrequire (\n\
         \tgithub.com/ebitengine/purego v0.11.3\n\
         \tgoogle.golang.org/protobuf v1.36.6\n)\n",
    )
    .unwrap();
    let sdk = fs::canonicalize(GO_SDK).expect("sdks/go/baml_go");
    let mut sum = fs::read_to_string(sdk.join("go.sum")).unwrap();
    sum.push_str(&fs::read_to_string(sdk.join("bamllib/go.sum")).unwrap());
    fs::write(mod_dir.join("go.sum"), sum).unwrap();
    fs::write(
        mod_dir.join("bridge3_gi_test.go"),
        r#"package bridge3gitest

import (
	"context"
	"testing"

	sdk "baml.local/bridge3gi/baml_sdk"
)

func TestBridge3GoGenericsAndInterfaces(t *testing.T) {
	ctx := context.Background()

	// 1. Generic *BoxRef[int64, int64, int64] from BAML & host allocation via alloc_typed
	bInt, err := sdk.MakeIntBox(ctx, 42)
	if err != nil {
		t.Fatalf("MakeIntBox: %v", err)
	}
	defer bInt.Close()
	if v, err := bInt.Value(ctx); err != nil || v != 42 {
		t.Fatalf("bInt.Value: %v, %v", v, err)
	}
	tagRef, err := bInt.Tag(ctx)
	if err != nil {
		t.Fatalf("bInt.Tag: %v", err)
	}
	if s, err := tagRef.Snapshot(ctx); err != nil || s != "int" {
		t.Fatalf("bInt.Tag.Snapshot: %q, %v", s, err)
	}
	if err := bInt.SetValue(ctx, 99); err != nil {
		t.Fatalf("bInt.SetValue: %v", err)
	}
	if v, err := sdk.UnboxInt(ctx, bInt); err != nil || v != 99 {
		t.Fatalf("UnboxInt: %v, %v", v, err)
	}

	bHost, err := sdk.NewBoxRef(ctx, sdk.IntOps(), 7, sdk.Str("host"))
	if err != nil {
		t.Fatalf("NewBoxRef[int64]: %v", err)
	}
	defer bHost.Close()
	if v, err := sdk.UnboxInt(ctx, bHost); err != nil || v != 7 {
		t.Fatalf("UnboxInt(bHost): %v, %v", v, err)
	}
	bFromVal, err := sdk.BoxRefFromValue(ctx, sdk.IntOps(), sdk.Box[int64]{Value: 123, Tag: "val"})
	if err != nil {
		t.Fatalf("BoxRefFromValue: %v", err)
	}
	defer bFromVal.Close()
	if v, err := sdk.UnboxInt(ctx, bFromVal); err != nil || v != 123 {
		t.Fatalf("UnboxInt(bFromVal): %v, %v", v, err)
	}
	snap, err := bHost.Snapshot(ctx)
	if err != nil || snap.Value != 7 || snap.Tag != "host" {
		t.Fatalf("bHost.Snapshot: %+v, %v", snap, err)
	}

	// Generic *BoxRef[*TeamRef, TeamInput, Team] with live aliasing
	team, err := sdk.NewTeamRef(ctx, sdk.Str("Core"))
	if err != nil {
		t.Fatalf("NewTeamRef: %v", err)
	}
	defer team.Close()
	bTeam, err := sdk.MakeTeamBox(ctx, team)
	if err != nil {
		t.Fatalf("MakeTeamBox: %v", err)
	}
	defer bTeam.Close()
	innerTeam, err := bTeam.Value(ctx)
	if err != nil || innerTeam != team || !innerTeam.Equal(team) {
		t.Fatalf("bTeam.Value aliasing failed: %v, %v", innerTeam, err)
	}
	if err := innerTeam.SetName(ctx, sdk.Str("Platform")); err != nil {
		t.Fatalf("innerTeam.SetName: %v", err)
	}
	teamNameRef, err := team.Name(ctx)
	if err != nil {
		t.Fatalf("team.Name: %v", err)
	}
	if s, err := teamNameRef.Snapshot(ctx); err != nil || s != "Platform" {
		t.Fatalf("team.Name.Snapshot: %q, %v", s, err)
	}
	bTeamHost, err := sdk.BoxOf(sdk.TeamRefOps()).New(ctx, team, sdk.Str("host-team"))
	if err != nil {
		t.Fatalf("NewBoxRef[*TeamRef]: %v", err)
	}
	defer bTeamHost.Close()
	if v, err := bTeamHost.Value(ctx); err != nil || v != team {
		t.Fatalf("bTeamHost.Value: %v, %v", v, err)
	}

	// 2. Interface *NamedRef across Person (slot 0) and Company (slot 1)
	p, err := sdk.NewPersonRef(ctx, sdk.Str("Alice"), 30)
	if err != nil {
		t.Fatalf("NewPersonRef: %v", err)
	}
	defer p.Close()
	c, err := sdk.NewCompanyRef(ctx, 7, sdk.Str("Acme"))
	if err != nil {
		t.Fatalf("NewCompanyRef: %v", err)
	}
	defer c.Close()
	np, err := sdk.AsNamedPerson(ctx, p)
	if err != nil {
		t.Fatalf("AsNamedPerson: %v", err)
	}
	nc, err := sdk.AsNamedCompany(ctx, c)
	if err != nil {
		t.Fatalf("AsNamedCompany: %v", err)
	}

	npNameRef, err := np.Name(ctx)
	if err != nil {
		t.Fatalf("np.Name: %v", err)
	}
	if s, err := npNameRef.Snapshot(ctx); err != nil || s != "Alice" {
		t.Fatalf("np.Name: %q, %v", s, err)
	}
	ncNameRef, err := nc.Name(ctx)
	if err != nil {
		t.Fatalf("nc.Name: %v", err)
	}
	if s, err := ncNameRef.Snapshot(ctx); err != nil || s != "Acme" {
		t.Fatalf("nc.Name: %q, %v", s, err)
	}

	// Live mutation through *NamedRef updates concrete handle in place!
	if err := np.SetName(ctx, sdk.Str("Alicia")); err != nil {
		t.Fatalf("np.SetName: %v", err)
	}
	if err := nc.SetName(ctx, sdk.Str("Boundary")); err != nil {
		t.Fatalf("nc.SetName: %v", err)
	}
	pNameRef, _ := p.Name(ctx)
	if s, _ := pNameRef.Snapshot(ctx); s != "Alicia" {
		t.Fatalf("p.Name after np.SetName: %q", s)
	}
	cNameRef, _ := c.Name(ctx)
	if s, _ := cNameRef.Snapshot(ctx); s != "Boundary" {
		t.Fatalf("c.Name after nc.SetName: %q", s)
	}

	// Dynamic interface method dispatch on *NamedRef AND passing *NamedRef / *PersonRef to BAML
	npLbl, err := np.Label(ctx)
	if err != nil {
		t.Fatalf("np.Label: %v", err)
	}
	if s, _ := npLbl.Snapshot(ctx); s != "person:Alicia" {
		t.Fatalf("np.Label: %q", s)
	}
	ncLbl, err := nc.Label(ctx)
	if err != nil {
		t.Fatalf("nc.Label: %v", err)
	}
	if s, _ := ncLbl.Snapshot(ctx); s != "company:Boundary" {
		t.Fatalf("nc.Label: %q", s)
	}
	if r, err := sdk.ReadNamedLabel(ctx, np); err != nil {
		t.Fatalf("ReadNamedLabel(np): %v", err)
	} else if s, _ := r.Snapshot(ctx); s != "person:Alicia" {
		t.Fatalf("ReadNamedLabel(np): %q", s)
	}
	if r, err := sdk.ReadNamedLabel(ctx, nc); err != nil {
		t.Fatalf("ReadNamedLabel(nc): %v", err)
	} else if s, _ := r.Snapshot(ctx); s != "company:Boundary" {
		t.Fatalf("ReadNamedLabel(nc): %q", s)
	}
	if r, err := sdk.ReadNamedLabel(ctx, p); err != nil {
		t.Fatalf("ReadNamedLabel(p): %v", err)
	} else if s, _ := r.Snapshot(ctx); s != "person:Alicia" {
		t.Fatalf("ReadNamedLabel(p): %q", s)
	}

	// Checked downcast back to concrete handle
	dp, ok, err := np.AsPerson(ctx)
	if err != nil || !ok || dp != p {
		t.Fatalf("np.AsPerson: dp=%v ok=%v err=%v", dp, ok, err)
	}
	if _, ok, err := np.AsCompany(ctx); err != nil || ok {
		t.Fatalf("np.AsCompany expected false, got ok=%v err=%v", ok, err)
	}
	dc, ok, err := nc.AsCompany(ctx)
	if err != nil || !ok || dc != c {
		t.Fatalf("nc.AsCompany: dc=%v ok=%v err=%v", dc, ok, err)
	}
}
"#,
    )
    .unwrap();

    // 1. go vet ./...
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
