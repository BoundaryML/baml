package sdk_test

import (
	"context"
	"reflect"
	"testing"

	"baml.local/sdk/baml_sdk"
)

// A projection the bound does not fix (projection.take_any<T extends
// Source>(source: T) -> T.Item). Each BAML interface is a Go interface, its
// view (ProjectionSourceView[Item]), and each implementor's AsSource method
// returns it, so Go infers Item from the source and each call's result has
// its static type: string for TextSource, int64 for CountSource, []int64
// for Wrap[int64].

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
func Test_projection_take_any_text_source(t *testing.T) {
	got, err := baml_sdk.ProjectionTakeAny(context.Background(), baml_sdk.ProjectionTextSource{Text: "text"})
	var _ string = got
	if err != nil || got != "text" {
		t.Fatalf("ProjectionTakeAny(TextSource) = %q, %v", got, err)
	}
}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
func Test_projection_take_any_count_source(t *testing.T) {
	got, err := baml_sdk.ProjectionTakeAny(context.Background(), baml_sdk.ProjectionCountSource{Count: 7})
	var _ int64 = got
	if err != nil || got != 7 {
		t.Fatalf("ProjectionTakeAny(CountSource) = %d, %v", got, err)
	}
}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
func Test_projection_take_pinned(t *testing.T) {
	got, err := baml_sdk.ProjectionTakePinned(context.Background(), baml_sdk.ProjectionTextSource{Text: "pinned"})
	if err != nil || got != "pinned" {
		t.Fatalf("ProjectionTakePinned = %q, %v", got, err)
	}
}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
func Test_projection_generic_implementor(t *testing.T) {
	ints, err := baml_sdk.ProjectionTakeAny(context.Background(), baml_sdk.ProjectionWrap[int64]{Items: []int64{1, 2, 3}})
	var _ []int64 = ints
	if err != nil || !reflect.DeepEqual(ints, []int64{1, 2, 3}) {
		t.Fatalf("ProjectionTakeAny(Wrap[int64]) = %v, %v", ints, err)
	}
	strings, err := baml_sdk.ProjectionTakeAny(context.Background(), baml_sdk.ProjectionWrap[string]{Items: []string{"a"}})
	if err != nil || !reflect.DeepEqual(strings, []string{"a"}) {
		t.Fatalf("ProjectionTakeAny(Wrap[string]) = %v, %v", strings, err)
	}
}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
func Test_projection_list(t *testing.T) {
	texts, err := baml_sdk.ProjectionTakeList(context.Background(), baml_sdk.ProjectionTextSource{Text: "x"})
	var _ []string = texts
	if err != nil || !reflect.DeepEqual(texts, []string{"x", "x"}) {
		t.Fatalf("ProjectionTakeList(TextSource) = %v, %v", texts, err)
	}
	counts, err := baml_sdk.ProjectionTakeList(context.Background(), baml_sdk.ProjectionCountSource{Count: 2})
	if err != nil || !reflect.DeepEqual(counts, []int64{2, 2}) {
		t.Fatalf("ProjectionTakeList(CountSource) = %v, %v", counts, err)
	}
}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
func Test_projection_parameter(t *testing.T) {
	counts, err := baml_sdk.ProjectionTakePair(context.Background(), baml_sdk.ProjectionCountSource{Count: 1}, 5)
	if err != nil || !reflect.DeepEqual(counts, []int64{1, 5}) {
		t.Fatalf("ProjectionTakePair(CountSource, 5) = %v, %v", counts, err)
	}
	texts, err := baml_sdk.ProjectionTakePair(context.Background(), baml_sdk.ProjectionTextSource{Text: "a"}, "b")
	if err != nil || !reflect.DeepEqual(texts, []string{"a", "b"}) {
		t.Fatalf("ProjectionTakePair(TextSource, b) = %v, %v", texts, err)
	}
}

// SDK_PARITY_LINT(skip): `T.Item` tests run in Rust, Go, Python and TypeScript (review/projections.md)
func Test_projection_broken_bound_refused(t *testing.T) {
	// Go refuses the call when it is compiled: ProjectionTakeAny(ctx,
	// ProjectionPlain{...}) does not type-check, because Plain implements
	// no Source and so has no AsSource method.
	type sourceOf[Item any] interface {
		AsSource() baml_sdk.ProjectionSourceView[Item]
	}
	if _, ok := any(baml_sdk.ProjectionPlain{Text: "unused"}).(sourceOf[string]); ok {
		t.Fatal("Plain has AsSource")
	}
	if _, ok := any(baml_sdk.ProjectionTextSource{}).(sourceOf[string]); !ok {
		t.Fatal("TextSource has no AsSource() ProjectionSourceView[string]")
	}
	if _, ok := any(baml_sdk.ProjectionWrap[int64]{}).(sourceOf[[]int64]); !ok {
		t.Fatal("Wrap[int64] has no AsSource() ProjectionSourceView[[]int64]")
	}
}
