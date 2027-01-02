package sdk_test

import (
	"context"
	"fmt"
	"reflect"
	"strings"
	"testing"

	"baml.local/sdk/baml_sdk"
	baml_go "baml.local/sdk/baml_sdk/baml_go"
	"baml.local/sdk/baml_sdk/baml_go/bamllib"
	"baml.local/sdk/baml_sdk/native"
)

func Test_generic_identity_inference_and_explicit_types(t *testing.T) {
	ctx := context.Background()
	integer, err := baml_sdk.GenericTestsIdentity(ctx, int64(5))
	if err != nil || integer != 5 {
		t.Fatalf("identity int = %d, %v", integer, err)
	}
	text, err := baml_sdk.GenericTestsIdentity(ctx, "hello")
	if err != nil || text != "hello" {
		t.Fatalf("identity string = %q, %v", text, err)
	}
	pair, err := baml_sdk.NewGenericTestsStringIntPair(ctx, "a", 1)
	if err != nil {
		t.Fatal(err)
	}
	defer pair.Close()
	gotPair, err := baml_sdk.GenericTestsIdentity(ctx, pair)
	if err != nil || gotPair != pair {
		t.Fatalf("identity class = %#v, %v", gotPair, err)
	}
	inner, err := baml_sdk.NewGenericTestsGenericBox[string](ctx, "nested")
	if err != nil {
		t.Fatal(err)
	}
	defer inner.Close()
	nested, err := baml_sdk.NewGenericTestsGenericBox[*baml_sdk.GenericTestsGenericBox[string]](ctx, inner)
	if err != nil {
		t.Fatal(err)
	}
	defer nested.Close()
	gotNested, err := baml_sdk.GenericTestsIdentity(ctx, nested)
	if err != nil || gotNested != nested {
		t.Fatalf("identity nested = %#v, %v", gotNested, err)
	}
}

func Test_generic_return_only_type_arguments(t *testing.T) {
	ctx := context.Background()
	name, err := baml_sdk.GenericTestsOneTypeArg[int64](ctx)
	if err != nil || name != "int" {
		t.Fatalf("one type arg = %q, %v", name, err)
	}
	two, err := baml_sdk.GenericTestsTwoTypeArgs[int64, string](ctx)
	if err != nil || two != "int | string" {
		t.Fatalf("two type args = %q, %v", two, err)
	}
	parsed, err := baml_sdk.GenericTestsParseAs[*baml_sdk.GenericTestsStringIntPair](ctx, `{"my_string":"x","my_int":3}`)
	if err != nil {
		t.Fatal(err)
	}
	defer parsed.Close()
	if ms, err := parsed.MyString(ctx); err != nil || ms != "x" {
		t.Fatalf("parse MyString = %q, %v", ms, err)
	}
	if mi, err := parsed.MyInt(ctx); err != nil || mi != 3 {
		t.Fatalf("parse MyInt = %d, %v", mi, err)
	}
}

