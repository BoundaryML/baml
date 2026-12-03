package bamllib

// These tests load a real library: set BAML_TEST_LIBRARY to a library packed
// from sdk_tests/fixtures/function_calls (its natively compilable part), which
// has round_trip_int(int) -> int and throws_test.SleepMs(int) -> null.
// Without it they are skipped.

import (
	"context"
	"errors"
	"os"
	"runtime"
	"runtime/pprof"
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
		{Name: "round_trip_int", Params: 1},
		{Name: "throws_test.SleepMs", Params: 1},
		{Name: "round_trip_string", Params: 1},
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
	w.Present(true)
	w.I64(v)
	r, err := c.Run()
	if err != nil {
		return 0, err
	}
	out := r.I64()
	return out, c.End()
}

func sleepMs(ctx context.Context, p *Program, ms int64) error {
	c, err := p.Begin(ctx, fnSleepMs, 0)
	if err != nil {
		return err
	}
	w := c.Writer()
	w.Present(true)
	w.I64(ms)
	if _, err := c.Run(); err != nil {
		return err
	}
	return c.End()
}

func roundTripString(ctx context.Context, p *Program, s string) (string, error) {
	c, err := p.Begin(ctx, fnRoundTripString, 0)
	if err != nil {
		return "", err
	}
	w := c.Writer()
	w.Present(true)
	w.String(s)
	r, err := c.Run()
	if err != nil {
		return "", err
	}
	out := r.String()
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
	big := make([]byte, 100_000)
	for i := range big {
		big[i] = 'a' + byte(i%26)
	}
	got, err := roundTripString(context.Background(), p, string(big))
	if err != nil || got != string(big) {
		t.Fatalf("round_trip_string(100 kB) = %d bytes, %v", len(got), err)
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
