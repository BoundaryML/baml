package bamllib

// These tests load a real library: set BAML_TEST_LIBRARY to a library packed
// from sdk_tests/fixtures/function_calls (its natively compilable part), which
// has round_trip_int(int) -> int and throws_test.SleepMs(int) -> null.
// Without it they are skipped.

import (
	"context"
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"runtime/pprof"
	"strings"
	"sync"
	"testing"
	"time"
)

const (
	fnRoundTripInt = iota
	fnSleepMs
	fnRoundTripString
)

var testProgram = NewProgram(Manifest{
	Functions: []FuncSpec{
		{Name: "round_trip_int", Params: []string{"int"}, Returns: "int"},
		{Name: "throws_test.SleepMs", Params: []string{"int"}, Returns: "null"},
		{Name: "round_trip_string", Params: []string{"string"}, Returns: "string"},
	},
})

func testLib(t testing.TB) *Program {
	t.Helper()
	path := os.Getenv("BAML_TEST_LIBRARY")
	if path == "" {
		t.Skip("BAML_TEST_LIBRARY not set")
	}
	if err := testProgram.Load(path); err != nil {
		t.Fatal(err)
	}
	return testProgram
}

func roundTripInt(ctx context.Context, p *Program, v int64) (int64, error) {
	c, err := p.Begin(ctx, fnRoundTripInt, 0)
	if err != nil {
		return 0, err
	}
	w := c.Writer()
	w.U32(1)
	w.WriteSlotInt(v)
	r, err := c.Run()
	if err != nil {
		return 0, err
	}
	out := r.ReadSlotInt()
	return out, c.End()
}

func sleepMs(ctx context.Context, p *Program, ms int64) error {
	c, err := p.Begin(ctx, fnSleepMs, 0)
	if err != nil {
		return err
	}
	w := c.Writer()
	w.U32(1)
	w.WriteSlotInt(ms)
	r, err := c.Run()
	if err != nil {
		return err
	}
	r.ReadSlotNull()
	return c.End()
}

func roundTripString(ctx context.Context, p *Program, s string) (string, error) {
	c, err := p.Begin(ctx, fnRoundTripString, 0)
	if err != nil {
		return "", err
	}
	w := c.Writer()
	w.U32(1)
	w.WriteSlotString(s)
	r, err := c.Run()
	if err != nil {
		return "", err
	}
	out := r.ReadSlotStringValue()
	return out, c.End()
}

func TestRoundTripInt(t *testing.T) {
	p := testLib(t)
	t.Logf("call path: %s", CallPath)
	for _, v := range []int64{0, 1, -7, 1 << 62} {
		got, err := roundTripInt(context.Background(), p, v)
		if err != nil || got != v {
			t.Fatalf("round_trip_int(%d) = %d, %v", v, got, err)
		}
	}
}

func TestLargeResultUsesTake(t *testing.T) {
	p := testLib(t)
	before := p.Library().takes.Load()
	// Larger than any buffer a pooled call keeps (they shrink above 1 MiB),
	// so the direct path must fetch it with baml_lib_take.
	big := make([]byte, 1_500_000)
	for i := range big {
		big[i] = 'a' + byte(i%26)
	}
	got, err := roundTripString(context.Background(), p, string(big))
	if err != nil || got != string(big) {
		t.Fatalf("round_trip_string(1.5 MB) = %d bytes, %v", len(got), err)
	}
	if p.Library().syncPath && p.Library().takes.Load() == before {
		t.Fatal("the large result did not go through baml_lib_take")
	}
}

func TestSleepAndCancel(t *testing.T) {
	p := testLib(t)
	if err := sleepMs(context.Background(), p, 1); err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	time.AfterFunc(30*time.Millisecond, cancel)
	start := time.Now()
	err := sleepMs(ctx, p, 5000)
	if !errors.Is(err, context.Canceled) {
		t.Fatalf("cancelled sleep = %v", err)
	}
	if d := time.Since(start); d > time.Second {
		t.Fatalf("cancellation took %s", d)
	}
	ctx, cancel2 := context.WithTimeout(context.Background(), 30*time.Millisecond)
	defer cancel2()
	if err := sleepMs(ctx, p, 5000); !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("sleep past deadline = %v", err)
	}
}

