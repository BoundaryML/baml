package sdk_test

import (
	"context"
	"errors"
	"fmt"
	"math"
	"reflect"
	"runtime"
	"strings"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	baml_sdk "baml.local/sdk/baml_sdk"
	"baml.local/sdk/baml_sdk/baml"
	baml_go "baml.local/sdk/baml_sdk/baml_go"
)

type callbackLifetimeMarker struct{ id uint64 }

var callbackLifetimeMarkerID atomic.Uint64

type callbackLifetimeError struct {
	marker *callbackLifetimeMarker
}

func (*callbackLifetimeError) Error() string { return "tracked callback error" }

func waitForFinalizers(t *testing.T, finalized *atomic.Int64, want int64) {
	t.Helper()
	deadline := time.Now().Add(5 * time.Second)
	for finalized.Load() < want && time.Now().Before(deadline) {
		_ = baml.SysCollectGarbage(context.Background())
		runtime.GC()
		runtime.Gosched()
		time.Sleep(10 * time.Millisecond)
	}
	if got := finalized.Load(); got != want {
		t.Fatalf("finalized callback identities = %d, want %d", got, want)
	}
}

func trackedCallbackError(finalized *atomic.Int64) error {
	marker := &callbackLifetimeMarker{id: callbackLifetimeMarkerID.Add(1)}
	runtime.SetFinalizer(marker, func(*callbackLifetimeMarker) { finalized.Add(1) })
	return &callbackLifetimeError{marker: marker}
}

func trackedPanicValue(finalized *atomic.Int64) any {
	marker := &callbackLifetimeMarker{id: callbackLifetimeMarkerID.Add(1)}
	runtime.SetFinalizer(marker, func(*callbackLifetimeMarker) { finalized.Add(1) })
	return &callbackLifetimeError{marker: marker}
}

func waitForCallbackStart(t *testing.T, started <-chan struct{}, done <-chan error) {
	t.Helper()
	select {
	case <-started:
		return
	case err := <-done:
		t.Fatalf("BAML call ended before dispatching callback: %v", err)
	case <-time.After(5 * time.Second):
		t.Fatal("timed out waiting for BAML callback dispatch")
	}
}

func Test_host_callable_primitive_and_multiple_arguments(t *testing.T) {
	ctx := context.Background()
	got, err := baml_sdk.HostCallableTestsCallWithCallback(ctx, func(_ context.Context, value int64) string {
		return fmt.Sprintf("got %d", value)
	}, 5)
	if err != nil || got != "got 5" {
		t.Fatalf("callback result = %q, %v", got, err)
	}

	got, err = baml_sdk.HostCallableTestsCallWithTwoArgs(ctx, func(_ context.Context, value int64, prefix string) string {
		return fmt.Sprintf("%s:%d", prefix, value)
	}, 7, "value")
	if err != nil || got != "value:7" {
		t.Fatalf("two-argument callback result = %q, %v", got, err)
	}

	integer, err := baml_sdk.HostCallableTestsCallIntCallback(ctx, func(_ context.Context, value int64) int64 {
		return value * 2
	}, 21)
	if err != nil || integer != 42 {
		t.Fatalf("integer callback result = %d, %v", integer, err)
	}
}

func Test_baml_closure_is_a_native_callable_with_host_language_arguments(t *testing.T) {
	ctx := context.Background()
	addTen, err := baml_sdk.HostCallableTestsMakeAdder(ctx, 10)
	if err != nil {
		t.Fatal(err)
	}
	if got, err := addTen(ctx, 5); err != nil || got != 15 {
		t.Fatalf("addTen(5) = %d, %v, want 15", got, err)
	}
	if got, err := addTen(ctx, 7); err != nil || got != 17 {
		t.Fatalf("addTen(7) = %d, %v, want 17", got, err)
	}
}

func Test_baml_closure_decodes_multiple_args_and_structured_return_values(t *testing.T) {
	ctx := context.Background()
	build, err := baml_sdk.HostCallableTestsMakePairBuilder(ctx, 30)
	if err != nil {
		t.Fatal(err)
	}
	ada, err := build(ctx, 12, "Ada")
	if err != nil {
		t.Fatal(err)
	}
	defer ada.Close()
	if n, _ := ada.Name(ctx); n != "Ada" {
		t.Fatalf("build(12, Ada).Name = %q", n)
	}
	if a, _ := ada.Age(ctx); a != 42 {
		t.Fatalf("build(12, Ada).Age = %d", a)
	}
	grace, err := build(ctx, 5, "Grace")
	if err != nil {
		t.Fatal(err)
	}
	defer grace.Close()
	if n, _ := grace.Name(ctx); n != "Grace" {
		t.Fatalf("build(5, Grace).Name = %q", n)
	}
	if a, _ := grace.Age(ctx); a != 35 {
		t.Fatalf("build(5, Grace).Age = %d", a)
	}
}

