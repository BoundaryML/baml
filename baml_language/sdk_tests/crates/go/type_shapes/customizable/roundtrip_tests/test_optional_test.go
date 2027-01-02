package sdk_test

import (
	"context"
	"testing"

	"baml.local/sdk/baml_sdk"
)

func Test_round_trip_optional_int(t *testing.T) {
	ctx := context.Background()
	value := int64(5)
	if got, err := baml_sdk.OptionalRoundTripOptionalInt(ctx, &value); err != nil || got == nil || *got != value {
		t.Fatalf("present int = %#v, %v", got, err)
	}
	if got, err := baml_sdk.OptionalRoundTripOptionalInt(ctx, nil); err != nil || got != nil {
		t.Fatalf("null int = %#v, %v", got, err)
	}
}

func Test_round_trip_optional_union(t *testing.T) {
	ctx := context.Background()
	integer := baml_sdk.NewIntOrStringFromInt(3)
	if got, err := baml_sdk.OptionalRoundTripOptionalUnion(ctx, integer); err != nil || got == nil {
		t.Fatalf("integer = %#v, %v", got, err)
	} else if arm, ok := got.(baml_sdk.IntOrStringInt); !ok || arm.Value != 3 {
		t.Fatalf("integer arm = %#v, %v", arm, ok)
	}
	text := baml_sdk.NewIntOrStringFromString("s")
	if got, err := baml_sdk.OptionalRoundTripOptionalUnion(ctx, text); err != nil || got == nil {
		t.Fatalf("string = %#v, %v", got, err)
	} else if arm, ok := got.(baml_sdk.IntOrStringString); !ok || arm.Value != "s" {
		t.Fatalf("string arm = %#v, %v", arm, ok)
	}
	if got, err := baml_sdk.OptionalRoundTripOptionalUnion(ctx, nil); err != nil || got != nil {
		t.Fatalf("null = %#v, %v", got, err)
	}
}

func Test_round_trip_optional_resume(t *testing.T) {
	ctx := context.Background()
	resume, err := baml_sdk.NewOptionalResume(ctx, "ada")
	if err != nil {
		t.Fatal(err)
	}
	defer resume.Close()
	if got, err := baml_sdk.OptionalRoundTripOptionalResume(ctx, resume); err != nil || got != resume {
		t.Fatalf("present resume = %#v, %v", got, err)
	}
	if got, err := baml_sdk.OptionalRoundTripOptionalResume(ctx, nil); err != nil || got != nil {
		t.Fatalf("null resume = %#v, %v", got, err)
	}
}

func Test_round_trip_required_resume(t *testing.T) {
	ctx := context.Background()
	want, err := baml_sdk.NewOptionalResume(ctx, "grace")
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.OptionalRoundTripResume(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v", got, err)
	}
}

func Test_round_trip_optional_container(t *testing.T) {
	ctx := context.Background()
	resume, err := baml_sdk.NewOptionalResume(ctx, "x")
	if err != nil {
		t.Fatal(err)
	}
	defer resume.Close()
	union := baml_sdk.NewIntOrStringFromString("y")
	want, err := baml_sdk.NewOptionalOptionalContainer(ctx, nil, resume, union)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.OptionalRoundTripOptionalContainer(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v", got, err)
	}
	if optInt, err := got.OptionalInt(ctx); err != nil || optInt != nil {
		t.Fatalf("OptionalInt = %#v, %v", optInt, err)
	}
	if optClass, err := got.OptionalClass(ctx); err != nil || optClass != resume {
		t.Fatalf("OptionalClass = %#v, %v", optClass, err)
	}
	optUnion, err := got.OptionalUnion(ctx)
	if err != nil || optUnion == nil {
		t.Fatalf("OptionalUnion = %#v, %v", optUnion, err)
	}
	if arm, ok := optUnion.(baml_sdk.IntOrStringString); !ok || arm.Value != "y" {
		t.Fatalf("union arm = %#v, %v", arm, ok)
	}
}
