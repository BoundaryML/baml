package sdk_test

import (
	"context"
	"errors"
	"reflect"
	"strings"
	"testing"
	"time"

	"baml.local/sdk/baml_sdk"
	"baml.local/sdk/baml_sdk/baml_go"
)

var (
	_ func(*baml_sdk.MethodSelfEdgesMethodSelfEdges, context.Context, string, ...baml_go.CallOption) (string, error) = (*baml_sdk.MethodSelfEdgesMethodSelfEdges).ThrowError
	_ func(*baml_sdk.MethodSelfEdgesMethodSelfEdges, context.Context, string, ...baml_go.CallOption) error           = (*baml_sdk.MethodSelfEdgesMethodSelfEdges).Panic
	_ func(*baml_sdk.MethodSelfEdgesMethodSelfEdges, context.Context, int64, ...baml_go.CallOption) error            = (*baml_sdk.MethodSelfEdgesMethodSelfEdges).SleepMs
	_ func(
		*baml_sdk.MethodSelfEdgesMethodSelfEdges,
		context.Context,
		baml_go.Image,
		...baml_sdk.MethodSelfEdgesMethodSelfEdgesRoundTripImageOption,
	) (baml_go.Image, error) = (*baml_sdk.MethodSelfEdgesMethodSelfEdges).RoundTripImage
	_ func(string) baml_sdk.MethodSelfEdgesMethodSelfEdgesRoundTripImageOption = baml_sdk.WithMethodSelfEdgesMethodSelfEdgesRoundTripImageExpectedReceiver
)

func Test_instance_methods_on_classes_round_trip(t *testing.T) {
	ctx := context.Background()
	greeter, err := baml_sdk.MethodsOnClassesGreeterCreate(ctx, "hopper")
	if err != nil {
		t.Fatal(err)
	}
	defer greeter.Close()
	if name, err := greeter.Name(ctx); err != nil || name != "hopper" {
		t.Fatalf("GreeterCreate().Name = %q, %v", name, err)
	}
	if got, err := greeter.Who(ctx); err != nil || got != "hopper" {
		t.Fatalf("Who() = %q, %v", got, err)
	}
	if got, err := greeter.Greet(ctx, "hello"); err != nil || got != "hello" {
		t.Fatalf("Greet() = %q, %v", got, err)
	}
}

func Test_instance_method_optional_arguments(t *testing.T) {
	ctx := context.Background()
	box, err := baml_sdk.OptBoxMake(ctx, 3)
	if err != nil {
		t.Fatal(err)
	}
	defer box.Close()
	if base, err := box.Base(ctx); err != nil || base != 10 {
		t.Fatalf("OptBoxMake(default).Base = %d, %v", base, err)
	}
	override := int64(4)
	box2, err := baml_sdk.OptBoxMake(ctx, 3, baml_sdk.WithOptBoxMakeOpt1(&override))
	if err != nil {
		t.Fatal(err)
	}
	defer box2.Close()
	if base, err := box2.Base(ctx); err != nil || base != 7 {
		t.Fatalf("OptBoxMake(override).Base = %d, %v", base, err)
	}
	box3, err := baml_sdk.NewOptBox(ctx, 10)
	if err != nil {
		t.Fatal(err)
	}
	defer box3.Close()
	want := []*int64{int64Pointer(10), int64Pointer(1), int64Pointer(5)}
	gotRef, err := box3.Probe(ctx, 1)
	if err != nil {
		t.Fatal(err)
	}
	defer gotRef.Close()
	if got, err := gotRef.Slice(ctx, 0, 3); err != nil || !reflect.DeepEqual(got, want) {
		t.Fatalf("Probe(default) = %#v, %v, want %#v", got, err, want)
	}
	want = []*int64{int64Pointer(10), int64Pointer(1), int64Pointer(8)}
	gotRef2, err := box3.Probe(ctx, 1, baml_sdk.WithOptBoxProbeOpt1(int64Pointer(8)))
	if err != nil {
		t.Fatal(err)
	}
	defer gotRef2.Close()
	if got, err := gotRef2.Slice(ctx, 0, 3); err != nil || !reflect.DeepEqual(got, want) {
		t.Fatalf("Probe(override) = %#v, %v, want %#v", got, err, want)
	}
}

