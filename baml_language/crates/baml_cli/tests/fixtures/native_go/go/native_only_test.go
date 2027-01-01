package sdk_test

// Tests of the native back end that read its own counters and handles
// (bamllib): host functions, host values and handles released, a handle
// released while a call uses it. They run only against the native package.

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"os/exec"
	"runtime"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	baml_sdk "baml.local/sdk/baml_sdk"
	"baml.local/sdk/baml_sdk/baml"
	baml_go "baml.local/sdk/baml_sdk/baml_go"
	"baml.local/sdk/baml_sdk/baml_go/bamllib"
	"baml.local/sdk/baml_sdk/native"
)

func lib(t *testing.T) *bamllib.Library {
	t.Helper()
	if _, err := baml_sdk.EchoInt(context.Background(), 1); err != nil {
		t.Fatal(err)
	}
	return native.Program.Library()
}

// ---------------------------------------------------------------- callbacks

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

func TestFunctionValueHandlesAreReleased(t *testing.T) {
	l := lib(t)
	before := l.HandleCount()
	for i := 0; i < 200; i++ {
		add, err := baml_sdk.MakeAdder(context.Background(), int64(i))
		if err != nil {
			t.Fatal(err)
		}
		if got, err := add(context.Background(), 1); err != nil || got != int64(i)+1 {
			t.Fatalf("add = %d, %v", got, err)
		}
	}
	waitFor(t, "function value handles to be released", func() bool { return l.HandleCount() <= before })
}

