package sdk_test

import (
	"context"
	"reflect"
	"testing"

	"baml.local/sdk/baml_sdk"
)

// Port of Python's test_aliases.py.
func Test_round_trip_string_list(t *testing.T) {
	want := baml_sdk.AliasesStringList{"a", "b"}
	got, err := baml_sdk.AliasesRoundTripStringList(context.Background(), want)
	if err != nil || !reflect.DeepEqual(got, want) {
		t.Fatalf("string list = %#v, %v, want %#v", got, err, want)
	}
}

// Python recursive-alias tests are deferred with recursive unions.

// RecList = int | RecList[]: a recursive alias, its union's struct breaking
// the cycle.
func Test_aliases_round_trip_rec_list(t *testing.T) {
	ctx := context.Background()
	one := baml_sdk.NewAliasesRecListFromInt(1)
	got, err := baml_sdk.AliasesRoundTripRecList(ctx, one)
	if value, ok := got.AsInt(); err != nil || !ok || value != 1 {
		t.Fatalf("rec list 1 = %#v, %v", got, err)
	}
	nested := baml_sdk.NewAliasesRecListFromRecListList([]baml_sdk.AliasesRecList{
		baml_sdk.NewAliasesRecListFromInt(1),
		baml_sdk.NewAliasesRecListFromRecListList([]baml_sdk.AliasesRecList{
			baml_sdk.NewAliasesRecListFromInt(2),
			baml_sdk.NewAliasesRecListFromInt(3),
		}),
	})
	got, err = baml_sdk.AliasesRoundTripRecList(ctx, nested)
	if err != nil || !reflect.DeepEqual(got, nested) {
		t.Fatalf("rec list [1, [2, 3]] = %#v, %v", got, err)
	}
}