func Test_method_self_all_supported_positions_round_trip(t *testing.T) {
	ctx := context.Background()
	value, err := baml_sdk.NewMethodSelfEdgesMethodSelfEdges(ctx, "edge")
	if err != nil {
		t.Fatal(err)
	}
	defer value.Close()

	if got, err := value.Clone(ctx); err != nil || got != value {
		t.Fatalf("Clone() = %#v, %v, want %#v", got, err, value)
	}
	if got, err := value.Nullable(ctx); err != nil || got != nil {
		t.Fatalf("Nullable(default) = %#v, %v, want nil", got, err)
	}
	if got, err := value.Nullable(ctx, baml_sdk.WithMethodSelfEdgesMethodSelfEdgesNullableValue(value)); err != nil || got != value {
		t.Fatalf("Nullable(value) = %#v, %v, want %#v", got, err, value)
	}

	list, err := baml_sdk.NewListRef[*baml_sdk.MethodSelfEdgesMethodSelfEdges](ctx, value)
	if err != nil {
		t.Fatal(err)
	}
	defer list.Close()
	if got, err := value.List(ctx, list); err != nil || got != list {
		t.Fatalf("List() = %#v, %v, want %#v", got, err, list)
	}
	values, err := baml_sdk.NewMapRefFrom[string, *baml_sdk.MethodSelfEdgesMethodSelfEdges](ctx, map[string]*baml_sdk.MethodSelfEdgesMethodSelfEdges{"value": value})
	if err != nil {
		t.Fatal(err)
	}
	defer values.Close()
	if got, err := value.Map(ctx, values); err != nil || got != values {
		t.Fatalf("Map() = %#v, %v, want %#v", got, err, values)
	}
	if got, err := value.Alias(ctx, value); err != nil || got != value {
		t.Fatalf("Alias() = %#v, %v, want %#v", got, err, value)
	}

	union := baml_sdk.NewMethodSelfEdgesOrStringFromMethodSelfEdges(value)
	gotUnion, err := value.Union(ctx, union)
	if err != nil {
		t.Fatal(err)
	}
	gotValue, ok := gotUnion.(*baml_sdk.MethodSelfEdgesMethodSelfEdges)
	if !ok || gotValue != value {
		t.Fatalf("Union(Self) = %#v, %v", gotValue, ok)
	}
	textUnion := baml_sdk.NewMethodSelfEdgesOrStringFromString("text")
	gotUnion, err = value.Union(ctx, textUnion)
	if err != nil {
		t.Fatal(err)
	}
	if arm, ok := gotUnion.(baml_sdk.MethodSelfEdgesOrStringString); !ok || arm.Value != "text" {
		t.Fatalf("Union(string) = %#v, %v", gotUnion, ok)
	}
}

