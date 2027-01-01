package sdk_test

import (
	"context"
	"errors"
	"math"
	"math/big"
	"reflect"
	"strings"
	"testing"

	"baml.local/sdk/baml_sdk"
	baml_go "baml.local/sdk/baml_sdk/baml_go"
)

func testBigInt(t *testing.T, decimal string) *big.Int {
	t.Helper()
	value, ok := new(big.Int).SetString(decimal, 10)
	if !ok {
		t.Fatalf("invalid bigint test fixture %q", decimal)
	}
	return value
}

func canonicalJSONFixture(t *testing.T) map[string]any {
	t.Helper()
	return map[string]any{
		"null":            nil,
		"bool":            true,
		"int":             int64(42),
		"float":           1.5,
		"string":          "value",
		"list":            []any{nil, false, int64(-3), 2.25, "nested"},
		"map":             map[string]any{"child": []any{}},
		"positive_bigint": testBigInt(t, "123123123123123123123123"),
		"negative_bigint": testBigInt(t, "-987654321098765432109876543210"),
		"nested_bigint":   []any{testBigInt(t, "340282366920938463463374607431768211456")},
	}
}

func Test_canonical_json_round_trips_at_top_level_and_through_alias(t *testing.T) {
	ctx := context.Background()
	want := canonicalJSONFixture(t)
	for name, call := range map[string]func(context.Context, any, ...baml_go.CallOption) (any, error){
		"canonical": baml_sdk.GoJsonTestsRoundTripJson,
		"alias":     baml_sdk.GoJsonTestsRoundTripJsonAlias,
	} {
		t.Run(name, func(t *testing.T) {
			got, err := call(ctx, want)
			if err != nil || !reflect.DeepEqual(got, want) {
				t.Fatalf("JSON round trip = %#v, %v; want %#v", got, err, want)
			}
		})
	}
}

