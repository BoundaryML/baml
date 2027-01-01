package sdk_test

import (
	"context"
	"testing"

	"baml.local/sdk/baml_sdk"
)

func Test_round_trip_wrapper_int(t *testing.T) {
	ctx := context.Background()
	want, err := baml_sdk.NewGenericsWrapper[int64](ctx, 5)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.GenericsRoundTripWrapperInt(ctx, want)
	if err != nil || got != want {
		t.Fatalf("wrapper = %#v, %v, want %#v", got, err, want)
	}
	if v, err := got.Value(ctx); err != nil || v != 5 {
		t.Fatalf("Value = %v, %v", v, err)
	}
}

func Test_round_trip_generic_linked_list_int(t *testing.T) {
	ctx := context.Background()
	tail, err := baml_sdk.NewGenericsGenericLinkedList[int64](ctx, 2, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer tail.Close()
	want, err := baml_sdk.NewGenericsGenericLinkedList[int64](ctx, 1, tail)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.GenericsRoundTripGenericLinkedListInt(ctx, want)
	if err != nil || got != want {
		t.Fatalf("linked list = %#v, %v, want %#v", got, err, want)
	}
	if next, err := got.Next(ctx); err != nil || next != tail {
		t.Fatalf("Next = %#v, %v", next, err)
	}
}

func Test_round_trip_generic_binary_tree_int(t *testing.T) {
	ctx := context.Background()
	want, err := baml_sdk.NewGenericsGenericBinaryTree[int64](ctx, 1, nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.GenericsRoundTripGenericBinaryTreeInt(ctx, want)
	if err != nil || got != want {
		t.Fatalf("binary tree = %#v, %v, want %#v", got, err, want)
	}
}

func Test_round_trip_box_int(t *testing.T) {
	ctx := context.Background()
	wrapped, err := baml_sdk.NewGenericsWrapper[int64](ctx, 4)
	if err != nil {
		t.Fatal(err)
	}
	defer wrapped.Close()
	want, err := baml_sdk.NewGenericsBox[int64](ctx, 3, wrapped)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.GenericsRoundTripBoxInt(ctx, want)
	if err != nil || got != want {
		t.Fatalf("box = %#v, %v, want %#v", got, err, want)
	}
	if w, err := got.Wrapped(ctx); err != nil || w != wrapped {
		t.Fatalf("Wrapped = %#v, %v", w, err)
	}
}

func Test_round_trip_nested_generics(t *testing.T) {
	t.Skip("deferred to Bridge3 generic/interface handle follow-up PR: NewGenericsNestedGenerics not emitted")
}

func Test_round_trip_differing_instantiation(t *testing.T) {
	t.Skip("deferred to Bridge3 generic/interface handle follow-up PR: NewGenericsDifferingInstantiation not emitted")
}
