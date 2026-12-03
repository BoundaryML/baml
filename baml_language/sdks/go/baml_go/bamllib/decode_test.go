package bamllib

import (
	"encoding/binary"
	"encoding/json"
	"math/big"
	"reflect"
	"testing"
)

func node(t *testing.T, text string) *TypeNode {
	t.Helper()
	n := new(TypeNode)
	if err := json.Unmarshal([]byte(text), n); err != nil {
		t.Fatal(err)
	}
	n.prepare()
	return n
}

func u32(v uint32) []byte { return binary.LittleEndian.AppendUint32(nil, v) }

// Review N2: the library keeps `(int | string)?` as one member of
// `(int | string)? | bool`. The site's arms flatten it the way the load
// check's canonical key does, and reading follows the nested bytes.
func TestNestedOptionalUnionArms(t *testing.T) {
	n := node(t, `{"kind":"union","members":[{"kind":"optional","of":{"kind":"union","members":[{"kind":"int"},{"kind":"string"}]}},{"kind":"bool"}]}`)
	if got := n.canonicalKey(nil); got != "opt(union(bool,int,string))" {
		t.Fatalf("canonical key = %s", got)
	}
	members := []string{"bool", "int", "string"}
	leaves := make([]*TypeNode, len(members))
	tree, err := (&Program{}).armTree(n, members, leaves)
	if err != nil {
		t.Fatal(err)
	}
	for _, leaf := range leaves {
		if leaf == nil {
			t.Fatal("an arm has no library type")
		}
	}
	cases := []struct {
		bytes []byte
		arm   int
	}{
		{append(append(u32(0), 1), u32(1)...), 2}, // the optional, present, its string member
		{append(append(u32(0), 1), u32(0)...), 1}, // ..., its int member
		{append(u32(0), 0), -1},                   // the optional, absent: null
		{u32(1), 0},                               // bool
	}
	for _, c := range cases {
		r := NewReader(c.bytes, nil)
		if got := tree.read(r, 0); got != c.arm || r.Done() != nil {
			t.Fatalf("% x: arm %d (%v), want %d", c.bytes, got, r.Err(), c.arm)
		}
	}
	r := NewReader(u32(7), nil)
	tree.read(r, 0)
	if r.Err() == nil {
		t.Fatal("an out-of-range member index was accepted")
	}
	// A union nested directly (no optional) flattens the same way.
	direct := node(t, `{"kind":"union","members":[{"kind":"union","members":[{"kind":"string"},{"kind":"int"}]},{"kind":"bool"}]}`)
	tree, err = (&Program{}).armTree(direct, members, make([]*TypeNode, 3))
	if err != nil {
		t.Fatal(err)
	}
	if got := tree.read(NewReader(append(u32(0), u32(0)...), nil), 0); got != 2 {
		t.Fatalf("nested string member = arm %d", got)
	}
}

// Review N4: a bigint at a literal position must be that literal.
func TestBigintLiteral(t *testing.T) {
	var w Writer
	w.Bigint(big.NewInt(6))
	r := NewReader(w.B, nil)
	r.BigintLiteral(big.NewInt(5))
	if r.Err() == nil {
		t.Fatal("6 accepted as the literal 5")
	}
	w.reset()
	w.Bigint(big.NewInt(5))
	r = NewReader(w.B, nil)
	if got := r.BigintLiteral(big.NewInt(5)); got.Int64() != 5 || r.Done() != nil {
		t.Fatal(got, r.Err())
	}
}

// Review N5: the runtime's index out of bounds arrives thrown, as a string;
// it is reported as the panic the other back end gives.
func TestRuntimePanics(t *testing.T) {
	kind, class, message, value, ok := runtimePanic(StatusThrew, "IndexOutOfBounds: index 5 out of range for length 1")
	if !ok || kind != "panic" || class != "baml.panics.IndexOutOfBounds" || message != "index 5 out of range for length 1" ||
		!reflect.DeepEqual(value, map[string]any{"index": int64(5), "length": int64(1)}) {
		t.Fatalf("index out of bounds = %q %q %q %#v %v", kind, class, message, value, ok)
	}
	if _, class, _, _, ok := runtimePanic(StatusPanicked, "DivisionByZero"); !ok || class != "baml.panics.DivisionByZero" {
		t.Fatalf("division by zero = %q %v", class, ok)
	}
	if _, _, _, _, ok := runtimePanic(StatusThrew, "user text: not a runtime failure"); ok {
		t.Fatal("a thrown user string became a panic")
	}
	if _, _, _, _, ok := runtimePanic(StatusThrew, "TypeError: x"); ok {
		t.Fatal("only index out of bounds is turned into a panic")
	}
}