func Test_canonical_json_composes_through_containers_and_classes(t *testing.T) {
	ctx := context.Background()
	values := []any{nil, canonicalJSONFixture(t), []any{}, map[string]any{}}
	inList, err := baml_sdk.NewListRef[any](ctx, values...)
	if err != nil {
		t.Fatal(err)
	}
	defer inList.Close()
	gotList, err := baml_sdk.GoJsonTestsRoundTripJsonList(ctx, inList)
	if err != nil || gotList != inList {
		t.Fatalf("JSON list = %#v, %v", gotList, err)
	}
	if sl, err := gotList.Slice(ctx, 0, len(values)); err != nil || !reflect.DeepEqual(sl, values) {
		t.Fatalf("JSON list slice = %#v, %v; want %#v", sl, err, values)
	}

	mapping := map[string]any{"value": canonicalJSONFixture(t), "null": nil}
	inMap, err := baml_sdk.NewMapRefFrom[string, any](ctx, mapping)
	if err != nil {
		t.Fatal(err)
	}
	defer inMap.Close()
	gotMap, err := baml_sdk.GoJsonTestsRoundTripJsonMap(ctx, inMap)
	if err != nil || gotMap != inMap {
		t.Fatalf("JSON map = %#v, %v", gotMap, err)
	}

	box, err := baml_sdk.NewGoJsonTestsJsonBox(ctx, canonicalJSONFixture(t), inList, inMap, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer box.Close()
	gotBox, err := baml_sdk.GoJsonTestsRoundTripJsonBox(ctx, box)
	if err != nil || gotBox != box {
		t.Fatalf("JSON class = %#v, %v; want %#v", gotBox, err, box)
	}
	if payload, err := gotBox.Payload(ctx); err != nil || !reflect.DeepEqual(payload, canonicalJSONFixture(t)) {
		t.Fatalf("JSON class Payload = %#v, %v", payload, err)
	}
}

func Test_canonical_json_defaults_and_callbacks(t *testing.T) {
	ctx := context.Background()
	got, err := baml_sdk.GoJsonTestsDefaultJson(ctx)
	if err != nil || got != nil {
		t.Fatalf("default JSON = %#v, %v; want nil", got, err)
	}

	want := canonicalJSONFixture(t)
	got, err = baml_sdk.GoJsonTestsDefaultJson(ctx, baml_sdk.WithGoJsonTestsDefaultJsonValue(want))
	if err != nil || !reflect.DeepEqual(got, want) {
		t.Fatalf("explicit JSON option = %#v, %v; want %#v", got, err, want)
	}

	got, err = baml_sdk.GoJsonTestsCallJsonCallback(ctx, func(_ context.Context, value any) any {
		object := value.(map[string]any)
		object["callback"] = true
		return object
	}, map[string]any{"input": int64(1)})
	wantCallback := map[string]any{"input": int64(1), "callback": true}
	if err != nil || !reflect.DeepEqual(got, wantCallback) {
		t.Fatalf("JSON callback = %#v, %v; want %#v", got, err, wantCallback)
	}
}

func Test_canonical_json_dynamic_union(t *testing.T) {
	ctx := context.Background()
	for name, want := range map[string]any{
		"object": canonicalJSONFixture(t),
		"null":   nil,
	} {
		t.Run(name, func(t *testing.T) {
			got, err := baml_sdk.GoJsonTestsRoundTripJsonOrImage(ctx, want)
			if err != nil || !reflect.DeepEqual(got, want) {
				t.Fatalf("JSON union = %#v, %v; want %#v", got, err, want)
			}
		})
	}

	const imageURL = "https://example.com/json-union.png"
	image, err := baml_go.NewImageFromUrl(imageURL, nil)
	if err != nil {
		t.Fatal(err)
	}
	got, err := baml_sdk.GoJsonTestsRoundTripJsonOrImage(ctx, image)
	if err != nil {
		t.Fatalf("image union: %v", err)
	}
	gotImage, ok := got.(baml_go.Image)
	if !ok {
		t.Fatalf("image union type = %T, want baml_go.Image", got)
	}
	gotURL, err := gotImage.Url()
	if err != nil || gotURL == nil || *gotURL != imageURL {
		t.Fatalf("image union URL = %v, %v; want %q", gotURL, err, imageURL)
	}
}

type nestedJSONMarshaler struct{}

func (nestedJSONMarshaler) BAMLInput() baml_go.Input {
	return baml_go.Input{}
}

func Test_canonical_json_class_union_uses_declared_field_codecs(t *testing.T) {
	ctx := context.Background()
	var typedNilMap map[string]any
	emptyList, err := baml_sdk.NewListRef[any](ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer emptyList.Close()
	emptyMap, err := baml_sdk.NewMapRef[string, any](ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer emptyMap.Close()
	box, err := baml_sdk.NewGoJsonTestsJsonBox(ctx, typedNilMap, emptyList, emptyMap, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer box.Close()

	typed := baml_sdk.NewImageOrJsonBoxFromJsonBox(box)
	typedResult, err := baml_sdk.GoJsonTestsRoundTripJsonBoxOrImage(ctx, typed)
	if err != nil {
		t.Fatal(err)
	}
	typedBox, ok := typedResult.(*baml_sdk.GoJsonTestsJsonBox)
	if !ok || typedBox != box {
		t.Fatalf("typed class union = %#v, %v", typedResult, ok)
	}
	if payload, err := typedBox.Payload(ctx); err != nil || payload != nil {
		t.Fatalf("typed class union payload = %#v, %v; want JSON null", payload, err)
	}

	dynamicResult, err := baml_sdk.GoJsonTestsRoundTripJsonBoxDynamic(ctx, baml_sdk.NewAudioOrImageOrJsonBoxOrVideoFromJsonBox(box))
	if err != nil {
		t.Fatal(err)
	}
	dynamicBox, ok := dynamicResult.(*baml_sdk.GoJsonTestsJsonBox)
	if !ok || dynamicBox != box {
		t.Fatalf("dynamic class union = %#v (%T)", dynamicResult, dynamicResult)
	}
	if payload, err := dynamicBox.Payload(ctx); err != nil || payload != nil {
		t.Fatalf("dynamic class union payload = %#v, %v; want JSON null", payload, err)
	}

	if err := box.SetPayload(ctx, nestedJSONMarshaler{}); err == nil || !strings.Contains(err.Error(), "unsupported Go type") {
		t.Fatalf("nested marshaler error = %v", err)
	}
	image, err := baml_go.NewImageFromUrl("https://example.com/pixel.png", nil)
	if err != nil {
		t.Fatal(err)
	}
	if err := box.SetPayload(ctx, image); err == nil || !strings.Contains(err.Error(), "generated BAML values are not JSON") {
		t.Fatalf("nested image error = %v", err)
	}
}

func Test_host_supplied_json_supports_typed_narrowing(t *testing.T) {
	ctx := context.Background()
	object := map[string]any{
		"type": "ok",
		"nested": map[string]any{
			"list": []any{int64(1), map[string]any{"deep": "found"}},
		},
	}

	kinds := map[string]any{
		"object": object,
		"array":  []any{int64(1)},
		"string": "text",
		"other":  int64(3),
	}
	for want, value := range kinds {
		got, err := baml_sdk.GoJsonTestsJsonKind(ctx, value)
		if err != nil || got != want {
			t.Fatalf("json_kind(%#v) = %q, %v; want %q", value, got, err, want)
		}
	}

	got, err := baml_sdk.GoJsonTestsJsonPathString(ctx, object, ".type")
	if err != nil || got != "ok" {
		t.Fatalf("json_path_string(.type) = %q, %v; want %q", got, err, "ok")
	}

	got, err = baml_sdk.GoJsonTestsJsonPathString(ctx, object, ".nested.list[1].deep")
	if err != nil || got != "found" {
		t.Fatalf("json_path_string(.nested.list[1].deep) = %q, %v; want %q", got, err, "found")
	}

	got, err = baml_sdk.GoJsonTestsJsonPathStringOr(ctx, object, ".missing", "fallback")
	if err != nil || got != "fallback" {
		t.Fatalf("json_path_string_or(.missing) = %q, %v; want %q", got, err, "fallback")
	}

	_, err = baml_sdk.GoJsonTestsJsonPathString(ctx, object, ".absent")
	if err == nil || !strings.Contains(err.Error(), "missing field") {
		t.Fatalf("json_path_string(.absent) error = %v; want missing-field PathError", err)
	}
}

func Test_json_returned_from_host_callback_supports_typed_narrowing(t *testing.T) {
	ctx := context.Background()
	got, err := baml_sdk.GoJsonTestsJsonCallbackKind(ctx, func(_ context.Context, value any) any {
		return map[string]any{"wrapped": value}
	}, "payload")
	if err != nil || got != "object" {
		t.Fatalf("json_callback_kind = %q, %v; want %q", got, err, "object")
	}
}

func Test_canonical_json_rejects_extensions_before_dispatch(t *testing.T) {
	ctx := context.Background()
	invalid := []struct {
		name  string
		value any
		want  string
	}{
		{"nan", math.NaN(), "non-finite"},
		{"infinity", math.Inf(1), "non-finite"},
		{"bytes", []byte("not json"), "byte slices"},
	}
	for _, test := range invalid {
		t.Run(test.name, func(t *testing.T) {
			_, err := baml_sdk.GoJsonTestsRoundTripJson(ctx, test.value)
			if err == nil || !strings.Contains(err.Error(), test.want) {
				t.Fatalf("invalid JSON error = %v, want %q", err, test.want)
			}

			_, err = baml_sdk.GoJsonTestsRoundTripJsonOrImage(ctx, test.value)
			if err == nil {
				t.Fatalf("dynamic JSON union unexpectedly accepted %T", test.value)
			}
		})
	}
}

func nestedJSON(depth int) any {
	var value any = int64(1)
	for range depth {
		value = []any{value}
	}
	return value
}

func Test_json_nested_deeper_than_the_wire_carries_is_refused_as_an_argument(t *testing.T) {
	ctx := context.Background()
	for _, depth := range []int{30, 100} {
		got, err := baml_sdk.GoJsonTestsRoundTripJson(ctx, nestedJSON(depth))
		if err != nil || !reflect.DeepEqual(got, nestedJSON(depth)) {
			t.Fatalf("%d-deep JSON round trip = %v; want the value unchanged", depth, err)
		}
	}

	for _, depth := range []int{256, 300, 1000} {
		_, err := baml_sdk.GoJsonTestsRoundTripJson(ctx, nestedJSON(depth))
		var failure *baml_go.BamlError
		if err == nil || errors.As(err, &failure) || !strings.Contains(err.Error(), `argument "value"`) {
			t.Fatalf("%d-deep JSON argument = %#v; want the argument's own refusal", depth, err)
		}
	}
}

func Test_json_nested_deeper_than_the_wire_carries_is_refused_as_a_callback_result(t *testing.T) {
	ctx := context.Background()
	for _, depth := range []int{30, 100} {
		got, err := baml_sdk.GoJsonTestsCallJsonCallback(ctx, func(context.Context, any) any {
			return nestedJSON(depth)
		}, int64(1))
		if err != nil || !reflect.DeepEqual(got, nestedJSON(depth)) {
			t.Fatalf("%d-deep JSON callback result = %v; want the value unchanged", depth, err)
		}
	}

	for _, depth := range []int{256, 300, 1000} {
		_, err := baml_sdk.GoJsonTestsCallJsonCallback(ctx, func(context.Context, any) any {
			return nestedJSON(depth)
		}, int64(1))
		var failure *baml_go.BamlError
		if !errors.As(err, &failure) || failure.Kind != "panic" || failure.ClassName != "baml.panics.SdkPanic" {
			t.Fatalf("%d-deep JSON callback result = %#v; want a baml.panics.SdkPanic panic", depth, err)
		}
	}
}
