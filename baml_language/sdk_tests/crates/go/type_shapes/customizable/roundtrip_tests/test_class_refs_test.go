package sdk_test

import (
	"context"
	"testing"

	"baml.local/sdk/baml_sdk"
)

func Test_make_outer(t *testing.T) {
	ctx := context.Background()
	got, err := baml_sdk.ClassRefsMakeOuter(ctx, 5)
	if err != nil {
		t.Fatal(err)
	}
	defer got.Close()
	inner, err := got.Inner(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if val, err := inner.Value(ctx); err != nil || val != 5 {
		t.Fatalf("got %v, %v", val, err)
	}
}

func Test_round_trip_inner(t *testing.T) {
	ctx := context.Background()
	want, err := baml_sdk.NewClassRefsInner(ctx, 3)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.ClassRefsRoundTripInner(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v", got, err)
	}
	if val, err := got.Value(ctx); err != nil || val != 3 {
		t.Fatalf("value = %v, %v", val, err)
	}
}

func Test_round_trip_outer(t *testing.T) {
	ctx := context.Background()
	inner, err := baml_sdk.NewClassRefsInner(ctx, 9)
	if err != nil {
		t.Fatal(err)
	}
	defer inner.Close()
	want, err := baml_sdk.NewClassRefsOuter(ctx, inner)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.ClassRefsRoundTripOuter(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v", got, err)
	}
	gotInner, err := got.Inner(ctx)
	if err != nil || gotInner != inner {
		t.Fatalf("inner = %#v, %v", gotInner, err)
	}
}
