package bamllib

import (
	"encoding/binary"
	"encoding/json"
	"math/big"
	"reflect"
	"testing"

	baml_go "github.com/boundaryml/baml-go"
)

func roundTrip[T any](t *testing.T, c *Codec[T], v T) {
	t.Helper()
	var w Writer
	c.Encode(&w, v, 0)
	if err := w.Err(); err != nil {
		t.Fatalf("encode %#v: %v", v, err)
	}
	r := NewReader(w.B, nil)
	got := c.Decode(r, 0)
	if err := r.Done(); err != nil {
		t.Fatalf("decode %#v: %v", v, err)
	}
	if !reflect.DeepEqual(got, v) {
		t.Fatalf("typed round trip: %#v, want %#v", got, v)
	}
	w = Writer{}
	c.EncodeAny(&w, v, 0)
	r = NewReader(w.B, nil)
	got = c.DecodeAny(r, 0)
	if err := r.Done(); err != nil {
		t.Fatalf("decode self-describing %#v: %v", v, err)
	}
	if !reflect.DeepEqual(got, v) {
		t.Fatalf("self-describing round trip: %#v, want %#v", got, v)
	}
}

func must[T any](t *testing.T) *Codec[T] {
	t.Helper()
	c, err := CodecFor[T]()
	if err != nil {
		t.Fatal(err)
	}
	return c
}

type myString string

func TestBuiltInCodecs(t *testing.T) {
	roundTrip(t, must[int64](t), 7)
	roundTrip(t, must[string](t), "s")
	roundTrip(t, must[float64](t), 2.5)
	roundTrip(t, must[bool](t), true)
	roundTrip(t, must[[]byte](t), []byte{1, 2})
	roundTrip(t, must[*big.Int](t), big.NewInt(-3))
	roundTrip(t, must[int](t), 9)
	roundTrip(t, must[uint8](t), 200)
	roundTrip(t, must[[]int64](t), []int64{1, 2, 3})
	roundTrip(t, must[map[string]int64](t), map[string]int64{"a": 1})
	five := int64(5)
	roundTrip(t, must[*int64](t), &five)
	roundTrip(t, must[*int64](t), nil)
	// Built from reflect.Type, once per type.
	roundTrip(t, must[[][]string](t), [][]string{{"a"}, {}})
	roundTrip(t, must[map[string][]int32](t), map[string][]int32{"k": {1, -2}})
	roundTrip(t, must[myString](t), "named")
	s := "x"
	roundTrip(t, must[**string](t), func() **string { p := &s; return &p }())
}

func TestCodecRefusals(t *testing.T) {
	for _, f := range []func() error{
		// Go `any` crosses as `unknown`, but cannot be a type argument
		// unless the call states it.
		func() error { _, err := TypeArgOf[any](nil); return err },
		func() error { _, err := CodecFor[error](); return err },
		func() error { _, err := CodecFor[chan int](); return err },
		func() error { _, err := CodecFor[map[int]string](); return err },
		func() error { _, err := CodecFor[struct{ A int }](); return err },
	} {
		if f() == nil {
			t.Fatal("a Go type with no BAML type got a codec")
		}
	}
	var w Writer
	must[uint8](t).Encode(&w, 255, 0)
	r := NewReader(w.B, nil)
	if must[int8](t).Decode(r, 0); r.Err() == nil {
		t.Fatal("255 decoded as an int8")
	}
	w = Writer{}
	if must[uint64](t).Encode(&w, 1<<63, 0); w.Err() == nil {
		t.Fatal("1<<63 encoded as a BAML int")
	}
}

// T? with a nullable T (T = int?) is one presence byte, as the library folds it.
func TestOptionalOfNullableIsOnePresenceByte(t *testing.T) {
	c := OptionalOf(OptionalOf(IntCodec))
	five := int64(5)
	pfive := &five
	var w Writer
	c.Encode(&w, &pfive, 0)
	if len(w.B) != 1+8 {
		t.Fatalf("T? over int? wrote %d bytes, want 9", len(w.B))
	}
	r := NewReader(w.B, nil)
	got := c.Decode(r, 0)
	if r.Done() != nil || got == nil || *got == nil || **got != 5 {
		t.Fatalf("decoded %v (%v)", got, r.Err())
	}
}

