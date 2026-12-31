package sdk_test

import (
	"context"
	"reflect"
	"strings"
	"testing"

	"baml.local/sdk/baml_sdk"
)

// A union of more than three members is a typed union too (one type per
// union, any size): each member has its constructor and its As method.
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
	if value, ok := got.AsInt(); err != nil || !ok || value != 7 {
		t.Fatalf("got %#v, %v", got, err)
	}
}

// A zero union value names no member: the call refuses it before BAML runs.
func Test_dynamic_union_delegates_semantic_validation_to_baml(t *testing.T) {
	var zero baml_sdk.BoolOrFloatOrIntOrString
	_, err := baml_sdk.GoCodegenUnionEdgesRoundTripLargeUnion(context.Background(), zero)
	if err == nil || !strings.Contains(err.Error(), "zero or invalid") {
		t.Fatalf("unexpected error: %v", err)
	}
}

func Test_dynamic_union_rejects_unserializable_go_values_in_bridge(t *testing.T) {
	var zero baml_sdk.IntListOrStringListOrStringToIntMapOrStringToStringMap
	_, err := baml_sdk.GoCodegenUnionEdgesRoundTripUnionOfContainers(context.Background(), zero)
	if err == nil || !strings.Contains(err.Error(), "zero or invalid") {
		t.Fatalf("unexpected error: %v", err)
	}
}

func Test_dynamic_union_nested_containers_round_trip(t *testing.T) {
	values := []baml_sdk.BoolOrFloatOrIntOrString{
		baml_sdk.NewBoolOrFloatOrIntOrStringFromInt(1),
		baml_sdk.NewBoolOrFloatOrIntOrStringFromString("two"),
		baml_sdk.NewBoolOrFloatOrIntOrStringFromFloat(3.5),
		baml_sdk.NewBoolOrFloatOrIntOrStringFromBool(false),
	}
	gotValues, err := baml_sdk.GoCodegenUnionEdgesRoundTripLargeUnionList(context.Background(), values)
	if err != nil || !reflect.DeepEqual(gotValues, values) {
		t.Fatalf("list = %#v, %v", gotValues, err)
	}

	container := baml_sdk.GoCodegenUnionEdgesDynamicUnionContainer{
		Value:  baml_sdk.NewBoolOrFloatOrIntOrStringFromString("top"),
		Values: values,
		Lookup: map[string]baml_sdk.BoolOrFloatOrIntOrString{
			"integer": baml_sdk.NewBoolOrFloatOrIntOrStringFromInt(1),
			"boolean": baml_sdk.NewBoolOrFloatOrIntOrStringFromBool(true),
		},
	}
	gotContainer, err := baml_sdk.GoCodegenUnionEdgesRoundTripDynamicUnionContainer(context.Background(), container)
	if err != nil || !reflect.DeepEqual(gotContainer, container) {
		t.Fatalf("container = %#v, %v", gotContainer, err)
	}
}

func Test_dynamic_union_of_containers_uses_selected_type_metadata(t *testing.T) {
	cases := []baml_sdk.IntListOrStringListOrStringToIntMapOrStringToStringMap{
		baml_sdk.NewIntListOrStringListOrStringToIntMapOrStringToStringMapFromIntList([]int64{}),
		baml_sdk.NewIntListOrStringListOrStringToIntMapOrStringToStringMapFromStringList([]string{}),
		baml_sdk.NewIntListOrStringListOrStringToIntMapOrStringToStringMapFromStringToIntMap(map[string]int64{}),
		baml_sdk.NewIntListOrStringListOrStringToIntMapOrStringToStringMapFromStringToStringMap(map[string]string{}),
	}
	for _, want := range cases {
		got, err := baml_sdk.GoCodegenUnionEdgesRoundTripUnionOfContainers(context.Background(), want)
		if err != nil || got.Kind() != want.Kind() {
			t.Fatalf("%q -> %q, %v", want.Kind(), got.Kind(), err)
		}
	}
}

