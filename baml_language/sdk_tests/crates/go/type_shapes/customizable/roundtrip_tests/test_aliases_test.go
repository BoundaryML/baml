package sdk_test

import (
	"context"
	"reflect"
	"testing"

	"baml.local/sdk/baml_sdk"
)

// Port of Python's test_aliases.py.
func Test_round_trip_string_list(t *testing.T) {
	ctx := context.Background()
	want, err := baml_sdk.NewListRef[string](ctx, "a", "b")
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.AliasesRoundTripStringList(ctx, want)
	if err != nil || got != want {
		t.Fatalf("string list = %#v, %v, want %#v", got, err, want)
	}
	sl, err := got.Slice(ctx, 0, 2)
	if err != nil || !reflect.DeepEqual(sl, []string{"a", "b"}) {
		t.Fatalf("string list elements = %#v, %v", sl, err)
	}
}

// RecList = int | RecList[]: a recursive alias.
func Test_aliases_round_trip_rec_list(t *testing.T) {
	ctx := context.Background()
	one := baml_sdk.NewIntOrRecListListFromInt(1)
	got, err := baml_sdk.AliasesRoundTripRecList(ctx, one)
	if arm, ok := got.(baml_sdk.IntOrRecListListInt); err != nil || !ok || arm.Value != 1 {
		t.Fatalf("rec list 1 = %#v, %v", got, err)
	}
	innerList, err := baml_sdk.NewListRef[baml_sdk.AliasesRecList](
		ctx,
		baml_sdk.NewIntOrRecListListFromInt(2),
		baml_sdk.NewIntOrRecListListFromInt(3),
	)
	if err != nil {
		t.Fatal(err)
	}
	defer innerList.Close()
	outerList, err := baml_sdk.NewListRef[baml_sdk.AliasesRecList](
		ctx,
		baml_sdk.NewIntOrRecListListFromInt(1),
		baml_sdk.NewIntOrRecListListFromRecListList(innerList),
	)
	if err != nil {
		t.Fatal(err)
	}
	defer outerList.Close()
	nested := baml_sdk.NewIntOrRecListListFromRecListList(outerList)
	got, err = baml_sdk.AliasesRoundTripRecList(ctx, nested)
	if err != nil {
		t.Fatal(err)
	}
	gotOuter, ok := got.(baml_sdk.IntOrRecListListRecListList)
	if !ok || gotOuter.Value != outerList {
		t.Fatalf("rec list [1, [2, 3]] = %#v, want %#v", got, outerList)
	}
}
