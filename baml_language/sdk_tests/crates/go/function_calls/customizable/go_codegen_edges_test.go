package sdk_test

import (
	"bytes"
	"context"
	"errors"
	"math/big"
	"reflect"
	"strings"
	"testing"
	"time"

	"baml.local/sdk/baml_sdk"
	"baml.local/sdk/baml_sdk/baml_go"
)

var (
	_ func(context.Context, func(context.Context, int64, baml_sdk.CallbackIntWithYIntWithZIntOptions) int64, int64, ...baml_go.CallOption) (*baml_sdk.ListRef[int64], error)     = baml_sdk.HostCallableTestsCallCallbackWithOptionalArgsAllUnset
	_ func(context.Context, func(context.Context, int64, baml_sdk.CallbackIntWithValueOptionalIntOptions) int64, int64, ...baml_go.CallOption) (*baml_sdk.ListRef[int64], error) = baml_sdk.HostCallableTestsCallCallbackWithNullableOptionalStates
	_ func(context.Context, int64, ...baml_sdk.OptionalArgsProbeOption) (*baml_sdk.ListRef[*int64], error)                                                                       = baml_sdk.OptionalArgsProbe
	_ func(*int64) baml_sdk.OptionalArgsProbeOption                                                                                                                              = baml_sdk.WithOptionalArgsProbeOpt1
	_ func(*int64) baml_sdk.OptionalArgsProbeOption                                                                                                                              = baml_sdk.WithOptionalArgsProbeOpt2
	_ func(context.Context, ...baml_sdk.DefaultArgsMatrixOption) (*baml_sdk.DefaultArgsMatrixResult, error)                                                                      = baml_sdk.DefaultArgsMatrix
	_ func(string) baml_sdk.DefaultArgsMatrixOption                                                                                                                              = baml_sdk.WithDefaultArgsMatrixStringValue
	_ func(int64) baml_sdk.DefaultArgsMatrixOption                                                                                                                               = baml_sdk.WithDefaultArgsMatrixIntValue
	_ func(*big.Int) baml_sdk.DefaultArgsMatrixOption                                                                                                                            = baml_sdk.WithDefaultArgsMatrixBigintValue
	_ func(float64) baml_sdk.DefaultArgsMatrixOption                                                                                                                             = baml_sdk.WithDefaultArgsMatrixFloatValue
	_ func(bool) baml_sdk.DefaultArgsMatrixOption                                                                                                                                = baml_sdk.WithDefaultArgsMatrixBoolValue
	_ func(baml_go.Null) baml_sdk.DefaultArgsMatrixOption                                                                                                                        = baml_sdk.WithDefaultArgsMatrixNullValue
	_ func(*[]byte) baml_sdk.DefaultArgsMatrixOption                                                                                                                             = baml_sdk.WithDefaultArgsMatrixBytesValue
	_ func(*baml_sdk.Person) baml_sdk.DefaultArgsMatrixOption                                                                                                                    = baml_sdk.WithDefaultArgsMatrixClassValue
	_ func(*baml_sdk.ListRef[string]) baml_sdk.DefaultArgsMatrixOption                                                                                                           = baml_sdk.WithDefaultArgsMatrixListValue
	_ func(*baml_sdk.MapRef[string, int64]) baml_sdk.DefaultArgsMatrixOption                                                                                                     = baml_sdk.WithDefaultArgsMatrixMapValue
	_ func(*baml_sdk.ListRef[*string]) baml_sdk.DefaultArgsMatrixOption                                                                                                          = baml_sdk.WithDefaultArgsMatrixListOptional
	_ func(*baml_sdk.MapRef[string, *int64]) baml_sdk.DefaultArgsMatrixOption                                                                                                    = baml_sdk.WithDefaultArgsMatrixMapOptional
	_ func(*string) baml_sdk.DefaultArgsMatrixOption                                                                                                                             = baml_sdk.WithDefaultArgsMatrixNullableValue
	_ func(*baml_sdk.Person) baml_sdk.DefaultArgsMatrixOption                                                                                                                    = baml_sdk.WithDefaultArgsMatrixOptionalClass
	_ func(*baml_sdk.ListRef[string]) baml_sdk.DefaultArgsMatrixOption                                                                                                           = baml_sdk.WithDefaultArgsMatrixOptionalList
	_ func(*baml_sdk.MapRef[string, int64]) baml_sdk.DefaultArgsMatrixOption                                                                                                     = baml_sdk.WithDefaultArgsMatrixOptionalMap
	_ func(context.Context, ...baml_sdk.DefaultedVoidOption) error                                                                                                               = baml_sdk.DefaultedVoid
	_ func(string) baml_sdk.DefaultedVoidOption                                                                                                                                  = baml_sdk.WithDefaultedVoidValue
	_ func(*int64) baml_sdk.GenericTestsOptionalOnlyOption                                                                                                                       = baml_sdk.WithGenericTestsOptionalOnlyX[int64]
	_ func(string) baml_sdk.GenericTestsIdentityWithDefaultOption                                                                                                                = baml_sdk.WithGenericTestsIdentityWithDefaultLabel
	_ func(context.Context, *baml_sdk.ListRef[string], func(context.Context, string) int64, ...baml_sdk.GenericTestsMapGenericOption) (*baml_sdk.ListRef[int64], error)          = baml_sdk.GenericTestsMapGeneric[string, int64]
)