func Test_union_aliases_are_transparent_and_flatten_before_thresholding(t *testing.T) {
	ctx := context.Background()
	small := baml_sdk.NewIntOrStringFromInt(9)
	gotSmall, err := baml_sdk.GoCodegenUnionEdgesRoundTripSmallAlias(ctx, small)
	if err != nil || gotSmall.Kind() != small.Kind() {
		t.Fatalf("small alias = %#v, %v", gotSmall, err)
	}

	composed := baml_sdk.NewBoolOrIntOrStringFromBool(true)
	gotComposed, err := baml_sdk.GoCodegenUnionEdgesRoundTripComposedAlias(ctx, composed)
	if err != nil || gotComposed.Kind() != composed.Kind() {
		t.Fatalf("composed alias = %#v, %v", gotComposed, err)
	}

	large := baml_sdk.NewBoolOrFloatOrIntOrStringFromString("alias")
	gotLarge, err := baml_sdk.GoCodegenUnionEdgesRoundTripLargeAlias(ctx, large)
	if err != nil || gotLarge == nil {
		t.Fatalf("large alias = %#v, %v", gotLarge, err)
	}
	if value, ok := gotLarge.AsString(); !ok || value != "alias" {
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
	if err == nil || !strings.Contains(err.Error(), "zero or invalid") {
		t.Fatalf("unexpected zero-union error: %v", err)
	}
}

func Test_overlapping_list_arms_preserve_exact_kind_for_empty_and_nonempty_values(t *testing.T) {
	integer := int64(7)
	cases := []baml_sdk.IntListOrOptionalIntList{
		baml_sdk.NewIntListOrOptionalIntListFromIntList([]int64{}),
		baml_sdk.NewIntListOrOptionalIntListFromIntList([]int64{7}),
		baml_sdk.NewIntListOrOptionalIntListFromOptionalIntList([]*int64{}),
		baml_sdk.NewIntListOrOptionalIntListFromOptionalIntList([]*int64{&integer}),
	}
	for _, input := range cases {
		got, err := baml_sdk.GoCodegenUnionEdgesRoundTripOverlappingLists(context.Background(), input)
		if err != nil || got.Kind() != input.Kind() {
			t.Fatalf("list kind %q -> %q, %v", input.Kind(), got.Kind(), err)
		}
		if input.Kind() == baml_sdk.IntListOrOptionalIntListKindIntList {
			if _, ok := got.AsIntList(); !ok {
				t.Fatalf("expected int-list arm, got %q", got.Kind())
			}
		} else if _, ok := got.AsOptionalIntList(); !ok {
			t.Fatalf("expected optional-int-list arm, got %q", got.Kind())
		}
	}
}

func Test_overlapping_map_arms_preserve_exact_kind_for_empty_and_nonempty_values(t *testing.T) {
	integer := int64(7)
	cases := []baml_sdk.StringToIntMapOrStringToOptionalIntMap{
		baml_sdk.NewStringToIntMapOrStringToOptionalIntMapFromStringToIntMap(map[string]int64{}),
		baml_sdk.NewStringToIntMapOrStringToOptionalIntMapFromStringToIntMap(map[string]int64{"x": 7}),
		baml_sdk.NewStringToIntMapOrStringToOptionalIntMapFromStringToOptionalIntMap(map[string]*int64{}),
		baml_sdk.NewStringToIntMapOrStringToOptionalIntMapFromStringToOptionalIntMap(map[string]*int64{"x": &integer}),
	}
	for _, input := range cases {
		got, err := baml_sdk.GoCodegenUnionEdgesRoundTripOverlappingMaps(context.Background(), input)
		if err != nil || got.Kind() != input.Kind() {
			t.Fatalf("map kind %q -> %q, %v", input.Kind(), got.Kind(), err)
		}
		if input.Kind() == baml_sdk.StringToIntMapOrStringToOptionalIntMapKindStringToIntMap {
			if _, ok := got.AsStringToIntMap(); !ok {
				t.Fatalf("expected int-map arm, got %q", got.Kind())
			}
		} else if _, ok := got.AsStringToOptionalIntMap(); !ok {
			t.Fatalf("expected optional-int-map arm, got %q", got.Kind())
		}
	}
}

func Test_overlapping_literal_arms_round_trip_with_exact_kind(t *testing.T) {
	broad := baml_sdk.NewDraftOrStringFromString("ordinary")
	literal := baml_sdk.NewDraftOrStringFromDraft()
	for _, input := range []baml_sdk.DraftOrString{broad, literal} {
		got, err := baml_sdk.GoCodegenUnionEdgesRoundTripStringAndLiteral(context.Background(), input)
		if err != nil || got.Kind() != input.Kind() {
			t.Fatalf("string/literal kind %q -> %q, %v", input.Kind(), got.Kind(), err)
		}
	}

	draft := baml_sdk.NewDraftOrPublishedFromDraft()
	published := baml_sdk.NewDraftOrPublishedFromPublished()
	for _, input := range []baml_sdk.DraftOrPublished{draft, published} {
		got, err := baml_sdk.GoCodegenUnionEdgesRoundTripStringLiterals(context.Background(), input)
		if err != nil || got.Kind() != input.Kind() {
			t.Fatalf("literal kind %q -> %q, %v", input.Kind(), got.Kind(), err)
		}
		gotReordered, err := baml_sdk.GoCodegenUnionEdgesRoundTripReorderedLiterals(context.Background(), input)
		if err != nil || gotReordered.Kind() != input.Kind() {
			t.Fatalf("reordered literal kind %q -> %q, %v", input.Kind(), gotReordered.Kind(), err)
		}
	}
}

func Test_primitive_literal_union_constructors_round_trip_with_exact_kind_and_value(t *testing.T) {
	ctx := context.Background()

	minusOne := baml_sdk.NewInt42OrIntNeg1FromIntNeg1()
	gotMinusOne, err := baml_sdk.GoCodegenUnionEdgesRoundTripIntLiterals(ctx, minusOne)
	if value, ok := gotMinusOne.AsIntNeg1(); err != nil || gotMinusOne.Kind() != minusOne.Kind() || !ok || value != -1 {
		t.Fatalf("int -1 literal = %d, %t, %q -> %q, %v", value, ok, minusOne.Kind(), gotMinusOne.Kind(), err)
	}
	fortyTwo := baml_sdk.NewInt42OrIntNeg1FromInt42()
	gotFortyTwo, err := baml_sdk.GoCodegenUnionEdgesRoundTripIntLiterals(ctx, fortyTwo)
	if value, ok := gotFortyTwo.AsInt42(); err != nil || gotFortyTwo.Kind() != fortyTwo.Kind() || !ok || value != 42 {
		t.Fatalf("int 42 literal = %d, %t, %q -> %q, %v", value, ok, fortyTwo.Kind(), gotFortyTwo.Kind(), err)
	}

	huge := baml_sdk.NewBigint123456789012345678901234567890OrBigint42FromBigint123456789012345678901234567890()
	gotHuge, err := baml_sdk.GoCodegenUnionEdgesRoundTripBigintLiterals(ctx, huge)
	if value, ok := gotHuge.AsBigint123456789012345678901234567890(); err != nil || gotHuge.Kind() != huge.Kind() || !ok || value.String() != "123456789012345678901234567890" {
		t.Fatalf("huge bigint literal = %v, %t, %q -> %q, %v", value, ok, huge.Kind(), gotHuge.Kind(), err)
	}
	bigFortyTwo := baml_sdk.NewBigint123456789012345678901234567890OrBigint42FromBigint42()
	gotBigFortyTwo, err := baml_sdk.GoCodegenUnionEdgesRoundTripBigintLiterals(ctx, bigFortyTwo)
	if value, ok := gotBigFortyTwo.AsBigint42(); err != nil || gotBigFortyTwo.Kind() != bigFortyTwo.Kind() || !ok || value.String() != "42" {
		t.Fatalf("bigint 42 literal = %v, %t, %q -> %q, %v", value, ok, bigFortyTwo.Kind(), gotBigFortyTwo.Kind(), err)
	}

	falseLiteral := baml_sdk.NewFalseOrTrueFromFalse()
	gotFalse, err := baml_sdk.GoCodegenUnionEdgesRoundTripBoolLiterals(ctx, falseLiteral)
	if value, ok := gotFalse.AsFalse(); err != nil || gotFalse.Kind() != falseLiteral.Kind() || !ok || value {
		t.Fatalf("false literal = %t, %t, %q -> %q, %v", value, ok, falseLiteral.Kind(), gotFalse.Kind(), err)
	}
	trueLiteral := baml_sdk.NewFalseOrTrueFromTrue()
	gotTrue, err := baml_sdk.GoCodegenUnionEdgesRoundTripBoolLiterals(ctx, trueLiteral)
	if value, ok := gotTrue.AsTrue(); err != nil || gotTrue.Kind() != trueLiteral.Kind() || !ok || !value {
		t.Fatalf("true literal = %t, %t, %q -> %q, %v", value, ok, trueLiteral.Kind(), gotTrue.Kind(), err)
	}
}

// A union of four classes is a typed union in Go. Whichever way the SDK
// decodes a class into that field (a typed return or a generic `T`), the value
// must be the generated union, so it encodes back under the declared union.
// SDK_PARITY_LINT(skip): Go-only generic decoding of class unions.
func Test_dynamic_class_union_field_round_trips_through_typed_decode(t *testing.T) {
	ctx := context.Background()
	holder, err := baml_sdk.GoCodegenUnionEdgesMakeClassUnionHolder(ctx)
	if err != nil {
		t.Fatal(err)
	}
	want := baml_sdk.NewClassArmAwsOrClassArmAzureOrClassArmGcpOrClassArmOtherFromClassArmAws(baml_sdk.GoCodegenUnionEdgesClassArmAws{RoleArn: "arn", Platform: "aws"})
	if holder.Config == nil || !reflect.DeepEqual(*holder.Config, want) {
		t.Fatalf("config = %#v, want %#v", holder.Config, want)
	}
	got, err := baml_sdk.GoCodegenUnionEdgesRoundTripClassUnionHolder(ctx, holder)
	if err != nil || !reflect.DeepEqual(got, holder) {
		t.Fatalf("round trip = %#v, %v", got, err)
	}
}

// SDK_PARITY_LINT(skip): Go-only generic decoding of class unions.
func Test_dynamic_class_union_field_round_trips_through_generic_decode(t *testing.T) {
	ctx := context.Background()
	source := `{"config": {"role_arn": "arn", "platform": "aws"}}`
	holder, err := baml_sdk.GoCodegenUnionEdgesClassUnionHolderFromJson[baml_sdk.GoCodegenUnionEdgesClassUnionHolder](ctx, source)
	if err != nil {
		t.Fatal(err)
	}
	want := baml_sdk.NewClassArmAwsOrClassArmAzureOrClassArmGcpOrClassArmOtherFromClassArmAws(baml_sdk.GoCodegenUnionEdgesClassArmAws{RoleArn: "arn", Platform: "aws"})
	if holder.Config == nil || !reflect.DeepEqual(*holder.Config, want) {
		t.Fatalf("config = %#v, want %#v", holder.Config, want)
	}
	encoded, err := baml_sdk.GoCodegenUnionEdgesClassUnionHolderToJson(ctx, holder)
	if err != nil {
		t.Fatal(err)
	}
	decoded, err := baml_sdk.GoCodegenUnionEdgesClassUnionHolderFromJson[baml_sdk.GoCodegenUnionEdgesClassUnionHolder](ctx, encoded)
	if err != nil || !reflect.DeepEqual(decoded, holder) {
		t.Fatalf("re-decoded %s = %#v, %v", encoded, decoded, err)
	}
}

// SDK_PARITY_LINT(skip): Go-only generic decoding of class unions.
func Test_dynamic_class_union_field_round_trips_through_generic_list_decode(t *testing.T) {
	ctx := context.Background()
	source := `[{"config": {"note": "n", "platform": "other"}}, {"config": null}]`
	holders, err := baml_sdk.GoCodegenUnionEdgesClassUnionHolderFromJson[[]baml_sdk.GoCodegenUnionEdgesClassUnionHolder](ctx, source)
	if err != nil {
		t.Fatal(err)
	}
	other := baml_sdk.NewClassArmAwsOrClassArmAzureOrClassArmGcpOrClassArmOtherFromClassArmOther(baml_sdk.GoCodegenUnionEdgesClassArmOther{Note: "n", Platform: "other"})
	want := []baml_sdk.GoCodegenUnionEdgesClassUnionHolder{
		{Config: &other},
		{Config: nil},
	}
	if !reflect.DeepEqual(holders, want) {
		t.Fatalf("holders = %#v, want %#v", holders, want)
	}
	if _, err := baml_sdk.GoCodegenUnionEdgesClassUnionHolderToJson(ctx, holders); err != nil {
		t.Fatal(err)
	}
}
