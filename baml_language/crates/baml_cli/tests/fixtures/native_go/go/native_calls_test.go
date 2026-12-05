package sdk_test

// The Go native back end end to end (see ../baml_src/calls.baml): run by
// baml_cli's native_go_e2e test against a library packed from that project,
// with the pure-Go loader, with cgo, and under the race detector.

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"reflect"
	"runtime"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	baml_sdk "baml.local/sdk/baml_sdk"
	"baml.local/sdk/baml_sdk/baml"
	"baml.local/sdk/baml_sdk/native"
	baml_go "github.com/boundaryml/baml-go"
	"github.com/boundaryml/baml-go/bamllib"
)

func bamlError(t *testing.T, err error) *baml_go.BamlError {
	t.Helper()
	var failure *baml_go.BamlError
	if !errors.As(err, &failure) {
		t.Fatalf("error %v (%T) is not a *baml_go.BamlError", err, err)
	}
	return failure
}

// waitFor polls cond (running BAML collections in between) until it holds.
func waitFor(t *testing.T, what string, cond func() bool) {
	t.Helper()
	deadline := time.Now().Add(10 * time.Second)
	for !cond() {
		if time.Now().After(deadline) {
			t.Fatalf("timed out waiting for %s", what)
		}
		if _, err := baml_sdk.Churn(context.Background(), 20000); err != nil {
			t.Fatal(err)
		}
		runtime.GC()
		time.Sleep(10 * time.Millisecond)
	}
}

func lib(t *testing.T) *bamllib.Library {
	t.Helper()
	if _, err := baml_sdk.EchoInt(context.Background(), 1); err != nil {
		t.Fatal(err)
	}
	return native.Program.Library()
}

// ---------------------------------------------------------------- callbacks

func TestCallbackPrimitive(t *testing.T) {
	ctx := context.Background()
	got, err := baml_sdk.Apply(ctx, func(_ context.Context, x int64) int64 { return x * 2 }, 21)
	if err != nil || got != 42 {
		t.Fatalf("Apply = %d, %v", got, err)
	}
	got, err = baml_sdk.ApplyTwice(ctx, func(_ context.Context, x int64) int64 { return x + 1 }, 1)
	if err != nil || got != 3 {
		t.Fatalf("ApplyTwice = %d, %v", got, err)
	}
}

func TestCallbackStructuredValues(t *testing.T) {
	ctx := context.Background()
	name, err := baml_sdk.ApplyPerson(ctx, func(_ context.Context, p baml_sdk.Person) baml_sdk.Person {
		p.Name = strings.ToUpper(p.Name)
		p.Age++
		return p
	}, baml_sdk.Person{Name: "ada", Age: 36})
	if err != nil || name != "ADA" {
		t.Fatalf("ApplyPerson = %q, %v", name, err)
	}
	mood, err := baml_sdk.ApplyMood(ctx, func(_ context.Context, m baml_sdk.Mood) baml_sdk.Mood {
		if m == baml_sdk.MoodHappy {
			return baml_sdk.MoodSad
		}
		return baml_sdk.MoodHappy
	}, baml_sdk.MoodHappy)
	if err != nil || mood != baml_sdk.MoodSad {
		t.Fatalf("ApplyMood = %v, %v", mood, err)
	}
	xs, err := baml_sdk.ApplyList(ctx, func(_ context.Context, xs []int64) []int64 { return append(xs, 9) }, []int64{1, 2})
	if err != nil || !reflect.DeepEqual(xs, []int64{1, 2, 9}) {
		t.Fatalf("ApplyList = %v, %v", xs, err)
	}
	u, err := baml_sdk.ApplyUnion(ctx, func(_ context.Context, x int64) baml_sdk.StringOrInt {
		if x > 0 {
			return baml_sdk.NewStringOrIntFromString("positive")
		}
		return baml_sdk.NewStringOrIntFromInt(x)
	}, 5)
	if s, ok := u.AsString(); err != nil || !ok || s != "positive" {
		t.Fatalf("ApplyUnion(5) = %#v, %v", u, err)
	}
	u, err = baml_sdk.ApplyUnion(ctx, func(_ context.Context, x int64) baml_sdk.StringOrInt {
		return baml_sdk.NewStringOrIntFromInt(x)
	}, -3)
	if i, ok := u.AsInt(); err != nil || !ok || i != -3 {
		t.Fatalf("ApplyUnion(-3) = %#v, %v", u, err)
	}
	var seen atomic.Int64
	n, err := baml_sdk.ApplyVoid(ctx, func(_ context.Context, x int64) { seen.Store(x) }, 7)
	if err != nil || n != 7 || seen.Load() != 7 {
		t.Fatalf("ApplyVoid = %d, %v, seen %d", n, err, seen.Load())
	}
}

