package sdk_test

import (
	"context"
	"reflect"
	"strings"
	"testing"

	"baml.local/sdk/baml_sdk"
)

// A union of more than three members is a sealed Go interface too: each member
// has its constructor and concrete Go arm type.
func Test_dynamic_union_candidates_round_trip_as_concrete_go_values(t *testing.T) {
	ctx := context.Background()
	cases := []baml_sdk.BoolOrFloatOrIntOrString{
		baml_sdk.NewBoolOrFloatOrIntOrStringFromInt(7),
		baml_sdk.NewBoolOrFloatOrIntOrStringFromString("seven"),
		baml_sdk.NewBoolOrFloatOrIntOrStringFromFloat(7.5),
		baml_sdk.NewBoolOrFloatOrIntOrStringFromBool(true),
	}
	for _, want := range cases {
		got, err := baml_sdk.GoCodegenUnionEdgesRoundTripLargeUnion(ctx, want)
		if err != nil || !reflect.DeepEqual(got, want) {
			t.Fatalf("%#v -> %#v, %v", want, got, err)
		}
	}
}

func Test_dynamic_union_accepts_natural_go_integers(t *testing.T) {
	got, err := baml_sdk.GoCodegenUnionEdgesRoundTripLargeUnion(context.Background(), baml_sdk.NewBoolOrFloatOrIntOrStringFromInt(7))
	if arm, ok := got.(baml_sdk.BoolOrFloatOrIntOrStringInt); err != nil || !ok || arm.Value != 7 {
		t.Fatalf("got %#v, %v", got, err)
	}
}

// A nil union interface for a non-nullable union is refused before BAML runs.
func Test_dynamic_union_delegates_semantic_validation_to_baml(t *testing.T) {
	var zero baml_sdk.BoolOrFloatOrIntOrString
	_, err := baml_sdk.GoCodegenUnionEdgesRoundTripLargeUnion(context.Background(), zero)
	if err == nil || !strings.Contains(err.Error(), "nil") {
		t.Fatalf("unexpected error: %v", err)
	}
}

func Test_dynamic_union_rejects_unserializable_go_values_in_bridge(t *testing.T) {
	var zero baml_sdk.IntListOrStringListOrStringToIntMapOrStringToStringMap
	_, err := baml_sdk.GoCodegenUnionEdgesRoundTripUnionOfContainers(context.Background(), zero)
	if err == nil || !strings.Contains(err.Error(), "nil") {
		t.Fatalf("unexpected error: %v", err)
	}
}

func Test_dynamic_union_nested_containers_round_trip(t *testing.T) {
	ctx := context.Background()
	elems := []baml_sdk.BoolOrFloatOrIntOrString{
		baml_sdk.NewBoolOrFloatOrIntOrStringFromInt(1),
		baml_sdk.NewBoolOrFloatOrIntOrStringFromString("two"),
		baml_sdk.NewBoolOrFloatOrIntOrStringFromFloat(3.5),
		baml_sdk.NewBoolOrFloatOrIntOrStringFromBool(false),
	}
	values, err := baml_sdk.NewListRef[baml_sdk.BoolOrFloatOrIntOrString](ctx, elems...)
	if err != nil {
		t.Fatal(err)
	}
	defer values.Close()
	gotValues, err := baml_sdk.GoCodegenUnionEdgesRoundTripLargeUnionList(ctx, values)
	if err != nil || gotValues != values {
		t.Fatalf("list = %#v, %v", gotValues, err)
	}
	sl, err := gotValues.Slice(ctx, 0, len(elems))
	if err != nil || !reflect.DeepEqual(sl, elems) {
		t.Fatalf("list slice = %#v, %v", sl, err)
	}

	lookup, err := baml_sdk.NewMapRefFrom[string, baml_sdk.BoolOrFloatOrIntOrString](ctx, map[string]baml_sdk.BoolOrFloatOrIntOrString{
		"integer": baml_sdk.NewBoolOrFloatOrIntOrStringFromInt(1),
		"boolean": baml_sdk.NewBoolOrFloatOrIntOrStringFromBool(true),
	})
	if err != nil {
		t.Fatal(err)
	}
	defer lookup.Close()
	container, err := baml_sdk.NewGoCodegenUnionEdgesDynamicUnionContainer(
		ctx,
		baml_sdk.NewBoolOrFloatOrIntOrStringFromString("top"),
		values,
		lookup,
	)
	if err != nil {
		t.Fatal(err)
	}
	defer container.Close()
	gotContainer, err := baml_sdk.GoCodegenUnionEdgesRoundTripDynamicUnionContainer(ctx, container)
	if err != nil || gotContainer != container {
		t.Fatalf("container = %#v, %v", gotContainer, err)
	}
}

