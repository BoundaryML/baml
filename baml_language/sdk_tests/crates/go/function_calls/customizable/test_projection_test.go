package sdk_test

import (
	"context"
	"reflect"
	"testing"

	"baml.local/sdk/baml_sdk"
)

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
func Test_projection_take_any_text_source(t *testing.T) {
	ctx := context.Background()
	src, err := baml_sdk.NewProjectionTextSource(ctx, "text")
	if err != nil {
		t.Fatal(err)
	}
	defer src.Close()
	got, err := baml_sdk.ProjectionTakeAny(ctx, src)
	var _ string = got
	if err != nil || got != "text" {
		t.Fatalf("ProjectionTakeAny(TextSource) = %q, %v", got, err)
	}
}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
func Test_projection_take_any_count_source(t *testing.T) {
	ctx := context.Background()
	src, err := baml_sdk.NewProjectionCountSource(ctx, 7)
	if err != nil {
		t.Fatal(err)
	}
	defer src.Close()
	got, err := baml_sdk.ProjectionTakeAny(ctx, src)
	var _ int64 = got
	if err != nil || got != 7 {
		t.Fatalf("ProjectionTakeAny(CountSource) = %d, %v", got, err)
	}
}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
func Test_projection_take_pinned(t *testing.T) {
	ctx := context.Background()
	src, err := baml_sdk.NewProjectionTextSource(ctx, "pinned")
	if err != nil {
		t.Fatal(err)
	}
	defer src.Close()
	got, err := baml_sdk.ProjectionTakePinned(ctx, src)
	if err != nil || got != "pinned" {
		t.Fatalf("ProjectionTakePinned = %q, %v", got, err)
	}
}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
func Test_projection_generic_implementor(t *testing.T) {
	ctx := context.Background()
	intList, err := baml_sdk.NewListRef[int64](ctx, 1, 2, 3)
	if err != nil {
		t.Fatal(err)
	}
	defer intList.Close()
	wrapInt, err := baml_sdk.NewProjectionWrap[int64](ctx, intList)
	if err != nil {
		t.Fatal(err)
	}
	defer wrapInt.Close()
	intsRef, err := baml_sdk.ProjectionTakeAny(ctx, wrapInt)
	var _ *baml_sdk.ListRef[int64] = intsRef
	if err != nil {
		t.Fatal(err)
	}
	defer intsRef.Close()
	if ints, err := intsRef.Slice(ctx, 0, 3); err != nil || !reflect.DeepEqual(ints, []int64{1, 2, 3}) {
		t.Fatalf("ProjectionTakeAny(Wrap[int64]) = %v, %v", ints, err)
	}

	strList, err := baml_sdk.NewListRef[string](ctx, "a")
	if err != nil {
		t.Fatal(err)
	}
	defer strList.Close()
	wrapStr, err := baml_sdk.NewProjectionWrap[string](ctx, strList)
	if err != nil {
		t.Fatal(err)
	}
	defer wrapStr.Close()
	strsRef, err := baml_sdk.ProjectionTakeAny(ctx, wrapStr)
	if err != nil {
		t.Fatal(err)
	}
	defer strsRef.Close()
	if strs, err := strsRef.Slice(ctx, 0, 1); err != nil || !reflect.DeepEqual(strs, []string{"a"}) {
		t.Fatalf("ProjectionTakeAny(Wrap[string]) = %v, %v", strs, err)
	}
}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
func Test_projection_list(t *testing.T) {
	ctx := context.Background()
	textSrc, err := baml_sdk.NewProjectionTextSource(ctx, "x")
	if err != nil {
		t.Fatal(err)
	}
	defer textSrc.Close()
	textsRef, err := baml_sdk.ProjectionTakeList(ctx, textSrc)
	var _ *baml_sdk.ListRef[string] = textsRef
	if err != nil {
		t.Fatal(err)
	}
	defer textsRef.Close()
	if texts, err := textsRef.Slice(ctx, 0, 2); err != nil || !reflect.DeepEqual(texts, []string{"x", "x"}) {
		t.Fatalf("ProjectionTakeList(TextSource) = %v, %v", texts, err)
	}

	countSrc, err := baml_sdk.NewProjectionCountSource(ctx, 2)
	if err != nil {
		t.Fatal(err)
	}
	defer countSrc.Close()
	countsRef, err := baml_sdk.ProjectionTakeList(ctx, countSrc)
	if err != nil {
		t.Fatal(err)
	}
	defer countsRef.Close()
	if counts, err := countsRef.Slice(ctx, 0, 2); err != nil || !reflect.DeepEqual(counts, []int64{2, 2}) {
		t.Fatalf("ProjectionTakeList(CountSource) = %v, %v", counts, err)
	}
}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
func Test_projection_parameter(t *testing.T) {
	ctx := context.Background()
	countSrc, err := baml_sdk.NewProjectionCountSource(ctx, 1)
	if err != nil {
		t.Fatal(err)
	}
	defer countSrc.Close()
	countsRef, err := baml_sdk.ProjectionTakePair(ctx, countSrc, 5)
	if err != nil {
		t.Fatal(err)
	}
	defer countsRef.Close()
	if counts, err := countsRef.Slice(ctx, 0, 2); err != nil || !reflect.DeepEqual(counts, []int64{1, 5}) {
		t.Fatalf("ProjectionTakePair(CountSource, 5) = %v, %v", counts, err)
	}

	textSrc, err := baml_sdk.NewProjectionTextSource(ctx, "a")
	if err != nil {
		t.Fatal(err)
	}
	defer textSrc.Close()
	textsRef, err := baml_sdk.ProjectionTakePair(ctx, textSrc, "b")
	if err != nil {
		t.Fatal(err)
	}
	defer textsRef.Close()
	if texts, err := textsRef.Slice(ctx, 0, 2); err != nil || !reflect.DeepEqual(texts, []string{"a", "b"}) {
		t.Fatalf("ProjectionTakePair(TextSource, b) = %v, %v", texts, err)
	}
}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
func Test_projection_broken_bound_refused(t *testing.T) {
	type sourceOf[Item any] interface {
		AsSource() baml_sdk.ProjectionSourceView[Item]
	}
	if _, ok := any((*baml_sdk.ProjectionPlain)(nil)).(sourceOf[string]); ok {
		t.Fatal("Plain has AsSource")
	}
	if _, ok := any((*baml_sdk.ProjectionTextSource)(nil)).(sourceOf[string]); !ok {
		t.Fatal("*ProjectionTextSource has no AsSource() ProjectionSourceView[string]")
	}
	if _, ok := any((*baml_sdk.ProjectionWrap[int64])(nil)).(sourceOf[*baml_sdk.ListRef[int64]]); !ok {
		t.Fatal("*ProjectionWrap[int64] has no AsSource() ProjectionSourceView[*ListRef[int64]]")
	}
}
