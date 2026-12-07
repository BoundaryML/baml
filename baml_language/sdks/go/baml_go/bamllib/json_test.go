package bamllib

import (
	"math"
	"testing"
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