func Test_generic_classes_containers_and_concrete_outputs(t *testing.T) {
	ctx := context.Background()
	abList, err := baml_sdk.NewListRef[string](ctx, "a", "b")
	if err != nil {
		t.Fatal(err)
	}
	defer abList.Close()
	kMap, err := baml_sdk.NewMapRefFrom[string, bool](ctx, map[string]bool{"k": true})
	if err != nil {
		t.Fatal(err)
	}
	defer kMap.Close()
	triple, err := baml_sdk.GenericTestsMakeTriple(ctx, int64(1), abList, kMap)
	if err != nil {
		t.Fatal(err)
	}
	defer triple.Close()
	if f, err := triple.First(ctx); err != nil || f != 1 {
		t.Fatalf("triple.First = %v, %v", f, err)
	}
	if s, err := triple.Second(ctx); err != nil || s != abList {
		t.Fatalf("triple.Second = %#v, %v", s, err)
	}
	if th, err := triple.Third(ctx); err != nil || th != kMap {
		t.Fatalf("triple.Third = %#v, %v", th, err)
	}

	itemsIn, err := baml_sdk.NewListRef[int64](ctx, 1, 2, 3)
	if err != nil {
		t.Fatal(err)
	}
	defer itemsIn.Close()
	byKeyIn, err := baml_sdk.NewMapRefFrom[string, int64](ctx, map[string]int64{"k": 4})
	if err != nil {
		t.Fatal(err)
	}
	defer byKeyIn.Close()
	shape, err := baml_sdk.NewGenericTestsContainerShapes[int64](ctx, 1, itemsIn, byKeyIn, nil, int64(5))
	if err != nil {
		t.Fatal(err)
	}
	defer shape.Close()
	items, err := baml_sdk.GenericTestsReadItems(ctx, shape)
	if err != nil {
		t.Fatal(err)
	}
	defer items.Close()
	if sl, err := items.Slice(ctx, 0, 3); err != nil || !reflect.DeepEqual(sl, []int64{1, 2, 3}) {
		t.Fatalf("items = %#v, %v", sl, err)
	}

	tail, err := baml_sdk.NewGenericTestsGenericRecursive[int64](ctx, 8, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer tail.Close()
	linked, err := baml_sdk.NewGenericTestsGenericRecursive[int64](ctx, 7, tail)
	if err != nil {
		t.Fatal(err)
	}
	defer linked.Close()
	head, err := baml_sdk.GenericTestsListHead(ctx, linked)
	if err != nil || head != 7 {
		t.Fatalf("head = %d, %v", head, err)
	}

	box, err := baml_sdk.GenericTestsMakeIntBox(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer box.Close()
	if v, err := box.Value(ctx); err != nil || v != 7 {
		t.Fatalf("int box = %d, %v", v, err)
	}

	outer, err := baml_sdk.GenericTestsMakeNestedBox(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer outer.Close()
	innerBox, err := outer.Value(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if v, err := innerBox.Value(ctx); err != nil || v != 9 {
		t.Fatalf("nested box = %d, %v", v, err)
	}

	container, err := baml_sdk.GenericTestsMakeIntContainer(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer container.Close()
	if mixed, err := container.Mixed(ctx); err != nil || mixed != int64(5) {
		t.Fatalf("container.Mixed = %#v, %v", mixed, err)
	}
	if maybe, err := container.Maybe(ctx); err != nil || maybe != nil {
		t.Fatalf("container.Maybe = %#v, %v", maybe, err)
	}

	closedUnion := baml_sdk.NewIntOrStringFromString("union")
	gotUnion, err := baml_sdk.GenericTestsIdentity(ctx, closedUnion)
	if err != nil {
		t.Fatal(err)
	}
	if arm, ok := gotUnion.(baml_sdk.IntOrStringString); !ok || arm.Value != "union" {
		t.Fatalf("generic closed union = %#v", gotUnion)
	}
}

func Test_generic_nullable_type_variables_preserve_every_pointer_boundary(t *testing.T) {
	ctx := context.Background()
	value := int64(5)
	present, err := baml_sdk.GenericTestsMaybeId(ctx, &value)
	if err != nil || present == nil || *present != 5 {
		t.Fatalf("maybe present = %#v, %v", present, err)
	}
	absent, err := baml_sdk.GenericTestsMaybeId[int64](ctx, nil)
	if err != nil || absent != nil {
		t.Fatalf("maybe absent = %#v, %v", absent, err)
	}

	optionalValue := &value
	doublePointer := &optionalValue
	nested, err := baml_sdk.GenericTestsMaybeId[*int64](ctx, doublePointer)
	if err != nil || nested == nil || *nested == nil || **nested != 5 {
		t.Fatalf("nested optional = %#v, %v", nested, err)
	}
	nestedAbsent, err := baml_sdk.GenericTestsMaybeId[*int64](ctx, nil)
	if err != nil || nestedAbsent != nil {
		t.Fatalf("nested outer nil = %#v, %v", nestedAbsent, err)
	}
	var nilInner *int64
	pointerToNil := &nilInner
	nestedAbsent, err = baml_sdk.GenericTestsMaybeId[*int64](ctx, pointerToNil)
	if err != nil || nestedAbsent != nil {
		t.Fatalf("nested inner nil = %#v, %v", nestedAbsent, err)
	}

	emptyList, err := baml_sdk.NewListRef[int64](ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer emptyList.Close()
	empty, err := baml_sdk.GenericTestsFirstOr[int64](ctx, emptyList)
	if err != nil || empty != nil {
		t.Fatalf("first empty = %#v, %v", empty, err)
	}

	optItems, err := baml_sdk.NewListRef[*int64](ctx, optionalValue)
	if err != nil {
		t.Fatal(err)
	}
	defer optItems.Close()
	optMap, err := baml_sdk.NewMapRefFrom[string, *int64](ctx, map[string]*int64{"value": optionalValue})
	if err != nil {
		t.Fatal(err)
	}
	defer optMap.Close()
	nestedShape, err := baml_sdk.NewGenericTestsContainerShapes[*int64](ctx, optionalValue, optItems, optMap, doublePointer, optionalValue)
	if err != nil {
		t.Fatal(err)
	}
	defer nestedShape.Close()
	itemsRef, err := baml_sdk.GenericTestsReadItems(ctx, nestedShape)
	if err != nil {
		t.Fatal(err)
	}
	defer itemsRef.Close()
	items, err := itemsRef.Slice(ctx, 0, 1)
	if err != nil || len(items) != 1 || items[0] == nil || *items[0] != 5 {
		t.Fatalf("nullable class items = %#v, %v", items, err)
	}
}

func Test_generic_receiver_and_static_helpers(t *testing.T) {
	ctx := context.Background()
	box, err := baml_sdk.NewGenericTestsGenericBox[int64](ctx, 5)
	if err != nil {
		t.Fatal(err)
	}
	defer box.Close()
	got, err := box.Get(ctx)
	if err != nil || got != "int" {
		t.Fatalf("get = %q, %v", got, err)
	}
	pair, err := baml_sdk.GenericTestsGenericBoxPairWith(ctx, box, "hello")
	if err != nil || pair != "int | string" {
		t.Fatalf("pair_with = %q, %v", pair, err)
	}
	created, err := baml_sdk.GenericTestsGenericBoxNew(ctx, int64(9))
	if err != nil {
		t.Fatal(err)
	}
	defer created.Close()
	if v, err := created.Value(ctx); err != nil || v != 9 {
		t.Fatalf("static new = %d, %v", v, err)
	}
	echoed, err := baml_sdk.GenericTestsGenericBoxStaticEcho(ctx, int64(11))
	if err != nil || echoed != 11 {
		t.Fatalf("static class TypeVar = %#v, %v", echoed, err)
	}
	pairStatic, err := baml_sdk.GenericTestsGenericBoxStaticPair(ctx, int64(11), "text")
	if err != nil || pairStatic != "int | string" {
		t.Fatalf("static class + method TypeVars = %#v, %v", pairStatic, err)
	}
	static, err := baml_sdk.GenericTestsNamedStaticMake(ctx, int64(1), "x")
	if err != nil || static != "int | string" {
		t.Fatalf("named static = %q, %v", static, err)
	}
}

func Test_generic_union_input_and_engine_validation(t *testing.T) {
	ctx := context.Background()
	tag, err := baml_sdk.GenericTestsTagOrValue[int64](ctx, int64(5))
	if err != nil || tag != "int" {
		t.Fatalf("tag = %q, %v", tag, err)
	}
	_, err = baml_sdk.GenericTestsChoose(ctx, int64(1), int64(2))
	if err != nil {
		t.Fatal(err)
	}
	_, err = baml_sdk.GenericTestsTagOrValue[int64](ctx, true)
	if err == nil || !strings.Contains(err.Error(), "BAML") {
		t.Fatalf("invalid generic union argument = %v", err)
	}
}

func Test_generic_identity_accepts_nested_dynamic_containers(t *testing.T) {
	ctx := context.Background()
	for _, test := range []struct {
		name  string
		value any
	}{
		{"list of lists", [][]any{{int64(1), "a"}, {}}},
		{"list of maps", []map[string]any{{"k": int64(1), "s": "a"}, {}}},
		{"map of lists", map[string][]any{"k": {int64(1), "a"}, "empty": {}}},
	} {
		t.Run(test.name, func(t *testing.T) {
			got, err := baml_sdk.GenericTestsIdentity[any](ctx, test.value, baml_go.WithTypeArg("T", baml_go.UnknownBAMLType()))
			if err != nil {
				t.Fatalf("identity %T: %v", test.value, err)
			}
			// Under Bridge3 Format v7, `unknown` returns live container handles;
			// materialize the returned handle tree to verify the exact heap contents.
			materialized, err := materializeDynamicContainer(ctx, got)
			if err != nil {
				t.Fatalf("materialize dynamic container %T: %v", test.value, err)
			}
			if want := erasedContainer(test.value); !reflect.DeepEqual(materialized, want) {
				t.Fatalf("identity %T = %#v; want %#v", test.value, materialized, want)
			}
		})
	}
}

func materializeDynamicContainer(ctx context.Context, value any) (any, error) {
	switch v := value.(type) {
	case *bamllib.ListRef[any]:
		defer v.Release()
		n, err := v.Len(ctx)
		if err != nil {
			return nil, err
		}
		items := make([]any, n)
		for i := range n {
			elem, err := v.Get(ctx, i)
			if err != nil {
				return nil, err
			}
			items[i], err = materializeDynamicContainer(ctx, elem)
			if err != nil {
				return nil, err
			}
		}
		return items, nil
	case *bamllib.MapRef[any, any]:
		defer v.Release()
		entries, err := v.Entries(ctx)
		if err != nil {
			return nil, err
		}
		out := make(map[string]any, len(entries))
		for _, e := range entries {
			k, ok := e.Key.(string)
			if !ok {
				return nil, fmt.Errorf("expected string map key, got %T", e.Key)
			}
			val, err := materializeDynamicContainer(ctx, e.Value)
			if err != nil {
				return nil, err
			}
			out[k] = val
		}
		return out, nil
	case *bamllib.Handle:
		defer v.Release()
		list := bamllib.WrapListRef[any](native.Program, v, bamllib.ListOps[any]{
			DecodeElem: func(r *bamllib.Reader) any { return r.ReadSlotAny(0) },
		})
		if n, err := list.Len(ctx); err == nil {
			items := make([]any, n)
			for i := range n {
				elem, err := list.Get(ctx, i)
				if err != nil {
					return nil, err
				}
				items[i], err = materializeDynamicContainer(ctx, elem)
				if err != nil {
					return nil, err
				}
			}
			return items, nil
		}
		m := bamllib.WrapMapRef[string, any](native.Program, v, bamllib.MapOps[string, any]{
			DecodeKey: func(r *bamllib.Reader) string { return r.ReadSlotString() },
			DecodeVal: func(r *bamllib.Reader) any { return r.ReadSlotAny(0) },
		})
		entries, err := m.Entries(ctx)
		if err != nil {
			return nil, err
		}
		out := make(map[string]any, len(entries))
		for _, e := range entries {
			val, err := materializeDynamicContainer(ctx, e.Value)
			if err != nil {
				return nil, err
			}
			out[e.Key] = val
		}
		return out, nil
	default:
		return value, nil
	}
}

func erasedContainer(value any) any {
	reflected := reflect.ValueOf(value)
	switch reflected.Kind() {
	case reflect.Slice:
		items := make([]any, reflected.Len())
		for index := range items {
			items[index] = erasedContainer(reflected.Index(index).Interface())
		}
		return items
	case reflect.Map:
		entries := make(map[string]any, reflected.Len())
		iterator := reflected.MapRange()
		for iterator.Next() {
			entries[iterator.Key().String()] = erasedContainer(iterator.Value().Interface())
		}
		return entries
	default:
		return value
	}
}

// SDK_PARITY_LINT(skip): pins Go's functional-option setters, generic when the defaulted value mentions a type parameter
func Test_generic_defaulted_parameters_use_option_setters(t *testing.T) {
	ctx := context.Background()
	integer, err := baml_sdk.GenericTestsIdentityWithDefault(ctx, int64(5))
	if err != nil || integer != 5 {
		t.Fatalf("identity with default = %d, %v", integer, err)
	}
	text, err := baml_sdk.GenericTestsIdentityWithDefault(ctx, "x", baml_sdk.WithGenericTestsIdentityWithDefaultLabel("named"))
	if err != nil || text != "x" {
		t.Fatalf("identity with label = %q, %v", text, err)
	}

	absent, err := baml_sdk.GenericTestsOptionalOnly[int64](ctx)
	if err != nil || absent != nil {
		t.Fatalf("optional only omitted = %#v, %v", absent, err)
	}
	seven := int64(7)
	present, err := baml_sdk.GenericTestsOptionalOnly[int64](ctx, baml_sdk.WithGenericTestsOptionalOnlyX(&seven))
	if err != nil || present == nil || *present != 7 {
		t.Fatalf("optional only set = %#v, %v", present, err)
	}

	box, err := baml_sdk.NewGenericTestsGenericBox[int64](ctx, 5)
	if err != nil {
		t.Fatal(err)
	}
	defer box.Close()
	other, err := baml_sdk.GenericTestsGenericBoxPairWithDefault(ctx, box, "inferred", baml_sdk.WithGenericTestsGenericBoxPairWithDefaultLabel("named"))
	if err != nil || other != "inferred" {
		t.Fatalf("pair_with_default = %q, %v", other, err)
	}
	created, err := baml_sdk.GenericTestsGenericBoxNewWithDefault(ctx, int64(42), baml_sdk.WithGenericTestsGenericBoxNewWithDefaultLabel("named"))
	if err != nil {
		t.Fatal(err)
	}
	defer created.Close()
	if v, err := created.Value(ctx); err != nil || v != 42 {
		t.Fatalf("new_with_default = %d, %v", v, err)
	}
}

// SDK_PARITY_LINT(skip): pins Go's generic host-callback adapters
func Test_generic_host_callbacks_share_the_function_type_parameters(t *testing.T) {
	ctx := context.Background()
	doubled, err := baml_sdk.GenericTestsApplyGeneric(ctx, int64(21), func(_ context.Context, value int64) int64 {
		return value * 2
	})
	if err != nil || doubled != 42 {
		t.Fatalf("apply int = %d, %v", doubled, err)
	}
	pair, err := baml_sdk.NewGenericTestsStringIntPair(ctx, "a", 1)
	if err != nil {
		t.Fatal(err)
	}
	defer pair.Close()
	bumped, err := baml_sdk.GenericTestsApplyGeneric(ctx, pair, func(cbCtx context.Context, value *baml_sdk.GenericTestsStringIntPair) *baml_sdk.GenericTestsStringIntPair {
		cur, _ := value.MyInt(cbCtx)
		_ = value.SetMyInt(cbCtx, cur+1)
		return value
	})
	if err != nil || bumped != pair {
		t.Fatalf("apply class = %#v, %v", bumped, err)
	}
	if mi, err := bumped.MyInt(ctx); err != nil || mi != 2 {
		t.Fatalf("apply class MyInt = %d, %v", mi, err)
	}

	words, err := baml_sdk.NewListRef[string](ctx, "a", "bb", "ccc")
	if err != nil {
		t.Fatal(err)
	}
	defer words.Close()
	lengthsRef, err := baml_sdk.GenericTestsMapGeneric(ctx, words, func(_ context.Context, value string) int64 {
		return int64(len(value))
	})
	if err != nil {
		t.Fatal(err)
	}
	defer lengthsRef.Close()
	if lengths, err := lengthsRef.Slice(ctx, 0, 3); err != nil || !reflect.DeepEqual(lengths, []int64{1, 2, 3}) {
		t.Fatalf("map = %#v, %v", lengths, err)
	}
}
