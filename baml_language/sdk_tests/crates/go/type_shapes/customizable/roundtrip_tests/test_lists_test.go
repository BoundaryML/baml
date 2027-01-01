package sdk_test

import (
	"context"
	"reflect"
	"testing"

	"baml.local/sdk/baml_sdk"
)

func Test_round_trip_ints(t *testing.T) {
	ctx := context.Background()
	want, err := baml_sdk.NewListRef[int64](ctx, 1, 2, 3)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.ListsRoundTripInts(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v", got, err)
	}
	sl, err := got.Slice(ctx, 0, 3)
	if err != nil || !reflect.DeepEqual(sl, []int64{1, 2, 3}) {
		t.Fatalf("slice = %#v, %v", sl, err)
	}
}

func Test_round_trip_empty_list(t *testing.T) {
	ctx := context.Background()
	want, err := baml_sdk.NewListRef[int64](ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.ListsRoundTripInts(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v", got, err)
	}
	if n, err := got.Len(ctx); err != nil || n != 0 {
		t.Fatalf("len = %d, %v", n, err)
	}
}

func Test_round_trip_optional_strings(t *testing.T) {
	ctx := context.Background()
	a, b := "a", "b"
	want, err := baml_sdk.NewListRef[*string](ctx, &a, nil, &b)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.ListsRoundTripOptionalStrings(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v", got, err)
	}
	sl, err := got.Slice(ctx, 0, 3)
	if err != nil || !reflect.DeepEqual(sl, []*string{&a, nil, &b}) {
		t.Fatalf("slice = %#v, %v", sl, err)
	}
}

func Test_round_trip_union_list(t *testing.T) {
	ctx := context.Background()
	elems := []baml_sdk.IntOrString{
		baml_sdk.NewIntOrStringFromInt(1),
		baml_sdk.NewIntOrStringFromString("two"),
		baml_sdk.NewIntOrStringFromInt(3),
	}
	want, err := baml_sdk.NewListRef[baml_sdk.IntOrString](ctx, elems...)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.ListsRoundTripUnionList(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v", got, err)
	}
	sl, err := got.Slice(ctx, 0, 3)
	if err != nil || !reflect.DeepEqual(sl, elems) {
		t.Fatalf("slice = %#v, %v", sl, err)
	}
}

func Test_round_trip_list_container(t *testing.T) {
	ctx := context.Background()
	z := "z"
	ints, err := baml_sdk.NewListRef[int64](ctx, 1, 2)
	if err != nil {
		t.Fatal(err)
	}
	defer ints.Close()
	optStrings, err := baml_sdk.NewListRef[*string](ctx, nil, &z)
	if err != nil {
		t.Fatal(err)
	}
	defer optStrings.Close()
	unionList, err := baml_sdk.NewListRef[baml_sdk.IntOrString](
		ctx,
		baml_sdk.NewIntOrStringFromInt(1),
		baml_sdk.NewIntOrStringFromString("x"),
	)
	if err != nil {
		t.Fatal(err)
	}
	defer unionList.Close()
	want, err := baml_sdk.NewListsListContainer(ctx, ints, optStrings, unionList)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.ListsRoundTripListContainer(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v", got, err)
	}
	if gotInts, err := got.Ints(ctx); err != nil || gotInts != ints {
		t.Fatalf("Ints = %#v, %v", gotInts, err)
	}
	if gotOpt, err := got.OptionalStrings(ctx); err != nil || gotOpt != optStrings {
		t.Fatalf("OptionalStrings = %#v, %v", gotOpt, err)
	}
	if gotUnion, err := got.UnionList(ctx); err != nil || gotUnion != unionList {
		t.Fatalf("UnionList = %#v, %v", gotUnion, err)
	}
}