func Test_baml_closure_is_reusable_and_retains_mutable_captures(t *testing.T) {
	ctx := context.Background()
	nextValue, err := baml_sdk.HostCallableTestsMakeCounter(ctx, 40)
	if err != nil {
		t.Fatal(err)
	}
	if got, err := nextValue(ctx); err != nil || got != 41 {
		t.Fatalf("first counter value = %d, %v, want 41", got, err)
	}
	if got, err := nextValue(ctx); err != nil || got != 42 {
		t.Fatalf("second counter value = %d, %v, want 42", got, err)
	}
}

func optionalArgsCallback(_ context.Context,
	x int64,
	options baml_sdk.CallbackIntWithYIntWithZIntOptions,
) int64 {
	return x*100 + options.Y.Or(8)*10 + options.Z.Or(9)
}

func Test_host_callable_optional_arguments(t *testing.T) {
	ctx := context.Background()

	unsetRef, err := baml_sdk.HostCallableTestsCallCallbackWithOptionalArgsAllUnset(ctx, optionalArgsCallback, 5)
	if err != nil {
		t.Fatal(err)
	}
	defer unsetRef.Close()
	if unset, err := unsetRef.Slice(ctx, 0, 1); err != nil || !reflect.DeepEqual(unset, []int64{589}) {
		t.Fatalf("all-unset optional callback = %#v, %v; want [589]", unset, err)
	}

	partialRef, err := baml_sdk.HostCallableTestsCallCallbackWithOptionalArgsPartiallySet(ctx, optionalArgsCallback, 5)
	if err != nil {
		t.Fatal(err)
	}
	defer partialRef.Close()
	if partial, err := partialRef.Slice(ctx, 0, 2); err != nil || !reflect.DeepEqual(partial, []int64{529, 583}) {
		t.Fatalf("partially-set optional callback = %#v, %v; want [529 583]", partial, err)
	}

	allRef, err := baml_sdk.HostCallableTestsCallCallbackWithOptionalArgsAllSet(ctx, optionalArgsCallback, 5)
	if err != nil {
		t.Fatal(err)
	}
	defer allRef.Close()
	if all, err := allRef.Slice(ctx, 0, 1); err != nil || !reflect.DeepEqual(all, []int64{523}) {
		t.Fatalf("all-set optional callback = %#v, %v; want [523]", all, err)
	}
}

func Test_host_callable_nullable_optional_distinguishes_all_three_states(t *testing.T) {
	ctx := context.Background()
	callback := func(_ context.Context, x int64, options baml_sdk.CallbackIntWithValueOptionalIntOptions) int64 {
		value, supplied := options.Value.Get()
		if !supplied {
			return x * 100
		}
		if value == nil {
			return x*100 + 1
		}
		return x*100 + *value
	}
	gotRef, err := baml_sdk.HostCallableTestsCallCallbackWithNullableOptionalStates(ctx, callback, 5)
	if err != nil {
		t.Fatal(err)
	}
	defer gotRef.Close()
	if got, err := gotRef.Slice(ctx, 0, 3); err != nil || !reflect.DeepEqual(got, []int64{500, 501, 507}) {
		t.Fatalf("nullable optional states = %#v, %v; want [500 501 507]", got, err)
	}
}

func Test_host_callable_optional_names_avoid_generated_and_projection_collisions(t *testing.T) {
	callback := func(_ context.Context, options baml_sdk.CallbackWithCtxIntWithErrIntWithResultIntWithZeroIntWithBootstrapIntWithInitIntWithMainIntWithFooBarIntWithFooBarIntOptions) int64 {
		return options.Ctx.Or(0) + options.Err.Or(0) + options.Result.Or(0) +
			options.Zero.Or(0) + options.Bootstrap.Or(0) + options.Init.Or(0) +
			options.Main.Or(0) + options.FooBar.Or(0)*10 + options.FooBar_.Or(0)
	}
	got, err := baml_sdk.HostCallableTestsCallCallbackWithOptionalNameEdges(
		context.Background(),
		callback,
	)
	if err != nil || got != 117 {
		t.Fatalf("optional callback name edges = %d, %v; want 117", got, err)
	}
}

func Test_host_callable_two_cbs_callbacks_named_f_and_f_returns_both_run(t *testing.T) {
	got, err := baml_sdk.HostCallableTestsTwoCbs(
		context.Background(),
		func(_ context.Context, x int64) int64 { return x * 10 },
		func(_ context.Context, x int64) int64 { return x * 100 },
	)
	if err != nil || got != 210 {
		t.Fatalf("two_cbs = %d, %v; want 210", got, err)
	}
}