func TestCallbackGetsTheCallsContext(t *testing.T) {
	type key struct{}
	ctx := context.WithValue(context.Background(), key{}, "mine")
	got, err := baml_sdk.Apply(ctx, func(inner context.Context, x int64) int64 {
		if inner.Value(key{}) != "mine" {
			return -1
		}
		return x
	}, 4)
	if err != nil || got != 4 {
		t.Fatalf("callback context: %d, %v", got, err)
	}
}

func TestCallbackInSpawnedTaskAndAfterTheCallReturned(t *testing.T) {
	ctx := context.Background()
	got, err := baml_sdk.CallInTask(ctx, func(_ context.Context, x int64) int64 { return x + 100 }, 1)
	if err != nil || got != 101 {
		t.Fatalf("CallInTask = %d, %v", got, err)
	}
	done := make(chan int64, 1)
	got, err = baml_sdk.CallLater(ctx, func(_ context.Context, x int64) int64 {
		done <- x
		return x
	}, 20)
	if err != nil || got != 0 {
		t.Fatalf("CallLater = %d, %v", got, err)
	}
	select {
	case x := <-done:
		if x != 20 {
			t.Fatalf("late callback got %d", x)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("the callback of a task that outlived its call never ran")
	}
}

func TestReentrantCallbacks(t *testing.T) {
	ctx := context.Background()
	var depth func(context.Context, int64) int64
	depth = func(inner context.Context, n int64) int64 {
		if n == 0 {
			return 0
		}
		got, err := baml_sdk.Reenter(inner, depth, n-1)
		if err != nil {
			panic(err)
		}
		v, err := baml_sdk.EchoInt(inner, got+1)
		if err != nil {
			panic(err)
		}
		return v
	}
	got, err := baml_sdk.Reenter(ctx, depth, 30)
	if err != nil || got != 30 {
		t.Fatalf("re-entry 30 deep = %d, %v", got, err)
	}
}

func TestCallbackThrowsADeclaredValue(t *testing.T) {
	ctx := context.Background()
	got, err := baml_sdk.CallCatch(ctx, func(_ context.Context, x int64) (int64, error) {
		return 0, baml_go.Throw(baml_sdk.MyError{Code: x, Message: "bad"})
	}, 7)
	if err != nil || got != "caught 7" {
		t.Fatalf("CallCatch = %q, %v", got, err)
	}
	got, err = baml_sdk.CallCatch(ctx, func(_ context.Context, x int64) (int64, error) { return x, nil }, 3)
	if err != nil || got != "ok 3" {
		t.Fatalf("CallCatch ok = %q, %v", got, err)
	}
	_, err = baml_sdk.CallPropagate(ctx, func(_ context.Context, x int64) (int64, error) {
		return 0, baml_go.Throw(baml_sdk.MyError{Code: x, Message: "up"})
	}, 9)
	failure := bamlError(t, err)
	if failure.Kind != "error" || failure.ClassName != "user.MyError" ||
		!reflect.DeepEqual(failure.Value, map[string]any{"code": int64(9), "message": "up"}) {
		t.Fatalf("propagated throw = %#v", failure)
	}
}

func TestCallbackGoErrorIsAHostCallable(t *testing.T) {
	ctx := context.Background()
	got, err := baml_sdk.CallCatchHost(ctx, func(context.Context, int64) (int64, error) {
		return 0, errors.New("boom")
	}, 1)
	if err != nil || got != "caught Error: boom" {
		t.Fatalf("CallCatchHost = %q, %v", got, err)
	}
	_, err = baml_sdk.PassHostError(ctx, func(context.Context, int64) (int64, error) {
		return 0, &os.PathError{Op: "open", Path: "x", Err: os.ErrNotExist}
	}, 1)
	failure := bamlError(t, err)
	if failure.Kind != "error" || failure.ClassName != "baml.errors.HostCallable" {
		t.Fatalf("uncaught Go error = %#v", failure)
	}
	if value, ok := failure.Value.(map[string]any); !ok || value["class_name"] != "PathError" || value["language"] != "go" {
		t.Fatalf("HostCallable fields = %#v", failure.Value)
	}
}

func TestCallbackPanics(t *testing.T) {
	ctx := context.Background()
	// No throws clause: a panic is a HostCallable BAML code can catch.
	got, err := baml_sdk.CallOpen(ctx, func(context.Context, int64) int64 { panic("exploded") }, 1)
	if err != nil || got != "caught" {
		t.Fatalf("CallOpen = %q, %v", got, err)
	}
	// Uncaught: the call fails with it.
	_, err = baml_sdk.Apply(ctx, func(context.Context, int64) int64 { panic("exploded") }, 1)
	if failure := bamlError(t, err); failure.ClassName != "baml.errors.HostCallable" {
		t.Fatalf("uncaught panic = %#v", failure)
	}
	// runtime.Goexit ends only the callback's goroutine.
	_, err = baml_sdk.Apply(ctx, func(context.Context, int64) int64 {
		runtime.Goexit()
		return 0
	}, 1)
	if failure := bamlError(t, err); failure.ClassName != "baml.errors.HostCallable" {
		t.Fatalf("Goexit = %#v", failure)
	}
	// throws never: any failure breaks the contract.
	_, err = baml_sdk.ApplyNever(ctx, func(context.Context, int64) int64 { panic("never") }, 1)
	if failure := bamlError(t, err); failure.Kind != "panic" || failure.ClassName != "baml.panics.HostContractViolation" {
		t.Fatalf("throws never = %#v", failure)
	}
}

func TestNilCallbackIsRefusedBeforeTheCall(t *testing.T) {
	_, err := baml_sdk.Apply(context.Background(), nil, 1)
	if err == nil || !strings.Contains(err.Error(), `argument "f"`) || !strings.Contains(err.Error(), "host callable is nil") {
		t.Fatalf("nil callback = %v", err)
	}
}

func TestCancellationDuringACallback(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	started := make(chan struct{})
	release := make(chan struct{})
	done := make(chan error, 1)
	go func() {
		_, err := baml_sdk.Apply(ctx, func(context.Context, int64) int64 {
			close(started)
			<-release
			return 1
		}, 1)
		done <- err
	}()
	<-started
	cancel()
	select {
	case err := <-done:
		if !errors.Is(err, context.Canceled) {
			t.Fatalf("cancelled during a callback = %v", err)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("cancelling during a callback did not end the call")
	}
	close(release)
}

func TestDeadlineDuringACallbackStopsIt(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 100*time.Millisecond)
	defer cancel()
	stopped := make(chan error, 1)
	_, err := baml_sdk.Apply(ctx, func(inner context.Context, _ int64) int64 {
		<-inner.Done()
		stopped <- inner.Err()
		return 0
	}, 1)
	if err != ctx.Err() || !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("deadline during a callback = %v", err)
	}
	select {
	case err := <-stopped:
		if !errors.Is(err, context.DeadlineExceeded) {
			t.Fatalf("callback context ended with %v", err)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("the callback's context was not ended by the deadline")
	}
}

func TestHostFunctionsAreReleased(t *testing.T) {
	l := lib(t)
	before := l.HostFnCount()
	for i := 0; i < 50; i++ {
		if _, err := baml_sdk.Apply(context.Background(), func(_ context.Context, x int64) int64 { return x }, int64(i)); err != nil {
			t.Fatal(err)
		}
	}
	waitFor(t, "host functions to be released", func() bool { return l.HostFnCount() <= before })
}

// -------------------------------------------------------- function values

func TestFunctionValues(t *testing.T) {
	ctx := context.Background()
	add, err := baml_sdk.MakeAdder(ctx, 10)
	if err != nil {
		t.Fatal(err)
	}
	if got := add.Call(ctx, 5); got != 15 {
		t.Fatalf("add(5) = %d", got)
	}
	if got := add.Call(ctx, 7); got != 17 {
		t.Fatalf("add(7) = %d", got)
	}
	greet, err := baml_sdk.MakeGreeter(ctx, "hi")
	if err != nil {
		t.Fatal(err)
	}
	if got := greet.Call(ctx, "ada", 2); got != "hi ada;hi ada;" {
		t.Fatalf("greet = %q", got)
	}
	thrower, err := baml_sdk.MakeThrower(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := thrower.Call(ctx, 4); bamlError(t, err).ClassName != "user.MyError" {
		t.Fatalf("thrower = %v", err)
	}
	// A function value that calls back into Go.
	wrapped, err := baml_sdk.Wrap(ctx, func(_ context.Context, x int64) int64 { return x * 10 })
	if err != nil {
		t.Fatal(err)
	}
	if got := wrapped.Call(ctx, 3); got != 31 {
		t.Fatalf("wrapped(3) = %d", got)
	}
	// A function value passed back to BAML (as a Go function).
	got, err := baml_sdk.Apply(ctx, func(inner context.Context, x int64) int64 { return add.Call(inner, x) }, 1)
	if err != nil || got != 11 {
		t.Fatalf("Apply(add) = %d, %v", got, err)
	}
}

func TestFunctionValueWaitsAndIsCancelled(t *testing.T) {
	sleeper, err := baml_sdk.MakeSleeper(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if got, err := sleeper.Call(context.Background(), 10); err != nil || got != 10 {
		t.Fatalf("sleeper(10) = %d, %v", got, err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 50*time.Millisecond)
	defer cancel()
	start := time.Now()
	if _, err := sleeper.Call(ctx, 5000); err != ctx.Err() || !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("sleeper past its deadline = %v", err)
	}
	if elapsed := time.Since(start); elapsed > 2*time.Second {
		t.Fatalf("the deadline took %s", elapsed)
	}
}

func TestFunctionValueHandlesAreReleased(t *testing.T) {
	l := lib(t)
	before := l.HandleCount()
	for i := 0; i < 200; i++ {
		add, err := baml_sdk.MakeAdder(context.Background(), int64(i))
		if err != nil {
			t.Fatal(err)
		}
		if got := add.Call(context.Background(), 1); got != int64(i)+1 {
			t.Fatalf("add = %d", got)
		}
	}
	waitFor(t, "function value handles to be released", func() bool { return l.HandleCount() <= before })
}

// ------------------------------------------------------------------ methods

func TestMethods(t *testing.T) {
	ctx := context.Background()
	c, err := baml_sdk.CounterZero(ctx)
	if err != nil || c.N != 0 {
		t.Fatalf("CounterZero = %#v, %v", c, err)
	}
	c, err = c.Bump(ctx, 5)
	if err != nil || c.N != 5 {
		t.Fatalf("Bump = %#v, %v", c, err)
	}
	n, err := c.WaitAndRead(ctx, 5)
	if err != nil || n != 5 {
		t.Fatalf("WaitAndRead = %d, %v", n, err)
	}
	n, err = c.Apply(ctx, func(_ context.Context, x int64) int64 { return x * 3 })
	if err != nil || n != 15 {
		t.Fatalf("Counter.Apply = %d, %v", n, err)
	}
	short, cancel := context.WithTimeout(ctx, 30*time.Millisecond)
	defer cancel()
	if _, err := c.WaitAndRead(short, 5000); err != short.Err() {
		t.Fatalf("method deadline = %v", err)
	}
}

// ------------------------------------------------------------------- unions

func TestUnionsOfTwoListsNameTheirMember(t *testing.T) {
	ctx := context.Background()
	for _, tc := range []struct {
		value baml_sdk.StringListOrIntList
		kind  string
	}{
		{baml_sdk.NewStringListOrIntListFromIntList([]int64{1, 2}), "ints"},
		{baml_sdk.NewStringListOrIntListFromStringList([]string{"a"}), "strings"},
	} {
		kind, err := baml_sdk.ListKind(ctx, tc.value)
		if err != nil || kind != tc.kind {
			t.Fatalf("ListKind(%#v) = %q, %v", tc.value, kind, err)
		}
	}
	// An empty list is accepted under either member and comes back as the
	// member it was sent as. (Which arm BAML's own match takes for an empty
	// list is the compiled code's business: today it takes the first.)
	for _, tc := range []struct {
		value baml_sdk.StringListOrIntList
	}{
		{baml_sdk.NewStringListOrIntListFromIntList([]int64{})},
		{baml_sdk.NewStringListOrIntListFromStringList([]string{})},
	} {
		if _, err := baml_sdk.ListKind(ctx, tc.value); err != nil {
			t.Fatalf("ListKind(%#v): %v", tc.value, err)
		}
		back, err := baml_sdk.PickLists(ctx, tc.value)
		if err != nil || back.Kind() != tc.value.Kind() {
			t.Fatalf("PickLists(%#v) = %#v, %v", tc.value, back, err)
		}
	}
	got, err := baml_sdk.PickLists(ctx, baml_sdk.NewStringListOrIntListFromStringList([]string{"x"}))
	if s, ok := got.AsStringList(); err != nil || !ok || !reflect.DeepEqual(s, []string{"x"}) {
		t.Fatalf("PickLists = %#v, %v", got, err)
	}
	for _, tc := range []struct {
		value baml_sdk.StringToStringMapOrStringToIntMap
		kind  string
	}{
		{baml_sdk.NewStringToStringMapOrStringToIntMapFromStringToIntMap(map[string]int64{"a": 1}), "ints"},
		{baml_sdk.NewStringToStringMapOrStringToIntMapFromStringToStringMap(map[string]string{"a": "b"}), "strings"},
	} {
		kind, err := baml_sdk.MapKind(ctx, tc.value)
		if err != nil || kind != tc.kind {
			t.Fatalf("MapKind(%#v) = %q, %v", tc.value, kind, err)
		}
	}
}

// -------------------------------------------------------------- host values

func TestHostValues(t *testing.T) {
	ctx := context.Background()
	original := &struct{ name string }{"mine"}
	sent := baml_go.NewHostValue(original)
	back, err := baml_sdk.EchoHost(ctx, sent)
	if err != nil || back.Value() != any(original) || !back.Equal(sent) {
		t.Fatalf("EchoHost = %v, %v", back.Value(), err)
	}
	two, err := baml_sdk.TwiceHost(ctx, sent)
	if err != nil || len(two) != 2 || !two[0].Equal(sent) || !two[1].Equal(sent) {
		t.Fatalf("TwiceHost = %v, %v", two, err)
	}
	through, err := baml_sdk.HostThrough(ctx, func(_ context.Context, v baml_go.HostValue) baml_go.HostValue {
		if v.Value() != any(original) {
			panic("the callback did not get the host value")
		}
		return baml_go.NewHostValue("replaced")
	}, sent)
	if err != nil || through.Value() != "replaced" {
		t.Fatalf("HostThrough = %v, %v", through.Value(), err)
	}
	if _, err := baml_sdk.EchoHost(ctx, baml_go.HostValue{}); err == nil || !strings.Contains(err.Error(), "uninitialized BAML host value") {
		t.Fatalf("zero host value = %v", err)
	}
}

func TestHostValuesAreForgotten(t *testing.T) {
	l := lib(t)
	for i := 0; i < 100; i++ {
		if _, err := baml_sdk.EchoHost(context.Background(), baml_go.NewHostValue(i)); err != nil {
			t.Fatal(err)
		}
	}
	waitFor(t, "host values to be forgotten", func() bool { return l.HostValueCount() == 0 })
}

// --------------------------------------------------- deadlines and panics

func TestDeadlines(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 50*time.Millisecond)
	defer cancel()
	start := time.Now()
	_, err := baml_sdk.SleepMs(ctx, 5000)
	if err != ctx.Err() || !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("SleepMs past its deadline = %v", err)
	}
	if elapsed := time.Since(start); elapsed > 2*time.Second {
		t.Fatalf("the deadline took %s", elapsed)
	}
	// A WithOptions timeout bounds the call the same way.
	_, err = baml_sdk.SleepMs(context.Background(), 5000, baml_sdk.WithOptions(baml_sdk.BamlOptions{Timeout: 50 * time.Millisecond}))
	if !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("WithOptions timeout = %v", err)
	}
	// A call that ends before its deadline returns its value.
	got, err := baml_sdk.SleepMs(context.Background(), 1, baml_sdk.WithOptions(baml_sdk.BamlOptions{Timeout: 5 * time.Second}))
	if err != nil || got != 1 {
		t.Fatalf("SleepMs within its deadline = %d, %v", got, err)
	}
}

