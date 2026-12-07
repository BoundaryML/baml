package bamllib

import (
	"encoding/json"
	"testing"
)

func mustNode(t *testing.T, text string) *TypeNode {
	t.Helper()
	n := new(TypeNode)
	if err := json.Unmarshal([]byte(text), n); err != nil {
		t.Fatal(err)
	}
	return n
}

func nodeJSON(n *TypeNode) string {
	var walk func(n *TypeNode) any
	walk = func(n *TypeNode) any {
		if n == nil {
			return nil
		}
		j := map[string]any{"kind": n.Kind}
		if n.Of != nil {
			j["of"] = walk(n.Of)
		}
		if len(n.Members) > 0 {
			ms := make([]any, len(n.Members))
			for i, m := range n.Members {
				ms[i] = walk(m)
			}
			j["members"] = ms
		}
		if n.Kind == "map" {
			j["key"] = walk(n.Key)
			j["value"] = walk(n.MapValue())
		}
		return j
	}
	raw, _ := json.Marshal(walk(n))
	return string(raw)
}

// A generic class's field types under its instance's type arguments, as the
// library's codec substitutes them: a union is flat again, an optional is
// not.
func TestSubstituteFlattensUnionsNotOptionals(t *testing.T) {
	optInt := mustNode(t, `{"kind": "optional", "of": {"kind": "int"}}`)
	cases := []struct {
		field, want string
	}{
		// T? with T = int?: two presence bytes.
		{`{"kind": "optional", "of": {"kind": "erased", "type_param": 0}}`,
			`{"kind":"optional","of":{"kind":"optional","of":{"kind":"int"}}}`},
		// (T | string)? with T = int?: the union takes T's null.
		{`{"kind": "optional", "of": {"kind": "union", "members": [{"kind": "erased", "type_param": 0}, {"kind": "string"}]}}`,
			`{"kind":"optional","of":{"kind":"optional","of":{"kind":"union","members":[{"kind":"int"},{"kind":"string"}]}}}`},
		// T | string with T = int?.
		{`{"kind": "union", "members": [{"kind": "erased", "type_param": 0}, {"kind": "string"}]}`,
			`{"kind":"optional","of":{"kind":"union","members":[{"kind":"int"},{"kind":"string"}]}}`},
		// T | int with T = int?: the repeat goes.
		{`{"kind": "union", "members": [{"kind": "erased", "type_param": 0}, {"kind": "int"}]}`,
			`{"kind":"optional","of":{"kind":"int"}}`},
		// map<string, T>.
		{`{"kind": "map", "key": {"kind": "string"}, "value": {"kind": "erased", "type_param": 0}}`,
			`{"key":{"kind":"string"},"kind":"map","value":{"kind":"optional","of":{"kind":"int"}}}`},
	}
	for _, c := range cases {
		got := nodeJSON(subst(mustNode(t, c.field), []*TypeNode{optInt}))
		if got != c.want {
			t.Errorf("subst(%s) = %s, want %s", c.field, got, c.want)
		}
	}
	// The description it came from is unchanged.
	field := mustNode(t, `{"kind": "union", "members": [{"kind": "erased", "type_param": 0}, {"kind": "string"}]}`)
	_ = subst(field, []*TypeNode{optInt})
	if field.Members[0].TypeParam == nil {
		t.Fatal("subst changed the description")
	}
}

// Literal types read their value from the description (a top-level JSON
// value needs io.EOF to end).
func TestLiteralValuesFromTheDescription(t *testing.T) {
	for _, raw := range []string{`"aws"`, `5`, `true`} {
		got := literalOutbound(&TypeNode{Kind: "literal", Value: json.RawMessage(raw)})
		if got == nullOutbound || got.GetValue() == nil {
			t.Errorf("literal %s read as null", raw)
			continue
		}
	}
}
