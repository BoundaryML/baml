package sdk_test

import (
	"context"
	"testing"
	"time"

	baml_sdk "baml.local/sdk/baml_sdk"
	"baml.local/sdk/baml_sdk/baml"
)

func Test_invocation_options(t *testing.T) {
	ctx := context.Background()
	t.Run("four_call_forms", func(t *testing.T) {
		controls := baml_sdk.WithOptions(baml_sdk.BamlOptions{Timeout: time.Second})
		seven := int64(7)
		for index, options := range [][]baml_sdk.CallOption{nil, {baml_sdk.WithOptionalArgsProbeOpt1(&seven)}, {controls}, {baml_sdk.WithOptionalArgsProbeOpt1(&seven), controls}} {
			got, err := baml_sdk.OptionalArgsProbe(ctx, 1, options...)
			if err != nil {
				t.Fatalf("form %d: %v", index, err)
			}
			sl, err := got.Slice(ctx, 0, 3)
			got.Release()
			want := int64(5)
			if index%2 == 1 {
				want = 7
			}
			if err != nil || len(sl) != 3 || *sl[0] != 1 || *sl[1] != want || *sl[2] != 99 {
				t.Fatalf("form %d: %v %v", index, sl, err)
			}
		}
	})
	t.Run("empty_controls", func(t *testing.T) {
		for _, options := range [][]baml_sdk.CallOption{nil, {nil}, {baml_sdk.WithOptions(baml_sdk.BamlOptions{})}} {
			got, err := baml_sdk.HelloWorld(ctx, options...)
			if err != nil || got != "hello world" {
				t.Fatalf("%q %v", got, err)
			}
		}
	})
	t.Run("omitted_argument_is_not_null", func(t *testing.T) {
		got, err := baml_sdk.OptionalArgsProbe(ctx, 1, baml_sdk.WithOptionalArgsProbeOpt1(nil), baml_sdk.WithOptions(baml_sdk.BamlOptions{}))
		if err != nil {
			t.Fatal(err)
		}
		defer got.Close()
		v1, err := got.Get(ctx, 1)
		if err != nil || v1 != nil {
			t.Fatalf("null optional: %v %v", v1, err)
		}
	})
	t.Run("invalid_timeout_rejected", func(t *testing.T) {
		if _, err := baml_sdk.HelloWorld(ctx, baml_sdk.WithOptions(baml_sdk.BamlOptions{Timeout: -1})); err == nil {
			t.Fatal("negative timeout accepted")
		}
	})
	t.Run("duplicate_options_rejected_go_only", func(t *testing.T) {
		if _, err := baml_sdk.HelloWorld(ctx, baml_sdk.WithOptions(baml_sdk.BamlOptions{}), baml_sdk.WithOptions(baml_sdk.BamlOptions{})); err == nil {
			t.Fatal("two WithOptions accepted")
		}
	})
	t.Run("zero_duration_inherits_go_only", func(t *testing.T) {
		got, err := baml_sdk.HelloWorld(ctx, baml_sdk.WithOptions(baml_sdk.BamlOptions{Timeout: 0}))
		if err != nil || got != "hello world" {
			t.Fatalf("zero duration: %q %v", got, err)
		}
	})
}

func Test_invocation_surfaces(t *testing.T) {
	ctx := context.Background()
	controls := baml_sdk.WithOptions(baml_sdk.BamlOptions{Timeout: time.Second})
	t.Run("methods_accept_controls", func(t *testing.T) {
		value, err := baml_sdk.OptBoxMake(ctx, 1, controls)
		if err != nil {
			t.Fatal(err)
		}
		defer value.Close()
		got, err := value.Probe(ctx, 2, controls)
		if err != nil {
			t.Fatal(err)
		}
		defer got.Close()
		sl, err := got.Slice(ctx, 0, 3)
		if err != nil || len(sl) != 3 || *sl[0] != 8 || *sl[1] != 2 || *sl[2] != 5 {
			t.Fatalf("method: %v %v", sl, err)
		}
	})
	t.Run("returned_callable_accepts_controls", func(t *testing.T) {
		add, err := baml_sdk.HostCallableTestsMakeAdder(ctx, 3)
		if err != nil {
			t.Fatal(err)
		}
		if got, err := add(ctx, 4, controls); err != nil || got != 7 {
			t.Fatalf("returned callable: %d, %v", got, err)
		}
	})
}