// TestManyWaitingCalls runs N goroutines that each wait on a sleeping BAML
// call and reports the OS threads the process made. A goroutine blocked in
// C would hold a thread each; waiting on a channel holds none.
func TestManyWaitingCalls(t *testing.T) {
	p := testLib(t)
	n := 10_000
	if testing.Short() {
		n = 1000
	}
	threadsBefore := pprof.Lookup("threadcreate").Count()
	start := time.Now()
	var wg sync.WaitGroup
	errs := make(chan error, n)
	for i := 0; i < n; i++ {
		wg.Add(1)
		go func() {
			defer wg.Done()
			if err := sleepMs(context.Background(), p, 200); err != nil {
				errs <- err
			}
		}()
	}
	wg.Wait()
	close(errs)
	for err := range errs {
		t.Fatal(err)
	}
	threadsAfter := pprof.Lookup("threadcreate").Count()
	t.Logf("%d goroutines each waited on a 200 ms BAML sleep: all done in %s; OS threads made by the Go runtime: %d before, %d after (%s)",
		n, time.Since(start).Round(time.Millisecond), threadsBefore, threadsAfter, CallPath)
	if threadsAfter > 200 {
		t.Fatalf("too many OS threads: %d", threadsAfter)
	}
}

// growStack recurses to force a goroutine stack copy.
//
//go:noinline
func growStack(n int) int {
	var pad [256]byte
	pad[n%256] = byte(n)
	if n == 0 {
		return int(pad[0])
	}
	return growStack(n-1) + int(pad[n%256])
}

// TestBuffersSurviveStackMoves is the regression test for the trap the cost
// measurement hit: memory handed to C must be on the heap. Many goroutines
// call while their stacks grow (and are copied) between calls; if any
// buffer or result struct lived on a goroutine stack, C would write through
// a stale address and the round trips would come back wrong.
func TestBuffersSurviveStackMoves(t *testing.T) {
	p := testLib(t)
	var wg sync.WaitGroup
	failures := make(chan string, 64)
	for g := 0; g < 64; g++ {
		wg.Add(1)
		go func(g int) {
			defer wg.Done()
			for i := 0; i < 2000; i++ {
				v := int64(g*1_000_000 + i)
				go func() { growStack(64) }()
				growStack(i % 200)
				got, err := roundTripInt(context.Background(), p, v)
				if err != nil || got != v {
					failures <- "wrong round trip"
					return
				}
				if i%97 == 0 {
					runtime.GC()
				}
			}
		}(g)
	}
	wg.Wait()
	close(failures)
	for f := range failures {
		t.Fatal(f)
	}
}

// TestStaleLibraryIsRefused is review H's repro (M1) in miniature: a package
// generated when round_trip_int returned float, loaded with a library where
// it returns int, must refuse the call instead of reinterpreting the bytes.
func TestStaleLibraryIsRefused(t *testing.T) {
	path := testLib(t).path
	stale := NewProgram(Manifest{Functions: []FuncSpec{
		{Name: "round_trip_int", Params: []string{"int"}, Returns: "float"},
		{Name: "round_trip_string", Params: []string{"int"}, Returns: "string"},
		{Name: "round_trip_int", Params: []string{"int"}, Returns: "int"},
	}})
	if err := stale.Load(path); err != nil {
		t.Fatal(err)
	}
	for fn, want := range map[int]string{0: "returns int in the library, float here", 1: "is string in the library, int here"} {
		_, err := stale.Begin(context.Background(), fn, 0)
		if err == nil || !strings.Contains(err.Error(), want) {
			t.Fatalf("function %d: %v, want %q", fn, err, want)
		}
	}
	// Only the mismatched functions fail.
	c, err := stale.Begin(context.Background(), 2, 0)
	if err != nil {
		t.Fatal(err)
	}
	c.Writer().U32(1)
	c.Writer().WriteSlotInt(5)
	r, err := c.Run()
	if err != nil || r.ReadSlotInt() != 5 || c.End() != nil {
		t.Fatal("matching function failed", err)
	}
}