func Test_host_callable_class_argument(t *testing.T) {
	ctx := context.Background()
	person, err := baml_sdk.NewHostCallableTestsPerson(ctx, "Ada", 37)
	if err != nil {
		t.Fatal(err)
	}
	defer person.Close()
	got, err := baml_sdk.HostCallableTestsCallWithClassCallback(
		ctx,
		func(cbCtx context.Context, value *baml_sdk.HostCallableTestsPerson) string {
			name, _ := value.Name(cbCtx)
			age, _ := value.Age(cbCtx)
			return fmt.Sprintf("%s:%d", name, age)
		},
		person,
	)
	if err != nil || got != "Ada:37" {
		t.Fatalf("class callback result = %q, %v", got, err)
	}
}

func Test_host_callable_structured_round_trips(t *testing.T) {
	ctx := context.Background()
	person, err := baml_sdk.NewHostCallableTestsPerson(ctx, "Grace", 45)
	if err != nil {
		t.Fatal(err)
	}
	defer person.Close()
	gotPerson, err := baml_sdk.HostCallableTestsCallClassRoundtripCallback(ctx, func(cbCtx context.Context, value *baml_sdk.HostCallableTestsPerson) *baml_sdk.HostCallableTestsPerson {
		age, _ := value.Age(cbCtx)
		_ = value.SetAge(cbCtx, age+1)
		return value
	}, person)
	if err != nil || gotPerson != person {
		t.Fatalf("class round trip = %#v, %v", gotPerson, err)
	}
	if age, err := gotPerson.Age(ctx); err != nil || age != 46 {
		t.Fatalf("Age = %d, %v", age, err)
	}

	gotMood, err := baml_sdk.HostCallableTestsCallEnumRoundtripCallback(ctx, func(_ context.Context, value baml_sdk.HostCallableTestsCallbackMood) baml_sdk.HostCallableTestsCallbackMood {
		if value == baml_sdk.HostCallableTestsCallbackMoodHAPPY {
			return baml_sdk.HostCallableTestsCallbackMoodSAD
		}
		return baml_sdk.HostCallableTestsCallbackMoodHAPPY
	}, baml_sdk.HostCallableTestsCallbackMoodHAPPY)
	if err != nil || gotMood != baml_sdk.HostCallableTestsCallbackMoodSAD {
		t.Fatalf("enum round trip = %q, %v", gotMood, err)
	}

	inList, err := baml_sdk.NewListRef[int64](ctx, 1, 2)
	if err != nil {
		t.Fatal(err)
	}
	defer inList.Close()
	gotList, err := baml_sdk.HostCallableTestsCallListRoundtripCallback(ctx, func(cbCtx context.Context, values *baml_sdk.ListRef[int64]) *baml_sdk.ListRef[int64] {
		_ = values.Push(cbCtx, 3)
		return values
	}, inList)
	if err != nil || gotList != inList {
		t.Fatalf("list round trip = %#v, %v", gotList, err)
	}
	if sl, err := gotList.Slice(ctx, 0, 3); err != nil || !reflect.DeepEqual(sl, []int64{1, 2, 3}) {
		t.Fatalf("list slice = %#v, %v", sl, err)
	}

	inMap, err := baml_sdk.NewMapRefFrom[string, int64](ctx, map[string]int64{"one": 1})
	if err != nil {
		t.Fatal(err)
	}
	defer inMap.Close()
	gotMap, err := baml_sdk.HostCallableTestsCallMapRoundtripCallback(ctx, func(cbCtx context.Context, values *baml_sdk.MapRef[string, int64]) *baml_sdk.MapRef[string, int64] {
		_ = values.Set(cbCtx, "two", 2)
		return values
	}, inMap)
	if err != nil || gotMap != inMap {
		t.Fatalf("map round trip = %#v, %v", gotMap, err)
	}
	if v, ok, err := gotMap.Get(ctx, "two"); err != nil || !ok || v != 2 {
		t.Fatalf("map[two] = %d, %v, %v", v, ok, err)
	}
}

func Test_host_callable_closed_union_round_trips(t *testing.T) {
	ctx := context.Background()
	input := baml_sdk.NewIntOrStringFromInt(7)
	got, err := baml_sdk.HostCallableTestsCallUnionRoundtripCallback(ctx, func(_ context.Context, value baml_sdk.IntOrString) baml_sdk.IntOrString {
		if arm, ok := value.(baml_sdk.IntOrStringInt); !ok || arm.Value != 7 {
			t.Fatalf("union callback input = %#v", value)
		}
		return baml_sdk.NewIntOrStringFromString("seven")
	}, input)
	if err != nil {
		t.Fatal(err)
	}
	if arm, ok := got.(baml_sdk.IntOrStringString); !ok || arm.Value != "seven" {
		t.Fatalf("union callback output = %#v", got)
	}

	nullable, err := baml_sdk.HostCallableTestsCallNullableUnionRoundtripCallback(ctx, func(_ context.Context, value baml_sdk.IntOrString) baml_sdk.IntOrString {
		if value != nil {
			t.Fatalf("nullable union input = %#v; want nil", value)
		}
		return baml_sdk.NewIntOrStringFromInt(11)
	}, nil)
	if err != nil || nullable == nil {
		t.Fatalf("nullable union output = %#v, %v", nullable, err)
	}
	if arm, ok := nullable.(baml_sdk.IntOrStringInt); !ok || arm.Value != 11 {
		t.Fatalf("nullable union arm = %#v", nullable)
	}
	nullable, err = baml_sdk.HostCallableTestsCallNullableUnionRoundtripCallback(ctx, func(context.Context, baml_sdk.IntOrString) baml_sdk.IntOrString {
		return nil
	}, nullable)
	if err != nil || nullable != nil {
		t.Fatalf("nullable union null return = %#v, %v", nullable, err)
	}
}

