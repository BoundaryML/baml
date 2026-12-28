package sdk_test

// Recursive aliases: RecList = int | RecList[] (an alias of its union's
// struct), Nested = Nested[] and Tree = map<string, Tree> (defined types).

import (
	"context"
	"reflect"
	"testing"

	baml_sdk "baml.local/sdk/baml_sdk"
)

func recList(items ...baml_sdk.RecList) baml_sdk.RecList {
	return baml_sdk.NewRecListFromRecListList(items)
}

func TestRecursiveAliasesRoundTrip(t *testing.T) {
	ctx := context.Background()
	one := baml_sdk.NewRecListFromInt(1)
	nested := recList(one, recList(baml_sdk.NewRecListFromInt(2), recList(baml_sdk.NewRecListFromInt(3))))
	for _, value := range []baml_sdk.RecList{one, baml_sdk.NewRecListFromRecListList([]baml_sdk.RecList{}), nested} {
		got, err := baml_sdk.EchoRecList(ctx, value)
		if err != nil || !reflect.DeepEqual(got, value) {
			t.Fatalf("EchoRecList(%#v) = %#v, %v", value, got, err)
		}
	}
	if depth, err := baml_sdk.RecListDepth(ctx, nested); err != nil || depth != 3 {
		t.Fatalf("RecListDepth = %d, %v", depth, err)
	}
	tree := baml_sdk.Tree{"a": {"b": {}}, "c": {}}
	if got, err := baml_sdk.EchoTree(ctx, tree); err != nil || !reflect.DeepEqual(got, tree) {
		t.Fatalf("EchoTree = %#v, %v", got, err)
	}
	deep := baml_sdk.Nested{{}, {{}, {}}}
	if got, err := baml_sdk.EchoNested(ctx, deep); err != nil || !reflect.DeepEqual(got, deep) {
		t.Fatalf("EchoNested = %#v, %v", got, err)
	}
}

// Through a callback, both ways self-describing.
func TestRecursiveAliasThroughACallback(t *testing.T) {
	ctx := context.Background()
	value := recList(baml_sdk.NewRecListFromInt(4), recList(baml_sdk.NewRecListFromInt(5)))
	got, err := baml_sdk.RecListThrough(ctx, value, func(_ context.Context, r baml_sdk.RecList) baml_sdk.RecList {
		if !reflect.DeepEqual(r, value) {
			panic("the callback got another value")
		}
		return recList(r)
	})
	if err != nil || !reflect.DeepEqual(got, recList(value)) {
		t.Fatalf("RecListThrough = %#v, %v", got, err)
	}
}