// TestTwoProgramsShareOneLibrary: two generated packages that load the same
// file, even by different paths, share one Library, so one pump and one
// table of waiting calls.
func TestTwoProgramsShareOneLibrary(t *testing.T) {
	p := testLib(t)
	link := filepath.Join(t.TempDir(), "same-library.dylib")
	if err := os.Symlink(p.path, link); err != nil {
		t.Fatal(err)
	}
	other := NewProgram(Manifest{Functions: []FuncSpec{{Name: "throws_test.SleepMs", Params: []string{"int"}, Returns: "null"}}})
	if err := other.Load(link); err != nil {
		t.Fatal(err)
	}
	if other.Library() != p.Library() {
		t.Fatal("the same file opened twice gave two Libraries")
	}
	var wg sync.WaitGroup
	for i := 0; i < 50; i++ {
		wg.Add(2)
		go func() { defer wg.Done(); _ = sleepMs(context.Background(), p, 5) }()
		go func() {
			defer wg.Done()
			c, err := other.Begin(context.Background(), 0, 0)
			if err != nil {
				t.Error(err)
				return
			}
			c.Writer().U32(1)
			c.Writer().WriteSlotInt(5)
			r, err := c.Run()
			if err != nil {
				t.Error(err)
				return
			}
			r.ReadSlotNull()
			_ = c.End()
		}()
	}
	wg.Wait()
}

// TestFailedLoadCanBeRetried: a missing file leaves the program unloaded
// (review H, m3).
func TestFailedLoadCanBeRetried(t *testing.T) {
	path := os.Getenv("BAML_TEST_LIBRARY")
	if path == "" {
		t.Skip("BAML_TEST_LIBRARY not set")
	}
	p := NewProgram(Manifest{})
	if err := p.Load(filepath.Join(t.TempDir(), "missing.dylib")); err == nil {
		t.Fatal("loading a missing file succeeded")
	}
	if err := p.Load(path); err != nil {
		t.Fatalf("retry with the right path: %v", err)
	}
}

// TestDeadlineOnDirectPath: a call on the direct path whose deadline passed
// while it ran reports the context's error, like the waiting path.
func TestDeadlineOnDirectPath(t *testing.T) {
	p := testLib(t)
	if !p.Library().syncPath {
		t.Skip("async only")
	}
	ctx, cancel := context.WithTimeout(context.Background(), time.Nanosecond)
	defer cancel()
	time.Sleep(time.Millisecond)
	if _, err := roundTripInt(ctx, p, 1); !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("expired deadline = %v", err)
	}
}

// TestStoppedPumpFailsWaitingCalls runs in a child process, because it stops
// the shared pump: every waiting call must fail with the cause, and every
// later waiting call at once (review H, m4).
func TestStoppedPumpFailsWaitingCalls(t *testing.T) {
	if os.Getenv("BAML_TEST_PUMP_CHILD") == "" {
		testLib(t)
		cmd := exec.Command(os.Args[0], "-test.run=^TestStoppedPumpFailsWaitingCalls$", "-test.v")
		cmd.Env = append(os.Environ(), "BAML_TEST_PUMP_CHILD=1")
		out, err := cmd.CombinedOutput()
		if err != nil || !strings.Contains(string(out), "PASS") {
			t.Fatalf("child: %v\n%s", err, out)
		}
		return
	}
	p := testLib(t)
	errs := make(chan error, 20)
	for i := 0; i < 20; i++ {
		go func() { errs <- sleepMs(context.Background(), p, 5_000) }()
	}
	time.Sleep(100 * time.Millisecond)
	p.Library().stopPump(errors.New("test stop"))
	for i := 0; i < 20; i++ {
		select {
		case err := <-errs:
			if err == nil || !strings.Contains(err.Error(), "test stop") {
				t.Fatalf("waiting call = %v", err)
			}
		case <-time.After(5 * time.Second):
			t.Fatal("a waiting call hung after the pump stopped")
		}
	}
	start := time.Now()
	if err := sleepMs(context.Background(), p, 5_000); err == nil || time.Since(start) > time.Second {
		t.Fatalf("call after the pump stopped = %v after %s", err, time.Since(start))
	}
}