func TestUnionWithATypeParameterArm(t *testing.T) {
	// T | string with T = int: two members, numbered in arm order.
	u, err := UnionOf(nil, false, Arm(IntCodec), Arm(StringCodec))
	if err != nil {
		t.Fatal(err)
	}
	for _, v := range []any{int64(4), "a"} {
		var w Writer
		u.Encode(&w, v, 0)
		if w.B[0] != TagMember {
			t.Fatalf("no member tag: %v", w.B)
		}
		// The library writes the member number without the tag.
		r := NewReader(w.B[1:], nil)
		if got := u.Decode(r, 0); r.Done() != nil || got != v {
			t.Fatalf("%v: decoded %v (%v)", v, got, r.Err())
		}
	}
	// string | T with T = int: the same numbers (canonical order: int
	// before string), whatever order the union is written in.
	reversed, err := UnionOf(nil, false, Arm(StringCodec), Arm(IntCodec))
	if err != nil {
		t.Fatal(err)
	}
	for v, want := range map[any]uint32{int64(4): 0, "a": 1} {
		var w Writer
		reversed.Encode(&w, v, 0)
		if got := uint32(w.B[1]); got != want {
			t.Fatalf("%v: member %d, want %d", v, got, want)
		}
	}
	var w Writer
	u.Encode(&w, 2.5, 0)
	if w.Err() == nil {
		t.Fatal("a float went into int | string")
	}
	// T = string: the repeat goes, and one member is left: no member number.
	one, err := UnionOf(nil, false, Arm(StringCodec), Arm(StringCodec))
	if err != nil {
		t.Fatal(err)
	}
	w = Writer{}
	one.Encode(&w, "s", 0)
	if r := NewReader(w.B, nil); one.Decode(r, 0) != "s" || r.Done() != nil {
		t.Fatalf("collapsed union: %v", w.B)
	}
	// T = int?: the union is nullable, and the arm's member is int.
	opt, err := UnionOf(nil, false, Arm(OptionalOf(IntCodec)), Arm(StringCodec))
	if err != nil {
		t.Fatal(err)
	}
	five := int64(5)
	w = Writer{}
	opt.Encode(&w, &five, 0)
	if want := append([]byte{1, TagMember}, append(u32(0), 5, 0, 0, 0, 0, 0, 0, 0)...); !reflect.DeepEqual(w.B, want) {
		t.Fatalf("int? arm wrote %v, want %v", w.B, want)
	}
	w = Writer{}
	opt.Encode(&w, (*int64)(nil), 0)
	if !reflect.DeepEqual(w.B, []byte{0}) {
		t.Fatalf("a nil int? wrote %v, want one absent presence byte", w.B)
	}
	r := NewReader(append([]byte{1}, append(u32(0), 5, 0, 0, 0, 0, 0, 0, 0)...), nil)
	if got, ok := opt.Decode(r, 0).(*int64); !ok || got == nil || *got != 5 || r.Done() != nil {
		t.Fatalf("decoded %v (%v)", got, r.Err())
	}
}

// intOrBool is a typed union as generated code makes one: written int |
// bool, numbered bool 0, int 1 (the canonical order).
type intOrBool struct {
	isBool bool
	i      int64
	b      bool
}

var intOrBoolCodec = &Codec[intOrBool]{
	Type: func(p *Program) (any, error) { return UnionType(p, kind("int"), kind("bool")) },
	Encode: func(w *Writer, v intOrBool, d int) {
		w.U8(TagMember)
		if v.isBool {
			w.U32(0)
			w.Bool(v.b)
		} else {
			w.U32(1)
			w.I64(v.i)
		}
	},
	Decode: func(r *Reader, d int) (v intOrBool) {
		switch i := r.Member(); i {
		case 0:
			v = intOrBool{isBool: true, b: r.Bool()}
		case 1:
			v = intOrBool{i: r.I64()}
		default:
			r.Failf("union member %d out of range", i)
		}
		return v
	},
}

