package bamllib

import (
	"math"
	"strings"
	"testing"

	baml_go "github.com/boundaryml/baml-go"
)

// A `json` value refuses NaN and infinities with today's Go back end's
// message, at any depth; finite values are written as Any writes them.
func TestJSONRefusesNonFiniteFloats(t *testing.T) {
	cases := []struct {
		v    any
		want string
	}{
		{math.NaN(), "encode baml.json.json at $: non-finite float NaN is not JSON"},
		{[]any{int64(1), math.Inf(1)}, "encode baml.json.json at $[1]: non-finite float +Inf is not JSON"},
		{map[string]any{"a": []any{float32(math.Inf(-1))}}, `encode baml.json.json at $["a"][0]: non-finite float -Inf is not JSON`},
		{[]float64{1, math.NaN()}, "encode baml.json.json at $[1]: non-finite float NaN is not JSON"},
	}
	for _, c := range cases {
		var w Writer
		w.JSON(nil, c.v, 0)
		if w.Err() == nil || w.Err().Error() != c.want {
			t.Errorf("JSON(%v) error = %v; want %q", c.v, w.Err(), c.want)
		}
	}
	finite := map[string]any{"a": []any{1.5, int64(2), nil, "s"}}
	var plain, checked Writer
	plain.Any(nil, finite, 0)
	checked.JSON(nil, finite, 0)
	if checked.Err() != nil || string(checked.B) != string(plain.B) {
		t.Fatalf("JSON(finite) = %x, %v; want %x", checked.B, checked.Err(), plain.B)
	}
}

func TestJSONPreservesNilCollectionsAsNull(t *testing.T) {
	var w Writer
	w.JSON(nil, map[string]any{
		"nilSlice":   []any(nil),
		"emptySlice": []any{},
		"nilMap":     map[string]any(nil),
		"emptyMap":   map[string]any{},
	}, 0)
	if w.Err() != nil {
		t.Fatal(w.Err())
	}
	r := NewReader(w.B, nil)
	got, ok := r.Any(0).(map[string]any)
	if !ok || r.Done() != nil {
		t.Fatalf("decoded = %#v (%v)", got, r.Err())
	}
	if got["nilSlice"] != nil {
		t.Fatalf("nilSlice = %#v, want nil", got["nilSlice"])
	}
	if s, ok := got["emptySlice"].([]any); !ok || len(s) != 0 {
		t.Fatalf("emptySlice = %#v, want empty slice", got["emptySlice"])
	}
	if got["nilMap"] != nil {
		t.Fatalf("nilMap = %#v, want nil", got["nilMap"])
	}
	if m, ok := got["emptyMap"].(map[string]any); !ok || len(m) != 0 {
		t.Fatalf("emptyMap = %#v, want empty map", got["emptyMap"])
	}
}

func TestCycleAndDeepDAGStopImmediately(t *testing.T) {
	// Branching slice cycle: x[0] = x; x[1] = x.
	x := make([]any, 2)
	x[0] = x
	x[1] = x
	var w Writer
	w.JSON(nil, x, 0)
	if w.Err() == nil {
		t.Fatal("JSON accepted cyclic slice")
	}
	w = Writer{}
	w.Any(nil, x, 0)
	if w.Err() == nil {
		t.Fatal("Any accepted cyclic slice")
	}
}

func TestJSONRejectsMediaValues(t *testing.T) {
	img, err := baml_go.NewImageFromUrl("https://example.com/a.png", nil)
	if err != nil {
		t.Fatal(err)
	}
	var w Writer
	w.JSON(nil, map[string]any{"img": img}, 0)
	if w.Err() == nil || !strings.Contains(w.Err().Error(), "generated BAML values are not JSON") {
		t.Fatalf("JSON(media) error = %v; want generated BAML values rejection", w.Err())
	}
	// Non-cyclic branching DAG deeper than MaxDepth must also terminate fast.
	var dag any = int64(1)
	for i := 0; i < MaxDepth+5; i++ {
		dag = []any{dag, dag}
	}
	w = Writer{}
	w.JSON(nil, dag, 0)
	if w.Err() == nil {
		t.Fatal("JSON accepted excessively deep DAG")
	}
	w = Writer{}
	w.Any(nil, dag, 0)
	if w.Err() == nil {
		t.Fatal("Any accepted excessively deep DAG")
	}
}