func Test_empty_class_self_round_trip(t *testing.T) {
	ctx := context.Background()
	value, err := baml_sdk.NewMethodSelfEdgesEmptyMethodSelf(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer value.Close()
	got, err := value.Identity(ctx)
	if err != nil || got != value {
		t.Fatalf("Identity() = %#v, %v, want %#v", got, err, value)
	}
}

func Test_method_generated_name_collisions_stay_callable(t *testing.T) {
	ctx := context.Background()
	value, err := baml_sdk.NewMethodSelfEdgesMethodSelfEdges(ctx, "edge")
	if err != nil {
		t.Fatal(err)
	}
	defer value.Close()
	if got, err := value.BAMLClassName_(ctx); err != nil || got != "edge" {
		t.Fatalf("BAMLClassName_() = %q, %v", got, err)
	}
	if got, err := value.RoundTrip_fb92160d(ctx); err != nil || got != "edge" {
		t.Fatalf("projected collision method = %q, %v", got, err)
	}
	want := []string{"ctx", "err", "result", "zero", "bootstrap", "receiver"}
	gotRef, err := value.ProtectedLocals(ctx, want[0], want[1], want[2], want[3], want[4], want[5])
	if err != nil {
		t.Fatal(err)
	}
	defer gotRef.Close()
	if got, err := gotRef.Slice(ctx, 0, len(want)); err != nil || !reflect.DeepEqual(got, want) {
		t.Fatalf("ProtectedLocals() = %#v, %v, want %#v", got, err, want)
	}
}

func Test_instance_method_throw_preserves_current_go_error_contract(t *testing.T) {
	ctx := context.Background()
	value, err := baml_sdk.NewMethodSelfEdgesMethodSelfEdges(ctx, "edge")
	if err != nil {
		t.Fatal(err)
	}
	defer value.Close()
	got, err := value.ThrowError(ctx, "broken")
	if got != "" || err == nil {
		t.Fatalf("ThrowError() = %q, %v", got, err)
	}
	const wantFirstLine = "BAML error: user.method_self_edges.MethodSelfError: edge:broken"
	lines := strings.Split(err.Error(), "\n")
	if lines[0] != wantFirstLine {
		t.Fatalf("throw kind/FQN/message = %q, want %q", lines[0], wantFirstLine)
	}
	const wantTraceSuffix = ".MethodSelfEdges.throw_error"
	if len(lines) != 2 || !strings.HasPrefix(lines[1], `    File "`) || !strings.HasSuffix(lines[1], wantTraceSuffix) {
		t.Fatalf("throw trace = %#v", lines[1:])
	}
}

func Test_instance_never_method_has_error_only_signature_and_returns_panic(t *testing.T) {
	ctx := context.Background()
	value, err := baml_sdk.NewMethodSelfEdgesMethodSelfEdges(ctx, "edge")
	if err != nil {
		t.Fatal(err)
	}
	defer value.Close()
	var panicMethod func(context.Context, string, ...baml_go.CallOption) error = value.Panic
	err = panicMethod(ctx, "boom")
	if err == nil {
		t.Fatal("Panic() returned nil")
	}
	const wantFirstLine = "BAML panic: baml.panics.UserPanic: edge:boom"
	lines := strings.Split(err.Error(), "\n")
	if lines[0] != wantFirstLine {
		t.Fatalf("panic kind/FQN/message = %q, want %q", lines[0], wantFirstLine)
	}
	const wantTraceSuffix = ".MethodSelfEdges.panic"
	if len(lines) != 2 || !strings.HasPrefix(lines[1], `    File "`) || !strings.HasSuffix(lines[1], wantTraceSuffix) {
		t.Fatalf("panic trace = %#v", lines[1:])
	}
}

func Test_instance_method_cancellation_returns_exact_context_error(t *testing.T) {
	value, err := baml_sdk.NewMethodSelfEdgesMethodSelfEdges(context.Background(), "edge")
	if err != nil {
		t.Fatal(err)
	}
	defer value.Close()
	ctx, cancel := context.WithTimeout(context.Background(), 150*time.Millisecond)
	defer cancel()
	start := time.Now()
	err = value.SleepMs(ctx, 2000)
	if err != ctx.Err() {
		t.Fatalf("SleepMs error identity = %v, want exact ctx.Err() %v", err, ctx.Err())
	}
	if !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("SleepMs error = %v, want deadline exceeded", err)
	}
	if elapsed := time.Since(start); elapsed >= time.Second {
		t.Fatalf("SleepMs cancellation took %s", elapsed)
	}
}

func Test_instance_method_media_receiver_default_and_ownership_round_trip(t *testing.T) {
	ctx := context.Background()
	value, err := baml_sdk.NewMethodSelfEdgesMethodSelfEdges(ctx, "edge")
	if err != nil {
		t.Fatal(err)
	}
	defer value.Close()
	const mediaURL = "https://example.com/method.png"
	mime := "image/png"
	image, err := baml_go.NewImageFromUrl(mediaURL, &mime)
	if err != nil {
		t.Fatal(err)
	}
	got, err := value.RoundTripImage(ctx, image)
	if err != nil {
		t.Fatal(err)
	}
	url, err := got.Url()
	if err != nil || url == nil || *url != mediaURL {
		t.Fatalf("round-tripped URL = %#v, %v", url, err)
	}
	gotMime, err := got.MimeType()
	if err != nil || gotMime == nil || *gotMime != mime {
		t.Fatalf("round-tripped MIME = %#v, %v", gotMime, err)
	}
	if _, err := value.RoundTripImage(ctx, image); err != nil {
		t.Fatalf("reuse original media: %v", err)
	}
	if _, err := value.RoundTripImage(ctx, got); err != nil {
		t.Fatalf("reuse returned media: %v", err)
	}
	_, err = value.RoundTripImage(
		ctx,
		image,
		baml_sdk.WithMethodSelfEdgesMethodSelfEdgesRoundTripImageExpectedReceiver("wrong"),
	)
	if err == nil || !strings.HasPrefix(err.Error(), "BAML panic: baml.panics.UserPanic: wrong method receiver") {
		t.Fatalf("receiver/default override panic = %v", err)
	}
}

func int64Pointer(value int64) *int64 { return &value }