// T | string with T = IntOrBool: the arm brings its members, and the
// union's numbers are their places in the flat union (bool 0, int 1,
// string 2).
func TestUnionArmInstantiatedAsAUnion(t *testing.T) {
	u, err := UnionOf(nil, false, Arm(intOrBoolCodec), Arm(StringCodec))
	if err != nil {
		t.Fatal(err)
	}
	typ, _ := u.Type(nil)
	if got, _ := json.Marshal(typ); string(got) != `{"kind":"union","members":[{"kind":"bool"},{"kind":"int"},{"kind":"string"}]}` {
		t.Fatalf("type %s", got)
	}
	cases := []struct {
		v      any
		number uint32
	}{
		{intOrBool{isBool: true, b: true}, 0},
		{intOrBool{i: 7}, 1},
		{"a", 2},
	}
	for _, c := range cases {
		var w Writer
		u.Encode(&w, c.v, 0)
		if w.Err() != nil || w.B[0] != TagMember {
			t.Fatalf("%v: wrote %v (%v)", c.v, w.B, w.Err())
		}
		if got := binary.LittleEndian.Uint32(w.B[1:]); got != c.number {
			t.Fatalf("%v: member %d, want %d", c.v, got, c.number)
		}
		r := NewReader(w.B[1:], nil)
		if got := u.Decode(r, 0); r.Done() != nil || got != c.v {
			t.Fatalf("%v: decoded %v (%v)", c.v, got, r.Err())
		}
	}
	// string | T: the same numbers; a library int still goes to the arm
	// that has it.
	reversed, err := UnionOf(nil, false, Arm(StringCodec), Arm(intOrBoolCodec))
	if err != nil {
		t.Fatal(err)
	}
	r := NewReader(append(u32(1), 9, 0, 0, 0, 0, 0, 0, 0), nil)
	if got := reversed.Decode(r, 0); r.Done() != nil || got != (intOrBool{i: 9}) {
		t.Fatalf("decoded %v (%v)", got, r.Err())
	}
	// T | int with T = IntOrBool: int is in both arms; the library's int
	// goes to the first arm written that has it, the union arm.
	both, err := UnionOf(nil, false, Arm(intOrBoolCodec), Arm(IntCodec))
	if err != nil {
		t.Fatal(err)
	}
	r = NewReader(append(u32(1), 3, 0, 0, 0, 0, 0, 0, 0), nil)
	if got := both.Decode(r, 0); r.Done() != nil || got != (intOrBool{i: 3}) {
		t.Fatalf("decoded %v (%v)", got, r.Err())
	}
	var w Writer
	both.Encode(&w, int64(3), 0)
	if want := append([]byte{TagMember}, append(u32(1), 3, 0, 0, 0, 0, 0, 0, 0)...); !reflect.DeepEqual(w.B, want) {
		t.Fatalf("a Go int64 wrote %v, want %v", w.B, want)
	}
}

// T | string with T = *IntOrBool: the union is nullable, one presence byte,
// and the members are the arm's.
func TestUnionArmInstantiatedAsAnOptionalUnion(t *testing.T) {
	u, err := UnionOf(nil, false, Arm(OptionalOf(intOrBoolCodec)), Arm(StringCodec))
	if err != nil {
		t.Fatal(err)
	}
	if !u.Nullable {
		t.Fatal("not nullable")
	}
	v := &intOrBool{i: 2}
	var w Writer
	u.Encode(&w, v, 0)
	if want := append([]byte{1, TagMember}, append(u32(1), 2, 0, 0, 0, 0, 0, 0, 0)...); !reflect.DeepEqual(w.B, want) {
		t.Fatalf("wrote %v, want %v", w.B, want)
	}
	r := NewReader(append([]byte{1}, append(u32(1), 2, 0, 0, 0, 0, 0, 0, 0)...), nil)
	if got, ok := u.Decode(r, 0).(*intOrBool); !ok || got == nil || *got != *v || r.Done() != nil {
		t.Fatalf("decoded %v (%v)", got, r.Err())
	}
	w = Writer{}
	u.Encode(&w, (*intOrBool)(nil), 0)
	if !reflect.DeepEqual(w.B, []byte{0}) {
		t.Fatalf("a nil *IntOrBool wrote %v", w.B)
	}
}

// T | string with T = any: one member `unknown`, as the library has it.
func TestUnionArmInstantiatedAsUnknown(t *testing.T) {
	u, err := UnionOf(nil, false, ArmOf[any](), Arm(StringCodec))
	if err != nil {
		t.Fatal(err)
	}
	typ, _ := u.Type(nil)
	if got, _ := json.Marshal(typ); string(got) != `{"kind":"union","members":[{"kind":"string"},{"kind":"unknown"}]}` {
		t.Fatalf("type %s", got)
	}
}

type myInt8 int8
type myUint64 uint64