func Test_invocation_lifecycle(t *testing.T) {
	ctx := context.Background()
	t.Run("pre_cancelled_call_does_not_enter_callback", func(t *testing.T) {
		token, err := baml.SpawnCancelTokenNew(ctx)
		if err != nil {
			t.Fatal(err)
		}
		if _, err := token.Cancel(ctx); err != nil {
			t.Fatal(err)
		}
		calls := 0
		_, err = baml_sdk.HostCallableTestsCallIntCallback(ctx, func(context.Context, int64) int64 { calls++; return 1 }, 1, baml_sdk.WithOptions(baml_sdk.BamlOptions{Cancel: &token}))
		if err == nil || calls != 0 {
			t.Fatalf("pre-cancel: calls=%d err=%v", calls, err)
		}
	})
	t.Run("a_token_outlives_the_calls_it_controls", func(t *testing.T) {
		token, err := baml.SpawnCancelTokenNew(ctx)
		if err != nil {
			t.Fatal(err)
		}
		for call := 0; call < 3; call++ {
			if _, err := baml_sdk.HelloWorld(ctx, baml_sdk.WithOptions(baml_sdk.BamlOptions{Cancel: &token})); err != nil {
				t.Fatalf("call %d with a live token: %v", call, err)
			}
		}
		if _, err := token.Cancel(ctx); err != nil {
			t.Fatalf("cancel after its calls: %v", err)
		}
		if _, err := baml_sdk.HelloWorld(ctx, baml_sdk.WithOptions(baml_sdk.BamlOptions{Cancel: &token})); err == nil {
			t.Fatal("a cancelled token admitted a call")
		}
	})
	t.Run("composite_token_observes_every_source", func(t *testing.T) {
		for index := 0; index < 2; index++ {
			a, err := baml.SpawnCancelTokenNew(ctx)
			if err != nil {
				t.Fatal(err)
			}
			b, err := baml.SpawnCancelTokenNew(ctx)
			if err != nil {
				t.Fatal(err)
			}
			sources := []baml.SpawnCancelToken{a, b}
			sourcesRef, err := baml_sdk.NewListRef[baml.SpawnCancelToken](ctx, a, b)
			if err != nil {
				t.Fatal(err)
			}
			defer sourcesRef.Close()
			combined, err := baml.SpawnCancelTokenAny(ctx, sourcesRef)
			if err != nil {
				t.Fatal(err)
			}
			if _, err := sources[index].Cancel(ctx); err != nil {
				t.Fatal(err)
			}
			got, err := combined.IsCancelled(ctx)
			if err != nil || !got {
				t.Fatalf("composite: %v %v", got, err)
			}
			got, err = sources[1-index].IsCancelled(ctx)
			if err != nil || got {
				t.Fatalf("sibling source: %v %v", got, err)
			}
			if _, err := baml_sdk.HelloWorld(ctx, baml_sdk.WithOptions(baml_sdk.BamlOptions{Cancel: &combined})); err == nil {
				t.Fatal("composite didn't cancel admission")
			}
		}
	})
	t.Run("timeout_cancels_waiter_before_host_cleanup", func(t *testing.T) {
		exited := make(chan struct{})
		started := make(chan struct{})
		release := make(chan struct{})
		defer func() {
			close(release)
			select {
			case <-exited:
			case <-time.After(5 * time.Second):
				t.Error("callback cleanup stalled")
			}
		}()
		_, err := baml_sdk.HostCallableTestsCallIntCallback(ctx, func(child context.Context, value int64) int64 {
			close(started)
			<-release
			defer close(exited)
			return value
		}, 1, baml_sdk.WithOptions(baml_sdk.BamlOptions{Timeout: 100 * time.Millisecond}))
		if err == nil {
			t.Fatal("deadline ignored")
		}
		select {
		case <-started:
		default:
			t.Fatal("callback didn't start")
		}
		select {
		case <-exited:
			t.Fatal("waiter blocked on callback cleanup")
		default:
		}
	})
}

// SDK_PARITY_LINT(skip): Go cancellation controls remain usable with a canceled context
func Test_cancel_controls_with_cancelled_context_go_only(t *testing.T) {
	token, err := baml.SpawnCancelTokenNew(context.Background())
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	cancel()
	if _, err := token.Cancel(ctx); err != nil {
		t.Fatal(err)
	}
	cancelled, err := token.IsCancelled(ctx)
	if err != nil || !cancelled {
		t.Fatalf("cancelled token: %v %v", cancelled, err)
	}
}
