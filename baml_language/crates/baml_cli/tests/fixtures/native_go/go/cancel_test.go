package sdk_test

// Cancel tokens (baml.spawn.CancelToken) passed with a call through
// WithOptions, as with the default back end: the call ends cancelled when
// its token fires; cancelling the call never fires the token.

import (
	"context"
	"errors"
	"sync"
	"testing"
	"time"

	baml_sdk "baml.local/sdk/baml_sdk"
	"baml.local/sdk/baml_sdk/baml"
)

func newToken(t *testing.T) baml.SpawnCancelToken {
	t.Helper()
	token, err := baml.SpawnCancelTokenNew(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	return token
}

func cancelled(t *testing.T, token baml.SpawnCancelToken) bool {
	t.Helper()
	fired, err := token.IsCancelled(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	return fired
}

func withToken(token *baml.SpawnCancelToken) baml_sdk.CallOption {
	return baml_sdk.WithOptions(baml_sdk.BamlOptions{Cancel: token})
}

// The error of a call a token cancelled: today's baml.panics.Cancelled.
func wantTokenCancelled(t *testing.T, what string, err error) {
	t.Helper()
	if failure := bamlError(t, err); failure.Kind != "panic" || failure.ClassName != "baml.panics.Cancelled" {
		t.Fatalf("%s: %#v", what, err)
	}
}

func TestCancelTokenMethods(t *testing.T) {
	ctx := context.Background()
	token := newToken(t)
	if cancelled(t, token) {
		t.Fatal("a new token is cancelled")
	}
	if _, err := token.Cancel(ctx); err != nil {
		t.Fatal(err)
	}
	if !cancelled(t, token) {
		t.Fatal("Cancel did not fire the token")
	}
	// Usable with a context that has ended, as with the default back end.
	done, stop := context.WithCancel(ctx)
	stop()
	other := newToken(t)
	if _, err := other.Cancel(done); err != nil {
		t.Fatal(err)
	}
	if fired, err := other.IsCancelled(done); err != nil || !fired {
		t.Fatalf("IsCancelled with an ended context = %v, %v", fired, err)
	}
}

func TestCancelTokenFiredBeforeTheCall(t *testing.T) {
	ctx := context.Background()
	token := newToken(t)
	if _, err := token.Cancel(ctx); err != nil {
		t.Fatal(err)
	}
	// Also a call that never waits.
	_, err := baml_sdk.EchoInt(ctx, 1, withToken(&token))
	wantTokenCancelled(t, "echo_int with a fired token", err)
	calls := 0
	_, err = baml_sdk.Apply(ctx, func(context.Context, int64) int64 { calls++; return 1 }, 1, withToken(&token))
	if err == nil || calls != 0 {
		t.Fatalf("apply with a fired token: calls=%d err=%v", calls, err)
	}
}

func TestCancelTokenFiredDuringAWait(t *testing.T) {
	ctx := context.Background()
	token := newToken(t)
	// From another goroutine, through the token's own method.
	time.AfterFunc(30*time.Millisecond, func() { _, _ = token.Cancel(context.Background()) })
	start := time.Now()
	_, err := baml_sdk.SleepMs(ctx, 5000, withToken(&token))
	wantTokenCancelled(t, "sleep_ms cancelled by its token", err)
	if elapsed := time.Since(start); elapsed > 2*time.Second {
		t.Fatalf("the token took %s", elapsed)
	}
}

func TestCancelTokenFiredDuringACallback(t *testing.T) {
	ctx := context.Background()
	token := newToken(t)
	started := make(chan struct{})
	ended := make(chan error, 1)
	go func() {
		_, err := baml_sdk.Apply(ctx, func(inner context.Context, x int64) int64 {
			close(started)
			<-inner.Done() // the callback's context ends with the call
			return x
		}, 1, withToken(&token))
		ended <- err
	}()
	<-started
	if _, err := token.Cancel(ctx); err != nil {
		t.Fatal(err)
	}
	select {
	case err := <-ended:
		wantTokenCancelled(t, "apply cancelled during its callback", err)
	case <-time.After(5 * time.Second):
		t.Fatal("the call did not end when its token fired during a callback")
	}
}

func TestCancelTokenSharedByCalls(t *testing.T) {
	ctx := context.Background()
	token := newToken(t)
	// A live token lets calls through, many times.
	for i := 0; i < 3; i++ {
		if v, err := baml_sdk.EchoInt(ctx, int64(i), withToken(&token)); err != nil || v != int64(i) {
			t.Fatalf("echo_int %d with a live token = %d, %v", i, v, err)
		}
	}
	var wg sync.WaitGroup
	errs := make([]error, 4)
	for i := range errs {
		wg.Add(1)
		go func(i int) {
			defer wg.Done()
			_, errs[i] = baml_sdk.SleepMs(ctx, 5000, withToken(&token))
		}(i)
	}
	time.Sleep(50 * time.Millisecond)
	if _, err := token.Cancel(ctx); err != nil {
		t.Fatal(err)
	}
	wg.Wait()
	for i, err := range errs {
		wantTokenCancelled(t, "shared token call", err)
		_ = i
	}
}

// Go's WithOptions takes one token: two are combined with Any, as with the
// default back end.
func TestCancelTokensCombined(t *testing.T) {
	ctx := context.Background()
	a, b := newToken(t), newToken(t)
	tokens, err := baml_sdk.NewListRef(ctx, a, b)
	if err != nil {
		t.Fatal(err)
	}
	defer tokens.Close()
	both, err := baml.SpawnCancelTokenAny(ctx, tokens)
	if err != nil {
		t.Fatal(err)
	}
	time.AfterFunc(30*time.Millisecond, func() { _, _ = b.Cancel(context.Background()) })
	_, err = baml_sdk.SleepMs(ctx, 5000, withToken(&both))
	wantTokenCancelled(t, "a call under any(a, b) when b fires", err)
	if cancelled(t, a) {
		t.Fatal("firing b fired a")
	}
}

func TestCancellingACallLeavesItsTokenAlone(t *testing.T) {
	token := newToken(t)
	ctx, cancel := context.WithCancel(context.Background())
	time.AfterFunc(30*time.Millisecond, cancel)
	if _, err := baml_sdk.SleepMs(ctx, 5000, withToken(&token)); !errors.Is(err, context.Canceled) {
		t.Fatalf("a cancelled call = %v", err)
	}
	short, stop := context.WithTimeout(context.Background(), 30*time.Millisecond)
	defer stop()
	if _, err := baml_sdk.SleepMs(short, 5000, withToken(&token)); !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("a call past its deadline = %v", err)
	}
	if cancelled(t, token) {
		t.Fatal("cancelling the call fired its token")
	}
	if v, err := baml_sdk.EchoInt(context.Background(), 7, withToken(&token)); err != nil || v != 7 {
		t.Fatalf("the token after its call was cancelled = %d, %v", v, err)
	}
}

func TestCancelTokenOnAFunctionValueAndAGenericCall(t *testing.T) {
	ctx := context.Background()
	sleeper, err := baml_sdk.MakeSleeper(ctx)
	if err != nil {
		t.Fatal(err)
	}
	token := newToken(t)
	time.AfterFunc(30*time.Millisecond, func() { _, _ = token.Cancel(context.Background()) })
	_, err = sleeper(ctx, 5000, withToken(&token))
	wantTokenCancelled(t, "a function value cancelled by its token", err)
	generic := newToken(t)
	time.AfterFunc(30*time.Millisecond, func() { _, _ = generic.Cancel(context.Background()) })
	_, err = baml_sdk.GSlow(ctx, "x", 5000, withToken(&generic))
	wantTokenCancelled(t, "a generic call cancelled by its token", err)
}
