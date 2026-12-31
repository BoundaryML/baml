package sdk_test

// The Go native back end end to end (see ../baml_src/calls.baml): run by
// baml_cli's native_go_e2e test against a library packed from that project,
// with the pure-Go loader, with cgo, and under the race detector. These tests
// also pass against the default back end (today's), generated from the same
// project; the ones that read native-only counters are in
// native_only_test.go.

import (
	"context"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"reflect"
	"runtime"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	baml_sdk "baml.local/sdk/baml_sdk"
	"baml.local/sdk/baml_sdk/baml"
	baml_go "baml.local/sdk/baml_sdk/baml_go"
	"baml.local/sdk/baml_sdk/baml_go/bamllib"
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
	ada, err := baml_sdk.NewPerson(ctx, "ada", 36)
	if err != nil {
		t.Fatal(err)
	}
	defer ada.Close()
	name, err := baml_sdk.ApplyPerson(ctx, func(inner context.Context, p *baml_sdk.Person) *baml_sdk.Person {
		n, _ := p.Name(inner)
		a, _ := p.Age(inner)
		_ = p.SetName(inner, strings.ToUpper(n))
		_ = p.SetAge(inner, a+1)
		return p
	}, ada)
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
	inList, err := baml_sdk.NewListRef[int64](ctx, 1, 2)
	if err != nil {
		t.Fatal(err)
	}
	defer inList.Close()
	xs, err := baml_sdk.ApplyList(ctx, func(inner context.Context, xs *bamllib.ListRef[int64]) *bamllib.ListRef[int64] {
		_ = xs.Push(inner, 9)
		return xs
	}, inList)
	if err != nil {
		t.Fatalf("ApplyList = %v, %v", xs, err)
	}
	xsSlice, err := xs.Slice(ctx, 0, 10)
	if err != nil || !reflect.DeepEqual(xsSlice, []int64{1, 2, 9}) {
		t.Fatalf("ApplyList slice = %v, %v", xsSlice, err)
	}
	u, err := baml_sdk.ApplyUnion(ctx, func(_ context.Context, x int64) baml_sdk.IntOrString {
		if x > 0 {
			return baml_sdk.NewIntOrStringFromString("positive")
		}
		return baml_sdk.NewIntOrStringFromInt(x)
	}, 5)
	if s, ok := u.(baml_sdk.IntOrStringString); err != nil || !ok || s.Value != "positive" {
		t.Fatalf("ApplyUnion(5) = %#v, %v", u, err)
	}
	u, err = baml_sdk.ApplyUnion(ctx, func(_ context.Context, x int64) baml_sdk.IntOrString {
		return baml_sdk.NewIntOrStringFromInt(x)
	}, -3)
	if i, ok := u.(baml_sdk.IntOrStringInt); err != nil || !ok || i.Value != -3 {
		t.Fatalf("ApplyUnion(-3) = %#v, %v", u, err)
	}
	var seen atomic.Int64
	n, err := baml_sdk.ApplyVoid(ctx, func(_ context.Context, x int64) { seen.Store(x) }, 7)
	if err != nil || n != 7 || seen.Load() != 7 {
		t.Fatalf("ApplyVoid = %d, %v, seen %d", n, err, seen.Load())
	}
}

