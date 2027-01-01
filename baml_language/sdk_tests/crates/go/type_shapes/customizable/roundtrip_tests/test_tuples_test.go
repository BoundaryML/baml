package sdk_test

import (
	"context"
	"errors"
	"strings"
	"testing"

	"baml.local/sdk/baml_sdk"
	baml_go "baml.local/sdk/baml_sdk/baml_go"
)

// SDK_PARITY_LINT(skip): Go-only: Bridge3 live *Tuple2Ref round trips
func Test_tuples_return_expands_to_one_result_per_slot(t *testing.T) {
	ctx := context.Background()
	pair, err := baml_sdk.NewTuple2Ref[int64, string](ctx, 1, "one")
	if err != nil {
		t.Fatal(err)
	}
	defer pair.Close()
	gotPair, err := baml_sdk.TuplesRoundTripPair(ctx, pair)
	if err != nil || gotPair != pair {
		t.Fatalf("pair = %#v, %v", gotPair, err)
	}
	if i0, err := gotPair.Item0(ctx); err != nil || i0 != 1 {
		t.Fatalf("pair.Item0 = %v, %v", i0, err)
	}
	if i1, err := gotPair.Item1(ctx); err != nil || i1 != "one" {
		t.Fatalf("pair.Item1 = %q, %v", i1, err)
	}

	singleIn, err := baml_sdk.NewTupleRef(ctx, "only")
	if err != nil {
		t.Fatal(err)
	}
	defer singleIn.Close()
	single, err := baml_sdk.TuplesRoundTripSingle(ctx, singleIn)
	if err != nil || single != singleIn {
		t.Fatalf("single = %#v, %v", single, err)
	}
	if v, err := single.Get(ctx, 0); err != nil || v != "only" {
		t.Fatalf("single[0] = %#v, %v", v, err)
	}

	repIn, err := baml_sdk.NewTupleRef(ctx, int64(1), int64(2), int64(3))
	if err != nil {
		t.Fatal(err)
	}
	defer repIn.Close()
	rep, err := baml_sdk.TuplesRoundTripRepeated(ctx, repIn)
	if err != nil || rep != repIn {
		t.Fatalf("repeated = %#v, %v", rep, err)
	}
	for i, want := range []int64{1, 2, 3} {
		if v, err := rep.Get(ctx, i); err != nil || v != want {
			t.Fatalf("repeated[%d] = %#v, %v", i, v, err)
		}
	}

	made, err := baml_sdk.TuplesMakePair(ctx, 5, "five")
	if err != nil {
		t.Fatal(err)
	}
	defer made.Close()
	if i0, err := made.Item0(ctx); err != nil || i0 != 5 {
		t.Fatalf("made.Item0 = %v, %v", i0, err)
	}
	if i1, err := made.Item1(ctx); err != nil || i1 != "five" {
		t.Fatalf("made.Item1 = %q, %v", i1, err)
	}

	pair2, err := baml_sdk.NewTuple2Ref[int64, string](ctx, 2, "two")
	if err != nil {
		t.Fatal(err)
	}
	defer pair2.Close()
	swapped, err := baml_sdk.TuplesSwapPair(ctx, pair2)
	if err != nil {
		t.Fatal(err)
	}
	defer swapped.Close()
	if i0, err := swapped.Item0(ctx); err != nil || i0 != "two" {
		t.Fatalf("swapped.Item0 = %q, %v", i0, err)
	}
	if i1, err := swapped.Item1(ctx); err != nil || i1 != 2 {
		t.Fatalf("swapped.Item1 = %v, %v", i1, err)
	}

	pair9, err := baml_sdk.NewTuple2Ref[int64, string](ctx, 9, "nine")
	if err != nil {
		t.Fatal(err)
	}
	defer pair9.Close()
	first, err := baml_sdk.TuplesPairFirst(ctx, pair9)
	if err != nil || first != 9 {
		t.Fatalf("first = %v, %v", first, err)
	}
}

// SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
func Test_tuples_round_trip_nested(t *testing.T) {
	ctx := context.Background()
	inner, err := baml_sdk.NewTuple2Ref[int64, string](ctx, 1, "one")
	if err != nil {
		t.Fatal(err)
	}
	defer inner.Close()
	want, err := baml_sdk.NewTuple2Ref[*baml_sdk.Tuple2Ref[int64, string], bool](ctx, inner, true)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.TuplesRoundTripNested(ctx, want)
	if err != nil || got != want {
		t.Fatalf("nested = %#v, %v", got, err)
	}
	if gotInner, err := got.Item0(ctx); err != nil || gotInner != inner {
		t.Fatalf("nested.Item0 = %#v, %v", gotInner, err)
	}
	if flag, err := got.Item1(ctx); err != nil || !flag {
		t.Fatalf("nested.Item1 = %v, %v", flag, err)
	}
}

// SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
func Test_tuples_round_trip_optional_slot_and_optional_tuple(t *testing.T) {
	ctx := context.Background()
	label := "x"
	optWithVal, err := baml_sdk.NewTuple2Ref[int64, *string](ctx, 1, &label)
	if err != nil {
		t.Fatal(err)
	}
	defer optWithVal.Close()
	gotOpt, err := baml_sdk.TuplesRoundTripOptionalSlot(ctx, optWithVal)
	if err != nil || gotOpt != optWithVal {
		t.Fatalf("optional slot = %#v, %v", gotOpt, err)
	}
	if n, err := gotOpt.Item0(ctx); err != nil || n != 1 {
		t.Fatalf("optional slot Item0 = %v, %v", n, err)
	}
	if s, err := gotOpt.Item1(ctx); err != nil || s == nil || *s != "x" {
		t.Fatalf("optional slot Item1 = %#v, %v", s, err)
	}

	optNil, err := baml_sdk.NewTuple2Ref[int64, *string](ctx, 2, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer optNil.Close()
	gotNil, err := baml_sdk.TuplesRoundTripOptionalSlot(ctx, optNil)
	if err != nil || gotNil != optNil {
		t.Fatalf("null slot = %#v, %v", gotNil, err)
	}
	if s, err := gotNil.Item1(ctx); err != nil || s != nil {
		t.Fatalf("null slot Item1 = %#v, %v", s, err)
	}

	pair, err := baml_sdk.NewTuple2Ref[int64, string](ctx, 3, "three")
	if err != nil {
		t.Fatal(err)
	}
	defer pair.Close()
	present, err := baml_sdk.TuplesRoundTripOptionalTuple(ctx, pair)
	if err != nil || present != pair {
		t.Fatalf("optional tuple = %#v, %v", present, err)
	}
	absent, err := baml_sdk.TuplesRoundTripOptionalTuple(ctx, nil)
	if err != nil || absent != nil {
		t.Fatalf("null tuple = %#v, %v", absent, err)
	}
}

// SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
func Test_tuples_round_trip_containers(t *testing.T) {
	ctx := context.Background()
	p1, err := baml_sdk.NewTuple2Ref[string, int64](ctx, "a", 1)
	if err != nil {
		t.Fatal(err)
	}
	defer p1.Close()
	p2, err := baml_sdk.NewTuple2Ref[string, int64](ctx, "b", 2)
	if err != nil {
		t.Fatal(err)
	}
	defer p2.Close()
	list, err := baml_sdk.NewListRef[*baml_sdk.Tuple2Ref[string, int64]](ctx, p1, p2)
	if err != nil {
		t.Fatal(err)
	}
	defer list.Close()
	gotList, err := baml_sdk.TuplesRoundTripTupleList(ctx, list)
	if err != nil || gotList != list {
		t.Fatalf("list = %#v, %v", gotList, err)
	}

	mp, err := baml_sdk.NewTuple2Ref[int64, bool](ctx, 1, true)
	if err != nil {
		t.Fatal(err)
	}
	defer mp.Close()
	lookup, err := baml_sdk.NewMapRefFrom[string, *baml_sdk.Tuple2Ref[int64, bool]](
		ctx,
		map[string]*baml_sdk.Tuple2Ref[int64, bool]{"x": mp},
	)
	if err != nil {
		t.Fatal(err)
	}
	defer lookup.Close()
	gotMap, err := baml_sdk.TuplesRoundTripTupleMap(ctx, lookup)
	if err != nil || gotMap != lookup {
		t.Fatalf("map = %#v, %v", gotMap, err)
	}
}

// SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
func Test_tuples_round_trip_class_fields(t *testing.T) {
	ctx := context.Background()
	p1, err := baml_sdk.NewTuple2Ref[string, int64](ctx, "a", 1)
	if err != nil {
		t.Fatal(err)
	}
	defer p1.Close()
	p2, err := baml_sdk.NewTuple2Ref[string, int64](ctx, "b", 2)
	if err != nil {
		t.Fatal(err)
	}
	defer p2.Close()
	list, err := baml_sdk.NewListRef[*baml_sdk.Tuple2Ref[string, int64]](ctx, p1, p2)
	if err != nil {
		t.Fatal(err)
	}
	defer list.Close()

	pair, err := baml_sdk.NewTuple2Ref[int64, string](ctx, 1, "one")
	if err != nil {
		t.Fatal(err)
	}
	defer pair.Close()
	inner, err := baml_sdk.NewTuple2Ref[int64, string](ctx, 2, "two")
	if err != nil {
		t.Fatal(err)
	}
	defer inner.Close()
	nested, err := baml_sdk.NewTuple2Ref[*baml_sdk.Tuple2Ref[int64, string], bool](ctx, inner, false)
	if err != nil {
		t.Fatal(err)
	}
	defer nested.Close()
	label := "maybe"
	maybe, err := baml_sdk.NewTuple2Ref[int64, *string](ctx, 3, &label)
	if err != nil {
		t.Fatal(err)
	}
	defer maybe.Close()

	holder, err := baml_sdk.NewTuplesTupleHolder(ctx, pair, nested, maybe, list)
	if err != nil {
		t.Fatal(err)
	}
	defer holder.Close()
	gotHolder, err := baml_sdk.TuplesRoundTripHolder(ctx, holder)
	if err != nil || gotHolder != holder {
		t.Fatalf("holder = %#v, %v", gotHolder, err)
	}
}

// SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
func Test_tuples_round_trip_generic_argument(t *testing.T) {
	ctx := context.Background()
	pair, err := baml_sdk.NewTuple2Ref[int64, string](ctx, 4, "four")
	if err != nil {
		t.Fatal(err)
	}
	defer pair.Close()
	box, err := baml_sdk.NewTuplesTupleBox[*baml_sdk.Tuple2Ref[int64, string]](ctx, pair)
	if err != nil {
		t.Fatal(err)
	}
	defer box.Close()
	gotBox, err := baml_sdk.TuplesRoundTripTupleBox(ctx, box)
	if err != nil || gotBox != box {
		t.Fatalf("generic box = %#v, %v", gotBox, err)
	}
}

// SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
func Test_tuples_round_trip_union_arms(t *testing.T) {
	ctx := context.Background()
	pair, err := baml_sdk.NewTuple2Ref[int64, string](ctx, 1, "one")
	if err != nil {
		t.Fatal(err)
	}
	defer pair.Close()
	got, err := baml_sdk.TuplesRoundTripTupleOrString(ctx, baml_sdk.NewIntStringTupleOrStringFromIntStringTuple(pair))
	if arm, ok := got.(baml_sdk.IntStringTupleOrStringIntStringTuple); err != nil || !ok || arm.Value != pair {
		t.Fatalf("tuple arm = %#v, %v", got, err)
	}
	got, err = baml_sdk.TuplesRoundTripTupleOrString(ctx, baml_sdk.NewIntStringTupleOrStringFromString("text"))
	if arm, ok := got.(baml_sdk.IntStringTupleOrStringString); err != nil || !ok || arm.Value != "text" {
		t.Fatalf("string arm = %#v, %v", got, err)
	}

	swapped, err := baml_sdk.NewTuple2Ref[string, int64](ctx, "one", 1)
	if err != nil {
		t.Fatal(err)
	}
	defer swapped.Close()
	arms, err := baml_sdk.TuplesRoundTripTupleArms(ctx, baml_sdk.NewIntStringTupleOrStringIntTupleFromStringIntTuple(swapped))
	if arm, ok := arms.(baml_sdk.IntStringTupleOrStringIntTupleStringIntTuple); err != nil || !ok || arm.Value != swapped {
		t.Fatalf("(string, int) arm = %#v, %v", arms, err)
	}
	arms, err = baml_sdk.TuplesRoundTripTupleArms(ctx, baml_sdk.NewIntStringTupleOrStringIntTupleFromIntStringTuple(pair))
	if arm, ok := arms.(baml_sdk.IntStringTupleOrStringIntTupleIntStringTuple); err != nil || !ok || arm.Value != pair {
		t.Fatalf("(int, string) arm = %#v, %v", arms, err)
	}
}

// SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
func Test_tuples_dynamic_value_decodes_as_a_tuple(t *testing.T) {
	ctx := context.Background()
	pair, err := baml_sdk.NewTuple2Ref[int64, string](ctx, 1, "one")
	if err != nil {
		t.Fatal(err)
	}
	defer pair.Close()
	got, err := baml_sdk.GoCodegenTupleEdgesRoundTripDynamicTuple(ctx, baml_sdk.NewBoolOrIntOrIntStringTupleOrStringFromIntStringTuple(pair))
	if arm, ok := got.(baml_sdk.BoolOrIntOrIntStringTupleOrStringIntStringTuple); err != nil || !ok || arm.Value != pair {
		t.Fatalf("dynamic tuple = %#v, %v", got, err)
	}
	got, err = baml_sdk.GoCodegenTupleEdgesRoundTripDynamicTuple(ctx, baml_sdk.NewBoolOrIntOrIntStringTupleOrStringFromString("text"))
	if arm, ok := got.(baml_sdk.BoolOrIntOrIntStringTupleOrStringString); err != nil || !ok || arm.Value != "text" {
		t.Fatalf("dynamic string = %#v, %v", got, err)
	}
}

// SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
func Test_tuples_host_callback_args_and_results(t *testing.T) {
	ctx := context.Background()
	var received *baml_sdk.Tuple2Ref[int64, string]
	callback := func(cbCtx context.Context, value *baml_sdk.Tuple2Ref[int64, string]) *baml_sdk.Tuple2Ref[string, int64] {
		received = value
		n, _ := value.Item0(cbCtx)
		s, _ := value.Item1(cbCtx)
		out, _ := baml_sdk.NewTuple2Ref[string, int64](cbCtx, s, n*10)
		return out
	}
	input, err := baml_sdk.NewTuple2Ref[int64, string](ctx, 4, "four")
	if err != nil {
		t.Fatal(err)
	}
	defer input.Close()
	res, err := baml_sdk.TuplesCallTupleCallback(ctx, callback, input)
	if err != nil {
		t.Fatal(err)
	}
	defer res.Close()
	if label, err := res.Item0(ctx); err != nil || label != "four" {
		t.Fatalf("callback result Item0 = %q, %v", label, err)
	}
	if count, err := res.Item1(ctx); err != nil || count != 40 {
		t.Fatalf("callback result Item1 = %v, %v", count, err)
	}
	if received != input {
		t.Fatalf("callback received %#v, want %#v", received, input)
	}
}

// SDK_PARITY_LINT(skip): Go-only: a failing tuple return yields nil beside the error
func Test_tuples_failing_return_gives_zero_values_and_the_error(t *testing.T) {
	ctx := context.Background()
	got, err := baml_sdk.GoCodegenTupleEdgesPairOrFail(ctx, false)
	if err != nil {
		t.Fatalf("success err = %v", err)
	}
	defer got.Close()
	if n, err := got.Item0(ctx); err != nil || n != 7 {
		t.Fatalf("success Item0 = %v, %v", n, err)
	}
	if s, err := got.Item1(ctx); err != nil || s != "seven" {
		t.Fatalf("success Item1 = %q, %v", s, err)
	}

	got, err = baml_sdk.GoCodegenTupleEdgesPairOrFail(ctx, true)
	if err == nil || got != nil {
		t.Fatalf("failure = %#v, %v", got, err)
	}
	if !strings.Contains(err.Error(), "pair_or_fail") {
		t.Fatalf("failure error = %v", err)
	}
	pair, err := baml_sdk.NewTuple2Ref[int64, string](ctx, 1, "one")
	if err != nil {
		t.Fatal(err)
	}
	defer pair.Close()
	if _, err := baml_sdk.TuplesThrowPair(ctx, pair); err == nil {
		t.Fatal("throw_pair unexpectedly returned")
	}
}

// SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
func Test_tuples_round_trip_wide(t *testing.T) {
	ctx := context.Background()
	wantElems := []any{
		int64(0), "1", int64(2), "3", int64(4), "5", int64(6),
		"7", int64(8), "9", int64(10), "11", int64(12),
	}
	want, err := baml_sdk.NewTupleRef(ctx, wantElems...)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.TuplesRoundTripWide(ctx, want)
	if err != nil || got != want {
		t.Fatalf("wide = %#v, %v", got, err)
	}
	if n, err := got.Len(ctx); err != nil || n != len(wantElems) {
		t.Fatalf("wide len = %d, %v", n, err)
	}
	for i, wantVal := range wantElems {
		if v, err := got.Get(ctx, i); err != nil || v != wantVal {
			t.Fatalf("wide[%d] = %#v, %v; want %#v", i, v, err, wantVal)
		}
	}
}

// SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
func Test_tuples_reflected_type_token(t *testing.T) {
	want := baml_go.TupleBAMLType(baml_go.PrimitiveBAMLType(baml_go.IntType), baml_go.PrimitiveBAMLType(baml_go.StringType))
	if got := baml_go.TypeOf[*baml_sdk.Tuple2Ref[int64, string]](); !got.Equal(want) {
		t.Fatalf("TypeOf[*Tuple2Ref[int64, string]] = %v", got)
	}
	if baml_go.TypeOf[*baml_sdk.Tuple2Ref[string, int64]]().Equal(want) {
		t.Fatal("(string, int) reified as (int, string)")
	}
}

// SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
func Test_tuples_thrown_value(t *testing.T) {
	ctx := context.Background()
	pair, err := baml_sdk.NewTuple2Ref[int64, string](ctx, 1, "one")
	if err != nil {
		t.Fatal(err)
	}
	defer pair.Close()
	_, err = baml_sdk.TuplesThrowPair(ctx, pair)
	var failure *baml_go.BamlError
	if !errors.As(err, &failure) {
		t.Fatalf("thrown pair = %#v (%v)", failure, err)
	}
	if failure.Value == nil {
		t.Fatalf("thrown pair has nil Value: %#v", failure)
	}
}

// SDK_PARITY_LINT(skip): only Go and Java need a fallback for a tuple with no generated type
func Test_tuples_thrown_unnamed_tuple(t *testing.T) {
	_, err := baml_sdk.GoCodegenTupleEdgesThrowUnnamedPair(context.Background())
	var failure *baml_go.BamlError
	if !errors.As(err, &failure) || failure.Value == nil {
		t.Fatalf("thrown unnamed pair = %#v (%v)", failure, err)
	}
}

// SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
func Test_tuples_callback_forwards_a_thrown_tuple_under_its_carried_type(t *testing.T) {
	ctx := context.Background()
	rethrow := func(ctx context.Context) (int64, error) {
		pair, err := baml_sdk.NewTuple2Ref[int64, string](ctx, 7, "seven")
		if err != nil {
			return 0, err
		}
		_, err = baml_sdk.TuplesThrowPair(ctx, pair)
		return 0, err
	}
	caught, err := baml_sdk.GoCodegenTupleEdgesCatchCallbackPair(ctx, rethrow)
	if err != nil || caught != 7 {
		t.Fatalf("caught = %v, %v", caught, err)
	}
	_, err = baml_sdk.GoCodegenTupleEdgesPropagateCallbackPair(ctx, rethrow)
	var failure *baml_go.BamlError
	if !errors.As(err, &failure) || failure.Value == nil {
		t.Fatalf("propagated = %#v (%v)", failure, err)
	}
}

// SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
func Test_tuples_method_round_trip(t *testing.T) {
	ctx := context.Background()
	box, err := baml_sdk.NewTuplesTuplePairBox(ctx, 1, "one")
	if err != nil {
		t.Fatal(err)
	}
	defer box.Close()
	asPair, err := box.AsPair(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer asPair.Close()
	if n, err := asPair.Item0(ctx); err != nil || n != 1 {
		t.Fatalf("AsPair().Item0 = %v, %v", n, err)
	}
	if s, err := asPair.Item1(ctx); err != nil || s != "one" {
		t.Fatalf("AsPair().Item1 = %q, %v", s, err)
	}

	pair2, err := baml_sdk.NewTuple2Ref[int64, string](ctx, 2, "two")
	if err != nil {
		t.Fatal(err)
	}
	defer pair2.Close()
	with, err := box.WithPair(ctx, pair2)
	if err != nil {
		t.Fatal(err)
	}
	defer with.Close()
	if a, err := with.A(ctx); err != nil || a != 2 {
		t.Fatalf("WithPair().A = %v, %v", a, err)
	}
	if b, err := with.B(ctx); err != nil || b != "two" {
		t.Fatalf("WithPair().B = %q, %v", b, err)
	}

	pair3, err := baml_sdk.NewTuple2Ref[int64, string](ctx, 3, "three")
	if err != nil {
		t.Fatal(err)
	}
	defer pair3.Close()
	from, err := baml_sdk.TuplesTuplePairBoxFromPair(ctx, pair3)
	if err != nil {
		t.Fatal(err)
	}
	defer from.Close()
	if a, err := from.A(ctx); err != nil || a != 3 {
		t.Fatalf("FromPair().A = %v, %v", a, err)
	}
	if b, err := from.B(ctx); err != nil || b != "three" {
		t.Fatalf("FromPair().B = %q, %v", b, err)
	}
}

// SDK_PARITY_LINT(skip): C# covers tuples in its own tuples fixture
func Test_tuples_function_handle_round_trip(t *testing.T) {
	ctx := context.Background()
	swap, err := baml_sdk.TuplesMakeTupleSwapper(ctx)
	if err != nil {
		t.Fatal(err)
	}
	p1, err := baml_sdk.NewTuple2Ref[int64, string](ctx, 1, "one")
	if err != nil {
		t.Fatal(err)
	}
	defer p1.Close()
	got1, err := swap(ctx, p1)
	if err != nil {
		t.Fatal(err)
	}
	defer got1.Close()
	if s, err := got1.Item0(ctx); err != nil || s != "one" {
		t.Fatalf("swap(1, one).Item0 = %q, %v", s, err)
	}
	if n, err := got1.Item1(ctx); err != nil || n != 1 {
		t.Fatalf("swap(1, one).Item1 = %v, %v", n, err)
	}

	p2, err := baml_sdk.NewTuple2Ref[int64, string](ctx, 2, "two")
	if err != nil {
		t.Fatal(err)
	}
	defer p2.Close()
	got2, err := swap(ctx, p2)
	if err != nil {
		t.Fatal(err)
	}
	defer got2.Close()
	if s, err := got2.Item0(ctx); err != nil || s != "two" {
		t.Fatalf("swap(2, two).Item0 = %q, %v", s, err)
	}
	if n, err := got2.Item1(ctx); err != nil || n != 2 {
		t.Fatalf("swap(2, two).Item1 = %v, %v", n, err)
	}
}
