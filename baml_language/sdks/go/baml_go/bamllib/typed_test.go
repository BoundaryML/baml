package bamllib

import (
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
		t.Fatalf("slot round trip: %#v, want %#v", got, v)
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

func TestBuiltInScalarCodecs(t *testing.T) {
	roundTrip(t, must[int64](t), 7)
	roundTrip(t, must[string](t), "s")
	roundTrip(t, must[float64](t), 2.5)
	roundTrip(t, must[bool](t), true)
	roundTrip(t, must[[]byte](t), []byte{1, 2})
	roundTrip(t, must[*big.Int](t), big.NewInt(-3))
	roundTrip(t, must[int](t), 9)
	roundTrip(t, must[uint8](t), 200)
	five := int64(5)
	roundTrip(t, must[*int64](t), &five)
	roundTrip(t, must[*int64](t), nil)
	roundTrip(t, must[myString](t), "named")
	s := "x"
	roundTrip(t, must[**string](t), func() **string { p := &s; return &p }())
}

func TestCodecRefusals(t *testing.T) {
	for _, f := range []func() error{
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

func TestOptionalOfOptionalFlatSlot(t *testing.T) {
	c := OptionalOf(OptionalOf(IntCodec))
	five := int64(5)
	pfive := &five
	var w Writer
	c.Encode(&w, &pfive, 0)
	if len(w.B) != 1+8 || w.B[0] != SlotInt {
		t.Fatalf("T? over int? wrote %x, want 9-byte SlotInt", w.B)
	}
	r := NewReader(w.B, nil)
	got := c.Decode(r, 0)
	if r.Done() != nil || got == nil || *got == nil || **got != 5 {
		t.Fatalf("decoded %v (%v)", got, r.Err())
	}
	w = Writer{}
	c.Encode(&w, nil, 0)
	if len(w.B) != 1 || w.B[0] != SlotNull {
		t.Fatalf("nil wrote %x, want [SlotNull]", w.B)
	}
}

func TestUnionWithATypeParameterArm(t *testing.T) {
	u, err := UnionOf(nil, false, Arm(IntCodec), Arm(StringCodec))
	if err != nil {
		t.Fatal(err)
	}
	for _, v := range []any{int64(4), "a"} {
		var w Writer
		u.Encode(&w, v, 0)
		if w.Err() != nil {
			t.Fatalf("encode %v: %v", v, w.Err())
		}
		r := NewReader(w.B, nil)
		if got := u.Decode(r, 0); r.Done() != nil || got != v {
			t.Fatalf("%v: decoded %v (%v)", v, got, r.Err())
		}
	}
	var w Writer
	u.Encode(&w, 2.5, 0)
	if w.Err() == nil {
		t.Fatal("a float went into int | string")
	}

	opt, err := UnionOf(nil, false, Arm(OptionalOf(IntCodec)), Arm(StringCodec))
	if err != nil {
		t.Fatal(err)
	}
	five := int64(5)
	w = Writer{}
	opt.Encode(&w, &five, 0)
	r := NewReader(w.B, nil)
	if got, ok := opt.Decode(r, 0).(*int64); !ok || got == nil || *got != 5 || r.Done() != nil {
		t.Fatalf("decoded %v (%v)", got, r.Err())
	}
	w = Writer{}
	opt.Encode(&w, (*int64)(nil), 0)
	if len(w.B) != 1 || w.B[0] != SlotNull {
		t.Fatalf("nil *int64 wrote %x, want [SlotNull]", w.B)
	}
}

type myInt8 int8
type myUint64 uint64

func TestReflectionIntegerRangeChecks(t *testing.T) {
	var w Writer
	must[myUint64](t).Encode(&w, 1<<63, 0)
	if w.Err() == nil {
		t.Fatal("myUint64 encoded 1<<63 without error")
	}
	w = Writer{}
	w.WriteSlotInt(255)
	r := NewReader(w.B, nil)
	must[myInt8](t).Decode(r, 0)
	if r.Err() == nil {
		t.Fatal("myInt8 decoded 255 without error")
	}
}

func TestFloatLiteralTypeArgPreservesFloatJSON(t *testing.T) {
	proto, err := baml_go.NativeTypeProto(baml_go.FloatLiteralBAMLType("1.0"))
	if err != nil {
		t.Fatal(err)
	}
	p := &Program{lib: &Library{}}
	j, err := p.typeArgJSON(proto)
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

func TestEffectiveTypeArgEncodingAndDecoding(t *testing.T) {
	intNode := node(t, `{"kind":"int"}`)
	w := Writer{paramTypes: []ParamDesc{{Name: "x", Type: intNode}}, paramIndex: -1}
	w.Arg("x")
	Encode[any](&w, int64(7), 0)
	if w.Err() != nil || len(w.B) != 9 || w.B[0] != SlotInt {
		t.Fatalf("Encode[any] with int override wrote %x (%v), want 9-byte SlotInt", w.B, w.Err())
	}
	r := Reader{B: w.B, expectedType: intNode}
	if got := Decode[any](&r, 0); r.Done() != nil || got != int64(7) {
		t.Fatalf("Decode[any] = %#v (%v), want int64(7)", got, r.Err())
	}

	litNode := node(t, `{"kind":"literal","value":"ok"}`)
	w = Writer{paramTypes: []ParamDesc{{Name: "x", Type: litNode}}, paramIndex: -1}
	w.Arg("x")
	Encode(&w, "ok", 0)
	if w.Err() != nil || len(w.B) == 0 || w.B[0] != SlotString {
		t.Fatalf("Encode literal wrote %x (%v), want SlotString", w.B, w.Err())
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

type fakeHandleClass struct{ ObjectHandle }

func (*fakeHandleClass) BAMLCodec() (*Codec[*fakeHandleClass], error) {
	return &Codec[*fakeHandleClass]{
		Type:   func(*Program) (any, error) { return map[string]any{"kind": "class", "id": uint32(1)}, nil },
		Encode: func(w *Writer, v *fakeHandleClass, _ int) { w.WriteSlotNull() },
		Decode: func(r *Reader, _ int) *fakeHandleClass { return nil },
	}, nil
}

type fakeEnum string

func (fakeEnum) BAMLCodec() (*Codec[fakeEnum], error) {
	return &Codec[fakeEnum]{
		Type:   func(*Program) (any, error) { return map[string]any{"kind": "enum", "id": uint32(2)}, nil },
		Encode: func(w *Writer, v fakeEnum, _ int) { w.WriteSlotString(string(v)) },
		Decode: func(r *Reader, _ int) fakeEnum { return fakeEnum(r.ReadSlotString()) },
	}, nil
}

type fakeUnion interface{ isFakeUnion() }

func TestHandleContainerAndRegisteredUnionCodecs(t *testing.T) {
	// Plain slices/maps are rejected (strict handle inputs).
	if _, err := CodecFor[[]string](); err == nil {
		t.Fatal("plain []string unexpectedly got a codec")
	}
	if _, err := CodecFor[map[string]int64](); err == nil {
		t.Fatal("plain map[string]int64 unexpectedly got a codec")
	}

	// *ListRef[T], *MapRef[K, V], *Tuple2Ref[T0, T1] have built-in codecs.
	lc := must[*ListRef[string]](t)
	if raw, err := json.Marshal(mustType(t, lc)); err != nil || string(raw) != `{"kind":"list","of":{"kind":"string"}}` {
		t.Fatalf("ListRef[string] type = %s, %v", raw, err)
	}
	mc := must[*MapRef[string, *fakeHandleClass]](t)
	if raw, err := json.Marshal(mustType(t, mc)); err != nil || string(raw) != `{"key":{"kind":"string"},"kind":"map","value":{"id":1,"kind":"class"}}` {
		t.Fatalf("MapRef[string, *fakeHandleClass] type = %s, %v", raw, err)
	}
	tc := must[*Tuple2Ref[int64, string]](t)
	if raw, err := json.Marshal(mustType(t, tc)); err != nil || string(raw) != `{"items":[{"kind":"int"},{"kind":"string"}],"kind":"tuple"}` {
		t.Fatalf("Tuple2Ref[int64, string] type = %s, %v", raw, err)
	}

	// Pointer to value-receiver enum is OptionalOf(enum); pointer-receiver handle class is class (not optional).
	ec := must[*fakeEnum](t)
	if raw, err := json.Marshal(mustType(t, ec)); err != nil || string(raw) != `{"kind":"optional","of":{"id":2,"kind":"enum"}}` {
		t.Fatalf("*fakeEnum type = %s, %v", raw, err)
	}
	hc := must[*fakeHandleClass](t)
	if raw, err := json.Marshal(mustType(t, hc)); err != nil || string(raw) != `{"id":1,"kind":"class"}` {
		t.Fatalf("*fakeHandleClass type = %s, %v", raw, err)
	}

	// Registered sealed union interface works via RegisterCodec.
	RegisterCodec[fakeUnion](&Codec[fakeUnion]{
		Type: func(*Program) (any, error) {
			return map[string]any{"kind": "union", "members": []any{map[string]any{"kind": "int"}}}, nil
		},
		Encode: func(w *Writer, _ fakeUnion, _ int) { w.WriteSlotNull() },
		Decode: func(r *Reader, _ int) fakeUnion { return nil },
	})
	uc := must[*ListRef[fakeUnion]](t)
	if raw, err := json.Marshal(mustType(t, uc)); err != nil || string(raw) != `{"kind":"list","of":{"kind":"union","members":[{"kind":"int"}]}}` {
		t.Fatalf("ListRef[fakeUnion] type = %s, %v", raw, err)
	}
}

func mustType[T any](t *testing.T, c *Codec[T]) any {
	t.Helper()
	v, err := c.Type(nil)
	if err != nil {
		t.Fatal(err)
	}
	return v
}
