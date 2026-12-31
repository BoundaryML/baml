package sdk_test

import (
	"bytes"
	"context"
	"math/big"
	"reflect"
	"strings"
	"testing"

	"baml.local/sdk/baml_sdk"
	"baml.local/sdk/baml_sdk/baml_go"
)

// These assignments are intentionally compile-only. They pin the exact public
// Go signature generated for every primitive and primitive literal currently
// in scope, independently of runtime round-trip coverage.
var (
	_ func(context.Context, ...baml_go.CallOption) (int64, error)              = baml_sdk.PrimitivesReturnInt
	_ func(context.Context, ...baml_go.CallOption) (*big.Int, error)           = baml_sdk.PrimitivesReturnBigint
	_ func(context.Context, ...baml_go.CallOption) (float64, error)            = baml_sdk.PrimitivesReturnFloat
	_ func(context.Context, ...baml_go.CallOption) (string, error)             = baml_sdk.PrimitivesReturnString
	_ func(context.Context, ...baml_go.CallOption) (bool, error)               = baml_sdk.PrimitivesReturnBool
	_ func(context.Context, ...baml_go.CallOption) error                       = baml_sdk.PrimitivesReturnNull
	_ func(context.Context, int64, ...baml_go.CallOption) (int64, error)       = baml_sdk.PrimitivesRoundTripInt
	_ func(context.Context, *big.Int, ...baml_go.CallOption) (*big.Int, error) = baml_sdk.PrimitivesRoundTripBigint
	_ func(context.Context, float64, ...baml_go.CallOption) (float64, error)   = baml_sdk.PrimitivesRoundTripFloat
	_ func(context.Context, string, ...baml_go.CallOption) (string, error)     = baml_sdk.PrimitivesRoundTripString
	_ func(context.Context, bool, ...baml_go.CallOption) (bool, error)         = baml_sdk.PrimitivesRoundTripBool
	_ func(context.Context, baml_go.Null, ...baml_go.CallOption) error         = baml_sdk.PrimitivesRoundTripNull
	_ func(context.Context, []byte, ...baml_go.CallOption) ([]byte, error)     = baml_sdk.PrimitivesRoundTripUint8Array

	_ func(context.Context, ...baml_go.CallOption) (int64, error)          = baml_sdk.LiteralsReturnLiteral42
	_ func(context.Context, ...baml_go.CallOption) (int64, error)          = baml_sdk.LiteralsReturnLiteralNegOne
	_ func(context.Context, ...baml_go.CallOption) (string, error)         = baml_sdk.LiteralsReturnLiteralDraft
	_ func(context.Context, ...baml_go.CallOption) (string, error)         = baml_sdk.LiteralsReturnLiteralEscaped
	_ func(context.Context, ...baml_go.CallOption) (bool, error)           = baml_sdk.LiteralsReturnLiteralTrue
	_ func(context.Context, ...baml_go.CallOption) (bool, error)           = baml_sdk.LiteralsReturnLiteralFalse
	_ func(context.Context, int64, ...baml_go.CallOption) (int64, error)   = baml_sdk.LiteralsRoundTripLiteral42
	_ func(context.Context, string, ...baml_go.CallOption) (string, error) = baml_sdk.LiteralsRoundTripLiteralDraft
	_ func(context.Context, string, ...baml_go.CallOption) (string, error) = baml_sdk.LiteralsRoundTripLiteralEscaped
	_ func(context.Context, bool, ...baml_go.CallOption) (bool, error)     = baml_sdk.LiteralsRoundTripLiteralTrue
	_ func(context.Context, bool, ...baml_go.CallOption) (bool, error)     = baml_sdk.LiteralsRoundTripLiteralFalse

	_ func(context.Context, ...baml_go.CallOption) error = baml_sdk.VoidNoOp

	_ func(context.Context, string, ...baml_go.CallOption) (string, error)                                                                                             = baml_sdk.GoCodegenLeftEcho
	_ func(context.Context, string, ...baml_go.CallOption) (string, error)                                                                                             = baml_sdk.GoCodegenRightEcho
	_ func(context.Context, string, int64, bool, string, string, string, string, string, string, string, ...baml_go.CallOption) (string, error)                        = baml_sdk.GoCodegenNestedReservedArgs
	_ func(context.Context, *big.Int, ...baml_go.CallOption) (*big.Int, error)                                                                                         = baml_sdk.GoCodegenPrimitiveEdgesRoundTripLiteralBigint
	_ func(context.Context, string, string, string, string, string, string, string, string, string, string, ...baml_go.CallOption) (string, error)                     = baml_sdk.GoCodegenPrimitiveEdgesProtectedLocalNames
	_ func(context.Context, *big.Int, int64, float64, []byte, string, string, ...baml_go.CallOption) (*big.Int, error)                                                 = baml_sdk.GoCodegenPrimitiveEdgesReservedTypeNames
	_ func(context.Context, *baml_sdk.GoCodegenPrimitiveEdgesWirePrimitives, ...baml_go.CallOption) (*baml_sdk.GoCodegenPrimitiveEdgesWirePrimitives, error)           = baml_sdk.GoCodegenPrimitiveEdgesRoundTripWirePrimitives
	_ func(context.Context, int64, ...baml_go.CallOption) (*baml_sdk.ClassRefsOuter, error)                                                                            = baml_sdk.ClassRefsMakeOuter
	_ func(context.Context, *baml_sdk.ClassRefsOuter, ...baml_go.CallOption) (*baml_sdk.ClassRefsOuter, error)                                                         = baml_sdk.ClassRefsRoundTripOuter
	_ func(context.Context, *string, ...baml_go.CallOption) (*string, error)                                                                                           = baml_sdk.GoCodegenPrimitiveEdgesRoundTripOptionalString
	_ func(context.Context, *int64, ...baml_go.CallOption) (*int64, error)                                                                                             = baml_sdk.GoCodegenPrimitiveEdgesRoundTripOptionalInt
	_ func(context.Context, *big.Int, ...baml_go.CallOption) (*big.Int, error)                                                                                         = baml_sdk.GoCodegenPrimitiveEdgesRoundTripOptionalBigint
	_ func(context.Context, *float64, ...baml_go.CallOption) (*float64, error)                                                                                         = baml_sdk.GoCodegenPrimitiveEdgesRoundTripOptionalFloat
	_ func(context.Context, *bool, ...baml_go.CallOption) (*bool, error)                                                                                               = baml_sdk.GoCodegenPrimitiveEdgesRoundTripOptionalBool
	_ func(context.Context, *[]byte, ...baml_go.CallOption) (*[]byte, error)                                                                                           = baml_sdk.GoCodegenPrimitiveEdgesRoundTripOptionalBytes
	_ func(context.Context, *baml_sdk.GoCodegenPrimitiveEdgesWirePrimitives, ...baml_go.CallOption) (*baml_sdk.GoCodegenPrimitiveEdgesWirePrimitives, error)           = baml_sdk.GoCodegenPrimitiveEdgesRoundTripOptionalClass
	_ func(context.Context, *baml_sdk.GoCodegenPrimitiveEdgesNullableWire, ...baml_go.CallOption) (*baml_sdk.GoCodegenPrimitiveEdgesNullableWire, error)               = baml_sdk.GoCodegenPrimitiveEdgesRoundTripNullableWire
	_ func(context.Context, *baml_sdk.ListRef[int64], ...baml_go.CallOption) (*baml_sdk.ListRef[int64], error)                                                         = baml_sdk.ListsRoundTripInts
	_ func(context.Context, *baml_sdk.ListRef[*string], ...baml_go.CallOption) (*baml_sdk.ListRef[*string], error)                                                     = baml_sdk.ListsRoundTripOptionalStrings
	_ func(context.Context, *baml_sdk.MapRef[string, int64], ...baml_go.CallOption) (*baml_sdk.MapRef[string, int64], error)                                           = baml_sdk.MapsRoundTripSimpleMap
	_ func(context.Context, *baml_sdk.MapRef[string, *baml_sdk.MapsResume], ...baml_go.CallOption) (*baml_sdk.MapRef[string, *baml_sdk.MapsResume], error)             = baml_sdk.MapsRoundTripEnumKeyedMap
	_ func(context.Context, *baml_sdk.MapRef[string, *baml_sdk.ListRef[int64]], ...baml_go.CallOption) (*baml_sdk.MapRef[string, *baml_sdk.ListRef[int64]], error)     = baml_sdk.MapsRoundTripListValuedMap
	_ func(context.Context, *baml_sdk.MapsMapContainer, ...baml_go.CallOption) (*baml_sdk.MapsMapContainer, error)                                                     = baml_sdk.MapsRoundTripMapContainer
	_ func(context.Context, *baml_sdk.ListRef[int64], ...baml_go.CallOption) (*baml_sdk.ListRef[int64], error)                                                         = baml_sdk.GoCodegenPrimitiveEdgesRoundTripOptionalList
	_ func(context.Context, *baml_sdk.MapRef[string, int64], ...baml_go.CallOption) (*baml_sdk.MapRef[string, int64], error)                                           = baml_sdk.GoCodegenPrimitiveEdgesRoundTripOptionalMap
	_ func(context.Context, *baml_sdk.ListRef[*string], ...baml_go.CallOption) (*baml_sdk.ListRef[*string], error)                                                     = baml_sdk.GoCodegenPrimitiveEdgesRoundTripOptionalListOfOptional
	_ func(context.Context, *string, ...baml_go.CallOption) (*string, error)                                                                                           = baml_sdk.GoCodegenPrimitiveEdgesRoundTripRepeatedNull
	_ func(context.Context, *baml_sdk.GoCodegenPrimitiveEdgesNullableContainers, ...baml_go.CallOption) (*baml_sdk.GoCodegenPrimitiveEdgesNullableContainers, error)   = baml_sdk.GoCodegenPrimitiveEdgesRoundTripNullableContainers
	_ func(context.Context, *baml_sdk.GoCodegenPrimitiveEdgesContainerTree, ...baml_go.CallOption) (*baml_sdk.GoCodegenPrimitiveEdgesContainerTree, error)             = baml_sdk.GoCodegenPrimitiveEdgesRoundTripContainerTree
	_ func(context.Context, *baml_sdk.GoCodegenPrimitiveEdgesContainerLeafMatrix, ...baml_go.CallOption) (*baml_sdk.GoCodegenPrimitiveEdgesContainerLeafMatrix, error) = baml_sdk.GoCodegenPrimitiveEdgesRoundTripContainerLeafMatrix

	_ func(context.Context, bool, ...baml_go.CallOption) (baml_sdk.EnumsSentiment, error)                                                        = baml_sdk.EnumsPickSentiment
	_ func(context.Context, ...baml_go.CallOption) (baml_sdk.EnumsSentiment, error)                                                              = baml_sdk.EnumsPickPositive
	_ func(context.Context, baml_sdk.EnumsSentiment, ...baml_go.CallOption) (baml_sdk.EnumsSentiment, error)                                     = baml_sdk.EnumsRoundTripSentiment
	_ func(context.Context, baml_sdk.EnumsSentiment, ...baml_go.CallOption) (baml_sdk.EnumsSentiment, error)                                     = baml_sdk.EnumsRoundTripSentimentPositive
	_ func(context.Context, *baml_sdk.EnumsEnums, ...baml_go.CallOption) (*baml_sdk.EnumsEnums, error)                                           = baml_sdk.EnumsRoundTripEnums
	_ func(context.Context, baml_sdk.MapsSentiment, ...baml_go.CallOption) (baml_sdk.MapsSentiment, error)                                       = baml_sdk.MapsRoundTripSentiment
	_ func(context.Context, baml_sdk.GoCodegenEnumEdgesResponseState, ...baml_go.CallOption) (baml_sdk.GoCodegenEnumEdgesResponseState, error)   = baml_sdk.GoCodegenEnumEdgesRoundTripState
	_ func(context.Context, *baml_sdk.GoCodegenEnumEdgesResponseState, ...baml_go.CallOption) (*baml_sdk.GoCodegenEnumEdgesResponseState, error) = baml_sdk.GoCodegenEnumEdgesRoundTripOptionalState
	_ func(context.Context, *baml_sdk.GoCodegenEnumEdgesEnumMatrix, ...baml_go.CallOption) (*baml_sdk.GoCodegenEnumEdgesEnumMatrix, error)       = baml_sdk.GoCodegenEnumEdgesRoundTripMatrix
	_ func(context.Context, ...baml_sdk.GoCodegenEnumEdgesDefaultedStateOption) (baml_sdk.GoCodegenEnumEdgesResponseState, error)                = baml_sdk.GoCodegenEnumEdgesDefaultedState
	_ func(baml_sdk.GoCodegenEnumEdgesResponseState) baml_sdk.GoCodegenEnumEdgesDefaultedStateOption                                             = baml_sdk.WithGoCodegenEnumEdgesDefaultedStateValue

	_ func(context.Context, baml_sdk.AliasesStringList, ...baml_go.CallOption) (baml_sdk.AliasesStringList, error)                                 = baml_sdk.AliasesRoundTripStringList
	_ func(context.Context, baml_sdk.GoCodegenAliasEdgesTextChain, ...baml_go.CallOption) (baml_sdk.GoCodegenAliasEdgesTextChain, error)           = baml_sdk.GoCodegenAliasEdgesRoundTripText
	_ func(context.Context, *baml_sdk.GoCodegenAliasEdgesTextChain, ...baml_go.CallOption) (*baml_sdk.GoCodegenAliasEdgesTextChain, error)         = baml_sdk.GoCodegenAliasEdgesRoundTripOptionalText
	_ func(context.Context, baml_sdk.GoCodegenAliasEdgesOptionalState, ...baml_go.CallOption) (baml_sdk.GoCodegenAliasEdgesOptionalState, error)   = baml_sdk.GoCodegenAliasEdgesRoundTripOptionalState
	_ func(context.Context, baml_sdk.GoCodegenAliasEdgesBigNumber, ...baml_go.CallOption) (baml_sdk.GoCodegenAliasEdgesBigNumber, error)           = baml_sdk.GoCodegenAliasEdgesRoundTripOptionalBigNumber
	_ func(context.Context, baml_sdk.GoCodegenAliasEdgesStates, ...baml_go.CallOption) (baml_sdk.GoCodegenAliasEdgesStates, error)                 = baml_sdk.GoCodegenAliasEdgesRoundTripStates
	_ func(context.Context, baml_sdk.GoCodegenAliasEdgesStatesByKey, ...baml_go.CallOption) (baml_sdk.GoCodegenAliasEdgesStatesByKey, error)       = baml_sdk.GoCodegenAliasEdgesRoundTripStatesByKey
	_ func(context.Context, baml_sdk.GoCodegenAliasEdgesOptionalStates, ...baml_go.CallOption) (baml_sdk.GoCodegenAliasEdgesOptionalStates, error) = baml_sdk.GoCodegenAliasEdgesRoundTripOptionalStates
	_ func(context.Context, ...baml_sdk.GoCodegenAliasEdgesDefaultedStateOption) (baml_sdk.GoCodegenAliasEdgesState, error)                        = baml_sdk.GoCodegenAliasEdgesDefaultedState
	_ func(baml_sdk.GoCodegenAliasEdgesState) baml_sdk.GoCodegenAliasEdgesDefaultedStateOption                                                     = baml_sdk.WithGoCodegenAliasEdgesDefaultedStateValue
)