func Test_dynamic_union_of_containers_uses_selected_type_metadata(t *testing.T) {
	ctx := context.Background()
	intList, err := baml_sdk.NewListRef[int64](ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer intList.Close()
	strList, err := baml_sdk.NewListRef[string](ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer strList.Close()
	intMap, err := baml_sdk.NewMapRef[string, int64](ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer intMap.Close()
	strMap, err := baml_sdk.NewMapRef[string, string](ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer strMap.Close()

	cases := []baml_sdk.IntListOrStringListOrStringToIntMapOrStringToStringMap{
		baml_sdk.NewIntListOrStringListOrStringToIntMapOrStringToStringMapFromIntList(intList),
		baml_sdk.NewIntListOrStringListOrStringToIntMapOrStringToStringMapFromStringList(strList),
		baml_sdk.NewIntListOrStringListOrStringToIntMapOrStringToStringMapFromStringToIntMap(intMap),
		baml_sdk.NewIntListOrStringListOrStringToIntMapOrStringToStringMapFromStringToStringMap(strMap),
	}
	for _, want := range cases {
		got, err := baml_sdk.GoCodegenUnionEdgesRoundTripUnionOfContainers(ctx, want)
		if err != nil || reflect.TypeOf(got) != reflect.TypeOf(want) {
			t.Fatalf("%T -> %T, %v", want, got, err)
		}
	}
}

func Test_union_aliases_are_transparent_and_flatten_before_thresholding(t *testing.T) {
	ctx := context.Background()
	small := baml_sdk.NewIntOrStringFromInt(9)
	gotSmall, err := baml_sdk.GoCodegenUnionEdgesRoundTripSmallAlias(ctx, small)
	if err != nil || !reflect.DeepEqual(gotSmall, small) {
		t.Fatalf("small alias = %#v, %v", gotSmall, err)
	}

	composed := baml_sdk.NewBoolOrIntOrStringFromBool(true)
	gotComposed, err := baml_sdk.GoCodegenUnionEdgesRoundTripComposedAlias(ctx, composed)
	if err != nil || !reflect.DeepEqual(gotComposed, composed) {
		t.Fatalf("composed alias = %#v, %v", gotComposed, err)
	}

	large := baml_sdk.NewBoolOrFloatOrIntOrStringFromString("alias")
	gotLarge, err := baml_sdk.GoCodegenUnionEdgesRoundTripLargeAlias(ctx, large)
	if err != nil || gotLarge == nil {
		t.Fatalf("large alias = %#v, %v", gotLarge, err)
	}
	if arm, ok := gotLarge.(baml_sdk.BoolOrFloatOrIntOrStringString); !ok || arm.Value != "alias" {
		t.Fatalf("large alias = %#v, %v", gotLarge, err)
	}

	gotNull, err := baml_sdk.GoCodegenUnionEdgesRoundTripNullableLargeUnion(ctx, nil)
	if err != nil || gotNull != nil {
		t.Fatalf("nullable large alias = %#v, %v", gotNull, err)
	}
}

func Test_closed_union_zero_value_returns_an_input_error(t *testing.T) {
	var zero baml_sdk.IntOrString
	_, err := baml_sdk.GoCodegenUnionEdgesRoundTripSmallAlias(context.Background(), zero)
	if err == nil || !strings.Contains(err.Error(), "nil") {
		t.Fatalf("unexpected zero-union error: %v", err)
	}
}

func Test_overlapping_list_arms_preserve_exact_kind_for_empty_and_nonempty_values(t *testing.T) {
	ctx := context.Background()
	integer := int64(7)
	emptyInts, err := baml_sdk.NewListRef[int64](ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer emptyInts.Close()
	oneInt, err := baml_sdk.NewListRef[int64](ctx, 7)
	if err != nil {
		t.Fatal(err)
	}
	defer oneInt.Close()
	emptyOptInts, err := baml_sdk.NewListRef[*int64](ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer emptyOptInts.Close()
	oneOptInt, err := baml_sdk.NewListRef[*int64](ctx, &integer)
	if err != nil {
		t.Fatal(err)
	}
	defer oneOptInt.Close()

	cases := []baml_sdk.IntListOrOptionalIntList{
		baml_sdk.NewIntListOrOptionalIntListFromIntList(emptyInts),
		baml_sdk.NewIntListOrOptionalIntListFromIntList(oneInt),
		baml_sdk.NewIntListOrOptionalIntListFromOptionalIntList(emptyOptInts),
		baml_sdk.NewIntListOrOptionalIntListFromOptionalIntList(oneOptInt),
	}
	for _, input := range cases {
		got, err := baml_sdk.GoCodegenUnionEdgesRoundTripOverlappingLists(ctx, input)
		if err != nil || reflect.TypeOf(got) != reflect.TypeOf(input) {
			t.Fatalf("list arm %T -> %T, %v", input, got, err)
		}
	}
}

func Test_overlapping_map_arms_preserve_exact_kind_for_empty_and_nonempty_values(t *testing.T) {
	ctx := context.Background()
	integer := int64(7)
	emptyMap, err := baml_sdk.NewMapRef[string, int64](ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer emptyMap.Close()
	oneMap, err := baml_sdk.NewMapRefFrom[string, int64](ctx, map[string]int64{"x": 7})
	if err != nil {
		t.Fatal(err)
	}
	defer oneMap.Close()
	emptyOptMap, err := baml_sdk.NewMapRef[string, *int64](ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer emptyOptMap.Close()
	oneOptMap, err := baml_sdk.NewMapRefFrom[string, *int64](ctx, map[string]*int64{"x": &integer})
	if err != nil {
		t.Fatal(err)
	}
	defer oneOptMap.Close()

	cases := []baml_sdk.StringToIntMapOrStringToOptionalIntMap{
		baml_sdk.NewStringToIntMapOrStringToOptionalIntMapFromStringToIntMap(emptyMap),
		baml_sdk.NewStringToIntMapOrStringToOptionalIntMapFromStringToIntMap(oneMap),
		baml_sdk.NewStringToIntMapOrStringToOptionalIntMapFromStringToOptionalIntMap(emptyOptMap),
		baml_sdk.NewStringToIntMapOrStringToOptionalIntMapFromStringToOptionalIntMap(oneOptMap),
	}
	for _, input := range cases {
		got, err := baml_sdk.GoCodegenUnionEdgesRoundTripOverlappingMaps(ctx, input)
		if err != nil || reflect.TypeOf(got) != reflect.TypeOf(input) {
			t.Fatalf("map arm %T -> %T, %v", input, got, err)
		}
	}
}

func Test_overlapping_literal_arms_round_trip_with_exact_kind(t *testing.T) {
	ctx := context.Background()
	broad := baml_sdk.NewDraftOrStringFromString("ordinary")
	literal := baml_sdk.NewDraftOrStringFromDraft()
	for _, input := range []baml_sdk.DraftOrString{broad, literal} {
		got, err := baml_sdk.GoCodegenUnionEdgesRoundTripStringAndLiteral(ctx, input)
		if err != nil || reflect.TypeOf(got) != reflect.TypeOf(input) {
			t.Fatalf("string/literal arm %T -> %T, %v", input, got, err)
		}
	}

	draft := baml_sdk.NewDraftOrPublishedFromDraft()
	published := baml_sdk.NewDraftOrPublishedFromPublished()
	for _, input := range []baml_sdk.DraftOrPublished{draft, published} {
		got, err := baml_sdk.GoCodegenUnionEdgesRoundTripStringLiterals(ctx, input)
		if err != nil || reflect.TypeOf(got) != reflect.TypeOf(input) {
			t.Fatalf("literal arm %T -> %T, %v", input, got, err)
		}
		gotReordered, err := baml_sdk.GoCodegenUnionEdgesRoundTripReorderedLiterals(ctx, input)
		if err != nil || reflect.TypeOf(gotReordered) != reflect.TypeOf(input) {
			t.Fatalf("reordered literal arm %T -> %T, %v", input, gotReordered, err)
		}
	}
}

func Test_primitive_literal_union_constructors_round_trip_with_exact_kind_and_value(t *testing.T) {
	ctx := context.Background()

	minusOne := baml_sdk.NewInt42OrIntNeg1FromIntNeg1()
	gotMinusOne, err := baml_sdk.GoCodegenUnionEdgesRoundTripIntLiterals(ctx, minusOne)
	if arm, ok := gotMinusOne.(baml_sdk.Int42OrIntNeg1IntNeg1); err != nil || !ok || arm.Value != -1 {
		t.Fatalf("int -1 literal = %#v, %v", gotMinusOne, err)
	}
	fortyTwo := baml_sdk.NewInt42OrIntNeg1FromInt42()
	gotFortyTwo, err := baml_sdk.GoCodegenUnionEdgesRoundTripIntLiterals(ctx, fortyTwo)
	if arm, ok := gotFortyTwo.(baml_sdk.Int42OrIntNeg1Int42); err != nil || !ok || arm.Value != 42 {
		t.Fatalf("int 42 literal = %#v, %v", gotFortyTwo, err)
	}

	huge := baml_sdk.NewBigint123456789012345678901234567890OrBigint42FromBigint123456789012345678901234567890()
	gotHuge, err := baml_sdk.GoCodegenUnionEdgesRoundTripBigintLiterals(ctx, huge)
	if arm, ok := gotHuge.(baml_sdk.Bigint123456789012345678901234567890OrBigint42Bigint123456789012345678901234567890); err != nil || !ok || arm.Value.String() != "123456789012345678901234567890" {
		t.Fatalf("huge bigint literal = %#v, %v", gotHuge, err)
	}
	bigFortyTwo := baml_sdk.NewBigint123456789012345678901234567890OrBigint42FromBigint42()
	gotBigFortyTwo, err := baml_sdk.GoCodegenUnionEdgesRoundTripBigintLiterals(ctx, bigFortyTwo)
	if arm, ok := gotBigFortyTwo.(baml_sdk.Bigint123456789012345678901234567890OrBigint42Bigint42); err != nil || !ok || arm.Value.String() != "42" {
		t.Fatalf("bigint 42 literal = %#v, %v", gotBigFortyTwo, err)
	}

	falseLiteral := baml_sdk.NewFalseOrTrueFromFalse()
	gotFalse, err := baml_sdk.GoCodegenUnionEdgesRoundTripBoolLiterals(ctx, falseLiteral)
	if arm, ok := gotFalse.(baml_sdk.FalseOrTrueFalse); err != nil || !ok || arm.Value {
		t.Fatalf("false literal = %#v, %v", gotFalse, err)
	}
	trueLiteral := baml_sdk.NewFalseOrTrueFromTrue()
	gotTrue, err := baml_sdk.GoCodegenUnionEdgesRoundTripBoolLiterals(ctx, trueLiteral)
	if arm, ok := gotTrue.(baml_sdk.FalseOrTrueTrue); err != nil || !ok || !arm.Value {
		t.Fatalf("true literal = %#v, %v", gotTrue, err)
	}
}

// SDK_PARITY_LINT(skip): Go-only generic decoding of class unions.
func Test_dynamic_class_union_field_round_trips_through_typed_decode(t *testing.T) {
	ctx := context.Background()
	holder, err := baml_sdk.GoCodegenUnionEdgesMakeClassUnionHolder(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer holder.Close()
	cfg, err := holder.Config(ctx)
	if err != nil {
		t.Fatal(err)
	}
	aws, ok := cfg.(*baml_sdk.GoCodegenUnionEdgesClassArmAws)
	if !ok {
		t.Fatalf("config = %T, want *GoCodegenUnionEdgesClassArmAws", cfg)
	}
	if roleArn, err := aws.RoleArn(ctx); err != nil || roleArn != "arn" {
		t.Fatalf("RoleArn = %q, %v", roleArn, err)
	}
	if platform, err := aws.Platform(ctx); err != nil || platform != "aws" {
		t.Fatalf("Platform = %q, %v", platform, err)
	}
	got, err := baml_sdk.GoCodegenUnionEdgesRoundTripClassUnionHolder(ctx, holder)
	if err != nil || got != holder {
		t.Fatalf("round trip = %#v, %v", got, err)
	}
}

// SDK_PARITY_LINT(skip): Go-only generic decoding of class unions.
func Test_dynamic_class_union_field_round_trips_through_generic_decode(t *testing.T) {
	ctx := context.Background()
	source := `{"config": {"role_arn": "arn", "platform": "aws"}}`
	holder, err := baml_sdk.GoCodegenUnionEdgesClassUnionHolderFromJson[*baml_sdk.GoCodegenUnionEdgesClassUnionHolder](ctx, source)
	if err != nil {
		t.Fatal(err)
	}
	defer holder.Close()
	cfg, err := holder.Config(ctx)
	if err != nil {
		t.Fatal(err)
	}
	aws, ok := cfg.(*baml_sdk.GoCodegenUnionEdgesClassArmAws)
	if !ok {
		t.Fatalf("config = %T, want *GoCodegenUnionEdgesClassArmAws", cfg)
	}
	if roleArn, err := aws.RoleArn(ctx); err != nil || roleArn != "arn" {
		t.Fatalf("RoleArn = %q, %v", roleArn, err)
	}
	encoded, err := baml_sdk.GoCodegenUnionEdgesClassUnionHolderToJson(ctx, holder)
	if err != nil {
		t.Fatal(err)
	}
	decoded, err := baml_sdk.GoCodegenUnionEdgesClassUnionHolderFromJson[*baml_sdk.GoCodegenUnionEdgesClassUnionHolder](ctx, encoded)
	if err != nil {
		t.Fatal(err)
	}
	defer decoded.Close()
	cfg2, err := decoded.Config(ctx)
	if err != nil {
		t.Fatal(err)
	}
	aws2, ok := cfg2.(*baml_sdk.GoCodegenUnionEdgesClassArmAws)
	if !ok {
		t.Fatalf("re-decoded config = %T, want *GoCodegenUnionEdgesClassArmAws", cfg2)
	}
	if roleArn, err := aws2.RoleArn(ctx); err != nil || roleArn != "arn" {
		t.Fatalf("re-decoded RoleArn = %q, %v", roleArn, err)
	}
}

// SDK_PARITY_LINT(skip): Go-only generic decoding of class unions.
func Test_dynamic_class_union_field_round_trips_through_generic_list_decode(t *testing.T) {
	ctx := context.Background()
	source := `[{"config": {"note": "n", "platform": "other"}}, {"config": null}]`
	holders, err := baml_sdk.GoCodegenUnionEdgesClassUnionHolderFromJson[*baml_sdk.ListRef[*baml_sdk.GoCodegenUnionEdgesClassUnionHolder]](ctx, source)
	if err != nil {
		t.Fatal(err)
	}
	defer holders.Close()
	if n, err := holders.Len(ctx); err != nil || n != 2 {
		t.Fatalf("holders len = %d, %v", n, err)
	}
	first, err := holders.Get(ctx, 0)
	if err != nil {
		t.Fatal(err)
	}
	cfg0, err := first.Config(ctx)
	if err != nil {
		t.Fatal(err)
	}
	other, ok := cfg0.(*baml_sdk.GoCodegenUnionEdgesClassArmOther)
	if !ok {
		t.Fatalf("first config = %T, want *GoCodegenUnionEdgesClassArmOther", cfg0)
	}
	if note, err := other.Note(ctx); err != nil || note != "n" {
		t.Fatalf("note = %q, %v", note, err)
	}
	second, err := holders.Get(ctx, 1)
	if err != nil {
		t.Fatal(err)
	}
	if cfg1, err := second.Config(ctx); err != nil || cfg1 != nil {
		t.Fatalf("second config = %#v, %v", cfg1, err)
	}
	if _, err := baml_sdk.GoCodegenUnionEdgesClassUnionHolderToJson(ctx, holders); err != nil {
		t.Fatal(err)
	}
}