func Test_go_codegen_person_round_trip(t *testing.T) {
	ctx := context.Background()
	want, err := baml_sdk.NewPerson(ctx, "record", "Ada", 37)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.RoundTripPerson(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v, want %#v", got, err, want)
	}
	if name, err := got.Name(ctx); err != nil || name != "Ada" {
		t.Fatalf("Name = %q, %v", name, err)
	}
	if age, err := got.Age(ctx); err != nil || age != 37 {
		t.Fatalf("Age = %d, %v", age, err)
	}
}

func Test_go_codegen_defaulted_argument_type_matrix(t *testing.T) {
	ctx := context.Background()
	got, err := baml_sdk.DefaultArgsMatrix(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer got.Close()
	if sv, err := got.StringValue(ctx); err != nil || sv != "default" {
		t.Fatalf("default StringValue = %q, %v", sv, err)
	}
	if iv, err := got.IntValue(ctx); err != nil || iv != 10 {
		t.Fatalf("default IntValue = %d, %v", iv, err)
	}
	if bv, err := got.BigintValue(ctx); err != nil || bv.Cmp(big.NewInt(11)) != 0 {
		t.Fatalf("default BigintValue = %v, %v", bv, err)
	}
	if fv, err := got.FloatValue(ctx); err != nil || fv != 12.5 {
		t.Fatalf("default FloatValue = %v, %v", fv, err)
	}
	if bl, err := got.BoolValue(ctx); err != nil || !bl {
		t.Fatalf("default BoolValue = %v, %v", bl, err)
	}
	if cls, err := got.ClassValue(ctx); err != nil {
		t.Fatal(err)
	} else if name, err := cls.Name(ctx); err != nil || name != "Default" {
		t.Fatalf("default ClassValue.Name = %q, %v", name, err)
	}

	bytesValue := []byte{1, 2, 3}
	classValue, err := baml_sdk.NewPerson(ctx, "override", "Ada", 37)
	if err != nil {
		t.Fatal(err)
	}
	defer classValue.Close()
	listValue, err := baml_sdk.NewListRef[string](ctx, "one", "two")
	if err != nil {
		t.Fatal(err)
	}
	defer listValue.Close()
	mapValue, err := baml_sdk.NewMapRefFrom[string, int64](ctx, map[string]int64{"answer": 42})
	if err != nil {
		t.Fatal(err)
	}
	defer mapValue.Close()
	optionalText := "present"
	optionalInt := int64(9)
	listOptional, err := baml_sdk.NewListRef[*string](ctx, nil, &optionalText)
	if err != nil {
		t.Fatal(err)
	}
	defer listOptional.Close()
	mapOptional, err := baml_sdk.NewMapRefFrom[string, *int64](ctx, map[string]*int64{"null": nil, "value": &optionalInt})
	if err != nil {
		t.Fatal(err)
	}
	defer mapOptional.Close()

	got2, err := baml_sdk.DefaultArgsMatrix(ctx,
		baml_sdk.WithDefaultArgsMatrixStringValue("override"), baml_sdk.WithDefaultArgsMatrixIntValue(20),
		baml_sdk.WithDefaultArgsMatrixBigintValue(big.NewInt(21)), baml_sdk.WithDefaultArgsMatrixFloatValue(22.5),
		baml_sdk.WithDefaultArgsMatrixBoolValue(false), baml_sdk.WithDefaultArgsMatrixNullValue(baml_go.Null{}),
		baml_sdk.WithDefaultArgsMatrixBytesValue(&bytesValue), baml_sdk.WithDefaultArgsMatrixClassValue(classValue),
		baml_sdk.WithDefaultArgsMatrixListValue(listValue), baml_sdk.WithDefaultArgsMatrixMapValue(mapValue),
		baml_sdk.WithDefaultArgsMatrixListOptional(listOptional), baml_sdk.WithDefaultArgsMatrixMapOptional(mapOptional),
		baml_sdk.WithDefaultArgsMatrixNullableValue(&optionalText), baml_sdk.WithDefaultArgsMatrixOptionalClass(classValue),
		baml_sdk.WithDefaultArgsMatrixOptionalList(listValue), baml_sdk.WithDefaultArgsMatrixOptionalMap(mapValue),
	)
	if err != nil {
		t.Fatal(err)
	}
	defer got2.Close()
	if sv, err := got2.StringValue(ctx); err != nil || sv != "override" {
		t.Fatalf("override StringValue = %q, %v", sv, err)
	}
	if bv, err := got2.BytesValue(ctx); err != nil || bv == nil || !bytes.Equal(*bv, bytesValue) {
		t.Fatalf("override BytesValue = %#v, %v", bv, err)
	}
	if cls, err := got2.ClassValue(ctx); err != nil || cls != classValue {
		t.Fatalf("override ClassValue = %#v, %v", cls, err)
	}
	if lv, err := got2.ListValue(ctx); err != nil || lv != listValue {
		t.Fatalf("override ListValue = %#v, %v", lv, err)
	}
	if mv, err := got2.MapValue(ctx); err != nil || mv != mapValue {
		t.Fatalf("override MapValue = %#v, %v", mv, err)
	}
	if oc, err := got2.OptionalClass(ctx); err != nil || oc != classValue {
		t.Fatalf("override OptionalClass = %#v, %v", oc, err)
	}
	if ol, err := got2.OptionalList(ctx); err != nil || ol != listValue {
		t.Fatalf("override OptionalList = %#v, %v", ol, err)
	}
	if om, err := got2.OptionalMap(ctx); err != nil || om != mapValue {
		t.Fatalf("override OptionalMap = %#v, %v", om, err)
	}
}

func Test_go_codegen_option_name_collisions(t *testing.T) {
	ctx := context.Background()
	got, err := baml_sdk.DefaultNameCollisions(ctx, "required")
	if err != nil {
		t.Fatal(err)
	}
	defer got.Close()
	sl, err := got.Slice(ctx, 0, 3)
	want := []string{"required", "options", "option"}
	if err != nil || !reflect.DeepEqual(sl, want) {
		t.Fatalf("got %#v, %v, want %#v", sl, err, want)
	}
}

func Test_go_codegen_defaulted_void(t *testing.T) {
	if err := baml_sdk.DefaultedVoid(context.Background()); err != nil {
		t.Fatal(err)
	}
	if err := baml_sdk.DefaultedVoid(context.Background(), baml_sdk.WithDefaultedVoidValue("override")); err != nil {
		t.Fatal(err)
	}
}

func Test_go_codegen_optional_arg_last_value_wins(t *testing.T) {
	ctx := context.Background()
	pointer := func(value int64) *int64 { return &value }
	got, err := baml_sdk.OptionalArgsProbe(ctx, 3, nil,
		baml_sdk.WithOptionalArgsProbeOpt1(pointer(6)),
		baml_sdk.WithOptionalArgsProbeOpt1(pointer(7)),
	)
	if err != nil {
		t.Fatal(err)
	}
	defer got.Close()
	sl, err := got.Slice(ctx, 0, 3)
	want := []*int64{pointer(3), pointer(7), pointer(99)}
	if err != nil || !reflect.DeepEqual(sl, want) {
		t.Fatalf("got %#v, %v, want %#v", sl, err, want)
	}
}

func Test_go_codegen_context_deadline(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 50*time.Millisecond)
	defer cancel()
	start := time.Now()
	err := baml_sdk.ThrowsTestSleepMs(ctx, 2000)
	if !errors.Is(err, context.DeadlineExceeded) {
		t.Fatalf("deadline error = %v", err)
	}
	if elapsed := time.Since(start); elapsed >= 500*time.Millisecond {
		t.Fatalf("deadline took %s", elapsed)
	}
}

func Test_go_codegen_default_argument_serialization_error_names_argument(t *testing.T) {
	_, err := baml_sdk.DefaultArgsMatrix(
		context.Background(),
		baml_sdk.WithDefaultArgsMatrixBigintValue(nil),
	)
	if err == nil || !strings.Contains(err.Error(), `argument "bigint_value"`) || !strings.Contains(err.Error(), "uninitialized") {
		t.Fatalf("serialization error = %v", err)
	}
	if strings.Contains(err.Error(), "BAML error") {
		t.Fatalf("bridge serialization error was misclassified as runtime error: %v", err)
	}
}