var (
	_ = baml_sdk.NewPrimitivesPrimitives
	_ = baml_sdk.NewGoCodegenPrimitiveEdgesPrimitiveHolder
	_ = baml_sdk.NewClassRefsOuter
	_ = baml_sdk.NewRecursionIntBinaryTree
	_ = baml_sdk.NewRecursionA
	_ = baml_sdk.NewGoCodegenPrimitiveEdgesNullableContainers
	_ = baml_sdk.NewGoCodegenPrimitiveEdgesContainerTree
)

func Test_primitive_class_round_trip(t *testing.T) {
	ctx := context.Background()
	bigVal := new(big.Int).Lsh(big.NewInt(1), 80)
	bytesVal := []byte{0, 1, 127, 255}
	want, err := baml_sdk.NewGoCodegenPrimitiveEdgesWirePrimitives(
		ctx, "wire", 42, bigVal, 3.5, true, baml_go.Null{}, bytesVal,
	)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.GoCodegenPrimitiveEdgesRoundTripWirePrimitives(ctx, want)
	if err != nil || got != want {
		t.Fatalf("round trip = %#v, %v, want %#v", got, err, want)
	}
	if sv, err := got.StringValue(ctx); err != nil || sv != "wire" {
		t.Fatalf("StringValue = %q, %v", sv, err)
	}
	if iv, err := got.IntValue(ctx); err != nil || iv != 42 {
		t.Fatalf("IntValue = %d, %v", iv, err)
	}
	if bv, err := got.BigintValue(ctx); err != nil || bv.Cmp(bigVal) != 0 {
		t.Fatalf("BigintValue = %v, %v", bv, err)
	}
	if fv, err := got.FloatValue(ctx); err != nil || fv != 3.5 {
		t.Fatalf("FloatValue = %v, %v", fv, err)
	}
	if bl, err := got.BoolValue(ctx); err != nil || !bl {
		t.Fatalf("BoolValue = %v, %v", bl, err)
	}
	if bs, err := got.BytesValue(ctx); err != nil || !bytes.Equal(bs, bytesVal) {
		t.Fatalf("BytesValue = %v, %v", bs, err)
	}
}