func TestReflectionIntegerRangeChecks(t *testing.T) {
	// Reflection path: []uint64 and named integer types must enforce signedness and range.
	u64s := must[[]uint64](t)
	var w Writer
	u64s.Encode(&w, []uint64{1 << 63}, 0)
	if w.Err() == nil {
		t.Fatal("[]uint64 encoded 1<<63 without error")
	}
	w = Writer{}
	must[myUint64](t).Encode(&w, 1<<63, 0)
	if w.Err() == nil {
		t.Fatal("myUint64 encoded 1<<63 without error")
	}
	// Decode 255 into []int8 and myInt8 must fail.
	w = Writer{}
	w.Len(1)
	w.I64(255)
	r := NewReader(w.B, nil)
	must[[]int8](t).Decode(r, 0)
	if r.Err() == nil {
		t.Fatal("[]int8 decoded 255 without error")
	}
	w = Writer{}
	w.I64(255)
	r = NewReader(w.B, nil)
	must[myInt8](t).Decode(r, 0)
	if r.Err() == nil {
		t.Fatal("myInt8 decoded 255 without error")
	}
	// Negative into []uint8 must fail.
	w = Writer{}
	w.Len(1)
	w.I64(-1)
	r = NewReader(w.B, nil)
	must[[]uint16](t).Decode(r, 0)
	if r.Err() == nil {
		t.Fatal("[]uint16 decoded -1 without error")
	}
}

func TestUnionArmDoubleOptional(t *testing.T) {
	u, err := UnionOf(nil, false, Arm(must[**int64](t)), Arm(StringCodec))
	if err != nil {
		t.Fatal(err)
	}
	if !u.Nullable {
		t.Fatal("expected nullable union")
	}
	five := int64(5)
	pfive := &five
	var w Writer
	u.Encode(&w, &pfive, 0)
	if w.Err() != nil {
		t.Fatal(w.Err())
	}
	if want := append([]byte{1, TagMember}, append(u32(0), 5, 0, 0, 0, 0, 0, 0, 0)...); !reflect.DeepEqual(w.B, want) {
		t.Fatalf("**int64 wrote %v, want %v", w.B, want)
	}
	r := NewReader(append([]byte{1}, append(u32(0), 5, 0, 0, 0, 0, 0, 0, 0)...), nil)
	got, ok := u.Decode(r, 0).(**int64)
	if !ok || got == nil || *got == nil || **got != 5 || r.Done() != nil {
		t.Fatalf("decoded %#v (%v)", got, r.Err())
	}
	// Outer non-nil pointing to inner nil encodes as absent.
	var nilPtr *int64
	w = Writer{}
	u.Encode(&w, &nilPtr, 0)
	if w.Err() != nil || !reflect.DeepEqual(w.B, []byte{0}) {
		t.Fatalf("&(*int64)(nil) wrote %v (%v), want [0]", w.B, w.Err())
	}
}

func TestFloatLiteralTypeArgPreservesFloatJSON(t *testing.T) {
	desc, err := baml_go.NativeTypeDesc(baml_go.FloatLiteralBAMLType("1.0"))
	if err != nil {
		t.Fatal(err)
	}
	p := &Program{lib: &Library{}}
	j, err := p.typeArgJSON(desc)
	if err != nil {
		t.Fatal(err)
	}
	raw, err := json.Marshal(j)
	if err != nil {
		t.Fatal(err)
	}
	if string(raw) != `{"kind":"literal","value":1.0}` {
		t.Fatalf("marshaled float literal type arg = %s, want {\"kind\":\"literal\",\"value\":1.0}", raw)
	}
}

