package sdk_test

import (
	"context"
	"reflect"
	"testing"

	"baml.local/sdk/baml_sdk"
)

func makeJsonBoxes(t *testing.T, ctx context.Context) map[string]*baml_sdk.GoJsonTestsJsonBox {
	t.Helper()
	emptyList, err := baml_sdk.NewListRef[any](ctx)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { emptyList.Release() })
	emptyMap, err := baml_sdk.NewMapRef[string, any](ctx)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { emptyMap.Release() })
	emptyBox, err := baml_sdk.NewGoJsonTestsJsonBox(ctx, map[string]any{}, emptyList, emptyMap, nil)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { emptyBox.Release() })

	nestedList, err := baml_sdk.NewListRef[any](ctx, true, 1.5, []any{}, map[string]any{})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { nestedList.Release() })
	nestedMap, err := baml_sdk.NewMapRefFrom[string, any](ctx, map[string]any{"a": []any{map[string]any{"b": "c"}}})
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { nestedMap.Release() })
	nestedBox, err := baml_sdk.NewGoJsonTestsJsonBox(
		ctx,
		map[string]any{"k": []any{int64(1), "two", map[string]any{"n": nil}}, "empty": []any{}},
		nestedList,
		nestedMap,
		map[string]any{},
	)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { nestedBox.Release() })

	return map[string]*baml_sdk.GoJsonTestsJsonBox{
		"empty":  emptyBox,
		"nested": nestedBox,
	}
}

func Test_generic_class_with_a_json_field_round_trips(t *testing.T) {
	ctx := context.Background()
	for name, box := range makeJsonBoxes(t, ctx) {
		t.Run(name, func(t *testing.T) {
			gotBox, err := baml_sdk.GenericTestsIdentity(ctx, box)
			if err != nil || gotBox != box {
				t.Fatalf("identity(JsonBox) = %#v, %v; want %#v", gotBox, err, box)
			}
			generic, err := baml_sdk.NewGenericTestsGenericBox[*baml_sdk.GoJsonTestsJsonBox](ctx, box)
			if err != nil {
				t.Fatal(err)
			}
			defer generic.Close()
			gotGeneric, err := baml_sdk.GenericTestsIdentity(ctx, generic)
			if err != nil || gotGeneric != generic {
				t.Fatalf("identity(GenericBox<JsonBox>) = %#v, %v; want %#v", gotGeneric, err, generic)
			}

			itemsIn, err := baml_sdk.NewListRef[*baml_sdk.GoJsonTestsJsonBox](ctx, box, box)
			if err != nil {
				t.Fatal(err)
			}
			defer itemsIn.Close()
			byKeyIn, err := baml_sdk.NewMapRefFrom[string, *baml_sdk.GoJsonTestsJsonBox](ctx, map[string]*baml_sdk.GoJsonTestsJsonBox{"k": box})
			if err != nil {
				t.Fatal(err)
			}
			defer byKeyIn.Close()
			shape, err := baml_sdk.NewGenericTestsContainerShapes[*baml_sdk.GoJsonTestsJsonBox](ctx, box, itemsIn, byKeyIn, &box, box)
			if err != nil {
				t.Fatal(err)
			}
			defer shape.Close()
			itemsRef, err := baml_sdk.GenericTestsReadItems(ctx, shape)
			if err != nil {
				t.Fatal(err)
			}
			defer itemsRef.Close()
			if sl, err := itemsRef.Slice(ctx, 0, 2); err != nil || !reflect.DeepEqual(sl, []*baml_sdk.GoJsonTestsJsonBox{box, box}) {
				t.Fatalf("read_items(ContainerShapes<JsonBox>) = %#v, %v", sl, err)
			}
			if err := shape.SetMixed(ctx, "text"); err != nil {
				t.Fatalf("SetMixed(text): %v", err)
			}
			if _, err := baml_sdk.GenericTestsReadItems(ctx, shape); err != nil {
				t.Fatalf("read_items with a string `mixed`: %v", err)
			}
		})
	}
}

func Test_generic_class_instantiated_at_int(t *testing.T) {
	ctx := context.Background()
	box7, err := baml_sdk.NewGenericTestsGenericBox[int64](ctx, 7)
	if err != nil {
		t.Fatal(err)
	}
	defer box7.Close()
	got, err := baml_sdk.GenericTestsConsumeIntWrapper(ctx, box7)
	if err != nil || got != 7 {
		t.Fatalf("consume_int_wrapper(GenericBox<int>) = %d, %v", got, err)
	}
	box9, err := baml_sdk.NewGenericTestsGenericBox[int64](ctx, 9)
	if err != nil {
		t.Fatal(err)
	}
	defer box9.Close()
	gotBox, err := baml_sdk.GenericTestsIdentity(ctx, box9)
	if err != nil || gotBox != box9 {
		t.Fatalf("identity(GenericBox<int>) = %#v, %v", gotBox, err)
	}
	if v, err := gotBox.Value(ctx); err != nil || v != 9 {
		t.Fatalf("Value = %d, %v", v, err)
	}
}
