package sdk_test

// Recursive aliases: RecList = int | RecList[], Nested = Nested[], Tree = map<string, Tree>.

import (
	"context"
	"testing"

	baml_sdk "baml.local/sdk/baml_sdk"
)

func recList(t *testing.T, ctx context.Context, items ...baml_sdk.RecList) baml_sdk.RecList {
	t.Helper()
	l, err := baml_sdk.NewListRef[baml_sdk.RecList](ctx, items...)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { l.Close() })
	return baml_sdk.NewIntOrRecListListFromRecListList(l)
}

func recListEqual(t *testing.T, ctx context.Context, a, b baml_sdk.RecList) bool {
	t.Helper()
	switch av := a.(type) {
	case baml_sdk.IntOrRecListListInt:
		bv, ok := b.(baml_sdk.IntOrRecListListInt)
		return ok && av.Value == bv.Value
	case baml_sdk.IntOrRecListListRecListList:
		bv, ok := b.(baml_sdk.IntOrRecListListRecListList)
		if !ok {
			return false
		}
		if av.Value.Equal(bv.Value) {
			return true
		}
		sa, err1 := av.Value.Slice(ctx, 0, 100)
		sb, err2 := bv.Value.Slice(ctx, 0, 100)
		if err1 != nil || err2 != nil || len(sa) != len(sb) {
			return false
		}
		for i := range sa {
			if !recListEqual(t, ctx, sa[i], sb[i]) {
				return false
			}
		}
		return true
	default:
		return false
	}
}

func TestRecursiveAliasesRoundTrip(t *testing.T) {
	ctx := context.Background()
	one := baml_sdk.NewIntOrRecListListFromInt(1)
	nested := recList(t, ctx, one, recList(t, ctx, baml_sdk.NewIntOrRecListListFromInt(2), recList(t, ctx, baml_sdk.NewIntOrRecListListFromInt(3))))
	empty := recList(t, ctx)
	for _, value := range []baml_sdk.RecList{one, empty, nested} {
		got, err := baml_sdk.EchoRecList(ctx, value)
		if err != nil || !recListEqual(t, ctx, got, value) {
			t.Fatalf("EchoRecList(%#v) = %#v, %v", value, got, err)
		}
	}
	if depth, err := baml_sdk.RecListDepth(ctx, nested); err != nil || depth != 3 {
		t.Fatalf("RecListDepth = %d, %v", depth, err)
	}
	mkTree := func(m map[string]baml_sdk.Tree) baml_sdk.Tree {
		ref, err := baml_sdk.NewMapRefFrom[string, baml_sdk.Tree](ctx, m)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { ref.Close() })
		return baml_sdk.Tree(ref)
	}
	tree := mkTree(map[string]baml_sdk.Tree{
		"a": mkTree(map[string]baml_sdk.Tree{"b": mkTree(nil)}),
		"c": mkTree(nil),
	})
	if got, err := baml_sdk.EchoTree(ctx, tree); err != nil || got != tree {
		t.Fatalf("EchoTree = %#v, %v", got, err)
	}
	mkNested := func(elems ...baml_sdk.Nested) baml_sdk.Nested {
		ref, err := baml_sdk.NewListRef[baml_sdk.Nested](ctx, elems...)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { ref.Close() })
		return baml_sdk.Nested(ref)
	}
	deep := mkNested(mkNested(), mkNested(mkNested(), mkNested()))
	if got, err := baml_sdk.EchoNested(ctx, deep); err != nil || got != deep {
		t.Fatalf("EchoNested = %#v, %v", got, err)
	}
}

// Through a callback, both ways self-describing.
func TestRecursiveAliasThroughACallback(t *testing.T) {
	ctx := context.Background()
	value := recList(t, ctx, baml_sdk.NewIntOrRecListListFromInt(4), recList(t, ctx, baml_sdk.NewIntOrRecListListFromInt(5)))
	got, err := baml_sdk.RecListThrough(ctx, value, func(inner context.Context, r baml_sdk.RecList) baml_sdk.RecList {
		if !recListEqual(t, inner, r, value) {
			panic("the callback got another value")
		}
		return recList(t, inner, r)
	})
	if err != nil || !recListEqual(t, ctx, got, recList(t, ctx, value)) {
		t.Fatalf("RecListThrough = %#v, %v", got, err)
	}
}