func TestPanicsHaveTheirClass(t *testing.T) {
	_, err := baml_sdk.Divide(context.Background(), 1, 0)
	failure := bamlError(t, err)
	if failure.Kind != "panic" || failure.ClassName != "baml.panics.DivisionByZero" {
		t.Fatalf("divide by zero = %#v", failure)
	}
	_, err = baml_sdk.ThrowMyError(context.Background(), 3)
	if failure := bamlError(t, err); failure.Kind != "error" || failure.ClassName != "user.MyError" {
		t.Fatalf("thrown = %#v", failure)
	}
}

// A BAML panic a callback gets from a nested call stays that panic.
func TestPanicFromANestedCallStaysAPanic(t *testing.T) {
	if os.Getenv("BAML_NATIVE_PANIC_PASSTHROUGH") != "1" {
		t.Skip("pending: the library takes a received panic (tag 13) back in a PANIC reply from its next tip")
	}
	_, err := baml_sdk.CallCatchHost(context.Background(), func(ctx context.Context, x int64) (int64, error) {
		return baml_sdk.Divide(ctx, x, 0)
	}, 1)
	if failure := bamlError(t, err); failure.Kind != "panic" || failure.ClassName != "baml.panics.DivisionByZero" {
		t.Fatalf("nested panic = %#v", failure)
	}
}