func Test_nested_class_round_trip(t *testing.T) {
	ctx := context.Background()
	inner, err := baml_sdk.NewClassRefsInner(ctx, 42)
	if err != nil {
		t.Fatal(err)
	}
	defer inner.Close()
	want, err := baml_sdk.NewClassRefsOuter(ctx, inner)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.ClassRefsRoundTripOuter(ctx, want)
	if err != nil || got != want {
		t.Fatalf("round trip = %#v, %v, want %#v", got, err, want)
	}

	made, err := baml_sdk.ClassRefsMakeOuter(ctx, 73)
	if err != nil {
		t.Fatal(err)
	}
	defer made.Close()
	madeInner, err := made.Inner(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if v, err := madeInner.Value(ctx); err != nil || v != 73 {
		t.Fatalf("MakeOuter() inner value = %v, %v, want 73", v, err)
	}
}

func Test_optional_top_level_round_trips(t *testing.T) {
	ctx := context.Background()
	stringValue := "value"
	intValue := int64(42)
	bigintValue := new(big.Int).Lsh(big.NewInt(1), 80)
	floatValue := 3.5
	boolValue := true
	bytesValue := []byte{0, 1, 255}
	classValue, err := baml_sdk.NewGoCodegenPrimitiveEdgesWirePrimitives(
		ctx, "nested", 7, big.NewInt(99), 1.5, true, baml_go.Null{}, []byte{3, 2, 1},
	)
	if err != nil {
		t.Fatal(err)
	}
	defer classValue.Close()

	assertOptionalRoundTrip(t, baml_sdk.GoCodegenPrimitiveEdgesRoundTripOptionalString, &stringValue)
	assertOptionalRoundTrip(t, baml_sdk.GoCodegenPrimitiveEdgesRoundTripOptionalInt, &intValue)
	assertOptionalRoundTrip(t, baml_sdk.GoCodegenPrimitiveEdgesRoundTripOptionalBigint, bigintValue)
	assertOptionalRoundTrip(t, baml_sdk.GoCodegenPrimitiveEdgesRoundTripOptionalFloat, &floatValue)
	assertOptionalRoundTrip(t, baml_sdk.GoCodegenPrimitiveEdgesRoundTripOptionalBool, &boolValue)
	assertOptionalRoundTrip(t, baml_sdk.GoCodegenPrimitiveEdgesRoundTripOptionalBytes, &bytesValue)
	assertOptionalHandleRoundTrip(t, baml_sdk.GoCodegenPrimitiveEdgesRoundTripOptionalClass, classValue)
}

func Test_nullable_class_fields_round_trip(t *testing.T) {
	ctx := context.Background()
	emptyIn, err := baml_sdk.NewGoCodegenPrimitiveEdgesNullableWire(ctx, nil, nil, nil, nil, nil, nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer emptyIn.Close()
	empty, err := baml_sdk.GoCodegenPrimitiveEdgesRoundTripNullableWire(ctx, emptyIn)
	if err != nil || empty != emptyIn {
		t.Fatalf("null fields round trip = %#v, %v", empty, err)
	}
	if s, err := empty.StringValue(ctx); err != nil || s != nil {
		t.Fatalf("empty.StringValue = %#v, %v", s, err)
	}
	if c, err := empty.ClassValue(ctx); err != nil || c != nil {
		t.Fatalf("empty.ClassValue = %#v, %v", c, err)
	}

	stringValue := "value"
	intValue := int64(42)
	bigintValue := big.NewInt(123456789)
	floatValue := 3.5
	boolValue := true
	bytesValue := []byte{9, 8, 7}
	classValue, err := baml_sdk.NewGoCodegenPrimitiveEdgesWirePrimitives(
		ctx, "nested", 7, big.NewInt(99), 1.5, true, baml_go.Null{}, []byte{3, 2, 1},
	)
	if err != nil {
		t.Fatal(err)
	}
	defer classValue.Close()
	want, err := baml_sdk.NewGoCodegenPrimitiveEdgesNullableWire(
		ctx, &stringValue, &intValue, bigintValue, &floatValue, &boolValue, &bytesValue, classValue,
	)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.GoCodegenPrimitiveEdgesRoundTripNullableWire(ctx, want)
	if err != nil || got != want {
		t.Fatalf("non-null fields round trip = %#v, %v, want %#v", got, err, want)
	}
	if s, err := got.StringValue(ctx); err != nil || s == nil || *s != stringValue {
		t.Fatalf("StringValue = %#v, %v", s, err)
	}
	if c, err := got.ClassValue(ctx); err != nil || c != classValue {
		t.Fatalf("ClassValue = %#v, %v", c, err)
	}
}

func Test_nullable_recursive_classes_round_trip(t *testing.T) {
	ctx := context.Background()
	n4, err := baml_sdk.NewRecursionIntBinaryTree(ctx, 4, nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer n4.Close()
	n3, err := baml_sdk.NewRecursionIntBinaryTree(ctx, 3, n4, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer n3.Close()
	n2, err := baml_sdk.NewRecursionIntBinaryTree(ctx, 2, nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer n2.Close()
	tree, err := baml_sdk.NewRecursionIntBinaryTree(ctx, 1, n2, n3)
	if err != nil {
		t.Fatal(err)
	}
	defer tree.Close()
	gotTree, err := baml_sdk.RecursionRoundTripIntBinaryTree(ctx, tree)
	if err != nil || gotTree != tree {
		t.Fatalf("tree round trip = %#v, %v, want %#v", gotTree, err, tree)
	}

	bEmpty, err := baml_sdk.NewRecursionB(ctx, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer bEmpty.Close()
	mutual, err := baml_sdk.NewRecursionA(ctx, bEmpty)
	if err != nil {
		t.Fatal(err)
	}
	defer mutual.Close()
	gotMutual, err := baml_sdk.RecursionRoundTripA(ctx, mutual)
	if err != nil || gotMutual != mutual {
		t.Fatalf("mutual round trip = %#v, %v, want %#v", gotMutual, err, mutual)
	}
}

func Test_required_container_round_trips(t *testing.T) {
	ctx := context.Background()
	ints, err := baml_sdk.NewListRef[int64](ctx, 1, 2, 3)
	if err != nil {
		t.Fatal(err)
	}
	defer ints.Close()
	gotInts, err := baml_sdk.ListsRoundTripInts(ctx, ints)
	if err != nil || gotInts != ints {
		t.Fatalf("int list round trip = %#v, %v", gotInts, err)
	}

	value := "present"
	optionalStrings, err := baml_sdk.NewListRef[*string](ctx, nil, &value, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer optionalStrings.Close()
	gotStrings, err := baml_sdk.ListsRoundTripOptionalStrings(ctx, optionalStrings)
	if err != nil || gotStrings != optionalStrings {
		t.Fatalf("nullable-element list round trip = %#v, %v", gotStrings, err)
	}

	simpleMap, err := baml_sdk.NewMapRefFrom[string, int64](ctx, map[string]int64{"": 0, "one": 1})
	if err != nil {
		t.Fatal(err)
	}
	defer simpleMap.Close()
	gotSimpleMap, err := baml_sdk.MapsRoundTripSimpleMap(ctx, simpleMap)
	if err != nil || gotSimpleMap != simpleMap {
		t.Fatalf("simple map round trip = %#v, %v", gotSimpleMap, err)
	}

	ada, err := baml_sdk.NewMapsResume(ctx, "Ada")
	if err != nil {
		t.Fatal(err)
	}
	defer ada.Close()
	grace, err := baml_sdk.NewMapsResume(ctx, "Grace")
	if err != nil {
		t.Fatal(err)
	}
	defer grace.Close()
	classMap, err := baml_sdk.NewMapRefFrom[string, *baml_sdk.MapsResume](ctx, map[string]*baml_sdk.MapsResume{
		"first":  ada,
		"second": grace,
	})
	if err != nil {
		t.Fatal(err)
	}
	defer classMap.Close()
	gotClassMap, err := baml_sdk.MapsRoundTripEnumKeyedMap(ctx, classMap)
	if err != nil || gotClassMap != classMap {
		t.Fatalf("class map round trip = %#v, %v", gotClassMap, err)
	}

	emptyList, err := baml_sdk.NewListRef[int64](ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer emptyList.Close()
	valsList, err := baml_sdk.NewListRef[int64](ctx, 4, 5)
	if err != nil {
		t.Fatal(err)
	}
	defer valsList.Close()
	listMap, err := baml_sdk.NewMapRefFrom[string, *baml_sdk.ListRef[int64]](ctx, map[string]*baml_sdk.ListRef[int64]{
		"empty":  emptyList,
		"values": valsList,
	})
	if err != nil {
		t.Fatal(err)
	}
	defer listMap.Close()
	gotListMap, err := baml_sdk.MapsRoundTripListValuedMap(ctx, listMap)
	if err != nil || gotListMap != listMap {
		t.Fatalf("list-valued map round trip = %#v, %v", gotListMap, err)
	}

	container, err := baml_sdk.NewMapsMapContainer(ctx, simpleMap, classMap, listMap)
	if err != nil {
		t.Fatal(err)
	}
	defer container.Close()
	gotContainer, err := baml_sdk.MapsRoundTripMapContainer(ctx, container)
	if err != nil || gotContainer != container {
		t.Fatalf("map container round trip = %#v, %v", gotContainer, err)
	}
}

func Test_nullable_container_boundaries_round_trip(t *testing.T) {
	ctx := context.Background()
	if got, err := baml_sdk.GoCodegenPrimitiveEdgesRoundTripOptionalList(ctx, nil); err != nil || got != nil {
		t.Fatalf("null list round trip = %#v, %v", got, err)
	}
	list, err := baml_sdk.NewListRef[int64](ctx, 1, 2, 3)
	if err != nil {
		t.Fatal(err)
	}
	defer list.Close()
	gotList, err := baml_sdk.GoCodegenPrimitiveEdgesRoundTripOptionalList(ctx, list)
	if err != nil || gotList != list {
		t.Fatalf("present list round trip = %#v, %v", gotList, err)
	}
	emptyList, err := baml_sdk.NewListRef[int64](ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer emptyList.Close()
	gotEmptyList, err := baml_sdk.GoCodegenPrimitiveEdgesRoundTripOptionalList(ctx, emptyList)
	if err != nil || gotEmptyList != emptyList {
		t.Fatalf("present empty list round trip = %#v, %v", gotEmptyList, err)
	}
	if n, err := gotEmptyList.Len(ctx); err != nil || n != 0 {
		t.Fatalf("empty list len = %d, %v", n, err)
	}

	if got, err := baml_sdk.GoCodegenPrimitiveEdgesRoundTripOptionalMap(ctx, nil); err != nil || got != nil {
		t.Fatalf("null map round trip = %#v, %v", got, err)
	}
	mapValue, err := baml_sdk.NewMapRefFrom[string, int64](ctx, map[string]int64{"answer": 42})
	if err != nil {
		t.Fatal(err)
	}
	defer mapValue.Close()
	gotMap, err := baml_sdk.GoCodegenPrimitiveEdgesRoundTripOptionalMap(ctx, mapValue)
	if err != nil || gotMap != mapValue {
		t.Fatalf("present map round trip = %#v, %v", gotMap, err)
	}
	emptyMap, err := baml_sdk.NewMapRef[string, int64](ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer emptyMap.Close()
	gotEmptyMap, err := baml_sdk.GoCodegenPrimitiveEdgesRoundTripOptionalMap(ctx, emptyMap)
	if err != nil || gotEmptyMap != emptyMap {
		t.Fatalf("present empty map round trip = %#v, %v", gotEmptyMap, err)
	}
	if n, err := gotEmptyMap.Len(ctx); err != nil || n != 0 {
		t.Fatalf("empty map len = %d, %v", n, err)
	}

	text := "value"
	listOfOptional, err := baml_sdk.NewListRef[*string](ctx, nil, &text, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer listOfOptional.Close()
	gotListOfOptional, err := baml_sdk.GoCodegenPrimitiveEdgesRoundTripOptionalListOfOptional(ctx, listOfOptional)
	if err != nil || gotListOfOptional != listOfOptional {
		t.Fatalf("optional list of optional values = %#v, %v", gotListOfOptional, err)
	}

	assertOptionalRoundTrip(t, baml_sdk.GoCodegenPrimitiveEdgesRoundTripRepeatedNull, &text)
}

func Test_nullable_container_fields_round_trip(t *testing.T) {
	ctx := context.Background()
	text := "present"
	integer := int64(7)
	list, err := baml_sdk.NewListRef[string](ctx, "one", "two")
	if err != nil {
		t.Fatal(err)
	}
	defer list.Close()
	mapValue, err := baml_sdk.NewMapRefFrom[string, int64](ctx, map[string]int64{"answer": 42})
	if err != nil {
		t.Fatal(err)
	}
	defer mapValue.Close()
	optElems, err := baml_sdk.NewListRef[*string](ctx, nil, &text)
	if err != nil {
		t.Fatal(err)
	}
	defer optElems.Close()
	optVals, err := baml_sdk.NewMapRefFrom[string, *int64](ctx, map[string]*int64{"null": nil, "present": &integer})
	if err != nil {
		t.Fatal(err)
	}
	defer optVals.Close()
	n1, _ := baml_sdk.NewListRef[int64](ctx, 1, 2)
	defer n1.Close()
	n2, _ := baml_sdk.NewListRef[int64](ctx)
	defer n2.Close()
	n3, _ := baml_sdk.NewListRef[int64](ctx, 3)
	defer n3.Close()
	nestedLists, err := baml_sdk.NewListRef[*baml_sdk.ListRef[int64]](ctx, n1, n2, n3)
	if err != nil {
		t.Fatal(err)
	}
	defer nestedLists.Close()
	mapOfOptLists, err := baml_sdk.NewMapRefFrom[string, *baml_sdk.ListRef[*string]](ctx, map[string]*baml_sdk.ListRef[*string]{"values": optElems})
	if err != nil {
		t.Fatal(err)
	}
	defer mapOfOptLists.Close()

	want, err := baml_sdk.NewGoCodegenPrimitiveEdgesNullableContainers(
		ctx, list, mapValue, optElems, optVals, nestedLists, mapOfOptLists,
	)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.GoCodegenPrimitiveEdgesRoundTripNullableContainers(ctx, want)
	if err != nil || got != want {
		t.Fatalf("nullable container fields round trip = %#v, %v", got, err)
	}

	emptyOptElems, _ := baml_sdk.NewListRef[*string](ctx)
	defer emptyOptElems.Close()
	emptyOptVals, _ := baml_sdk.NewMapRef[string, *int64](ctx)
	defer emptyOptVals.Close()
	emptyNested, _ := baml_sdk.NewListRef[*baml_sdk.ListRef[int64]](ctx)
	defer emptyNested.Close()
	emptyMapOptLists, _ := baml_sdk.NewMapRef[string, *baml_sdk.ListRef[*string]](ctx)
	defer emptyMapOptLists.Close()
	emptyIn, err := baml_sdk.NewGoCodegenPrimitiveEdgesNullableContainers(
		ctx, nil, nil, emptyOptElems, emptyOptVals, emptyNested, emptyMapOptLists,
	)
	if err != nil {
		t.Fatal(err)
	}
	defer emptyIn.Close()
	empty, err := baml_sdk.GoCodegenPrimitiveEdgesRoundTripNullableContainers(ctx, emptyIn)
	if err != nil || empty != emptyIn {
		t.Fatalf("null container fields round trip = %#v, %v", empty, err)
	}
	if ol, err := empty.OptionalList(ctx); err != nil || ol != nil {
		t.Fatalf("OptionalList = %#v, %v", ol, err)
	}
	if om, err := empty.OptionalMap(ctx); err != nil || om != nil {
		t.Fatalf("OptionalMap = %#v, %v", om, err)
	}
}

func Test_every_supported_leaf_through_lists_and_maps(t *testing.T) {
	ctx := context.Background()
	stringValue := "optional"
	intValue := int64(8)
	floatValue := 2.5
	boolValue := true
	bytesValue := []byte{7, 8, 9}
	classValue, err := baml_sdk.NewGoCodegenPrimitiveEdgesWirePrimitives(
		ctx, "class", 9, big.NewInt(10), 3.5, true, baml_go.Null{}, []byte{1, 2, 3},
	)
	if err != nil {
		t.Fatal(err)
	}
	defer classValue.Close()

	lStr, err := baml_sdk.NewListRef[string](ctx, "value")
	if err != nil {
		t.Fatal(err)
	}
	defer lStr.Close()
	lInt, err := baml_sdk.NewListRef[int64](ctx, 1)
	if err != nil {
		t.Fatal(err)
	}
	defer lInt.Close()
	lBig, err := baml_sdk.NewListRef[*big.Int](ctx, big.NewInt(2))
	if err != nil {
		t.Fatal(err)
	}
	defer lBig.Close()
	lFlt, err := baml_sdk.NewListRef[float64](ctx, 1.5)
	if err != nil {
		t.Fatal(err)
	}
	defer lFlt.Close()
	lBool, err := baml_sdk.NewListRef[bool](ctx, true)
	if err != nil {
		t.Fatal(err)
	}
	defer lBool.Close()
	lNull, err := baml_sdk.NewListRef[baml_go.Null](ctx, baml_go.Null{})
	if err != nil {
		t.Fatal(err)
	}
	defer lNull.Close()
	lBytes, err := baml_sdk.NewListRef[[]byte](ctx, []byte{3, 4})
	if err != nil {
		t.Fatal(err)
	}
	defer lBytes.Close()
	lClass, err := baml_sdk.NewListRef[*baml_sdk.GoCodegenPrimitiveEdgesWirePrimitives](ctx, classValue)
	if err != nil {
		t.Fatal(err)
	}
	defer lClass.Close()

	lOptStr, err := baml_sdk.NewListRef[*string](ctx, nil, &stringValue)
	if err != nil {
		t.Fatal(err)
	}
	defer lOptStr.Close()
	lOptInt, err := baml_sdk.NewListRef[*int64](ctx, nil, &intValue)
	if err != nil {
		t.Fatal(err)
	}
	defer lOptInt.Close()
	lOptBig, err := baml_sdk.NewOptionalListRef[*big.Int](ctx, nil, big.NewInt(11))
	if err != nil {
		t.Fatal(err)
	}
	defer lOptBig.Close()
	lOptFlt, err := baml_sdk.NewListRef[*float64](ctx, nil, &floatValue)
	if err != nil {
		t.Fatal(err)
	}
	defer lOptFlt.Close()
	lOptBool, err := baml_sdk.NewListRef[*bool](ctx, nil, &boolValue)
	if err != nil {
		t.Fatal(err)
	}
	defer lOptBool.Close()
	lOptBytes, err := baml_sdk.NewListRef[*[]byte](ctx, nil, &bytesValue)
	if err != nil {
		t.Fatal(err)
	}
	defer lOptBytes.Close()
	lOptClass, err := baml_sdk.NewOptionalListRef[*baml_sdk.GoCodegenPrimitiveEdgesWirePrimitives](ctx, nil, classValue)
	if err != nil {
		t.Fatal(err)
	}
	defer lOptClass.Close()

	mStr, err := baml_sdk.NewMapRefFrom[string, string](ctx, map[string]string{"value": "string"})
	if err != nil {
		t.Fatal(err)
	}
	defer mStr.Close()
	mInt, err := baml_sdk.NewMapRefFrom[string, int64](ctx, map[string]int64{"value": 12})
	if err != nil {
		t.Fatal(err)
	}
	defer mInt.Close()
	mBig, err := baml_sdk.NewMapRefFrom[string, *big.Int](ctx, map[string]*big.Int{"value": big.NewInt(13)})
	if err != nil {
		t.Fatal(err)
	}
	defer mBig.Close()
	mFlt, err := baml_sdk.NewMapRefFrom[string, float64](ctx, map[string]float64{"value": 4.5})
	if err != nil {
		t.Fatal(err)
	}
	defer mFlt.Close()
	mBool, err := baml_sdk.NewMapRefFrom[string, bool](ctx, map[string]bool{"value": true})
	if err != nil {
		t.Fatal(err)
	}
	defer mBool.Close()
	mNull, err := baml_sdk.NewMapRefFrom[string, baml_go.Null](ctx, map[string]baml_go.Null{"value": {}})
	if err != nil {
		t.Fatal(err)
	}
	defer mNull.Close()
	mBytes, err := baml_sdk.NewMapRefFrom[string, []byte](ctx, map[string][]byte{"value": {5, 6}})
	if err != nil {
		t.Fatal(err)
	}
	defer mBytes.Close()
	mClass, err := baml_sdk.NewMapRefFrom[string, *baml_sdk.GoCodegenPrimitiveEdgesWirePrimitives](ctx, map[string]*baml_sdk.GoCodegenPrimitiveEdgesWirePrimitives{"value": classValue})
	if err != nil {
		t.Fatal(err)
	}
	defer mClass.Close()

	mOptStr, err := baml_sdk.NewMapRefFrom[string, *string](ctx, map[string]*string{"null": nil, "value": &stringValue})
	if err != nil {
		t.Fatal(err)
	}
	defer mOptStr.Close()
	mOptInt, err := baml_sdk.NewMapRefFrom[string, *int64](ctx, map[string]*int64{"null": nil, "value": &intValue})
	if err != nil {
		t.Fatal(err)
	}
	defer mOptInt.Close()
	mOptBig, err := baml_sdk.NewOptionalMapRefFrom[string, *big.Int](ctx, map[string]*big.Int{"null": nil, "value": big.NewInt(14)})
	if err != nil {
		t.Fatal(err)
	}
	defer mOptBig.Close()
	mOptFlt, err := baml_sdk.NewMapRefFrom[string, *float64](ctx, map[string]*float64{"null": nil, "value": &floatValue})
	if err != nil {
		t.Fatal(err)
	}
	defer mOptFlt.Close()
	mOptBool, err := baml_sdk.NewMapRefFrom[string, *bool](ctx, map[string]*bool{"null": nil, "value": &boolValue})
	if err != nil {
		t.Fatal(err)
	}
	defer mOptBool.Close()
	mOptBytes, err := baml_sdk.NewMapRefFrom[string, *[]byte](ctx, map[string]*[]byte{"null": nil, "value": &bytesValue})
	if err != nil {
		t.Fatal(err)
	}
	defer mOptBytes.Close()
	mOptClass, err := baml_sdk.NewOptionalMapRefFrom[string, *baml_sdk.GoCodegenPrimitiveEdgesWirePrimitives](ctx, map[string]*baml_sdk.GoCodegenPrimitiveEdgesWirePrimitives{"null": nil, "value": classValue})
	if err != nil {
		t.Fatal(err)
	}
	defer mOptClass.Close()

	want, err := baml_sdk.NewGoCodegenPrimitiveEdgesContainerLeafMatrix(
		ctx,
		lStr, lInt, lBig, lFlt, lBool, lNull, lBytes, lClass,
		lOptStr, lOptInt, lOptBig, lOptFlt, lOptBool, lOptBytes, lOptClass,
		mStr, mInt, mBig, mFlt, mBool, mNull, mBytes, mClass,
		mOptStr, mOptInt, mOptBig, mOptFlt, mOptBool, mOptBytes, mOptClass,
	)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.GoCodegenPrimitiveEdgesRoundTripContainerLeafMatrix(ctx, want)
	if err != nil || got != want {
		t.Fatalf("container leaf matrix round trip = %#v, %v", got, err)
	}
}

func Test_container_recursive_class_round_trip(t *testing.T) {
	ctx := context.Background()
	empty4, _ := baml_sdk.NewListRef[*baml_sdk.GoCodegenPrimitiveEdgesContainerTree](ctx)
	defer empty4.Close()
	n4, err := baml_sdk.NewGoCodegenPrimitiveEdgesContainerTree(ctx, 4, empty4)
	if err != nil {
		t.Fatal(err)
	}
	defer n4.Close()
	ch3, _ := baml_sdk.NewListRef[*baml_sdk.GoCodegenPrimitiveEdgesContainerTree](ctx, n4)
	defer ch3.Close()
	n3, err := baml_sdk.NewGoCodegenPrimitiveEdgesContainerTree(ctx, 3, ch3)
	if err != nil {
		t.Fatal(err)
	}
	defer n3.Close()
	empty2, _ := baml_sdk.NewListRef[*baml_sdk.GoCodegenPrimitiveEdgesContainerTree](ctx)
	defer empty2.Close()
	n2, err := baml_sdk.NewGoCodegenPrimitiveEdgesContainerTree(ctx, 2, empty2)
	if err != nil {
		t.Fatal(err)
	}
	defer n2.Close()
	ch1, _ := baml_sdk.NewListRef[*baml_sdk.GoCodegenPrimitiveEdgesContainerTree](ctx, n2, n3)
	defer ch1.Close()
	want, err := baml_sdk.NewGoCodegenPrimitiveEdgesContainerTree(ctx, 1, ch1)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()

	got, err := baml_sdk.GoCodegenPrimitiveEdgesRoundTripContainerTree(ctx, want)
	if err != nil || got != want {
		t.Fatalf("container-recursive class round trip = %#v, %v", got, err)
	}
}

func Test_declared_enum_functions_and_class_round_trip(t *testing.T) {
	ctx := context.Background()
	positive, err := baml_sdk.EnumsPickSentiment(ctx, true)
	if err != nil || positive != baml_sdk.EnumsSentimentPositive {
		t.Fatalf("PickSentiment(true) = %q, %v", positive, err)
	}
	negative, err := baml_sdk.EnumsPickSentiment(ctx, false)
	if err != nil || negative != baml_sdk.EnumsSentimentNegative {
		t.Fatalf("PickSentiment(false) = %q, %v", negative, err)
	}
	picked, err := baml_sdk.EnumsPickPositive(ctx)
	if err != nil || picked != baml_sdk.EnumsSentimentPositive {
		t.Fatalf("PickPositive() = %q, %v", picked, err)
	}

	roundTripped, err := baml_sdk.EnumsRoundTripSentiment(ctx, baml_sdk.EnumsSentimentNegative)
	if err != nil || roundTripped != baml_sdk.EnumsSentimentNegative {
		t.Fatalf("RoundTripSentiment() = %q, %v", roundTripped, err)
	}
	roundTripped, err = baml_sdk.EnumsRoundTripSentimentPositive(ctx, baml_sdk.EnumsSentimentPositive)
	if err != nil || roundTripped != baml_sdk.EnumsSentimentPositive {
		t.Fatalf("RoundTripSentimentPositive() = %q, %v", roundTripped, err)
	}

	wantClass, err := baml_sdk.NewEnumsEnums(ctx, baml_sdk.EnumsSentimentNegative, baml_sdk.EnumsSentimentPositive)
	if err != nil {
		t.Fatal(err)
	}
	defer wantClass.Close()
	gotClass, err := baml_sdk.EnumsRoundTripEnums(ctx, wantClass)
	if err != nil || gotClass != wantClass {
		t.Fatalf("RoundTripEnums() = %#v, %v", gotClass, err)
	}

	mapEnum, err := baml_sdk.MapsRoundTripSentiment(ctx, baml_sdk.MapsSentimentPositive)
	if err != nil || mapEnum != baml_sdk.MapsSentimentPositive {
		t.Fatalf("MapsRoundTripSentiment() = %q, %v", mapEnum, err)
	}
}

func Test_enum_composition_matrix_round_trip(t *testing.T) {
	ctx := context.Background()
	pending := baml_sdk.GoCodegenEnumEdgesResponseStatePendingReview
	accepted := baml_sdk.GoCodegenEnumEdgesResponseStateAccepted
	httpError := baml_sdk.GoCodegenEnumEdgesResponseStateHTTPError
	if string(httpError) != "HTTP_error" {
		t.Fatalf("HTTP variant wire value = %q", httpError)
	}

	states, err := baml_sdk.NewListRef[baml_sdk.GoCodegenEnumEdgesResponseState](ctx, pending, accepted, httpError)
	if err != nil {
		t.Fatal(err)
	}
	defer states.Close()
	optStates, err := baml_sdk.NewListRef[*baml_sdk.GoCodegenEnumEdgesResponseState](ctx, nil, &pending, &httpError)
	if err != nil {
		t.Fatal(err)
	}
	defer optStates.Close()
	statesByName, err := baml_sdk.NewMapRefFrom[string, baml_sdk.GoCodegenEnumEdgesResponseState](ctx, map[string]baml_sdk.GoCodegenEnumEdgesResponseState{"pending": pending, "accepted": accepted})
	if err != nil {
		t.Fatal(err)
	}
	defer statesByName.Close()
	optStatesByName, err := baml_sdk.NewMapRefFrom[string, *baml_sdk.GoCodegenEnumEdgesResponseState](ctx, map[string]*baml_sdk.GoCodegenEnumEdgesResponseState{"nil": nil, "value": &httpError})
	if err != nil {
		t.Fatal(err)
	}
	defer optStatesByName.Close()
	optList, err := baml_sdk.NewListRef[baml_sdk.GoCodegenEnumEdgesResponseState](ctx, accepted, pending)
	if err != nil {
		t.Fatal(err)
	}
	defer optList.Close()
	optMap, err := baml_sdk.NewMapRefFrom[string, baml_sdk.GoCodegenEnumEdgesResponseState](ctx, map[string]baml_sdk.GoCodegenEnumEdgesResponseState{"error": httpError})
	if err != nil {
		t.Fatal(err)
	}
	defer optMap.Close()

	want, err := baml_sdk.NewGoCodegenEnumEdgesEnumMatrix(
		ctx, httpError, &accepted, states, optStates, statesByName, optStatesByName, optList, optMap,
	)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.GoCodegenEnumEdgesRoundTripMatrix(ctx, want)
	if err != nil || got != want {
		t.Fatalf("enum matrix = %#v, %v", got, err)
	}

	emptyStates, _ := baml_sdk.NewListRef[baml_sdk.GoCodegenEnumEdgesResponseState](ctx)
	defer emptyStates.Close()
	emptyOptStates, _ := baml_sdk.NewListRef[*baml_sdk.GoCodegenEnumEdgesResponseState](ctx)
	defer emptyOptStates.Close()
	emptyByName, _ := baml_sdk.NewMapRef[string, baml_sdk.GoCodegenEnumEdgesResponseState](ctx)
	defer emptyByName.Close()
	emptyOptByName, _ := baml_sdk.NewMapRef[string, *baml_sdk.GoCodegenEnumEdgesResponseState](ctx)
	defer emptyOptByName.Close()
	emptyIn, err := baml_sdk.NewGoCodegenEnumEdgesEnumMatrix(
		ctx, pending, nil, emptyStates, emptyOptStates, emptyByName, emptyOptByName, nil, nil,
	)
	if err != nil {
		t.Fatal(err)
	}
	defer emptyIn.Close()
	empty, err := baml_sdk.GoCodegenEnumEdgesRoundTripMatrix(ctx, emptyIn)
	if err != nil || empty != emptyIn {
		t.Fatalf("null enum boundaries = %#v, %v", empty, err)
	}
	if os, err := empty.OptionalState(ctx); err != nil || os != nil {
		t.Fatalf("OptionalState = %#v, %v", os, err)
	}
	if ol, err := empty.OptionalList(ctx); err != nil || ol != nil {
		t.Fatalf("OptionalList = %#v, %v", ol, err)
	}
	if om, err := empty.OptionalMap(ctx); err != nil || om != nil {
		t.Fatalf("OptionalMap = %#v, %v", om, err)
	}

	assertOptionalRoundTrip(t, baml_sdk.GoCodegenEnumEdgesRoundTripOptionalState, &accepted)
}

func Test_defaulted_enum_argument_and_invalid_values(t *testing.T) {
	ctx := context.Background()
	pending := baml_sdk.GoCodegenEnumEdgesResponseStatePendingReview
	httpError := baml_sdk.GoCodegenEnumEdgesResponseStateHTTPError

	got, err := baml_sdk.GoCodegenEnumEdgesDefaultedState(ctx)
	if err != nil || got != pending {
		t.Fatalf("omitted default = %q, %v", got, err)
	}
	got, err = baml_sdk.GoCodegenEnumEdgesDefaultedState(
		ctx,
		baml_sdk.WithGoCodegenEnumEdgesDefaultedStateValue(httpError),
	)
	if err != nil || got != httpError {
		t.Fatalf("explicit default override = %q, %v", got, err)
	}

	invalid := baml_sdk.GoCodegenEnumEdgesResponseState("not_declared")
	if _, err := baml_sdk.GoCodegenEnumEdgesRoundTripState(ctx, invalid); err == nil || !strings.Contains(err.Error(), `invalid BAML enum "user.go_codegen.enum_edges.ResponseState" variant "not_declared"`) {
		t.Fatalf("invalid direct enum error = %v", err)
	}
	if _, err := baml_sdk.GoCodegenEnumEdgesDefaultedState(
		ctx,
		baml_sdk.WithGoCodegenEnumEdgesDefaultedStateValue(invalid),
	); err == nil || !strings.Contains(err.Error(), `invalid BAML enum "user.go_codegen.enum_edges.ResponseState" variant "not_declared"`) {
		t.Fatalf("invalid option enum error = %v", err)
	}
	if _, err := baml_sdk.NewListRef[baml_sdk.GoCodegenEnumEdgesResponseState](ctx, invalid); err == nil || !strings.Contains(err.Error(), `variant "not_declared"`) {
		t.Fatalf("invalid nested enum error = %v", err)
	}
}

func Test_enum_package_scope_collisions_compile_and_run(t *testing.T) {
	_ = baml_sdk.GoCodegenEnumEdgesCollisionItem_737da72b
	_ = baml_sdk.GoCodegenEnumEdgesCollisionItem_3b21dc73{}
	got, err := baml_sdk.GoCodegenEnumEdgesCollisionItem_40cc0a70(context.Background())
	if err != nil || got != "function" {
		t.Fatalf("colliding function = %q, %v", got, err)
	}
}

func Test_transparent_alias_functions_round_trip(t *testing.T) {
	ctx := context.Background()
	list, err := baml_sdk.NewListRef[string](ctx, "first", "second")
	if err != nil {
		t.Fatal(err)
	}
	defer list.Close()
	gotList, err := baml_sdk.AliasesRoundTripStringList(ctx, list)
	if err != nil || gotList != list {
		t.Fatalf("alias list = %#v, %v, want %#v", gotList, err, list)
	}

	text := baml_sdk.GoCodegenAliasEdgesTextChain("hello")
	gotText, err := baml_sdk.GoCodegenAliasEdgesRoundTripText(ctx, text)
	if err != nil || gotText != text {
		t.Fatalf("alias chain = %q, %v", gotText, err)
	}
	gotOptionalText, err := baml_sdk.GoCodegenAliasEdgesRoundTripOptionalText(ctx, &text)
	if err != nil || gotOptionalText == nil || *gotOptionalText != text {
		t.Fatalf("optional alias chain = %#v, %v", gotOptionalText, err)
	}
	gotOptionalText, err = baml_sdk.GoCodegenAliasEdgesRoundTripOptionalText(ctx, nil)
	if err != nil || gotOptionalText != nil {
		t.Fatalf("null optional alias chain = %#v, %v", gotOptionalText, err)
	}

	state := baml_sdk.GoCodegenAliasEdgesState(baml_sdk.GoCodegenEnumEdgesResponseStateAccepted)
	gotState, err := baml_sdk.GoCodegenAliasEdgesRoundTripOptionalState(ctx, &state)
	if err != nil || gotState == nil || *gotState != state {
		t.Fatalf("nullable alias over nullable enum = %#v, %v", gotState, err)
	}
	gotState, err = baml_sdk.GoCodegenAliasEdgesRoundTripOptionalState(ctx, nil)
	if err != nil || gotState != nil {
		t.Fatalf("null alias over nullable enum = %#v, %v", gotState, err)
	}

	bigNumber := baml_sdk.GoCodegenAliasEdgesBigNumber(big.NewInt(123456789))
	gotBigNumber, err := baml_sdk.GoCodegenAliasEdgesRoundTripOptionalBigNumber(ctx, bigNumber)
	if err != nil || gotBigNumber == nil || gotBigNumber.Cmp(bigNumber) != 0 {
		t.Fatalf("optional bigint alias = %v, %v", gotBigNumber, err)
	}
	gotBigNumber, err = baml_sdk.GoCodegenAliasEdgesRoundTripOptionalBigNumber(ctx, nil)
	if err != nil || gotBigNumber != nil {
		t.Fatalf("null bigint alias = %v, %v", gotBigNumber, err)
	}
}

func Test_alias_container_composition_and_defaults(t *testing.T) {
	ctx := context.Background()
	pending := baml_sdk.GoCodegenAliasEdgesState(baml_sdk.GoCodegenEnumEdgesResponseStatePendingReview)
	httpError := baml_sdk.GoCodegenAliasEdgesState(baml_sdk.GoCodegenEnumEdgesResponseStateHTTPError)
	states, err := baml_sdk.NewListRef[baml_sdk.GoCodegenAliasEdgesState](ctx, pending, httpError)
	if err != nil {
		t.Fatal(err)
	}
	defer states.Close()
	statesByKey, err := baml_sdk.NewMapRefFrom[baml_sdk.GoCodegenAliasEdgesKey, baml_sdk.GoCodegenAliasEdgesState](
		ctx,
		map[baml_sdk.GoCodegenAliasEdgesKey]baml_sdk.GoCodegenAliasEdgesState{
			baml_sdk.GoCodegenAliasEdgesKey("error"): httpError,
		},
	)
	if err != nil {
		t.Fatal(err)
	}
	defer statesByKey.Close()
	gotStates, err := baml_sdk.GoCodegenAliasEdgesRoundTripStates(ctx, states)
	if err != nil || gotStates != states {
		t.Fatalf("aliased list = %#v, %v", gotStates, err)
	}
	gotByKey, err := baml_sdk.GoCodegenAliasEdgesRoundTripStatesByKey(ctx, statesByKey)
	if err != nil || gotByKey != statesByKey {
		t.Fatalf("aliased map key = %#v, %v", gotByKey, err)
	}
	gotOptionalStates, err := baml_sdk.GoCodegenAliasEdgesRoundTripOptionalStates(ctx, states)
	if err != nil || gotOptionalStates != states {
		t.Fatalf("optional aliased list = %#v, %v", gotOptionalStates, err)
	}
	gotOptionalStates, err = baml_sdk.GoCodegenAliasEdgesRoundTripOptionalStates(ctx, nil)
	if err != nil || gotOptionalStates != nil {
		t.Fatalf("null optional aliased list = %#v, %v", gotOptionalStates, err)
	}

	defaulted, err := baml_sdk.GoCodegenAliasEdgesDefaultedState(ctx)
	if err != nil || defaulted != pending {
		t.Fatalf("defaulted alias = %q, %v", defaulted, err)
	}
	defaulted, err = baml_sdk.GoCodegenAliasEdgesDefaultedState(
		ctx,
		baml_sdk.WithGoCodegenAliasEdgesDefaultedStateValue(httpError),
	)
	if err != nil || defaulted != httpError {
		t.Fatalf("overridden alias default = %q, %v", defaulted, err)
	}

	invalid := baml_sdk.GoCodegenAliasEdgesState("not_declared")
	if _, err := baml_sdk.GoCodegenAliasEdgesDefaultedState(
		ctx,
		baml_sdk.WithGoCodegenAliasEdgesDefaultedStateValue(invalid),
	); err == nil || !strings.Contains(err.Error(), `variant "not_declared"`) {
		t.Fatalf("invalid enum alias error = %v", err)
	}
}

func Test_alias_package_scope_collisions_compile_and_run(t *testing.T) {
	_ = baml_sdk.GoCodegenAliasEdgesCollisionItem_ea5961c6("alias")
	_ = baml_sdk.GoCodegenAliasEdgesCollisionItem_f279d073
	got, err := baml_sdk.GoCodegenAliasEdgesCollisionItem_77850bc8(context.Background())
	if err != nil || got != "function" {
		t.Fatalf("colliding alias function = %q, %v", got, err)
	}
}

func assertOptionalRoundTrip[T any](
	t *testing.T,
	roundTrip func(context.Context, *T, ...baml_go.CallOption) (*T, error),
	want *T,
) {
	t.Helper()
	for _, value := range []*T{nil, want} {
		got, err := roundTrip(context.Background(), value)
		if err != nil {
			t.Fatal(err)
		}
		if !reflect.DeepEqual(got, value) {
			t.Fatalf("round trip = %#v, want %#v", got, value)
		}
	}
}

func assertOptionalHandleRoundTrip[T comparable](
	t *testing.T,
	roundTrip func(context.Context, *T, ...baml_go.CallOption) (*T, error),
	want *T,
) {
	t.Helper()
	for _, value := range []*T{nil, want} {
		got, err := roundTrip(context.Background(), value)
		if err != nil {
			t.Fatal(err)
		}
		if got != value {
			t.Fatalf("round trip = %#v, want %#v", got, value)
		}
	}
}