func Test_host_callable_closed_union_containers_and_nominal_arms(t *testing.T) {
	ctx := context.Background()
	listInput, err := baml_sdk.NewListRef[baml_sdk.IntOrString](
		ctx,
		baml_sdk.NewIntOrStringFromString("one"),
		baml_sdk.NewIntOrStringFromInt(2),
	)
	if err != nil {
		t.Fatal(err)
	}
	defer listInput.Close()
	list, err := baml_sdk.HostCallableTestsCallUnionListRoundtripCallback(ctx, func(cbCtx context.Context, values *baml_sdk.ListRef[baml_sdk.IntOrString]) *baml_sdk.ListRef[baml_sdk.IntOrString] {
		_ = values.Push(cbCtx, baml_sdk.NewIntOrStringFromString("three"))
		return values
	}, listInput)
	if err != nil {
		t.Fatal(err)
	}
	if n, err := list.Len(ctx); err != nil || n != 3 {
		t.Fatalf("nested union list len = %d, %v", n, err)
	}
	last, err := list.Get(ctx, 2)
	if err != nil {
		t.Fatal(err)
	}
	if arm, ok := last.(baml_sdk.IntOrStringString); !ok || arm.Value != "three" {
		t.Fatalf("nested union list arm = %#v", last)
	}

	mapInput, err := baml_sdk.NewMapRefFrom[string, baml_sdk.IntOrString](ctx, map[string]baml_sdk.IntOrString{
		"label": baml_sdk.NewIntOrStringFromString("ok"),
	})
	if err != nil {
		t.Fatal(err)
	}
	defer mapInput.Close()
	unionMap, err := baml_sdk.HostCallableTestsCallUnionMapRoundtripCallback(ctx, func(cbCtx context.Context, values *baml_sdk.MapRef[string, baml_sdk.IntOrString]) *baml_sdk.MapRef[string, baml_sdk.IntOrString] {
		_ = values.Set(cbCtx, "answer", baml_sdk.NewIntOrStringFromInt(42))
		return values
	}, mapInput)
	if err != nil {
		t.Fatal(err)
	}
	ans, ok, err := unionMap.Get(ctx, "answer")
	if err != nil || !ok {
		t.Fatalf("nested union map[answer]: ok=%v err=%v", ok, err)
	}
	if arm, ok := ans.(baml_sdk.IntOrStringInt); !ok || arm.Value != 42 {
		t.Fatalf("nested union map arm = %#v", ans)
	}

	ada, err := baml_sdk.NewHostCallableTestsPerson(ctx, "Ada", 37)
	if err != nil {
		t.Fatal(err)
	}
	defer ada.Close()
	person := baml_sdk.NewCallbackMoodOrPersonOrStringFromPerson(ada)
	nominal, err := baml_sdk.HostCallableTestsCallNominalUnionRoundtripCallback(ctx, func(cbCtx context.Context, value baml_sdk.CallbackMoodOrPersonOrString) baml_sdk.CallbackMoodOrPersonOrString {
		gotPerson, ok := value.(*baml_sdk.HostCallableTestsPerson)
		if !ok || gotPerson != ada {
			t.Fatalf("nominal union input = %#v", value)
		}
		return baml_sdk.NewCallbackMoodOrPersonOrStringFromCallbackMood(baml_sdk.HostCallableTestsCallbackMoodHAPPY)
	}, person)
	if err != nil {
		t.Fatal(err)
	}
	if arm, ok := nominal.(baml_sdk.CallbackMoodOrPersonOrStringCallbackMood); !ok || arm.Value != baml_sdk.HostCallableTestsCallbackMoodHAPPY {
		t.Fatalf("nominal union output = %#v", nominal)
	}
}

