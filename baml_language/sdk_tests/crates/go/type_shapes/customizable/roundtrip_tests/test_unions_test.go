package sdk_test

import (
	"context"
	"testing"

	"baml.local/sdk/baml_sdk"
)

func Test_round_trip_null_to_end(t *testing.T) {
	ctx := context.Background()
	integer := baml_sdk.NewIntOrStringFromInt(1)
	gotInteger, err := baml_sdk.UnionsRoundTripNullToEnd(ctx, integer)
	if err != nil || gotInteger == nil {
		t.Fatalf("integer union = %#v, %v", gotInteger, err)
	}
	if arm, ok := gotInteger.(baml_sdk.IntOrStringInt); !ok || arm.Value != 1 {
		t.Fatalf("integer arm = %#v, %v", arm, ok)
	}
	text := baml_sdk.NewIntOrStringFromString("s")
	gotText, err := baml_sdk.UnionsRoundTripNullToEnd(ctx, text)
	if err != nil || gotText == nil {
		t.Fatalf("string union = %#v, %v", gotText, err)
	}
	if arm, ok := gotText.(baml_sdk.IntOrStringString); !ok || arm.Value != "s" {
		t.Fatalf("string arm = %#v, %v", arm, ok)
	}
	if got, err := baml_sdk.UnionsRoundTripNullToEnd(ctx, nil); err != nil || got != nil {
		t.Fatalf("null union = %#v, %v", got, err)
	}
}

func Test_round_trip_dedup(t *testing.T) {
	ctx := context.Background()
	integer := baml_sdk.NewIntOrStringFromInt(2)
	if got, err := baml_sdk.UnionsRoundTripDedup(ctx, integer); err != nil {
		t.Fatal(err)
	} else if arm, ok := got.(baml_sdk.IntOrStringInt); !ok || arm.Value != 2 {
		t.Fatalf("integer arm = %#v, %v", arm, ok)
	}
	text := baml_sdk.NewIntOrStringFromString("x")
	if got, err := baml_sdk.UnionsRoundTripDedup(ctx, text); err != nil {
		t.Fatal(err)
	} else if arm, ok := got.(baml_sdk.IntOrStringString); !ok || arm.Value != "x" {
		t.Fatalf("string arm = %#v, %v", arm, ok)
	}
}

func Test_round_trip_singleton_unwrap(t *testing.T) {
	if got, err := baml_sdk.UnionsRoundTripSingletonUnwrap(context.Background(), 7); err != nil || got != 7 {
		t.Fatalf("singleton union = %v, %v", got, err)
	}
}

func Test_round_trip_optional_plus_null(t *testing.T) {
	ctx := context.Background()
	tVal, err := baml_sdk.NewUnionsT(ctx, 1)
	if err != nil {
		t.Fatal(err)
	}
	defer tVal.Close()
	class := baml_sdk.NewStringOrTFromT(tVal)
	if got, err := baml_sdk.UnionsRoundTripOptionalPlusNull(ctx, class); err != nil || got == nil {
		t.Fatalf("class union = %#v, %v", got, err)
	} else if value, ok := got.(*baml_sdk.UnionsT); !ok || value != tVal {
		t.Fatalf("class arm = %#v, %v", value, ok)
	}
	text := baml_sdk.NewStringOrTFromString("s")
	if got, err := baml_sdk.UnionsRoundTripOptionalPlusNull(ctx, text); err != nil || got == nil {
		t.Fatalf("string union = %#v, %v", got, err)
	} else if arm, ok := got.(baml_sdk.StringOrTString); !ok || arm.Value != "s" {
		t.Fatalf("string arm = %#v, %v", arm, ok)
	}
	if got, err := baml_sdk.UnionsRoundTripOptionalPlusNull(ctx, nil); err != nil || got != nil {
		t.Fatalf("null union = %#v, %v", got, err)
	}
}

func Test_round_trip_union_t(t *testing.T) {
	ctx := context.Background()
	want, err := baml_sdk.NewUnionsT(ctx, 4)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	if got, err := baml_sdk.UnionsRoundTripT(ctx, want); err != nil || got != want {
		t.Fatalf("T = %#v, %v", got, err)
	}
}

func Test_round_trip_union_container(t *testing.T) {
	ctx := context.Background()
	tVal, err := baml_sdk.NewUnionsT(ctx, 2)
	if err != nil {
		t.Fatal(err)
	}
	defer tVal.Close()
	dedup := baml_sdk.NewIntOrStringFromString("d")
	optional := baml_sdk.NewStringOrTFromT(tVal)
	want, err := baml_sdk.NewUnionsUnionContainer(ctx, nil, dedup, 5, optional)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.UnionsRoundTripUnionContainer(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v", got, err)
	}
	if nullToEnd, err := got.NullToEnd(ctx); err != nil || nullToEnd != nil {
		t.Fatalf("NullToEnd = %#v, %v", nullToEnd, err)
	}
	if singleton, err := got.SingletonUnwrap(ctx); err != nil || singleton != 5 {
		t.Fatalf("SingletonUnwrap = %v, %v", singleton, err)
	}
	gotDedup, err := got.Dedup(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if arm, ok := gotDedup.(baml_sdk.IntOrStringString); !ok || arm.Value != "d" {
		t.Fatalf("container dedup = %#v, %v", arm, ok)
	}
	gotOptional, err := got.OptionalPlusNull(ctx)
	if err != nil || gotOptional == nil {
		t.Fatalf("container optional union = %#v, %v", gotOptional, err)
	}
	if value, ok := gotOptional.(*baml_sdk.UnionsT); !ok || value != tVal {
		t.Fatalf("container optional arm = %#v, %v", value, ok)
	}
}
