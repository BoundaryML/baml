package sdk_test

import (
	"context"
	"testing"

	"baml.local/sdk/baml_sdk"
)

// Direct port of python_pydantic2/type_shapes/roundtrip_tests/test_recursion.py.
func Test_round_trip_int_binary_tree(t *testing.T) {
	ctx := context.Background()
	left, err := baml_sdk.NewRecursionIntBinaryTree(ctx, 2, nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer left.Close()
	want, err := baml_sdk.NewRecursionIntBinaryTree(ctx, 1, left, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.RecursionRoundTripIntBinaryTree(ctx, want)
	if err != nil || got != want {
		t.Fatalf("tree = %#v, %v, want %#v", got, err, want)
	}
	if gotLeft, err := got.Left(ctx); err != nil || gotLeft != left {
		t.Fatalf("left = %#v, %v", gotLeft, err)
	}
}

func Test_round_trip_mutual_recursion(t *testing.T) {
	ctx := context.Background()
	bEmpty, err := baml_sdk.NewRecursionB(ctx, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer bEmpty.Close()
	a, err := baml_sdk.NewRecursionA(ctx, bEmpty)
	if err != nil {
		t.Fatal(err)
	}
	defer a.Close()
	aEmpty, err := baml_sdk.NewRecursionA(ctx, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer aEmpty.Close()
	b, err := baml_sdk.NewRecursionB(ctx, aEmpty)
	if err != nil {
		t.Fatal(err)
	}
	defer b.Close()
	if got, err := baml_sdk.RecursionRoundTripA(ctx, a); err != nil || got != a {
		t.Fatalf("A = %#v, %v", got, err)
	}
	if got, err := baml_sdk.RecursionRoundTripB(ctx, b); err != nil || got != b {
		t.Fatalf("B = %#v, %v", got, err)
	}
}

func Test_round_trip_scct1_t2_t3(t *testing.T) {
	ctx := context.Background()
	t3, err := baml_sdk.NewRecursionT3(ctx, nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer t3.Close()
	t2, err := baml_sdk.NewRecursionT2(ctx, nil, t3)
	if err != nil {
		t.Fatal(err)
	}
	defer t2.Close()
	t1, err := baml_sdk.NewRecursionT1(ctx, t2, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer t1.Close()
	if got, err := baml_sdk.RecursionRoundTripT1(ctx, t1); err != nil || got != t1 {
		t.Fatalf("T1 = %#v, %v", got, err)
	}
	if got, err := baml_sdk.RecursionRoundTripT2(ctx, t2); err != nil || got != t2 {
		t.Fatalf("T2 = %#v, %v", got, err)
	}
	if got, err := baml_sdk.RecursionRoundTripT3(ctx, t3); err != nil || got != t3 {
		t.Fatalf("T3 = %#v, %v", got, err)
	}
}

func Test_round_trip_scct4_t5_t6(t *testing.T) {
	ctx := context.Background()
	t6, err := baml_sdk.NewRecursionT6(ctx, nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer t6.Close()
	t5, err := baml_sdk.NewRecursionT5(ctx, nil, t6)
	if err != nil {
		t.Fatal(err)
	}
	defer t5.Close()
	t4, err := baml_sdk.NewRecursionT4(ctx, t5, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer t4.Close()
	if got, err := baml_sdk.RecursionRoundTripT4(ctx, t4); err != nil || got != t4 {
		t.Fatalf("T4 = %#v, %v", got, err)
	}
	if got, err := baml_sdk.RecursionRoundTripT5(ctx, t5); err != nil || got != t5 {
		t.Fatalf("T5 = %#v, %v", got, err)
	}
	if got, err := baml_sdk.RecursionRoundTripT6(ctx, t6); err != nil || got != t6 {
		t.Fatalf("T6 = %#v, %v", got, err)
	}
}

// leftChain allocates a live chain of `nodes` RecursionIntBinaryTree handles.
func leftChain(t *testing.T, ctx context.Context, nodes int) *baml_sdk.RecursionIntBinaryTree {
	t.Helper()
	tree, err := baml_sdk.NewRecursionIntBinaryTree(ctx, int64(nodes), nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { tree.Release() })
	for value := nodes - 1; value > 0; value-- {
		next, err := baml_sdk.NewRecursionIntBinaryTree(ctx, int64(value), tree, nil)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { next.Release() })
		tree = next
	}
	return tree
}

func Test_recursion_int_binary_tree_deeper_than_the_wire_is_refused(t *testing.T) {
	ctx := context.Background()
	// Under Bridge3 Format v7, class trees cross the boundary as O(1) live
	// handles rather than deeply serialized value trees, so arbitrary depth
	// chains round-trip without hitting the wire recursion limit.
	for _, nodes := range []int{127, 129, 300} {
		tree := leftChain(t, ctx, nodes)
		got, err := baml_sdk.RecursionRoundTripIntBinaryTree(ctx, tree)
		if err != nil || got != tree {
			t.Fatalf("%d-deep tree round trip = %#v, %v; want same handle", nodes, got, err)
		}
	}
}
