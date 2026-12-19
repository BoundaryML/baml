package sdk_test

import (
	"context"
	"reflect"
	"testing"

	"baml.local/sdk/baml_sdk"
)

func Test_round_trip_string_list(t *testing.T) {
	want := baml_sdk.AliasesStringList{"a", "b"}
	got, err := baml_sdk.AliasesRoundTripStringList(context.Background(), want)
	if err != nil || !reflect.DeepEqual(got, want) {
		t.Fatalf("string list = %#v, %v, want %#v", got, err, want)
	}
}