func Test_host_callable_closed_union_literal_optional_and_selected_empty_container_arms(t *testing.T) {
	ctx := context.Background()
	literalInput := baml_sdk.NewFirstOrIntOrSecondFromFirst()
	literal, err := baml_sdk.HostCallableTestsCallLiteralUnionRoundtripCallback(ctx, func(_ context.Context, value baml_sdk.FirstOrIntOrSecond) baml_sdk.FirstOrIntOrSecond {
		if arm, ok := value.(baml_sdk.FirstOrIntOrSecondFirst); !ok || arm.Value != "first" {
			t.Fatalf("literal union input = %#v", value)
		}
		return baml_sdk.NewFirstOrIntOrSecondFromInt(9)
	}, literalInput)
	if err != nil {
		t.Fatal(err)
	}
	if arm, ok := literal.(baml_sdk.FirstOrIntOrSecondInt); !ok || arm.Value != 9 {
		t.Fatalf("literal union output = %#v", literal)
	}

	statesRef, err := baml_sdk.HostCallableTestsCallCallbackWithOptionalUnionStates(ctx, func(_ context.Context, options baml_sdk.CallbackWithValueOptionalStringOrIntOptions) int64 {
		value, supplied := options.Value.Get()
		if !supplied {
			return 0
		}
		if value == nil {
			return 1
		}
		if _, ok := value.(baml_sdk.IntOrStringString); ok {
			return 2
		}
		if _, ok := value.(baml_sdk.IntOrStringInt); ok {
			return 3
		}
		return -1
	})
	if err != nil {
		t.Fatal(err)
	}
	defer statesRef.Close()
	if states, err := statesRef.Slice(ctx, 0, 4); err != nil || !reflect.DeepEqual(states, []int64{0, 1, 2, 3}) {
		t.Fatalf("optional union states = %#v, %v", states, err)
	}

	emptyIntRef, err := baml_sdk.NewListRef[int64](ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer emptyIntRef.Close()
	emptyStrRef, err := baml_sdk.NewListRef[string](ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer emptyStrRef.Close()
	emptyInts := baml_sdk.NewIntListOrStringListFromIntList(emptyIntRef)
	emptyStrings, err := baml_sdk.HostCallableTestsCallOverlappingContainerUnionCallback(ctx, func(cbCtx context.Context, value baml_sdk.IntListOrStringList) baml_sdk.IntListOrStringList {
		arm, ok := value.(baml_sdk.IntListOrStringListIntList)
		if !ok {
			t.Fatalf("selected empty int-list arm = %#v (%T)", value, value)
		}
		if n, err := arm.Value.Len(cbCtx); err != nil || n != 0 {
			t.Fatalf("selected empty int-list len = %d, %v", n, err)
		}
		return baml_sdk.NewIntListOrStringListFromStringList(emptyStrRef)
	}, emptyInts)
	if err != nil {
		t.Fatal(err)
	}
	if arm, ok := emptyStrings.(baml_sdk.IntListOrStringListStringList); !ok || arm.Value != emptyStrRef {
		t.Fatalf("selected empty string-list arm = %#v", emptyStrings)
	}
}

func Test_host_callable_media_round_trip(t *testing.T) {
	mime := "image/png"
	image, err := baml_go.NewImageFromUrl("https://example.com/callback.png", &mime)
	if err != nil {
		t.Fatal(err)
	}
	got, err := baml_sdk.HostCallableTestsCallMediaRoundtripCallback(context.Background(), func(_ context.Context, value baml_go.Image) baml_go.Image {
		return value
	}, image)
	if err != nil {
		t.Fatal(err)
	}
	url, err := got.Url()
	if err != nil || url == nil || *url != "https://example.com/callback.png" {
		t.Fatalf("media callback URL = %#v, %v", url, err)
	}
}

func Test_host_callable_repeated_and_concurrent_reuse(t *testing.T) {
	ctx := context.Background()
	var calls atomic.Int64
	callback := func(_ context.Context, value int64) string {
		calls.Add(1)
		return fmt.Sprintf("item-%d", value)
	}
	gotRef, err := baml_sdk.HostCallableTestsCallRepeatedly(ctx, callback, 5)
	if err != nil {
		t.Fatal(err)
	}
	defer gotRef.Close()
	if got, err := gotRef.Slice(ctx, 0, 5); err != nil || !reflect.DeepEqual(got, []string{"item-0", "item-1", "item-2", "item-3", "item-4"}) {
		t.Fatalf("repeated callback result = %#v, %v", got, err)
	}

	const workers = 8
	var wait sync.WaitGroup
	errorsSeen := make(chan error, workers)
	for index := 0; index < workers; index++ {
		wait.Add(1)
		go func(index int) {
			defer wait.Done()
			value, err := baml_sdk.HostCallableTestsCallWithCallback(ctx, callback, int64(index))
			if err != nil {
				errorsSeen <- err
				return
			}
			if want := fmt.Sprintf("item-%d", index); value != want {
				errorsSeen <- fmt.Errorf("result %q, want %q", value, want)
			}
		}(index)
	}
	wait.Wait()
	close(errorsSeen)
	for err := range errorsSeen {
		t.Error(err)
	}
}

func Test_host_callable_declared_throw_is_catchable(t *testing.T) {
	got, err := baml_sdk.HostCallableTestsCallWithThrowing(
		context.Background(),
		func(context.Context, int64) (string, error) { return "", errors.New("callback failed") },
		1,
	)
	if err != nil || got != "caught:Error" {
		t.Fatalf("caught callback error = %q, %v", got, err)
	}
}

func Test_host_callable_panic_does_not_cross_cgo_boundary(t *testing.T) {
	_, err := baml_sdk.HostCallableTestsCallWithCallback(
		context.Background(),
		func(context.Context, int64) string { panic("callback exploded") },
		1,
	)
	if err == nil {
		t.Fatal("panicking callback unexpectedly succeeded")
	}
}

func Test_host_callable_failure_under_open_throws_is_catchable(t *testing.T) {
	ctx := context.Background()
	for _, test := range []struct {
		name     string
		callback func(context.Context) int64
	}{
		{"panic", func(context.Context) int64 { panic("callback exploded") }},
		{"goexit", func(context.Context) int64 {
			runtime.Goexit()
			return 1
		}},
	} {
		t.Run(test.name, func(t *testing.T) {
			got, err := baml_sdk.HostCallableTestsCallbackErrorCaught(ctx, test.callback)
			if err != nil || got != 0 {
				t.Fatalf("caught callback failure = %d, %v; want 0, nil", got, err)
			}
			_, err = baml_sdk.HostCallableTestsCallbackErrorRethrown(ctx, test.callback)
			var failure *baml_go.BamlError
			if !errors.As(err, &failure) || failure.Kind != "error" || failure.ClassName != "baml.errors.HostCallable" {
				t.Fatalf("rethrown callback failure = %#v; want a thrown baml.errors.HostCallable", err)
			}
		})
	}
}

func Test_host_callable_cancellation_while_dispatched(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	started := make(chan struct{})
	release := make(chan struct{})
	done := make(chan error, 1)
	go func() {
		_, err := baml_sdk.HostCallableTestsCallWithCallback(ctx, func(context.Context, int64) string {
			close(started)
			<-release
			return "late"
		}, 1)
		done <- err
	}()
	waitForCallbackStart(t, started, done)
	cancel()
	if err := <-done; !errors.Is(err, context.Canceled) {
		t.Fatalf("cancelled callback call returned %v", err)
	}
	close(release)
}

func Test_host_callable_void_signatures(t *testing.T) {
	var seen atomic.Int64
	got, err := baml_sdk.HostCallableTestsCallVoidCallback(context.Background(), func(_ context.Context, value int64) {
		seen.Store(value)
	}, 42)
	if err != nil || got != 42 || seen.Load() != 42 {
		t.Fatalf("void callback = %d, seen %d, error %v", got, seen.Load(), err)
	}

	if err := baml_sdk.HostCallableTestsCallThrowingVoidCallback(context.Background(), func(context.Context, int64) error { return nil }, 1); err != nil {
		t.Fatalf("throwing void callback success = %v", err)
	}
	if err := baml_sdk.HostCallableTestsCallThrowingVoidCallback(context.Background(), func(context.Context, int64) error {
		return errors.New("void failed")
	}, 1); err == nil {
		t.Fatal("throwing void callback error unexpectedly succeeded")
	}
	if _, err := baml_sdk.HostCallableTestsCallVoidCallback(context.Background(), func(context.Context, int64) {
		panic("void panic")
	}, 1); err == nil {
		t.Fatal("panicking void callback unexpectedly succeeded")
	}

	ctx := context.Background()
	var mu sync.Mutex
	var calls []string
	record := func(call string) {
		mu.Lock()
		defer mu.Unlock()
		calls = append(calls, call)
	}
	got, err = baml_sdk.HostCallableTestsCallVoidCallbackTwoArgs(ctx, func(_ context.Context, value int64, label string) {
		record(fmt.Sprintf("%d:%s", value, label))
	}, 2, "two")
	if err != nil || got != 2 {
		t.Fatalf("two-argument void callback = %d, error %v", got, err)
	}
	got, err = baml_sdk.HostCallableTestsCallVoidCallbackThreeArgs(ctx, func(_ context.Context, value int64, label string, flag bool) {
		record(fmt.Sprintf("%d:%s:%t", value, label, flag))
	}, 3, "three", true)
	if err != nil || got != 3 {
		t.Fatalf("three-argument void callback = %d, error %v", got, err)
	}

	nothing, err := baml_sdk.HostCallableTestsMakeVoidCallback(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if err := nothing(ctx); err != nil {
		t.Fatalf("nothing() = %v", err)
	}

	forward, err := baml_sdk.HostCallableTestsMakeVoidForwarder(ctx, func(_ context.Context, value int64, label string) error {
		if value < 0 {
			return errors.New("void failed")
		}
		record(fmt.Sprintf("%d:%s", value, label))
		return nil
	})
	if err != nil {
		t.Fatal(err)
	}
	if err := forward(ctx, 5, "five"); err != nil {
		t.Fatalf("forward(5, five) = %v", err)
	}
	if err := forward(ctx, -1, "negative"); err == nil {
		t.Fatal("forward(-1, negative) unexpectedly succeeded")
	}
	if err := forward(ctx, 6, "six"); err != nil {
		t.Fatalf("forward(6, six) = %v", err)
	}

	mu.Lock()
	defer mu.Unlock()
	if want := []string{"2:two", "3:three:true", "5:five", "6:six"}; !reflect.DeepEqual(calls, want) {
		t.Fatalf("void callbacks saw %v, want %v", calls, want)
	}
}

func Test_nil_host_callable_fails_before_dispatch(t *testing.T) {
	var callback func(context.Context, int64) string
	_, err := baml_sdk.HostCallableTestsIgnoreCallback(context.Background(), callback)
	if err == nil || !strings.Contains(err.Error(), `argument "callback"`) || !strings.Contains(err.Error(), "host callable is nil") {
		t.Fatalf("nil callback error = %v", err)
	}
}

func Test_host_callable_reentrant_call_does_not_deadlock(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	got, err := baml_sdk.HostCallableTestsCallWithCallback(ctx, func(context.Context, int64) string {
		inner, innerErr := baml_sdk.HelloWorld(ctx)
		if innerErr != nil {
			return "inner-error:" + innerErr.Error()
		}
		return inner
	}, 1)
	if err != nil || got != "hello world" {
		t.Fatalf("reentrant callback = %q, %v", got, err)
	}
}

func Test_host_callable_late_and_uncaught_failures_release_native_identity(t *testing.T) {
	const repetitions = 16
	var finalized atomic.Int64
	for index := 0; index < repetitions; index++ {
		_, err := baml_sdk.HostCallableTestsPropagateThrowingCallback(context.Background(), func(context.Context, int64) (string, error) {
			return "", trackedCallbackError(&finalized)
		}, 1)
		if err == nil {
			t.Fatal("uncaught callback error unexpectedly succeeded")
		}
		_, err = baml_sdk.HostCallableTestsCallWithCallback(context.Background(), func(context.Context, int64) string {
			panic(trackedPanicValue(&finalized))
		}, 1)
		if err == nil {
			t.Fatal("uncaught callback panic unexpectedly succeeded")
		}
	}
	waitForFinalizers(t, &finalized, 2*repetitions)

	for index := 0; index < repetitions; index++ {
		ctx, cancel := context.WithCancel(context.Background())
		started := make(chan struct{})
		release := make(chan struct{})
		done := make(chan error, 1)
		go func(panicLate bool) {
			if panicLate {
				_, err := baml_sdk.HostCallableTestsCallWithCallback(ctx, func(context.Context, int64) string {
					close(started)
					<-release
					panic(trackedPanicValue(&finalized))
				}, 1)
				done <- err
				return
			}
			_, err := baml_sdk.HostCallableTestsPropagateThrowingCallback(ctx, func(context.Context, int64) (string, error) {
				close(started)
				<-release
				return "", trackedCallbackError(&finalized)
			}, 1)
			done <- err
		}(index%2 == 1)
		waitForCallbackStart(t, started, done)
		cancel()
		if err := <-done; !errors.Is(err, context.Canceled) {
			t.Fatalf("late callback cancellation = %v", err)
		}
		close(release)
	}
	waitForFinalizers(t, &finalized, 3*repetitions)
}

func Test_host_callables_throwing_callable_bamlerror_wrapping_codegenned_class_is_caught_in_baml(t *testing.T) {
	ctx := context.Background()
	got, err := baml_sdk.HostCallableTestsCallWithTypedThrows(ctx, func(cbCtx context.Context, _ int64) (string, error) {
		fields, err := baml_sdk.NewListRef[string](cbCtx, "name", "age", "email", "phone")
		if err != nil {
			return "", err
		}
		valErr, err := baml_sdk.NewHostCallableTestsValidationError(cbCtx, 4, "bad shape", fields)
		if err != nil {
			return "", err
		}
		return "", baml_go.Throw(valErr)
	}, 1)
	if err != nil || got != "caught: bad shape" {
		t.Fatalf("typed callback throw = %q, %v; want \"caught: bad shape\"", got, err)
	}
}

func Test_host_callables_throwing_callable_bamlerror_propagates_back_with_typed_fields(t *testing.T) {
	ctx := context.Background()
	_, err := baml_sdk.HostCallableTestsCallWithTypedThrowsPropagating(ctx, func(cbCtx context.Context, _ int64) (string, error) {
		fields, err := baml_sdk.NewListRef[string](cbCtx, "x", "y")
		if err != nil {
			return "", err
		}
		valErr, err := baml_sdk.NewHostCallableTestsValidationError(cbCtx, 7, "propagated through", fields)
		if err != nil {
			return "", err
		}
		return "", baml_go.Throw(valErr)
	}, 1)
	var thrown *baml_sdk.ThrownError[*baml_sdk.HostCallableTestsValidationError]
	if !errors.As(err, &thrown) {
		t.Fatalf("propagated typed throw = %#v (%T); want *ThrownError[*HostCallableTestsValidationError]", err, err)
	}
	if code, err := thrown.Value.Code(ctx); err != nil || code != 7 {
		t.Fatalf("Code = %d, %v", code, err)
	}
	if msg, err := thrown.Value.Message(ctx); err != nil || msg != "propagated through" {
		t.Fatalf("Message = %q, %v", msg, err)
	}
	fields, err := thrown.Value.Fields(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if sl, err := fields.Slice(ctx, 0, 2); err != nil || !reflect.DeepEqual(sl, []string{"x", "y"}) {
		t.Fatalf("Fields = %#v, %v", sl, err)
	}
}

// SDK_PARITY_LINT(skip): Go's completion classification of a value thrown as a Go type other than the declared one
func Test_host_callables_thrown_value_of_another_go_type_is_a_contract_violation(t *testing.T) {
	_, err := baml_sdk.HostCallableTestsCallWithTypedThrows(context.Background(), func(context.Context, int64) (string, error) {
		return "", baml_go.Throw("not a ValidationError")
	}, 1)
	var failure *baml_go.BamlError
	if !errors.As(err, &failure) || failure.Kind != "panic" || failure.ClassName != "baml.panics.HostContractViolation" ||
		!strings.Contains(failure.Message, "threw a Go string") {
		t.Fatalf("mistyped callback throw = %#v; want a baml.panics.HostContractViolation panic naming the Go type", err)
	}
}

// SDK_PARITY_LINT(skip): Go's completion classification of a returned value that does not fit its declared type
func Test_host_callables_non_finite_json_result_is_a_contract_violation(t *testing.T) {
	_, err := baml_sdk.GoJsonTestsCallJsonCallback(context.Background(), func(context.Context, any) any {
		return math.NaN()
	}, int64(1))
	var failure *baml_go.BamlError
	if !errors.As(err, &failure) || failure.Kind != "panic" || failure.ClassName != "baml.panics.HostContractViolation" {
		t.Fatalf("non-finite JSON callback result = %#v; want a baml.panics.HostContractViolation panic", err)
	}
}

// SDK_PARITY_LINT(skip): Go's completion classification of a BAML error a callback forwards by panicking with it
func Test_host_callables_baml_error_panicked_with_is_thrown_on(t *testing.T) {
	ctx := context.Background()
	_, err := baml_sdk.HostCallableTestsCallbackErrorRethrown(ctx, func(ctx context.Context) int64 {
		_, err := baml_sdk.ThrowsTestThrowMyError(ctx)
		panic(err)
	})
	var thrown *baml_sdk.ThrownError[*baml_sdk.ThrowsTestMyError]
	if !errors.As(err, &thrown) {
		t.Fatalf("forwarded BAML error = %#v (%T); want *ThrownError[*ThrowsTestMyError]", err, err)
	}
	if code, err := thrown.Value.Code(ctx); err != nil || code != 42 {
		t.Fatalf("Code = %d, %v", code, err)
	}
	if detail, err := thrown.Value.Detail(ctx); err != nil || detail != "boom" {
		t.Fatalf("Detail = %q, %v", detail, err)
	}
}

// SDK_PARITY_LINT(skip): Go's completion classification of a forwarded BAML error held to the declared throws type
func Test_host_callables_forwarded_baml_error_is_held_to_the_declared_throws(t *testing.T) {
	ctx := context.Background()
	_, err := baml_sdk.HostCallableTestsPropagateThrowingCallback(ctx, func(ctx context.Context, _ int64) (string, error) {
		_, err := baml_sdk.ThrowsTestThrowMyError(ctx)
		return "", err
	}, 1)
	var failure *baml_go.BamlError
	if !errors.As(err, &failure) || failure.Kind != "panic" || failure.ClassName != "baml.panics.HostContractViolation" {
		t.Fatalf("forwarded undeclared BAML error = %#v; want a baml.panics.HostContractViolation panic", err)
	}
}

// SDK_PARITY_LINT(skip): pins a typed SDK's completion of a forwarded panic under a single-class throws
func Test_host_callables_forwarded_panic_stays_a_panic_under_a_declared_throws_class(t *testing.T) {
	ctx := context.Background()
	got, err := baml_sdk.HostCallableTestsCallWithThrowing(ctx, func(ctx context.Context, _ int64) (string, error) {
		return "", baml_sdk.ThrowsTestDoPanic(ctx, "forwarded")
	}, 1)
	var failure *baml_go.BamlError
	if !errors.As(err, &failure) || failure.Kind != "panic" || failure.ClassName != "baml.panics.UserPanic" {
		t.Fatalf("forwarded BAML panic = %q, %#v; want the baml.panics.UserPanic panic", got, err)
	}
}
