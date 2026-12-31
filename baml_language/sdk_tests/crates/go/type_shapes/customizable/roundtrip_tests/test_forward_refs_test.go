package sdk_test

import (
	"context"
	"testing"

	"baml.local/sdk/baml_sdk"
)

// Supported subset of the direct Python test_forward_refs.py port.
func Test_round_trip_forward_ref_other(t *testing.T) {
	ctx := context.Background()
	want, err := baml_sdk.NewForwardRefsOther(ctx, 7)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.ForwardRefsRoundTripOther(ctx, want)
	if err != nil || got != want {
		t.Fatalf("other = %#v, %v", got, err)
	}
	if v, err := got.V(ctx); err != nil || v != 7 {
		t.Fatalf("V = %v, %v", v, err)
	}
}

var _ = baml_sdk.ForwardRefsNode{}

func Test_round_trip_forward_ref_g_node_int(t *testing.T) {
	ctx := context.Background()
	empty, err := baml_sdk.NewListRef[*baml_sdk.ForwardRefsGNode[int64]](ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer empty.Close()
	child, err := baml_sdk.NewForwardRefsGNode[int64](ctx, empty)
	if err != nil {
		t.Fatal(err)
	}
	defer child.Close()
	children, err := baml_sdk.NewListRef[*baml_sdk.ForwardRefsGNode[int64]](ctx, child)
	if err != nil {
		t.Fatal(err)
	}
	defer children.Close()
	want, err := baml_sdk.NewForwardRefsGNode[int64](ctx, children)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.ForwardRefsRoundTripGNodeInt(ctx, want)
	if err != nil || got != want {
		t.Fatalf("generic node = %#v, %v, want %#v", got, err, want)
	}
}

// RecListWithOther = int | Other | RecListWithOther[].
func Test_forward_refs_round_trip_rec_list_with_other(t *testing.T) {
	ctx := context.Background()
	innerList, err := baml_sdk.NewListRef[baml_sdk.ForwardRefsRecListWithOther](
		ctx,
		baml_sdk.NewIntOrOtherOrRecListWithOtherListFromInt(2),
	)
	if err != nil {
		t.Fatal(err)
	}
	defer innerList.Close()
	outerList, err := baml_sdk.NewListRef[baml_sdk.ForwardRefsRecListWithOther](
		ctx,
		baml_sdk.NewIntOrOtherOrRecListWithOtherListFromInt(1),
		baml_sdk.NewIntOrOtherOrRecListWithOtherListFromRecListWithOtherList(innerList),
	)
	if err != nil {
		t.Fatal(err)
	}
	defer outerList.Close()
	value := baml_sdk.NewIntOrOtherOrRecListWithOtherListFromRecListWithOtherList(outerList)
	got, err := baml_sdk.ForwardRefsRoundTripRecListWithOther(ctx, value)
	if err != nil {
		t.Fatal(err)
	}
	gotOuter, ok := got.(baml_sdk.IntOrOtherOrRecListWithOtherListRecListWithOtherList)
	if !ok || gotOuter.Value != outerList {
		t.Fatalf("rec list with other = %#v, want %#v", got, outerList)
	}
}