// As with the default back end, a callback gets a context of its own: not
// the caller's (its values do not reach it), cancelled when the call ends
// early.
func TestCallbackGetsAContextOfItsOwn(t *testing.T) {
	type key struct{}
	ctx := context.WithValue(context.Background(), key{}, "mine")
	got, err := baml_sdk.Apply(ctx, func(inner context.Context, x int64) int64 {
		if inner == nil || inner.Value(key{}) != nil || inner.Err() != nil {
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
	got, err := baml_sdk.CallCatch(ctx, func(inner context.Context, x int64) (int64, error) {
		e, err := baml_sdk.NewMyError(inner, x, "bad")
		if err != nil {
			return 0, err
		}
		return 0, baml_go.Throw(e)
	}, 7)
	if err != nil || got != "caught 7" {
		t.Fatalf("CallCatch = %q, %v", got, err)
	}
	got, err = baml_sdk.CallCatch(ctx, func(_ context.Context, x int64) (int64, error) { return x, nil }, 3)
	if err != nil || got != "ok 3" {
		t.Fatalf("CallCatch ok = %q, %v", got, err)
	}
	_, err = baml_sdk.CallPropagate(ctx, func(inner context.Context, x int64) (int64, error) {
		e, err := baml_sdk.NewMyError(inner, x, "up")
		if err != nil {
			return 0, err
		}
		return 0, baml_go.Throw(e)
	}, 9)
	failure := bamlError(t, err)
	var thrown *baml_sdk.ThrownError[*baml_sdk.MyError]
	if failure.Kind != "error" || failure.ClassName != "user.MyError" || !errors.As(err, &thrown) {
		t.Fatalf("propagated throw = %#v", failure)
	}
	code, err1 := thrown.Value.Code(ctx)
	msg, err2 := thrown.Value.Message(ctx)
	if err1 != nil || err2 != nil || code != 9 || msg != "up" {
		t.Fatalf("propagated MyError fields = %d %q (%v, %v)", code, msg, err1, err2)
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
	var thrown *baml_sdk.ThrownError[*baml.ErrorsHostCallable]
	if !errors.As(err, &thrown) {
		t.Fatalf("expected *ThrownError[*baml.ErrorsHostCallable], got %T: %v", err, err)
	}
	cn, _ := thrown.Value.ClassName(ctx)
	lang, _ := thrown.Value.Language(ctx)
	if cn != "PathError" || lang != "go" {
		t.Fatalf("HostCallable fields = class_name=%q language=%q", cn, lang)
	}
}

// A callback whose throws clause admits two values and
// baml.errors.HostCallable: it returns, throws either value, or raises a Go
// error.
func TestCallbackThrowsValuesOrHostCallable(t *testing.T) {
	ctx := context.Background()
	got, err := baml_sdk.PassValuesOrHost(ctx, func(_ context.Context, k int64) (int64, error) {
		return k + 1, nil
	}, 4)
	if err != nil || got != 5 {
		t.Fatalf("PassValuesOrHost = %v, %v", got, err)
	}
	_, err = baml_sdk.PassValuesOrHost(ctx, func(inner context.Context, k int64) (int64, error) {
		oe, err := baml_sdk.NewOtherError(inner, k)
		if err != nil {
			return 0, err
		}
		return 0, baml_go.Throw(baml_sdk.NewMyErrorOrOtherErrorFromOtherError(oe))
	}, 6)
	if failure := bamlError(t, err); failure.ClassName != "user.OtherError" {
		t.Fatalf("thrown OtherError = %#v", failure)
	}
	_, err = baml_sdk.PassValuesOrHost(ctx, func(context.Context, int64) (int64, error) {
		return 0, errors.New("boom")
	}, 1)
	if failure := bamlError(t, err); failure.ClassName != "baml.errors.HostCallable" {
		t.Fatalf("raised Go error = %#v", failure)
	}
}

// An empty list inside a list of a four-member union names its member, as it
// does as a direct argument.
func TestEmptyListInsideAListOfAWideUnion(t *testing.T) {
	ctx := context.Background()
	emptyInts, err := baml_sdk.NewListRef[int64](ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer emptyInts.Close()
	strs, err := baml_sdk.NewListRef[string](ctx, "a")
	if err != nil {
		t.Fatal(err)
	}
	defer strs.Close()
	wide, err := baml_sdk.NewListRef[baml_sdk.BoolOrFloatOrIntListOrStringList](ctx,
		baml_sdk.NewBoolOrFloatOrIntListOrStringListFromIntList(emptyInts),
		baml_sdk.NewBoolOrFloatOrIntListOrStringListFromStringList(strs),
		baml_sdk.NewBoolOrFloatOrIntListOrStringListFromBool(true),
		baml_sdk.NewBoolOrFloatOrIntListOrStringListFromFloat(1.5),
	)
	if err != nil {
		t.Fatal(err)
	}
	defer wide.Close()
	got, err := baml_sdk.CountWide(ctx, wide)
	if err != nil || got != 4 {
		t.Fatalf("CountWide = %v, %v", got, err)
	}
}

func TestCallbackPanics(t *testing.T) {
	ctx := context.Background()
	// No throws clause: a panic is a HostCallable BAML code can catch.
	got, err := baml_sdk.CallOpen(ctx, func(context.Context, int64) int64 { panic("exploded") }, 1)
	if err != nil || got != "caught" {
		t.Fatalf("CallOpen = %q, %v", got, err)
	}
	// Uncaught: the call fails with it; a panic's class name is "Error".
	_, err = baml_sdk.Apply(ctx, func(context.Context, int64) int64 { panic("exploded") }, 1)
	if failure := bamlError(t, err); failure.ClassName != "baml.errors.HostCallable" {
		t.Fatalf("uncaught panic = %#v", failure)
	} else if hc, ok := failure.Value.(*baml.ErrorsHostCallable); !ok {
		t.Fatalf("panic value = %T", failure.Value)
	} else if cn, _ := hc.ClassName(ctx); cn != "Error" {
		t.Fatalf("panic class name = %q", cn)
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

// A nested call's cancellation that reaches a callback and passes through
// leaves the outer call as that panic (a WithOptions timeout ends the
// nested call with baml.panics.Cancelled), whatever the callback declares;
// a context's own deadline in the nested call is a Go error, which the
// callback raises as a HostCallable. Both as with the default back end.
func TestNestedCancellationThroughACallback(t *testing.T) {
	ctx := context.Background()
	nested := func(inner context.Context) error {
		_, err := baml_sdk.SleepMs(inner, 5000, baml_sdk.WithOptions(baml_sdk.BamlOptions{Timeout: 20 * time.Millisecond}))
		return err
	}
	_, err := baml_sdk.PassHostError(ctx, func(inner context.Context, _ int64) (int64, error) {
		return 0, nested(inner)
	}, 1)
	if failure := bamlError(t, err); failure.Kind != "panic" || failure.ClassName != "baml.panics.Cancelled" {
		t.Fatalf("returned nested cancellation = %#v", failure)
	}
	_, err = baml_sdk.ApplyNever(ctx, func(inner context.Context, _ int64) int64 {
		panic(nested(inner))
	}, 1)
	if failure := bamlError(t, err); failure.Kind != "panic" || failure.ClassName != "baml.panics.Cancelled" {
		t.Fatalf("nested cancellation under throws never = %#v", failure)
	}
	got, err := baml_sdk.CallCatchHost(ctx, func(inner context.Context, _ int64) (int64, error) {
		short, cancel := context.WithTimeout(inner, 20*time.Millisecond)
		defer cancel()
		_, err := baml_sdk.SleepMs(short, 5000)
		return 0, err
	}, 1)
	if err != nil || got != "caught Error: context deadline exceeded" {
		t.Fatalf("nested context deadline = %q, %v", got, err)
	}
}

// Process exit does not wait for callbacks that are still running, as with
// the default back end (in a child process).
func TestExitDoesNotWaitForCallbacks(t *testing.T) {
	if os.Getenv("BAML_NATIVE_EXIT_CHILD") == "1" {
		started := make(chan struct{})
		failed := make(chan error, 1)
		go func() {
			_, err := baml_sdk.Apply(context.Background(), func(context.Context, int64) int64 {
				close(started)
				select {} // never returns
			}, 1)
			failed <- err
		}()
		select {
		case <-started:
		case err := <-failed:
			// The call ended without calling back: say so instead of
			// waiting for a callback that never starts.
			fmt.Println("CALL ENDED:", err)
			return
		}
		fmt.Println("CALLBACK RUNNING")
		return // the test binary's main returns with the callback running
	}
	cmd := exec.Command(os.Args[0], "-test.run=^TestExitDoesNotWaitForCallbacks$")
	cmd.Env = append(os.Environ(), "BAML_NATIVE_EXIT_CHILD=1")
	start := time.Now()
	out, err := cmd.CombinedOutput()
	if err != nil || !strings.Contains(string(out), "CALLBACK RUNNING") {
		t.Fatalf("child: %v\n%s", err, out)
	}
	if elapsed := time.Since(start); elapsed > 10*time.Second {
		t.Fatalf("exit took %s with a callback running", elapsed)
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
		// The callback's own context is cancelled, as today.
		if !errors.Is(err, context.Canceled) {
			t.Fatalf("callback context ended with %v", err)
		}
	case <-time.After(5 * time.Second):
		t.Fatal("the callback's context was not ended by the deadline")
	}
}

func TestFunctionValues(t *testing.T) {
	ctx := context.Background()
	add, err := baml_sdk.MakeAdder(ctx, 10)
	if err != nil {
		t.Fatal(err)
	}
	if got, err := add(ctx, 5); err != nil || got != 15 {
		t.Fatalf("add(5) = %d, %v", got, err)
	}
	if got, err := add(ctx, 7); err != nil || got != 17 {
		t.Fatalf("add(7) = %d, %v", got, err)
	}
	greet, err := baml_sdk.MakeGreeter(ctx, "hi")
	if err != nil {
		t.Fatal(err)
	}
	if got, err := greet(ctx, "ada", 2); err != nil || got != "hi ada;hi ada;" {
		t.Fatalf("greet = %q, %v", got, err)
	}
	thrower, err := baml_sdk.MakeThrower(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := thrower(ctx, 4); bamlError(t, err).ClassName != "user.MyError" {
		t.Fatalf("thrower = %v", err)
	}
	// A function value that calls back into Go.
	wrapped, err := baml_sdk.Wrap(ctx, func(_ context.Context, x int64) int64 { return x * 10 })
	if err != nil {
		t.Fatal(err)
	}
	if got, err := wrapped(ctx, 3); err != nil || got != 31 {
		t.Fatalf("wrapped(3) = %d, %v", got, err)
	}
	// A function value passed back to BAML (as a Go function).
	got, err := baml_sdk.Apply(ctx, func(inner context.Context, x int64) int64 {
		v, err := add(inner, x)
		if err != nil {
			panic(err)
		}
		return v
	}, 1)
	if err != nil || got != 11 {
		t.Fatalf("Apply(add) = %d, %v", got, err)
	}
}

func TestFunctionValueWaitsAndIsCancelled(t *testing.T) {
	sleeper, err := baml_sdk.MakeSleeper(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	if got, err := sleeper(context.Background(), 10); err != nil || got != 10 {
		t.Fatalf("sleeper(10) = %d, %v", got, err)
	}
	ctx, cancel := context.WithTimeout(context.Background(), 50*time.Millisecond)
	defer cancel()
	start := time.Now()
	if _, err := sleeper(ctx, 5000); err != ctx.Err() || !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("sleeper past its deadline = %v", err)
	}
	if elapsed := time.Since(start); elapsed > 2*time.Second {
		t.Fatalf("the deadline took %s", elapsed)
	}
}

func TestMethods(t *testing.T) {
	ctx := context.Background()
	c, err := baml_sdk.CounterZero(ctx)
	if err != nil {
		t.Fatalf("CounterZero = %#v, %v", c, err)
	}
	defer c.Close()
	if n, err := c.N(ctx); err != nil || n != 0 {
		t.Fatalf("CounterZero.N = %d, %v", n, err)
	}
	c2, err := c.Bump(ctx, 5)
	if err != nil {
		t.Fatalf("Bump = %#v, %v", c2, err)
	}
	defer c2.Close()
	if n, err := c2.N(ctx); err != nil || n != 5 {
		t.Fatalf("Bump.N = %d, %v", n, err)
	}
	n, err := c2.WaitAndRead(ctx, 5)
	if err != nil || n != 5 {
		t.Fatalf("WaitAndRead = %d, %v", n, err)
	}
	n, err = c2.Apply(ctx, func(_ context.Context, x int64) int64 { return x * 3 })
	if err != nil || n != 15 {
		t.Fatalf("Counter.Apply = %d, %v", n, err)
	}
	short, cancel := context.WithTimeout(ctx, 30*time.Millisecond)
	defer cancel()
	if _, err := c2.WaitAndRead(short, 5000); err != short.Err() {
		t.Fatalf("method deadline = %v", err)
	}
}

// ------------------------------------------------------------------- unions

func TestUnionsOfTwoListsNameTheirMember(t *testing.T) {
	ctx := context.Background()
	intList, _ := baml_sdk.NewListRef[int64](ctx, 1, 2)
	strList, _ := baml_sdk.NewListRef[string](ctx, "a")
	emptyIntList, _ := baml_sdk.NewListRef[int64](ctx)
	emptyStrList, _ := baml_sdk.NewListRef[string](ctx)
	strListX, _ := baml_sdk.NewListRef[string](ctx, "x")
	defer intList.Close()
	defer strList.Close()
	defer emptyIntList.Close()
	defer emptyStrList.Close()
	defer strListX.Close()

	for _, tc := range []struct {
		value baml_sdk.IntListOrStringList
		kind  string
	}{
		{baml_sdk.NewIntListOrStringListFromIntList(intList), "ints"},
		{baml_sdk.NewIntListOrStringListFromStringList(strList), "strings"},
	} {
		kind, err := baml_sdk.ListKind(ctx, tc.value)
		if err != nil || kind != tc.kind {
			t.Fatalf("ListKind(%#v) = %q, %v", tc.value, kind, err)
		}
	}
	// An empty list is accepted under either member and comes back as the
	// member it was sent as.
	for _, tc := range []struct {
		value   baml_sdk.IntListOrStringList
		wantInt bool
	}{
		{baml_sdk.NewIntListOrStringListFromIntList(emptyIntList), true},
		{baml_sdk.NewIntListOrStringListFromStringList(emptyStrList), false},
	} {
		if _, err := baml_sdk.ListKind(ctx, tc.value); err != nil {
			t.Fatalf("ListKind(%#v): %v", tc.value, err)
		}
		back, err := baml_sdk.PickLists(ctx, tc.value)
		_, isInt := back.(baml_sdk.IntListOrStringListIntList)
		if err != nil || isInt != tc.wantInt {
			t.Fatalf("PickLists(%#v) = %#v, %v", tc.value, back, err)
		}
	}
	got, err := baml_sdk.PickLists(ctx, baml_sdk.NewIntListOrStringListFromStringList(strListX))
	if s, ok := got.(baml_sdk.IntListOrStringListStringList); err != nil || !ok {
		t.Fatalf("PickLists = %#v, %v", got, err)
	} else if sl, err := s.Value.Slice(ctx, 0, 10); err != nil || !reflect.DeepEqual(sl, []string{"x"}) {
		t.Fatalf("PickLists slice = %v, %v", sl, err)
	}
	intMap, _ := baml_sdk.NewMapRefFrom[string, int64](ctx, map[string]int64{"a": 1})
	strMap, _ := baml_sdk.NewMapRefFrom[string, string](ctx, map[string]string{"a": "b"})
	defer intMap.Close()
	defer strMap.Close()
	for _, tc := range []struct {
		value baml_sdk.StringToIntMapOrStringToStringMap
		kind  string
	}{
		{baml_sdk.NewStringToIntMapOrStringToStringMapFromStringToIntMap(intMap), "ints"},
		{baml_sdk.NewStringToIntMapOrStringToStringMapFromStringToStringMap(strMap), "strings"},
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
	twoRef, err := baml_sdk.TwiceHost(ctx, sent)
	if err != nil {
		t.Fatalf("TwiceHost = %v", err)
	}
	defer twoRef.Close()
	two, err := twoRef.Slice(ctx, 0, 10)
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
	// A WithOptions timeout is the call's own deadline: when it ends the
	// call, the call fails with the panic baml.panics.Cancelled, as today.
	_, err = baml_sdk.SleepMs(context.Background(), 5000, baml_sdk.WithOptions(baml_sdk.BamlOptions{Timeout: 50 * time.Millisecond}))
	if failure := bamlError(t, err); failure.Kind != "panic" || failure.ClassName != "baml.panics.Cancelled" {
		t.Fatalf("WithOptions timeout = %#v", failure)
	}
	// A call that only computes past a WithOptions timeout returns its
	// value, as today. The timeout leaves a busy machine time to start the
	// call: one that ends before the call starts cancels it.
	n, err := baml_sdk.Spin(context.Background(), 300_000_000, baml_sdk.WithOptions(baml_sdk.BamlOptions{Timeout: 50 * time.Millisecond}))
	if err != nil || n != 300_000_000 {
		t.Fatalf("Spin past a WithOptions timeout = %d, %v", n, err)
	}
	// A context deadline or cancel ends the wait for a call that only
	// computes at once, as today.
	short, cancelShort := context.WithTimeout(context.Background(), 50*time.Millisecond)
	defer cancelShort()
	start = time.Now()
	if _, err := baml_sdk.Spin(short, 3_000_000_000); err != short.Err() || !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("Spin past a context deadline = %v", err)
	}
	if elapsed := time.Since(start); elapsed > time.Second {
		t.Fatalf("a context deadline took %s to end a computing call", elapsed)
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
	emptyStrs, _ := baml_sdk.NewListRef[string](ctx)
	emptyInts, _ := baml_sdk.NewListRef[int64](ctx)
	ints12, _ := baml_sdk.NewListRef[int64](ctx, 1, 2)
	strA, _ := baml_sdk.NewListRef[string](ctx, "a")
	defer emptyStrs.Close()
	defer emptyInts.Close()
	defer ints12.Close()
	defer strA.Close()
	for _, value := range []baml_sdk.IntListOrStringList{
		baml_sdk.NewIntListOrStringListFromStringList(emptyStrs),
		baml_sdk.NewIntListOrStringListFromIntList(emptyInts),
		baml_sdk.NewIntListOrStringListFromIntList(ints12),
	} {
		n, err := baml_sdk.ListsFromCallback(ctx, func(context.Context, int64) baml_sdk.IntListOrStringList { return value }, 1)
		if err != nil {
			t.Fatalf("ListsFromCallback(%#v) = %d, %v", value, n, err)
		}
	}
	reader, err := baml_sdk.MakeListsReader(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if got, err := reader(ctx, baml_sdk.NewIntListOrStringListFromStringList(strA)); err != nil || got != 101 {
		t.Fatalf("lists reader = %d, %v", got, err)
	}
	if _, err := reader(ctx, baml_sdk.NewIntListOrStringListFromIntList(emptyInts)); err != nil {
		t.Fatalf("lists reader empty ints: %v", err)
	}
}

// Empty containers the library sends under two list or two map members (a
// callback argument, a function value result) arrive as the member they
// are.
func TestEmptyContainersReachTheHostAsTheirMember(t *testing.T) {
	ctx := context.Background()
	for which, wantInt := range []bool{false, true} {
		var isInt bool
		if _, err := baml_sdk.ListsToCallback(ctx, func(_ context.Context, xs baml_sdk.IntListOrStringList) int64 {
			_, isInt = xs.(baml_sdk.IntListOrStringListIntList)
			return 0
		}, int64(which)); err != nil || isInt != wantInt {
			t.Fatalf("lists to callback %d: isInt=%v, %v; want %v", which, isInt, err, wantInt)
		}
	}
	for which, wantInt := range []bool{true, false} {
		var isInt bool
		if _, err := baml_sdk.MapsToCallback(ctx, func(_ context.Context, m baml_sdk.StringToIntMapOrStringToStringMap) int64 {
			_, isInt = m.(baml_sdk.StringToIntMapOrStringToStringMapStringToIntMap)
			return 0
		}, int64(which)); err != nil || isInt != wantInt {
			t.Fatalf("maps to callback %d: isInt=%v, %v; want %v", which, isInt, err, wantInt)
		}
	}
	maker, err := baml_sdk.MakeListsMaker(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if got, err := maker(ctx, 0); err != nil {
		t.Fatalf("lists maker(0): %v", err)
	} else if _, ok := got.(baml_sdk.IntListOrStringListStringList); !ok {
		t.Fatalf("lists maker(0) = %#v", got)
	}
	if got, err := maker(ctx, 1); err != nil {
		t.Fatalf("lists maker(1): %v", err)
	} else if _, ok := got.(baml_sdk.IntListOrStringListIntList); !ok {
		t.Fatalf("lists maker(1) = %#v", got)
	}
}

// ------------------------------------------------- failures nobody awaited

// unhandledEventWaitsForRuntime is set by native_only_test.go: the native
// runtime gives the library no way to learn that nobody can await a failed
// task any more, so the library never reports such a failure.
var unhandledEventWaitsForRuntime bool

func TestUnhandledFailureEndsTheProcess(t *testing.T) {
	if unhandledEventWaitsForRuntime {
		t.Skip("waits for the runtime: the native runtime cannot tell the library that nobody can await a failed task, so no failure nobody awaited is reported")
	}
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
	manyRef, err := baml_sdk.Tokens(ctx, 3)
	if err != nil {
		t.Fatalf("Tokens = %v", err)
	}
	defer manyRef.Close()
	many, err := manyRef.Slice(ctx, 0, 10)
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
	if got, err := reader(ctx, token, 5); err != nil || got != 1005 {
		t.Fatalf("token reader = %d, %v", got, err)
	}
	maker, err := baml_sdk.MakeTokenMaker(ctx)
	if err != nil {
		t.Fatal(err)
	}
	fresh, err := maker(ctx, 1)
	if err != nil {
		t.Fatalf("token maker = %v", err)
	}
	if fired, err := baml_sdk.TokenFired(ctx, fresh); err != nil || fired {
		t.Fatalf("token from a function value = %v, %v", fired, err)
	}
}

// A callback that returns the BAML error a nested call threw throws it on as
// the callback declares it: each member of a union listed in another order
// reaches BAML as itself, a member the callback's union lacks or a class it
// does not declare is a contract violation, and a single declared class or
// a class with a union field passes. With the callback's context (the async
// path) and with a background context (the direct path).
func TestForwardedErrorsNameTheCallbacksMember(t *testing.T) {
	ctx := context.Background()
	for _, mode := range []string{"callback context", "background context"} {
		pick := func(c context.Context) context.Context {
			if mode == "background context" {
				return context.Background()
			}
			return c
		}
		inner := func(c context.Context, k int64) (int64, error) { return baml_sdk.FwdInner(pick(c), k) }
		cases := []struct {
			name string
			run  func(int64) (string, error)
			want [2]string // per k; "" = a HostContractViolation
		}{
			{"union in another order", func(k int64) (string, error) { return baml_sdk.FwdOuter(ctx, inner, k) }, [2]string{"FwdA 1", "FwdB 2"}},
			{"int | float against float | int", func(k int64) (string, error) {
				return baml_sdk.FwdOuterNum(ctx, func(c context.Context, k int64) (int64, error) { return baml_sdk.FwdInnerNum(pick(c), k) }, k)
			}, [2]string{"int 7", "float 2.5"}},
			{"union lacking the member", func(k int64) (string, error) { return baml_sdk.FwdOuterLacks(ctx, inner, k) }, [2]string{"FwdA 1", ""}},
			{"one declared class", func(k int64) (string, error) { return baml_sdk.FwdOuterOne(ctx, inner, k) }, [2]string{"FwdA 1", ""}},
			{"class with a union field", func(k int64) (string, error) {
				return baml_sdk.FwdOuterC(ctx, func(c context.Context, k int64) (int64, error) { return baml_sdk.FwdInnerC(pick(c), k) }, k)
			}, [2]string{"FwdC 5", "FwdC five"}},
		}
		for _, tc := range cases {
			for k, want := range tc.want {
				got, err := tc.run(int64(k))
				if want == "" {
					if failure := bamlError(t, err); failure.Kind != "panic" || failure.ClassName != "baml.panics.HostContractViolation" {
						t.Errorf("%s, %s, k=%d: %q, %#v; want a HostContractViolation", mode, tc.name, k, got, failure)
					}
					continue
				}
				if err != nil || got != want {
					t.Errorf("%s, %s, k=%d: %q, %v; want %q", mode, tc.name, k, got, err, want)
				}
			}
		}
	}
}