func TestTypeArgJSONMediaInterfaceEnumVariantAndAlias(t *testing.T) {
	p := &Program{lib: &Library{desc: Description{
		Types: []TypeDesc{
			{ID: 0, Name: "Image", QualifiedName: "baml.media.Image", Kind: "class"},
			{ID: 1, Name: "Audio", QualifiedName: "baml.media.Audio", Kind: "class"},
			{ID: 2, Name: "Video", QualifiedName: "baml.media.Video", Kind: "class"},
			{ID: 3, Name: "Pdf", QualifiedName: "baml.media.Pdf", Kind: "class"},
			{ID: 4, Name: "Speaker", QualifiedName: "Speaker", Kind: "interface"},
			{ID: 5, Name: "Color", QualifiedName: "Color", Kind: "enum", Variants: []string{"Red", "Blue"}},
		},
	}}}

	cases := []struct {
		name string
		ty   baml_go.BAMLType
		want string
	}{
		{"image", baml_go.TypeOf[baml_go.Image](), `{"id":0,"kind":"class"}`},
		{"audio", baml_go.TypeOf[baml_go.Audio](), `{"id":1,"kind":"class"}`},
		{"video", baml_go.TypeOf[baml_go.Video](), `{"id":2,"kind":"class"}`},
		{"pdf", baml_go.TypeOf[baml_go.Pdf](), `{"id":3,"kind":"class"}`},
		{"media list", baml_go.TypeOf[[]baml_go.Image](), `{"kind":"list","of":{"id":0,"kind":"class"}}`},
		{"interface", baml_go.InterfaceBAMLType("user.Speaker"), `{"id":4,"kind":"interface"}`},
		{"enum variant", baml_go.EnumVariantBAMLType("user.Color", "Blue"), `{"id":5,"kind":"enum","variant":1}`},
		{"type alias", baml_go.TypeAliasBAMLType("user.JsonNode"), `{"kind":"alias","qualified_name":"JsonNode"}`},
		{"stdlib alias", baml_go.TypeAliasBAMLType("baml.json.json"), `{"kind":"alias","qualified_name":"baml.json.json"}`},
		{
			"function",
			baml_go.FunctionBAMLType(
				[]baml_go.FunctionParamBAMLType{{Type: baml_go.PrimitiveBAMLType(baml_go.IntType)}},
				baml_go.PrimitiveBAMLType(baml_go.StringType),
				baml_go.NeverBAMLType(),
			),
			`{"kind":"function","signature":{"params":[{"kind":"int"}],"returns":{"kind":"string"},"throws":{"kind":"never"}}}`,
		},
	}

	for _, tc := range cases {
		t.Run(tc.name, func(t *testing.T) {
			desc, err := baml_go.NativeTypeDesc(tc.ty)
			if err != nil {
				t.Fatal(err)
			}
			j, err := p.typeArgJSON(desc)
			if err != nil {
				t.Fatalf("typeArgJSON failed: %v", err)
			}
			raw, err := json.Marshal(j)
			if err != nil {
				t.Fatal(err)
			}
			if string(raw) != tc.want {
				t.Fatalf("got %s, want %s", raw, tc.want)
			}
			var parsed TypeNode
			if err := json.Unmarshal(raw, &parsed); err != nil {
				t.Fatal(err)
			}
			roundTripped, err := nodeToBAMLType(p, &parsed)
			if err != nil {
				t.Fatalf("nodeToBAMLType failed: %v", err)
			}
			if !roundTripped.Equal(tc.ty) {
				t.Fatalf("round-trip mismatch: got %#v, want %#v", roundTripped, tc.ty)
			}
		})
	}

	optFn := baml_go.FunctionBAMLType(
		[]baml_go.FunctionParamBAMLType{{Name: "x", Type: baml_go.PrimitiveBAMLType(baml_go.IntType), Optional: true}},
		baml_go.PrimitiveBAMLType(baml_go.StringType),
		baml_go.NeverBAMLType(),
	)
	optDesc, err := baml_go.NativeTypeDesc(optFn)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := p.typeArgJSON(optDesc); err == nil {
		t.Fatal("typeArgJSON accepted a function type with an optional parameter")
	}
}

func TestEffectiveTypeArgEncodingAndDecoding(t *testing.T) {
	// Go `any` with WithTypeArg("T", IntBAMLType()): bare int64, not self-describing.
	intNode := node(t, `{"kind":"int"}`)
	w := Writer{paramTypes: []ParamDesc{{Name: "x", Type: intNode}}, paramIndex: -1}
	w.Arg("x")
	Encode[any](&w, int64(7), 0)
	if w.Err() != nil || len(w.B) != 8 {
		t.Fatalf("Encode[any] with int override wrote %x (%v), want 8 bytes", w.B, w.Err())
	}
	r := Reader{B: w.B, expectedType: intNode}
	if got := Decode[any](&r, 0); r.Done() != nil || got != int64(7) {
		t.Fatalf("Decode[any] = %#v (%v), want int64(7)", got, r.Err())
	}
	// Go `string` with WithTypeArg("T", StringLiteralBAMLType("ok")): 0 bytes on the wire.
	litNode := node(t, `{"kind":"literal","value":"ok"}`)
	w = Writer{paramTypes: []ParamDesc{{Name: "x", Type: litNode}}, paramIndex: -1}
	w.Arg("x")
	Encode(&w, "ok", 0)
	if w.Err() != nil || len(w.B) != 0 {
		t.Fatalf("Encode literal wrote %x (%v), want 0 bytes", w.B, w.Err())
	}
	r = Reader{B: w.B, expectedType: litNode}
	if got := Decode[string](&r, 0); r.Done() != nil || got != "ok" {
		t.Fatalf("Decode literal = %q (%v), want \"ok\"", got, r.Err())
	}
	// Mismatched literal must fail.
	w = Writer{paramTypes: []ParamDesc{{Name: "x", Type: litNode}}, paramIndex: -1}
	w.Arg("x")
	Encode(&w, "nope", 0)
	if w.Err() == nil {
		t.Fatal("mismatched string literal succeeded")
	}
}
