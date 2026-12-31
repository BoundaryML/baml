package bamllib

import (
	"encoding/binary"
	"encoding/json"
	"math/big"
	"slices"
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

func TestFlatUnionArms(t *testing.T) {
	ret := node(t, `{"kind":"optional","of":{"kind":"union","members":[{"kind":"int"},{"kind":"string"},{"kind":"bool"}]}}`)
	if got := ret.canonicalKey(nil); got != "opt(union(bool,int,string))" {
		t.Fatalf("canonical key = %s", got)
	}
	p := &Program{lib: &Library{desc: Description{Functions: []FuncDesc{{QualifiedName: "f", Returns: ret}}}}}
	p.funcs = []funcSlot{{id: 0}}
	p.m.Sites = []SiteSpec{{Func: 0, Type: -1, Parent: -1, Members: []string{"bool", "int", "string"}}}
	p.sites = make([]site, 1)
	p.resolveSite(0, nil)
	s := p.sites[0]
	if s.err != nil {
		t.Fatal(s.err)
	}
	if !s.optional {
		t.Fatal("the site is not optional")
	}
	if want := []int{1, 2, 0}; !slices.Equal(s.arms, want) {
		t.Fatalf("arms = %v, want %v", s.arms, want)
	}
	for libIndex, arm := range []int{1, 2, 0} {
		r := NewReader(u32(uint32(libIndex)), p)
		if got := r.Arm(0); got != arm || r.Done() != nil {
			t.Fatalf("index %d: arm %d (%v), want %d", libIndex, got, r.Err(), arm)
		}
	}
	r := NewReader(u32(3), p)
	r.Arm(0)
	if r.Err() == nil {
		t.Fatal("an out-of-range member index was accepted")
	}
	for _, members := range [][]string{{"bool", "int"}, {"bool", "int", "string", "float"}} {
		p.m.Sites[0].Members = members
		p.sites[0] = site{}
		if p.resolveSite(0, nil); p.sites[0].err == nil {
			t.Fatalf("members %v accepted against union[int,string,bool]", members)
		}
	}
}

func TestCollapsedSite(t *testing.T) {
	p := &Program{lib: &Library{desc: Description{Functions: []FuncDesc{{QualifiedName: "f", Returns: node(t, `{"kind":"bigint"}`)}}}}}
	p.funcs = []funcSlot{{id: 0}}
	p.m.Sites = []SiteSpec{{Func: 0, Type: -1, Parent: -1, Members: []string{"bigint", "bigint"}}}
	p.sites = make([]site, 1)
	p.resolveSite(0, nil)
	if s := p.sites[0]; s.err != nil || !s.collapsed {
		t.Fatalf("bigint | 1n: collapsed=%v err=%v", s.collapsed, s.err)
	}
	p.m.Sites[0].Members = []string{"bigint", "int"}
	p.sites[0] = site{}
	p.resolveSite(0, nil)
	if s := p.sites[0]; s.err == nil || s.collapsed {
		t.Fatal("a plain bigint accepted where the generated code expects bigint | int")
	}
	if got := node(t, `{"kind":"union","members":[{"kind":"int"},{"kind":"int"}]}`).canonicalKey(nil); got != "int" {
		t.Fatalf("canonical key = %s", got)
	}
}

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

func TestBigintLiteralType(t *testing.T) {
	five := node(t, `{"kind":"literal","value":"5","bigint":true}`)
	if got := five.canonicalKey(nil); got != "lit:n:5" {
		t.Fatalf("key = %s", got)
	}
	u := node(t, `{"kind":"union","members":[{"kind":"literal","value":"1","bigint":true},{"kind":"literal","value":"-2","bigint":true}]}`)
	if got := u.canonicalKey(nil); got != "union(lit:n:-2,lit:n:1)" {
		t.Fatalf("key = %s", got)
	}
	var w Writer
	w.Bigint(big.NewInt(5))
	r := NewReader(w.B, nil)
	if got, ok := r.Node(five, 0).(*big.Int); !ok || got.Int64() != 5 || r.Done() != nil {
		t.Fatal(got, r.Err())
	}
}

func TestGenericClassFieldSubstitution(t *testing.T) {
	p := &Program{lib: &Library{desc: Description{
		Types: []TypeDesc{{
			ID:            0,
			Name:          "Box",
			QualifiedName: "Box",
			Kind:          "class",
			TypeParams:    1,
			Fields: []FieldDesc{
				{Name: "value", Type: node(t, `{"kind":"erased","type_param":0}`)},
				{Name: "opt", Type: node(t, `{"kind":"optional","of":{"kind":"erased","type_param":0}}`)},
			},
		}},
	}}}
	boxInt := node(t, `{"kind":"class","id":0,"args":[{"kind":"int"}]}`)
	var w Writer
	w.I64(42)
	w.Present(true)
	w.I64(99)
	r := NewReader(w.B, p)
	got, ok := r.Node(boxInt, 0).(map[string]any)
	if !ok || r.Done() != nil {
		t.Fatalf("decoded = %#v (%v)", got, r.Err())
	}
	if got["value"] != int64(42) || got["opt"] != int64(99) {
		t.Fatalf("got = %#v, want value=42 opt=99", got)
	}
	w = Writer{}
	w.U8(TagInstance)
	w.U32(0)
	w.U8(TagInt)
	w.I64(7)
	w.Present(false)
	r = NewReader(w.B, p)
	got2, ok := r.Any(0).(map[string]any)
	if !ok || r.Done() != nil {
		t.Fatalf("tag 10 decoded = %#v (%v)", got2, r.Err())
	}
	if got2["value"] != int64(7) || got2["opt"] != nil {
		t.Fatalf("tag 10 got = %#v, want value=7 opt=nil", got2)
	}
}