// A value thrown as another Go type breaks the callback's contract: a
// HostContractViolation panic with today's message.
func TestContractViolationsArePanics(t *testing.T) {
	_, err := baml_sdk.CallCatch(context.Background(), func(context.Context, int64) (int64, error) {
		return 0, baml_go.Throw("not a MyError")
	}, 1)
	failure := bamlError(t, err)
	if failure.Kind != "panic" || failure.ClassName != "baml.panics.HostContractViolation" || !strings.Contains(failure.Message, "threw a Go string") {
		t.Fatalf("mistyped throw = %#v", failure)
	}
}

// A callback result and a function value argument under string[] | int[]
// that only tag 16 can name (an empty list): accepted, as on today's Go back
// end.
func TestUnionsOfTwoListsInsideFunctionTypes(t *testing.T) {
	ctx := context.Background()
	for _, value := range []baml_sdk.StringListOrIntList{
		baml_sdk.NewStringListOrIntListFromStringList([]string{}),
		baml_sdk.NewStringListOrIntListFromIntList([]int64{}),
		baml_sdk.NewStringListOrIntListFromIntList([]int64{1, 2}),
	} {
		n, err := baml_sdk.ListsFromCallback(ctx, func(context.Context, int64) baml_sdk.StringListOrIntList { return value }, 1)
		if err != nil {
			t.Fatalf("ListsFromCallback(%#v) = %d, %v", value, n, err)
		}
	}
	reader, err := baml_sdk.MakeListsReader(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if got := reader.Call(ctx, baml_sdk.NewStringListOrIntListFromStringList([]string{"a"})); got != 101 {
		t.Fatalf("lists reader = %d", got)
	}
	reader.Call(ctx, baml_sdk.NewStringListOrIntListFromIntList([]int64{}))
}

// Empty containers the library sends under two list or two map members (a
// callback argument, a function value result) arrive as the member they
// are.
func TestEmptyContainersReachTheHostAsTheirMember(t *testing.T) {
	if os.Getenv("BAML_NATIVE_MEMBER_TO_HOST") != "1" {
		t.Skip("pending: the library sends tag 16 to the host from its next tip")
	}
	ctx := context.Background()
	for which, want := range []baml_sdk.StringListOrIntListKind{
		baml_sdk.NewStringListOrIntListFromStringList(nil).Kind(),
		baml_sdk.NewStringListOrIntListFromIntList(nil).Kind(),
	} {
		var got baml_sdk.StringListOrIntListKind
		if _, err := baml_sdk.ListsToCallback(ctx, func(_ context.Context, xs baml_sdk.StringListOrIntList) int64 {
			got = xs.Kind()
			return 0
		}, int64(which)); err != nil || got != want {
			t.Fatalf("lists to callback %d: %q, %v; want %q", which, got, err, want)
		}
	}
	for which, want := range []baml_sdk.StringToStringMapOrStringToIntMapKind{
		baml_sdk.NewStringToStringMapOrStringToIntMapFromStringToIntMap(nil).Kind(),
		baml_sdk.NewStringToStringMapOrStringToIntMapFromStringToStringMap(nil).Kind(),
	} {
		var got baml_sdk.StringToStringMapOrStringToIntMapKind
		if _, err := baml_sdk.MapsToCallback(ctx, func(_ context.Context, m baml_sdk.StringToStringMapOrStringToIntMap) int64 {
			got = m.Kind()
			return 0
		}, int64(which)); err != nil || got != want {
			t.Fatalf("maps to callback %d: %q, %v; want %q", which, got, err, want)
		}
	}
	maker, err := baml_sdk.MakeListsMaker(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if got := maker.Call(ctx, 0); got.Kind() != baml_sdk.NewStringListOrIntListFromStringList(nil).Kind() {
		t.Fatalf("lists maker(0) = %#v", got)
	}
	if got := maker.Call(ctx, 1); got.Kind() != baml_sdk.NewStringListOrIntListFromIntList(nil).Kind() {
		t.Fatalf("lists maker(1) = %#v", got)
	}
}

// ------------------------------------------------- failures nobody awaited

func TestUnhandledFailureEndsTheProcess(t *testing.T) {
	if os.Getenv("BAML_NATIVE_UNHANDLED_CHILD") == "1" {
		if _, err := baml_sdk.FailUnawaited(context.Background(), 7); err != nil {
			fmt.Println("call failed:", err)
			os.Exit(3)
		}
		for i := 0; i < 500; i++ {
			baml_sdk.Churn(context.Background(), 20000)
			time.Sleep(10 * time.Millisecond)
		}
		fmt.Println("no unhandled failure reported")
		os.Exit(0)
	}
	cmd := exec.Command(os.Args[0], "-test.run=^TestUnhandledFailureEndsTheProcess$")
	cmd.Env = append(os.Environ(), "BAML_NATIVE_UNHANDLED_CHILD=1")
	out, err := cmd.CombinedOutput()
	if err == nil || !strings.Contains(string(out), "user.MyError") {
		t.Fatalf("child: %v\n%s", err, out)
	}
}

// ------------------------------------------------------------------- stress

func TestManyCallbacksFromManyConcurrentCalls(t *testing.T) {
	l := lib(t)
	const calls, each = 200, 50
	var total atomic.Int64
	var wg sync.WaitGroup
	errs := make(chan error, calls)
	for i := 0; i < calls; i++ {
		wg.Add(1)
		go func(i int) {
			defer wg.Done()
			got, err := baml_sdk.CallMany(context.Background(), func(_ context.Context, x int64) int64 {
				total.Add(1)
				return x
			}, each)
			if err != nil {
				errs <- err
				return
			}
			if want := int64(each * (each - 1) / 2); got != want {
				errs <- fmt.Errorf("call %d: %d, want %d", i, got, want)
			}
		}(i)
	}
	wg.Wait()
	close(errs)
	for err := range errs {
		t.Error(err)
	}
	if total.Load() != calls*each {
		t.Fatalf("%d callbacks ran, want %d", total.Load(), calls*each)
	}
	waitFor(t, "host functions to be released", func() bool { return l.HostFnCount() == 0 })
}

func TestCancelledCallsLeaveNothingBehind(t *testing.T) {
	l := lib(t)
	var wg sync.WaitGroup
	for i := 0; i < 300; i++ {
		wg.Add(1)
		go func(i int) {
			defer wg.Done()
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			_, err := baml_sdk.Apply(ctx, func(_ context.Context, x int64) int64 {
				if i%3 == 0 {
					cancel()
					time.Sleep(time.Millisecond)
				}
				return x
			}, int64(i))
			if i%3 != 0 && err != nil {
				t.Errorf("call %d: %v", i, err)
			}
			if i%3 == 0 && err != nil && !errors.Is(err, context.Canceled) {
				t.Errorf("call %d cancelled: %v", i, err)
			}
		}(i)
	}
	wg.Wait()
	waitFor(t, "everything to be released", func() bool {
		return l.HostFnCount() == 0 && l.HostValueCount() == 0
	})
}

// ------------------------------------------------------------------ handles

func handleOf(t *testing.T, token baml.SpawnCancelToken) *bamllib.Handle {
	t.Helper()
	owner, ok := baml_go.NativeOpaqueInputOwner(token.BAMLInput())
	h, _ := owner.(*bamllib.Handle)
	if !ok || h == nil {
		t.Fatalf("token %#v holds no native handle", token)
	}
	return h
}

func TestHandles(t *testing.T) {
	ctx := context.Background()
	token, err := baml_sdk.NewToken(ctx)
	if err != nil {
		t.Fatal(err)
	}
	fired, err := baml_sdk.TokenFired(ctx, token)
	if err != nil || fired {
		t.Fatalf("TokenFired before = %v, %v", fired, err)
	}
	if _, err := baml_sdk.FireToken(ctx, token); err != nil {
		t.Fatal(err)
	}
	fired, err = baml_sdk.TokenFired(ctx, token)
	if err != nil || !fired {
		t.Fatalf("TokenFired after = %v, %v", fired, err)
	}
	many, err := baml_sdk.Tokens(ctx, 3)
	if err != nil || len(many) != 3 {
		t.Fatalf("Tokens = %v, %v", many, err)
	}
	if many[0].Equal(many[1]) || !many[0].Equal(many[0]) {
		t.Fatal("Equal does not tell two instances apart")
	}
	// A wrapper the library did not issue is refused before the call.
	if _, err := baml_sdk.TokenFired(ctx, baml.SpawnCancelToken{}); err == nil {
		t.Fatal("a zero token was accepted")
	}
}

func TestHandleReleasedWhileACallUsesIt(t *testing.T) {
	ctx := context.Background()
	token, err := baml_sdk.NewToken(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := baml_sdk.FireToken(ctx, token); err != nil {
		t.Fatal(err)
	}
	h := handleOf(t, token)
	done := make(chan error, 1)
	go func() {
		fired, err := baml_sdk.TokenFiredLater(ctx, token, 100)
		if err == nil && !fired {
			err = errors.New("the token was not fired")
		}
		done <- err
	}()
	time.Sleep(20 * time.Millisecond)
	h.Release() // waits for the call
	if err := <-done; err != nil {
		t.Fatalf("a handle released while a call uses it: %v", err)
	}
	if _, err := baml_sdk.TokenFired(ctx, token); err == nil {
		t.Fatal("a released handle was accepted")
	}
}

func TestHandlesInsideFunctionTypes(t *testing.T) {
	ctx := context.Background()
	token, err := baml_sdk.NewToken(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := baml_sdk.FireToken(ctx, token); err != nil {
		t.Fatal(err)
	}
	got, err := baml_sdk.TokenToCallback(ctx, func(inner context.Context, tok baml.SpawnCancelToken, x int64) int64 {
		fired, err := baml_sdk.TokenFired(inner, tok)
		if err != nil {
			panic(err)
		}
		if fired {
			return x + 1
		}
		return x
	}, token, 41)
	if err != nil || got != 42 {
		t.Fatalf("TokenToCallback = %d, %v", got, err)
	}
	fired, err := baml_sdk.TokenFromCallback(ctx, func(context.Context, int64) baml.SpawnCancelToken { return token }, 1)
	if err != nil || !fired {
		t.Fatalf("TokenFromCallback = %v, %v", fired, err)
	}
	reader, err := baml_sdk.MakeTokenReader(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if got := reader.Call(ctx, token, 5); got != 1005 {
		t.Fatalf("token reader = %d", got)
	}
	maker, err := baml_sdk.MakeTokenMaker(ctx)
	if err != nil {
		t.Fatal(err)
	}
	fresh := maker.Call(ctx, 1)
	if fired, err := baml_sdk.TokenFired(ctx, fresh); err != nil || fired {
		t.Fatalf("token from a function value = %v, %v", fired, err)
	}
}

func TestHandlesAreReleased(t *testing.T) {
	l := lib(t)
	before := l.HandleCount()
	for i := 0; i < 100; i++ {
		if _, err := baml_sdk.Tokens(context.Background(), 5); err != nil {
			t.Fatal(err)
		}
	}
	waitFor(t, "handles to be released", func() bool { return l.HandleCount() <= before })
}

// ------------------------------------------------------------ the counts

// Runs last (file order): after everything above, every count is back to
// zero once Go and BAML have collected: host functions, host values and
// handles Go holds, and the library's own handles, waiting host calls and
// calls in flight.
func TestEverythingReturnsToZero(t *testing.T) {
	l := lib(t)
	stats := func() map[string]any {
		var m map[string]any
		if err := json.Unmarshal(l.Stats(), &m); err != nil {
			t.Fatal(err)
		}
		return m
	}
	waitFor(t, "every count to return to zero", func() bool {
		s := stats()
		return l.HostFnCount() == 0 && l.HostValueCount() == 0 && l.HandleCount() == 0 &&
			s["handles"] == float64(0) && s["host_calls_waiting"] == float64(0) && s["calls_in_flight"] == float64(0)
	})
	t.Logf("host functions %d, host values %d, handles %d, library %v", l.HostFnCount(), l.HostValueCount(), l.HandleCount(), stats())
}