// ------------------------------------------------------------------ methods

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
	accepted := make(chan struct{})
	released := make(chan struct{})
	done := make(chan error, 1)
	go func() {
		got, err := baml_sdk.TokenToCallback(ctx, func(cbctx context.Context, tok baml.SpawnCancelToken, x int64) int64 {
			// Verify the handle is live before Release(), then wait for Release().
			fired, ferr := baml_sdk.TokenFired(cbctx, tok)
			if ferr != nil || !fired {
				return -3
			}
			close(accepted)
			select {
			case <-released:
			case <-time.After(5 * time.Second):
				return -1
			}
			// Under Bridge3 H1 interning, tok and token share the same *Handle,
			// so Release() invalidates new uses of tok while this in-flight call
			// itself still finishes cleanly.
			if _, ferr := baml_sdk.TokenFired(cbctx, tok); ferr == nil {
				return -2
			}
			return x
		}, token, 42)
		if err == nil && got != 42 {
			err = fmt.Errorf("callback returned %d, want 42", got)
		}
		done <- err
	}()
	select {
	case <-accepted:
	case err := <-done:
		t.Fatalf("call ended before accepting the handle: %v", err)
	case <-time.After(5 * time.Second):
		t.Fatal("timed out waiting for the call to accept the handle")
	}
	h.Release() // waits for the call
	close(released)
	if err := <-done; err != nil {
		t.Fatalf("a handle released while a call uses it: %v", err)
	}
	if _, err := baml_sdk.TokenFired(ctx, token); err == nil {
		t.Fatal("a released handle was accepted")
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

// Review A, C1: callers that give up at random points while their callbacks
// run, many goroutines, each starting its next call at once. Under -race,
// a callback reading the context of another call is a reported race.
func TestCancelSoak(t *testing.T) {
	if testing.Short() {
		t.Skip("soak")
	}
	stop := time.Now().Add(2 * time.Second)
	var wg sync.WaitGroup
	var calls, wrong atomic.Int64
	for g := 0; g < 64; g++ {
		wg.Add(1)
		go func(g int) {
			defer wg.Done()
			for i := 0; time.Now().Before(stop); i++ {
				ctx, cancel := context.WithCancel(context.Background())
				if i%4 == 0 {
					time.AfterFunc(time.Duration(i%2000)*time.Microsecond, cancel)
				}
				x := int64(g*1_000_000 + i)
				var got int64
				var err error
				switch i % 3 {
				case 0:
					got, err = baml_sdk.Apply(ctx, func(_ context.Context, v int64) int64 { return v + 1 }, x)
				case 1:
					got, err = baml_sdk.CallInTask(ctx, func(_ context.Context, v int64) int64 { return v + 100 }, x)
					got -= 99
				default:
					got, err = baml_sdk.NapThenApply(ctx, func(_ context.Context, v int64) int64 { return x + 1 }, 0)
				}
				cancel()
				calls.Add(1)
				if err == nil && got != x+1 {
					wrong.Add(1)
				}
			}
		}(g)
	}
	wg.Wait()
	if wrong.Load() != 0 {
		t.Fatalf("%d of %d calls returned a wrong value", wrong.Load(), calls.Load())
	}
	t.Logf("%d calls", calls.Load())
}

// Review A, M1: calls whose context ends while they compute drop their
// results; the handles in them are still released in the library.
func TestDroppedResultsReleaseTheirHandles(t *testing.T) {
	l := lib(t)
	// Calibrate the spin count to ~20ms on this host so a 1ms context deadline
	// always expires mid-computation, even on fast Apple Silicon runners.
	spinN := int64(20_000_000)
	for attempt := 0; attempt < 5; attempt++ {
		start := time.Now()
		if _, err := baml_sdk.Spin(context.Background(), spinN); err != nil {
			t.Fatal(err)
		}
		elapsed := time.Since(start)
		if elapsed >= 20*time.Millisecond {
			break
		}
		if elapsed < time.Microsecond {
			spinN *= 10
		} else {
			spinN = int64(float64(spinN) * float64(25*time.Millisecond) / float64(elapsed))
		}
	}
	for i := 0; i < 20; i++ {
		ctx1, cancel1 := context.WithTimeout(context.Background(), time.Millisecond)
		if _, err := baml_sdk.SpinTokens(ctx1, spinN, 50); !errors.Is(err, context.DeadlineExceeded) {
			cancel1()
			t.Fatalf("SpinTokens with an ended context = %v", err)
		}
		cancel1()
		ctx2, cancel2 := context.WithTimeout(context.Background(), time.Millisecond)
		if _, err := baml_sdk.SpinAdder(ctx2, spinN, 1); !errors.Is(err, context.DeadlineExceeded) {
			cancel2()
			t.Fatalf("SpinAdder with an ended context = %v", err)
		}
		cancel2()
	}
	libraryStats := func() map[string]any {
		var m map[string]any
		_ = json.Unmarshal(l.Stats(), &m)
		return m
	}
	waitFor(t, "the library's handles and detached calls to return to zero", func() bool {
		m := libraryStats()
		return m["handles"] == float64(0) &&
			m["calls_in_flight"] == float64(0) &&
			m["results_kept"] == float64(0) &&
			m["events_queued"] == float64(0) &&
			l.HandleCount() == 0
	})
}

// Review A, C2: a handle a callback returns is read by the library only
// when the waiting task resumes. With the only worker busy for longer than
// any timer, the task still reads it (in a child process: one worker).
func TestLateReplyHandleSurvivesABusyWorker(t *testing.T) {
	if testing.Short() {
		t.Skip("takes about 12 s")
	}
	if os.Getenv("BAML_NATIVE_LATE_REPLY_CHILD") != "1" {
		cmd := exec.Command(os.Args[0], "-test.run=^TestLateReplyHandleSurvivesABusyWorker$", "-test.v")
		cmd.Env = append(os.Environ(), "BAML_NATIVE_LATE_REPLY_CHILD=1", "BAML_WORKERS=1")
		out, err := cmd.CombinedOutput()
		if err != nil || !strings.Contains(string(out), "LATE REPLY: fired") {
			t.Fatalf("child: %v\n%s", err, out)
		}
		return
	}
	bg := context.Background()
	n := int64(20_000_000)
	start := time.Now()
	if _, err := baml_sdk.SpinWait(bg, n); err != nil {
		t.Fatal(err)
	}
	n = int64(float64(n) * float64(11*time.Second) / float64(time.Since(start)))
	tok, err := baml_sdk.NewToken(bg)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := baml_sdk.FireToken(bg, tok); err != nil {
		t.Fatal(err)
	}
	report := make(chan string, 1)
	spinDone := make(chan error, 1)
	var once sync.Once
	_, err = baml_sdk.LaterToken(bg, func(context.Context, int64) baml.SpawnCancelToken {
		once.Do(func() {
			go func() { _, err := baml_sdk.SpinWait(bg, n); spinDone <- err }()
		})
		time.Sleep(300 * time.Millisecond) // the spin takes the only worker
		out := tok
		tok = baml.SpawnCancelToken{} // Go keeps no reference of its own
		return out
	}, func(_ context.Context, s string) { report <- s }, 10)
	if err != nil {
		t.Fatal(err)
	}
	for i := 0; i < 12; i++ {
		time.Sleep(time.Second)
		runtime.GC()
	}
	if err := <-spinDone; err != nil {
		t.Fatal(err)
	}
	select {
	case s := <-report:
		fmt.Println("LATE REPLY:", s)
	case <-time.After(30 * time.Second):
		t.Fatal("the task left running never reported")
	}
}

// A call that waits a long time does not hold back the release of host
// values for the rest of the process: its result is registered as read only
// when it arrives.
func TestLongCallDoesNotHoldBackReleases(t *testing.T) {
	l := lib(t)
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	long := make(chan error, 1)
	go func() {
		_, err := baml_sdk.SleepMs(ctx, 60_000)
		long <- err
	}()
	time.Sleep(50 * time.Millisecond)
	for i := 0; i < 100; i++ {
		if _, err := baml_sdk.EchoHost(context.Background(), baml_go.NewHostValue(i)); err != nil {
			t.Fatal(err)
		}
	}
	waitFor(t, "host values to be forgotten while a long call waits", func() bool { return l.HostValueCount() == 0 })
	select {
	case err := <-long:
		t.Fatalf("the long call ended early: %v", err)
	default:
	}
	cancel()
	<-long
}

// Handles a callback returns are let go as soon as the library accepted the
// reply (it keeps them valid until it has read it), so a long-lived
// callback returning 100,000 handles holds none of them: the counts return
// to zero while the callback is still registered.
func TestHandlesReturnedByALongLivedCallbackAreReleased(t *testing.T) {
	l := lib(t)
	const n = 100_000
	ctx := context.Background()
	tokensRef, err := baml_sdk.Tokens(ctx, n)
	if err != nil {
		t.Fatalf("Tokens(%d) = %v", n, err)
	}
	tokens, err := tokensRef.Slice(ctx, 0, n)
	tokensRef.Close()
	if err != nil || len(tokens) != n {
		t.Fatalf("Tokens(%d) slice = %d, %v", n, len(tokens), err)
	}
	libraryHandles := func() float64 {
		var m map[string]any
		_ = json.Unmarshal(l.Stats(), &m)
		h, _ := m["handles"].(float64)
		return h
	}
	got, err := baml_sdk.TokensFromCallback(ctx, func(_ context.Context, i int64) baml.SpawnCancelToken {
		tok := tokens[i]
		tokens[i] = baml.SpawnCancelToken{} // Go keeps no reference of its own
		return tok
	}, func(_ context.Context, fired int64) int64 {
		// Still inside the call: the callback above is registered.
		deadline := time.Now().Add(20 * time.Second)
		for (l.HandleCount() != 0 || libraryHandles() != 0) && time.Now().Before(deadline) {
			runtime.GC()
			time.Sleep(10 * time.Millisecond)
		}
		return int64(l.HandleCount()) + int64(libraryHandles())
	}, n)
	if err != nil || got != 0 {
		t.Fatalf("handles left while the callback is registered = %d, %v (Go %d, library %v)", got, err, l.HandleCount(), libraryHandles())
	}
}
