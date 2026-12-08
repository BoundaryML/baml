package bamllib

// Codecs: how a Go type crosses the library. Every Go type a generated
// package sends or receives has one codec: built-in types here, generated
// classes, enums and unions through their BAMLCodec method, and containers
// composed from their elements' codecs. Generated function bodies write
// arguments and read results with them; a generic function's body gets the
// codecs of its type arguments from CodecFor, composes them where its
// signature gives the shape (ListOf, MapOf, OptionalOf), and states the type
// arguments to the library from the codecs' types. The same rule as the Rust
// SDK, whose traits Encode, Decode and BamlType play this part.

import (
	"context"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"math/big"
	"reflect"
	"sort"
	"sync"
	"time"

	baml_go "github.com/boundaryml/baml-go"
)

// Codec is how values of the Go type T cross the library: in the typed form
// (where the library knows the type) and in the self-describing form (a
// host function's arguments and result, values inside `unknown`).
type Codec[T any] struct {
	// Type is T's type as `describe` writes it: the JSON baml_lib_instantiate
	// takes for a type argument.
	Type func(p *Program) (any, error)
	// Encode and Decode are the typed form; d is the nesting depth.
	Encode func(w *Writer, v T, d int)
	Decode func(r *Reader, d int) T
	// EncodeAny and DecodeAny are the self-describing form.
	EncodeAny func(w *Writer, v T, d int)
	DecodeAny func(r *Reader, d int) T
	// Nullable: T writes its own presence byte (an optional, a nullable
	// union). An optional around it is that same presence byte, as the
	// library folds `T?` with a nullable T into one optional.
	Nullable bool
	// optional is set for an optional's codec: its inner type, for a union
	// arm instantiated as an optional.
	optional *optionalParts
}

type optionalParts struct {
	isNil func(v any) bool
	inner *erased
	deref func(v any) any
	wrap  func(v any) any
	none  any
}

// NativeCodec is what generated classes, enums and unions implement: their
// codec. A generic class's codec composes its type arguments' codecs.
type NativeCodec[T any] interface {
	BAMLCodec() (*Codec[T], error)
}

// TypeOf is the type of codec c as `describe` writes it (for a type
// argument).
func (c *Codec[T]) TypeOf(p *Program) (any, error) { return c.Type(p) }

// erased is the codec with its values as `any`, for codecs built from
// reflect.Type (a composite type argument such as []Person).
type erased struct {
	typ       func(p *Program) (any, error)
	encode    func(w *Writer, v any, d int)
	decode    func(r *Reader, d int) any
	encodeAny func(w *Writer, v any, d int)
	decodeAny func(r *Reader, d int) any
	nullable  bool
	optional  *optionalParts // set for a Go pointer (an optional)
}

func (c *Codec[T]) erase() *erased {
	return &erased{
		typ:       c.Type,
		encode:    func(w *Writer, v any, d int) { c.Encode(w, v.(T), d) },
		decode:    func(r *Reader, d int) any { return c.Decode(r, d) },
		encodeAny: func(w *Writer, v any, d int) { c.EncodeAny(w, v.(T), d) },
		decodeAny: func(r *Reader, d int) any { return c.DecodeAny(r, d) },
		nullable:  c.Nullable,
		optional:  c.optional,
	}
}

type eraser interface{ erase() *erased }

// ---------------------------------------------------------------- built-ins

func kind(k string) func(*Program) (any, error) {
	return func(*Program) (any, error) { return map[string]any{"kind": k}, nil }
}

// IntCodec is BAML `int` as an int64.
var IntCodec = &Codec[int64]{
	Type:      kind("int"),
	Encode:    func(w *Writer, v int64, _ int) { w.I64(v) },
	Decode:    func(r *Reader, _ int) int64 { return r.I64() },
	EncodeAny: func(w *Writer, v int64, _ int) { w.U8(TagInt); w.I64(v) },
	DecodeAny: func(r *Reader, _ int) int64 { return r.SDInt() },
}

// FloatCodec is BAML `float` as a float64.
var FloatCodec = &Codec[float64]{
	Type:      kind("float"),
	Encode:    func(w *Writer, v float64, _ int) { w.F64(v) },
	Decode:    func(r *Reader, _ int) float64 { return r.F64() },
	EncodeAny: func(w *Writer, v float64, _ int) { w.U8(TagFloat); w.F64(v) },
	DecodeAny: func(r *Reader, _ int) float64 { return r.SDFloat() },
}

// StringCodec is BAML `string`.
var StringCodec = &Codec[string]{
	Type:      kind("string"),
	Encode:    func(w *Writer, v string, _ int) { w.String(v) },
	Decode:    func(r *Reader, _ int) string { return r.String() },
	EncodeAny: func(w *Writer, v string, _ int) { w.U8(TagString); w.String(v) },
	DecodeAny: func(r *Reader, _ int) string { return r.SDString() },
}

// BoolCodec is BAML `bool`.
var BoolCodec = &Codec[bool]{
	Type:      kind("bool"),
	Encode:    func(w *Writer, v bool, _ int) { w.Bool(v) },
	Decode:    func(r *Reader, _ int) bool { return r.Bool() },
	EncodeAny: func(w *Writer, v bool, _ int) { w.U8(TagBool); w.Bool(v) },
	DecodeAny: func(r *Reader, _ int) bool { return r.SDBool() },
}

// BytesCodec is BAML `bytes`.
var BytesCodec = &Codec[[]byte]{
	Type:      kind("bytes"),
	Encode:    func(w *Writer, v []byte, _ int) { w.Bytes(v) },
	Decode:    func(r *Reader, _ int) []byte { return r.Bytes() },
	EncodeAny: func(w *Writer, v []byte, _ int) { w.U8(TagBytes); w.Bytes(v) },
	DecodeAny: func(r *Reader, _ int) []byte { return r.SDBytes() },
}

// BigintCodec is BAML `bigint`.
var BigintCodec = &Codec[*big.Int]{
	Type:      kind("bigint"),
	Encode:    func(w *Writer, v *big.Int, _ int) { w.Bigint(v) },
	Decode:    func(r *Reader, _ int) *big.Int { return r.Bigint() },
	EncodeAny: func(w *Writer, v *big.Int, _ int) { w.U8(TagBigint); w.Bigint(v) },
	DecodeAny: func(r *Reader, _ int) *big.Int { return r.SDBigint() },
}

// intCodec is BAML `int` as another Go integer type: a value Go cannot
// hold is an error, not a wrapped number.
func intCodec[T int | int8 | int16 | int32 | uint | uint8 | uint16 | uint32 | uint64 | uintptr]() *Codec[T] {
	var zero T
	unsigned := zero-1 > 0
	from := func(r *Reader, x int64) T {
		v := T(x)
		if int64(v) != x || (unsigned && x < 0) {
			r.Failf("the BAML int %d does not fit in a Go %T", x, v)
			return 0
		}
		return v
	}
	to := func(w *Writer, v T) int64 {
		x := int64(v)
		if T(x) != v || (unsigned && x < 0) {
			w.Failf("the Go %T %v does not fit in a BAML int", v, v)
		}
		return x
	}
	return &Codec[T]{
		Type:      kind("int"),
		Encode:    func(w *Writer, v T, _ int) { w.I64(to(w, v)) },
		Decode:    func(r *Reader, _ int) T { return from(r, r.I64()) },
		EncodeAny: func(w *Writer, v T, _ int) { w.U8(TagInt); w.I64(to(w, v)) },
		DecodeAny: func(r *Reader, _ int) T { return from(r, r.SDInt()) },
	}
}

var float32Codec = &Codec[float32]{
	Type:      kind("float"),
	Encode:    func(w *Writer, v float32, _ int) { w.F64(float64(v)) },
	Decode:    func(r *Reader, _ int) float32 { return float32(r.F64()) },
	EncodeAny: func(w *Writer, v float32, _ int) { w.U8(TagFloat); w.F64(float64(v)) },
	DecodeAny: func(r *Reader, _ int) float32 { return float32(r.SDFloat()) },
}

// unknownCodec is Go `any` as BAML `unknown`: its values are
// self-describing in both forms. Go cannot state `any` as a type argument by
// itself (it says nothing of the values): a call states it with WithTypeArg
// (baml_go.UnknownBAMLType()), as with the default back end.
var unknownCodec = &Codec[any]{
	Type: func(*Program) (any, error) {
		return nil, errors.New("unsupported Go type token interface {}: Go cannot state an interface type as a BAML type argument (state it with WithTypeArg)")
	},
	Encode:    func(w *Writer, v any, d int) { writeUnknown(w, v, d) },
	Decode:    func(r *Reader, d int) any { return r.Any(d) },
	EncodeAny: func(w *Writer, v any, d int) { writeUnknown(w, v, d) },
	DecodeAny: func(r *Reader, d int) any { return r.Any(d) },
}

func writeUnknown(w *Writer, v any, d int) {
	p := w.program()
	if p == nil {
		w.Failf("a value of BAML type unknown cannot be written here")
		return
	}
	w.Any(p, v, d)
}

// program is the program the writer's library serves (for self-describing
// values of generated types).
func (w *Writer) program() *Program {
	if w.lib == nil {
		return nil
	}
	w.lib.mu.Lock()
	defer w.lib.mu.Unlock()
	if len(w.lib.progs) == 0 {
		return nil
	}
	return w.lib.progs[0]
}

// ---------------------------------------------------------------- containers

// ListOf is `E[]` from E's codec.
func ListOf[E any](e *Codec[E]) *Codec[[]E] {
	return &Codec[[]E]{
		Type: func(p *Program) (any, error) {
			of, err := e.Type(p)
			return map[string]any{"kind": "list", "of": of}, err
		},
		Encode: func(w *Writer, v []E, d int) {
			w.Len(len(v))
			for _, x := range v {
				e.Encode(w, x, d+1)
			}
		},
		Decode: func(r *Reader, d int) []E {
			if !r.Enter(d) {
				return nil
			}
			v := make([]E, r.Len())
			for i := range v {
				if r.Err() != nil {
					break
				}
				v[i] = e.Decode(r, d+1)
			}
			return v
		},
		EncodeAny: func(w *Writer, v []E, d int) {
			w.U8(TagList)
			w.Len(len(v))
			for _, x := range v {
				e.EncodeAny(w, x, d+1)
			}
		},
		DecodeAny: func(r *Reader, d int) []E {
			if !r.Enter(d) || r.Tag(TagList) != TagList {
				return nil
			}
			v := make([]E, r.Len())
			for i := range v {
				if r.Err() != nil {
					break
				}
				v[i] = e.DecodeAny(r, d+1)
			}
			return v
		},
	}
}

// MapOf is `map<K, V>` from its key's and value's codecs (BAML map keys are
// strings, enums or string literals: Go types whose kind is string).
func MapOf[K ~string, V any](k *Codec[K], v *Codec[V]) *Codec[map[K]V] {
	return &Codec[map[K]V]{
		Type: func(p *Program) (any, error) {
			key, err := k.Type(p)
			if err != nil {
				return nil, err
			}
			value, err := v.Type(p)
			return map[string]any{"kind": "map", "key": key, "value": value}, err
		},
		Encode: func(w *Writer, m map[K]V, d int) {
			w.Len(len(m))
			for key, value := range m {
				k.Encode(w, key, d+1)
				v.Encode(w, value, d+1)
			}
		},
		Decode: func(r *Reader, d int) map[K]V {
			if !r.Enter(d) {
				return nil
			}
			n := r.Len()
			m := make(map[K]V, n)
			for i := 0; i < n && r.Err() == nil; i++ {
				key := k.Decode(r, d+1)
				m[key] = v.Decode(r, d+1)
			}
			return m
		},
		EncodeAny: func(w *Writer, m map[K]V, d int) {
			w.U8(TagMap)
			w.Len(len(m))
			for key, value := range m {
				k.EncodeAny(w, key, d+1)
				v.EncodeAny(w, value, d+1)
			}
		},
		DecodeAny: func(r *Reader, d int) map[K]V {
			if !r.Enter(d) || r.Tag(TagMap) != TagMap {
				return nil
			}
			n := r.Len()
			m := make(map[K]V, n)
			for i := 0; i < n && r.Err() == nil; i++ {
				key := k.DecodeAny(r, d+1)
				m[key] = v.DecodeAny(r, d+1)
			}
			return m
		},
	}
}

// OptionalOf is `E?` from E's codec: a presence byte, then the value. Over
// a nullable E (itself an optional) the presence byte is E's own.
func OptionalOf[E any](e *Codec[E]) *Codec[*E] {
	parts := &optionalParts{
		isNil: func(v any) bool { return v.(*E) == nil },
		inner: e.erase(),
		deref: func(v any) any { return *v.(*E) },
		wrap:  func(v any) any { x := v.(E); return &x },
		none:  (*E)(nil),
	}
	return &Codec[*E]{
		optional: parts,
		Type: func(p *Program) (any, error) {
			of, err := e.Type(p)
			return map[string]any{"kind": "optional", "of": of}, err
		},
		Encode: func(w *Writer, v *E, d int) {
			switch {
			case v == nil:
				w.Present(false)
			case e.Nullable:
				e.Encode(w, *v, d+1)
			default:
				w.Present(true)
				e.Encode(w, *v, d+1)
			}
		},
		Decode: func(r *Reader, d int) *E {
			if e.Nullable {
				mark := r.Mark()
				if !r.Present() {
					return nil
				}
				r.Reset(mark)
			} else if !r.Present() {
				return nil
			}
			x := e.Decode(r, d+1)
			return &x
		},
		EncodeAny: func(w *Writer, v *E, d int) {
			if v == nil {
				w.U8(TagNull)
				return
			}
			e.EncodeAny(w, *v, d+1)
		},
		DecodeAny: func(r *Reader, d int) *E {
			if r.PeekTag() == TagNull {
				r.Tag(TagNull)
				return nil
			}
			x := e.DecodeAny(r, d+1)
			return &x
		},
		Nullable: true,
	}
}

// ---------------------------------------------------------------- CodecFor

var codecs sync.Map // reflect.Type → *Codec[T] (or error)

type codecErr struct{ err error }

// CodecFor is the codec of the Go type T, built once per type: a generated
// class, enum or union through its BAMLCodec method; a built-in type; or a
// composite type (a slice, a map with string keys, a pointer) built from
// its parts. An interface type, or a Go type with no BAML form, has none.
func CodecFor[T any]() (*Codec[T], error) {
	t := reflect.TypeFor[T]()
	if c, ok := codecs.Load(t); ok {
		if e, failed := c.(codecErr); failed {
			return nil, e.err
		}
		return c.(*Codec[T]), nil
	}
	c, err := buildCodec[T]()
	if err != nil {
		codecs.Store(t, codecErr{err})
		return nil, err
	}
	codecs.Store(t, c)
	return c, nil
}

func buildCodec[T any]() (*Codec[T], error) {
	var zero T
	if g, ok := any(zero).(NativeCodec[T]); ok {
		return g.BAMLCodec()
	}
	if reflect.TypeFor[T]() == reflect.TypeFor[any]() {
		return any(unknownCodec).(*Codec[T]), nil
	}
	var c any
	switch any(zero).(type) {
	case int64:
		c = IntCodec
	case float64:
		c = FloatCodec
	case string:
		c = StringCodec
	case bool:
		c = BoolCodec
	case []byte:
		c = BytesCodec
	case *big.Int:
		c = BigintCodec
	case int:
		c = intCodec[int]()
	case int8:
		c = intCodec[int8]()
	case int16:
		c = intCodec[int16]()
	case int32:
		c = intCodec[int32]()
	case uint:
		c = intCodec[uint]()
	case uint8:
		c = intCodec[uint8]()
	case uint16:
		c = intCodec[uint16]()
	case uint32:
		c = intCodec[uint32]()
	case uint64:
		c = intCodec[uint64]()
	case float32:
		c = float32Codec
	// The composite types used most, without reflection.
	case []int64:
		c = ListOf(IntCodec)
	case []string:
		c = ListOf(StringCodec)
	case []float64:
		c = ListOf(FloatCodec)
	case []bool:
		c = ListOf(BoolCodec)
	case map[string]string:
		c = MapOf(StringCodec, StringCodec)
	case map[string]int64:
		c = MapOf(StringCodec, IntCodec)
	case *int64:
		c = OptionalOf(IntCodec)
	case *string:
		c = OptionalOf(StringCodec)
	}
	if c != nil {
		return c.(*Codec[T]), nil
	}
	e, err := reflectCodec(reflect.TypeFor[T](), 0)
	if err != nil {
		return nil, err
	}
	return &Codec[T]{
		Type:      e.typ,
		Encode:    func(w *Writer, v T, d int) { e.encode(w, v, d) },
		Decode:    func(r *Reader, d int) T { return e.decode(r, d).(T) },
		EncodeAny: func(w *Writer, v T, d int) { e.encodeAny(w, v, d) },
		DecodeAny: func(r *Reader, d int) T { return e.decodeAny(r, d).(T) },
		Nullable:  e.nullable,
		optional:  e.optional,
	}, nil
}

// reflectCodec builds the codec of a type CodecFor has no static case for.
func reflectCodec(t reflect.Type, depth int) (*erased, error) {
	if depth > 64 {
		return nil, fmt.Errorf("Go type %s is nested too deeply for a BAML type", t)
	}
	if c, ok := codecs.Load(t); ok {
		if e, failed := c.(codecErr); failed {
			return nil, e.err
		}
		if er, ok := c.(eraser); ok {
			return er.erase(), nil
		}
	}
	// A generated type: its BAMLCodec method.
	if m, ok := t.MethodByName("BAMLCodec"); ok && t.Kind() != reflect.Pointer && m.Type.NumIn() == 1 && m.Type.NumOut() == 2 {
		out := m.Func.Call([]reflect.Value{reflect.Zero(t)})
		if err, _ := out[1].Interface().(error); err != nil {
			return nil, err
		}
		if er, ok := out[0].Interface().(eraser); ok {
			return er.erase(), nil
		}
	}
	switch t.Kind() {
	case reflect.Interface:
		return nil, fmt.Errorf("unsupported Go type token %s: an interface type has no BAML type (state the type argument)", t)
	case reflect.Int64, reflect.Int, reflect.Int8, reflect.Int16, reflect.Int32,
		reflect.Uint, reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64:
		return convertCodec(t, reflect.TypeFor[int64](), IntCodec.erase()), nil
	case reflect.Float64, reflect.Float32:
		return convertCodec(t, reflect.TypeFor[float64](), FloatCodec.erase()), nil
	case reflect.String:
		return convertCodec(t, reflect.TypeFor[string](), StringCodec.erase()), nil
	case reflect.Bool:
		return convertCodec(t, reflect.TypeFor[bool](), BoolCodec.erase()), nil
	case reflect.Slice:
		if t.Elem().Kind() == reflect.Uint8 {
			return convertCodec(t, reflect.TypeFor[[]byte](), BytesCodec.erase()), nil
		}
		e, err := reflectCodec(t.Elem(), depth+1)
		if err != nil {
			return nil, err
		}
		return reflectList(t, e), nil
	case reflect.Map:
		if t.Key().Kind() != reflect.String {
			return nil, fmt.Errorf("unsupported Go type token %s: BAML map keys are strings", t)
		}
		k, err := reflectCodec(t.Key(), depth+1)
		if err != nil {
			return nil, err
		}
		v, err := reflectCodec(t.Elem(), depth+1)
		if err != nil {
			return nil, err
		}
		return reflectMap(t, k, v), nil
	case reflect.Pointer:
		if t == reflect.TypeFor[*big.Int]() {
			return BigintCodec.erase(), nil
		}
		e, err := reflectCodec(t.Elem(), depth+1)
		if err != nil {
			return nil, err
		}
		return reflectOptional(t, e), nil
	}
	return nil, fmt.Errorf("unsupported Go type token %s: it has no BAML type", t)
}

// convertCodec is base's codec for a Go type of the same kind (a named
// string or integer type).
func convertCodec(t, base reflect.Type, b *erased) *erased {
	if t == base {
		return b
	}
	to := func(v any) any { return reflect.ValueOf(v).Convert(base).Interface() }
	from := func(v any) any { return reflect.ValueOf(v).Convert(t).Interface() }
	return &erased{
		typ:       b.typ,
		encode:    func(w *Writer, v any, d int) { b.encode(w, to(v), d) },
		decode:    func(r *Reader, d int) any { return from(b.decode(r, d)) },
		encodeAny: func(w *Writer, v any, d int) { b.encodeAny(w, to(v), d) },
		decodeAny: func(r *Reader, d int) any { return from(b.decodeAny(r, d)) },
	}
}

func reflectList(t reflect.Type, e *erased) *erased {
	read := func(r *Reader, d int, item func(*Reader, int) any) any {
		if !r.Enter(d) {
			return reflect.Zero(t).Interface()
		}
		n := r.Len()
		v := reflect.MakeSlice(t, n, n)
		for i := 0; i < n && r.Err() == nil; i++ {
			if x := item(r, d+1); x != nil {
				v.Index(i).Set(reflect.ValueOf(x))
			}
		}
		return v.Interface()
	}
	return &erased{
		typ: func(p *Program) (any, error) {
			of, err := e.typ(p)
			return map[string]any{"kind": "list", "of": of}, err
		},
		encode: func(w *Writer, v any, d int) {
			s := reflect.ValueOf(v)
			w.Len(s.Len())
			for i := 0; i < s.Len(); i++ {
				e.encode(w, s.Index(i).Interface(), d+1)
			}
		},
		decode: func(r *Reader, d int) any { return read(r, d, e.decode) },
		encodeAny: func(w *Writer, v any, d int) {
			s := reflect.ValueOf(v)
			w.U8(TagList)
			w.Len(s.Len())
			for i := 0; i < s.Len(); i++ {
				e.encodeAny(w, s.Index(i).Interface(), d+1)
			}
		},
		decodeAny: func(r *Reader, d int) any {
			if r.Tag(TagList) != TagList {
				return reflect.Zero(t).Interface()
			}
			return read(r, d, e.decodeAny)
		},
	}
}

func reflectMap(t reflect.Type, k, e *erased) *erased {
	read := func(r *Reader, d int, key, item func(*Reader, int) any) any {
		if !r.Enter(d) {
			return reflect.Zero(t).Interface()
		}
		n := r.Len()
		m := reflect.MakeMapWithSize(t, n)
		for i := 0; i < n && r.Err() == nil; i++ {
			kv, x := key(r, d+1), item(r, d+1)
			if kv != nil && x != nil {
				m.SetMapIndex(reflect.ValueOf(kv), reflect.ValueOf(x))
			}
		}
		return m.Interface()
	}
	return &erased{
		typ: func(p *Program) (any, error) {
			key, err := k.typ(p)
			if err != nil {
				return nil, err
			}
			value, err := e.typ(p)
			return map[string]any{"kind": "map", "key": key, "value": value}, err
		},
		encode: func(w *Writer, v any, d int) {
			m := reflect.ValueOf(v)
			w.Len(m.Len())
			for it := m.MapRange(); it.Next(); {
				k.encode(w, it.Key().Interface(), d+1)
				e.encode(w, it.Value().Interface(), d+1)
			}
		},
		decode: func(r *Reader, d int) any { return read(r, d, k.decode, e.decode) },
		encodeAny: func(w *Writer, v any, d int) {
			m := reflect.ValueOf(v)
			w.U8(TagMap)
			w.Len(m.Len())
			for it := m.MapRange(); it.Next(); {
				k.encodeAny(w, it.Key().Interface(), d+1)
				e.encodeAny(w, it.Value().Interface(), d+1)
			}
		},
		decodeAny: func(r *Reader, d int) any {
			if r.Tag(TagMap) != TagMap {
				return reflect.Zero(t).Interface()
			}
			return read(r, d, k.decodeAny, e.decodeAny)
		},
	}
}

func reflectOptional(t reflect.Type, e *erased) *erased {
	wrap := func(x any) any {
		p := reflect.New(t.Elem())
		if x != nil {
			p.Elem().Set(reflect.ValueOf(x))
		}
		return p.Interface()
	}
	return &erased{
		optional: &optionalParts{
			isNil: func(v any) bool { return reflect.ValueOf(v).IsNil() },
			inner: e,
			deref: func(v any) any { return reflect.ValueOf(v).Elem().Interface() },
			wrap:  wrap,
			none:  reflect.Zero(t).Interface(),
		},
		typ: func(p *Program) (any, error) {
			of, err := e.typ(p)
			return map[string]any{"kind": "optional", "of": of}, err
		},
		encode: func(w *Writer, v any, d int) {
			p := reflect.ValueOf(v)
			switch {
			case p.IsNil():
				w.Present(false)
			case e.nullable:
				e.encode(w, p.Elem().Interface(), d+1)
			default:
				w.Present(true)
				e.encode(w, p.Elem().Interface(), d+1)
			}
		},
		decode: func(r *Reader, d int) any {
			if e.nullable {
				mark := r.Mark()
				if !r.Present() {
					return reflect.Zero(t).Interface()
				}
				r.Reset(mark)
			} else if !r.Present() {
				return reflect.Zero(t).Interface()
			}
			return wrap(e.decode(r, d+1))
		},
		encodeAny: func(w *Writer, v any, d int) {
			p := reflect.ValueOf(v)
			if p.IsNil() {
				w.U8(TagNull)
				return
			}
			e.encodeAny(w, p.Elem().Interface(), d+1)
		},
		decodeAny: func(r *Reader, d int) any {
			if r.PeekTag() == TagNull {
				r.Tag(TagNull)
				return reflect.Zero(t).Interface()
			}
			return wrap(e.decodeAny(r, d+1))
		},
		nullable: true,
	}
}

// ---------------------------------------------------------------- generated types

// ClassType is the type of class slot (manifest index) of p with the type
// arguments args (a generic class's), as `describe` writes it.
func ClassType(p *Program, slot int, args ...func(*Program) (any, error)) (any, error) {
	return namedType(p, slot, "class", args)
}

// UnionType is the type of a union of members, as `describe` writes it.
func UnionType(p *Program, members ...func(*Program) (any, error)) (any, error) {
	list := make([]any, len(members))
	for i, m := range members {
		v, err := m(p)
		if err != nil {
			return nil, err
		}
		list[i] = v
	}
	return map[string]any{"kind": "union", "members": list}, nil
}

// EnumType is the type of enum slot of p.
func EnumType(p *Program, slot int) (any, error) { return namedType(p, slot, "enum", nil) }

func namedType(p *Program, slot int, kind string, args []func(*Program) (any, error)) (any, error) {
	if !p.ready() {
		if err := p.ensure(); err != nil {
			return nil, err
		}
	}
	if slot < 0 || slot >= len(p.typeIDs) || p.typeIDs[slot] == ^uint32(0) {
		name := "?"
		if slot >= 0 && slot < len(p.m.Types) {
			name = p.m.Types[slot].Name
		}
		return nil, fmt.Errorf("type %s is not in the BAML library", name)
	}
	j := map[string]any{"kind": kind, "id": p.typeIDs[slot]}
	if len(args) > 0 {
		list := make([]any, len(args))
		for i, a := range args {
			v, err := a(p)
			if err != nil {
				return nil, err
			}
			list[i] = v
		}
		j["args"] = list
	}
	return j, nil
}

// ---------------------------------------------------------------- unions with type-parameter arms

// UnionArm is one arm of a union whose arms include a type parameter
// (`T | string`, Go `any`).
type UnionArm struct {
	t      reflect.Type
	err    error
	opt    *optionalParts
	typ    func(*Program) (any, error)
	is     func(v any) bool
	encode func(w *Writer, v any, d int)
	decode func(r *Reader, d int) any
	encAny func(w *Writer, v any, d int)
}

// Arm is the arm of codec c: a value is this arm's when it is a Go T.
func Arm[T any](c *Codec[T]) UnionArm {
	return UnionArm{
		opt:    c.optional,
		typ:    c.Type,
		is:     func(v any) bool { _, ok := v.(T); return ok },
		encode: func(w *Writer, v any, d int) { c.Encode(w, v.(T), d) },
		decode: func(r *Reader, d int) any { return c.Decode(r, d) },
		encAny: func(w *Writer, v any, d int) { c.EncodeAny(w, v.(T), d) },
	}
}

// optionalArm is arm a (of an optional type) reading and writing its inner
// value: the union's presence byte stands for its own.
func optionalArm(a UnionArm) UnionArm {
	o := a.opt
	return UnionArm{
		t:      a.t,
		opt:    o,
		typ:    a.typ,
		is:     a.is,
		encode: func(w *Writer, v any, d int) { o.inner.encode(w, o.deref(v), d) },
		decode: func(r *Reader, d int) any { return o.wrap(o.inner.decode(r, d)) },
		encAny: a.encAny,
	}
}

// UnionOf is the codec of a union whose arms include a type parameter, for
// the type arguments its arms were built with. The library lays a union out
// flat for each instantiation (crate README, "Unions and optionals"), so
// the member numbers are found once here, from the arms' types: nested
// unions inline, `null` and optionals make the whole union nullable,
// repeats go (the first stays), and a member's number is its place in the
// canonical order of what is left (README, "Union member numbers"). A Go
// value goes to the first arm, in the order written, whose Go type it has.
//
// An arm instantiated as a union (`T | string` with T = IntOrBool, or
// *IntOrBool) brings all its members. Its own codec says which of them a
// value holds (its member number, in the arm's canonical order); the
// union's number is that member's place in the flat union. A member number
// from the library goes to the first arm, in the order written, that has
// that member. An arm instantiated as `unknown` is one member, as in the
// library: its values cross self-describing.
//
// The typed form is then: a presence byte when nullable; no member number
// when one member is left; otherwise the member number (tag 16 from the
// host, a plain u32 from the library) and the member's typed form.
func UnionOf(p *Program, nullable bool, arms ...UnionArm) (*Codec[any], error) {
	arms = append([]UnionArm(nil), arms...)
	var none any
	type member struct {
		key  string
		arm  int // the first arm, in the order written, that has the member
		node *TypeNode
		raw  any // its type, as the arm's codec gives it
	}
	var members []member
	// armMembers[i] is arm i's members (indexes into members): one, or for
	// an arm instantiated as a union, its members by its own numbers.
	armMembers := make([][]int, len(arms))
	isUnion := make([]bool, len(arms))
	for i, a := range arms {
		raw, err := a.typ(p)
		if err != nil {
			return nil, err
		}
		text, _ := json.Marshal(raw)
		n := new(TypeNode)
		if err := json.Unmarshal(text, n); err != nil {
			return nil, err
		}
		// An arm instantiated as an optional (T = *int64, T = *IntOrBool):
		// the union is nullable, and the arm's members are its inner type's.
		if n.Kind == "optional" && a.opt != nil && n.Of != nil {
			nullable = true
			n = n.Of
			raw = field(raw, "of")
			arms[i] = optionalArm(a)
		}
		own, ownRaw := []*TypeNode{n}, []any{raw}
		switch n.Kind {
		case "union":
			// The arm's codec numbers its members in the canonical order.
			isUnion[i] = true
			list, _ := field(raw, "members").([]any)
			if len(list) != len(n.Members) {
				return nil, fmt.Errorf("a union arm's type has no member list")
			}
			own, ownRaw = own[:0], ownRaw[:0]
			for _, j := range canonicalOrder(p, n.Members) {
				own = append(own, n.Members[j])
				ownRaw = append(ownRaw, list[j])
			}
		case "optional", "null":
			return nil, fmt.Errorf("a union arm instantiated as %s cannot be told apart from the other arms natively", n.canonicalKey(p))
		}
		for o, m := range own {
			k := flatKey(m)
			at := -1
			for j := range members {
				if members[j].key == k {
					at = j
					break
				}
			}
			if at < 0 {
				at = len(members)
				members = append(members, member{k, i, m, ownRaw[o]})
			}
			armMembers[i] = append(armMembers[i], at)
		}
		if a.opt != nil && none == nil {
			none = a.opt.none
		}
	}
	// The members' numbers: their places in the canonical order (rule 9),
	// not the order written, which only decides which arm a value goes to.
	nodes := make([]*TypeNode, len(members))
	for j, m := range members {
		nodes[j] = m.node
	}
	order := canonicalOrder(p, nodes)
	number := make([]uint32, len(members))
	for place, j := range order {
		number[j] = uint32(place)
	}
	// armNumbers[i][k] is the union's number of arm i's k-th member.
	armNumbers := make([][]uint32, len(arms))
	for i, own := range armMembers {
		for _, j := range own {
			armNumbers[i] = append(armNumbers[i], number[j])
		}
	}
	// By the union's number: the arm a library value goes to and, for an
	// arm instantiated as a union, the arm's own number of that member.
	type target struct {
		arm int
		own int
	}
	targets := make([]target, len(members))
	for j, m := range members {
		own := -1
		if isUnion[m.arm] {
			for k, at := range armMembers[m.arm] {
				if at == j {
					own = k
				}
			}
		}
		targets[number[j]] = target{m.arm, own}
	}
	types := make([]func(*Program) (any, error), len(members))
	for place, j := range order {
		raw := members[j].raw
		types[place] = func(*Program) (any, error) { return raw, nil }
	}
	one := len(members) == 1
	pick := func(w *Writer, v any) int {
		for i, a := range arms {
			if a.is(v) {
				return i
			}
		}
		w.FailMismatch("a Go %T is none of the union's members", v)
		return -1
	}
	return &Codec[any]{
		Type: func(p *Program) (any, error) {
			list := make([]any, len(types))
			for j, t := range types {
				v, err := t(p)
				if err != nil {
					return nil, err
				}
				list[j] = v
			}
			var u any = map[string]any{"kind": "union", "members": list}
			if one {
				u = list[0]
			}
			if nullable {
				u = map[string]any{"kind": "optional", "of": u}
			}
			return u, nil
		},
		Encode: func(w *Writer, v any, d int) {
			i := -1
			if v != nil {
				i = pick(w, v)
				if i < 0 {
					return
				}
				if arms[i].opt != nil && arms[i].opt.isNil(v) {
					v = nil
				}
			}
			if nullable {
				w.Present(v != nil)
				if v == nil {
					return
				}
			} else if v == nil {
				w.FailMismatch("null is not a member of the union")
				return
			}
			if isUnion[i] {
				// The arm writes tag 16 and its own number; the union's
				// number of that member takes its place.
				start := len(w.B)
				arms[i].encode(w, v, d+1)
				if w.err != nil {
					return
				}
				if len(w.B) < start+5 || w.B[start] != TagMember {
					w.Failf("a union arm wrote no member number")
					return
				}
				own := binary.LittleEndian.Uint32(w.B[start+1:])
				if int(own) >= len(armNumbers[i]) {
					w.Failf("union member %d out of range", own)
					return
				}
				binary.LittleEndian.PutUint32(w.B[start+1:], armNumbers[i][own])
				return
			}
			if !one {
				w.U8(TagMember)
				w.U32(armNumbers[i][0])
			}
			arms[i].encode(w, v, d+1)
		},
		Decode: func(r *Reader, d int) any {
			if nullable && !r.Present() {
				return none
			}
			j := 0
			if !one {
				j = int(r.U32())
				if r.Err() != nil {
					return nil
				}
				if j >= len(targets) {
					r.Failf("union member %d out of range", j)
					return nil
				}
			}
			t := targets[j]
			if t.own >= 0 {
				r.member = uint32(t.own) + 1
			}
			return arms[t.arm].decode(r, d+1)
		},
		EncodeAny: func(w *Writer, v any, d int) {
			if v == nil {
				w.U8(TagNull)
				return
			}
			if i := pick(w, v); i >= 0 {
				arms[i].encAny(w, v, d+1)
			}
		},
		DecodeAny: func(r *Reader, d int) any { return r.Any(d) },
		Nullable:  nullable,
	}, nil
}

// field is key of a type's JSON object, or nil.
func field(raw any, key string) any {
	m, _ := raw.(map[string]any)
	return m[key]
}

// ---------------------------------------------------------------- calls

// TypeArgOf is the type of the Go type T as a type argument (its codec's
// type).
func TypeArgOf[T any](p *Program) (any, error) {
	c, err := CodecFor[T]()
	if err != nil {
		return nil, err
	}
	return c.Type(p)
}

// TypeArg is one type argument of a generic call: its type parameter's
// name and the Go type the call instantiates it with.
type TypeArg struct {
	name string
	of   func(*Program) (any, error)
}

// TypeArgFor is type parameter name instantiated with the Go type T.
func TypeArgFor[T any](name string) TypeArg { return TypeArg{name, TypeArgOf[T]} }

// UnknownTypeArg stands for a type parameter the call does not state (a
// static method of a generic class takes the class's parameters first even
// when it does not use them).
func UnknownTypeArg(name string) TypeArg {
	return TypeArg{name, func(*Program) (any, error) { return map[string]any{"kind": "unknown"}, nil }}
}

// Instance is the function a call runs: the derived function of a generic
// function for the type arguments a call states (see InstanceOf).
type Instance struct {
	id      uint64
	mayWait bool
	discard func(uint32, []byte)
}

type instanceKey struct {
	fn     int
	args   reflect.Type
	stated string
}

type instanceEntry struct {
	lib      *Library // the library the instance belongs to
	instance *Instance
	err      error
}

// InstanceOf is generic function fn (manifest index) instantiated with the
// type arguments args, in the order `describe` lists its type parameters
// (a method's class's first); stated holds the ones a call states with
// WithTypeArg, which take the place of the Go types. K names the Go type
// arguments (a func type over them, such as func(T, U)): the instance is
// made once per K, stated types and library, so a call costs one lookup.
func InstanceOf[K any](p *Program, fn int, stated map[string]baml_go.BAMLType, args ...TypeArg) (*Instance, error) {
	key := instanceKey{fn: fn, args: reflect.TypeFor[K]()}
	if len(stated) > 0 {
		names := make([]string, 0, len(stated))
		for name := range stated {
			names = append(names, name)
		}
		sort.Strings(names)
		for _, name := range names {
			proto, _ := baml_go.NativeTypeProto(stated[name])
			key.stated += name + "=" + fmt.Sprint(proto) + ";"
		}
	}
	if v, ok := p.instances.Load(key); ok && v.(*instanceEntry).lib == p.lib {
		e := v.(*instanceEntry)
		return e.instance, e.err
	}
	if !p.ready() {
		if err := p.ensure(); err != nil {
			return nil, err
		}
	}
	typeArgs := make([]func(*Program) (any, error), len(args))
	for i, a := range args {
		typeArgs[i] = a.of
		if t, ok := stated[a.name]; ok {
			typeArgs[i] = func(p *Program) (any, error) {
				proto, err := baml_go.NativeTypeProto(t)
				if err != nil {
					return nil, err
				}
				return p.typeArgJSON(proto)
			}
		}
	}
	e := &instanceEntry{lib: p.lib}
	e.instance, e.err = p.instantiateWith(fn, typeArgs)
	p.instances.Store(key, e)
	return e.instance, e.err
}

func (p *Program) instantiateWith(fn int, typeArgs []func(*Program) (any, error)) (*Instance, error) {
	if fn < 0 || fn >= len(p.funcs) {
		return nil, fmt.Errorf("function index %d out of range", fn)
	}
	slot := &p.funcs[fn]
	if slot.err != nil {
		return nil, slot.err
	}
	fd := &p.lib.desc.Functions[slot.id]
	if fd.TypeParams == 0 {
		return &Instance{id: uint64(slot.id), mayWait: slot.mayWait, discard: slot.discard}, nil
	}
	if len(typeArgs) != fd.TypeParams {
		return nil, fmt.Errorf("%s takes %d type arguments, %d were stated", fd.Name, fd.TypeParams, len(typeArgs))
	}
	args := make([]any, len(typeArgs))
	for i, t := range typeArgs {
		j, err := t(p)
		if err != nil {
			name := fmt.Sprint(i)
			if i < len(fd.TypeParamNames) {
				name = fd.TypeParamNames[i]
			}
			return nil, p.invalidArgument(fmt.Sprintf("type argument %s of %s: %v", name, fd.Name, err))
		}
		args[i] = j
	}
	raw, err := json.Marshal(args)
	if err != nil {
		return nil, err
	}
	d, err := p.instantiate(fd.ID, raw)
	var refused *NotInstantiableError
	if errors.As(err, &refused) {
		return nil, p.invalidArgument(refused.Message)
	}
	if err != nil {
		return nil, err
	}
	return &Instance{id: d.id, mayWait: d.desc.MayWait, discard: d.discard}, nil
}

// ---------------------------------------------------------------- helpers for generated code

// Encode writes v in the typed form of its Go type (CodecFor). Generated
// code uses it where a value's type involves a type parameter or a generic
// class; the codec is looked up once per type.
func Encode[T any](w *Writer, v T, d int) {
	c, err := CodecFor[T]()
	if err != nil {
		w.Fail(err)
		return
	}
	c.Encode(w, v, d)
}

// Decode reads a T in the typed form.
func Decode[T any](r *Reader, d int) T {
	c, err := CodecFor[T]()
	if err != nil {
		r.Fail(err)
		var zero T
		return zero
	}
	return c.Decode(r, d)
}

// EncodeAny writes v in the self-describing form.
func EncodeAny[T any](w *Writer, v T, d int) {
	c, err := CodecFor[T]()
	if err != nil {
		w.Fail(err)
		return
	}
	c.EncodeAny(w, v, d)
}

// DecodeAny reads a T in the self-describing form.
func DecodeAny[T any](r *Reader, d int) T {
	c, err := CodecFor[T]()
	if err != nil {
		r.Fail(err)
		var zero T
		return zero
	}
	return c.DecodeAny(r, d)
}

// EncodeList writes a list of E (E's codec looked up once).
func EncodeList[E any](w *Writer, v []E, d int) {
	c, err := CodecFor[E]()
	if err != nil {
		w.Fail(err)
		return
	}
	w.Len(len(v))
	for _, x := range v {
		c.Encode(w, x, d+1)
	}
}

// DecodeList reads a list of E.
func DecodeList[E any](r *Reader, d int) []E {
	c, err := CodecFor[E]()
	if err != nil {
		r.Fail(err)
		return nil
	}
	if !r.Enter(d) {
		return nil
	}
	v := make([]E, r.Len())
	for i := range v {
		if r.Err() != nil {
			break
		}
		v[i] = c.Decode(r, d+1)
	}
	return v
}

// DecodeListAny reads a typed list whose elements are self-describing (a
// generic class instance's field `T[]` in the self-describing form).
func DecodeListAny[E any](r *Reader, d int) []E {
	c, err := CodecFor[E]()
	if err != nil {
		r.Fail(err)
		return nil
	}
	if !r.Enter(d) {
		return nil
	}
	v := make([]E, r.Len())
	for i := range v {
		if r.Err() != nil {
			break
		}
		v[i] = c.DecodeAny(r, d+1)
	}
	return v
}

// EncodeMap writes a map.
func EncodeMap[K ~string, V any](w *Writer, m map[K]V, d int) {
	k, err := CodecFor[K]()
	if err != nil {
		w.Fail(err)
		return
	}
	c, err := CodecFor[V]()
	if err != nil {
		w.Fail(err)
		return
	}
	w.Len(len(m))
	for key, value := range m {
		k.Encode(w, key, d+1)
		c.Encode(w, value, d+1)
	}
}

// DecodeMap reads a map.
func DecodeMap[K ~string, V any](r *Reader, d int) map[K]V {
	return decodeMap[K, V](r, d, false)
}

// DecodeMapAny reads a typed map whose values are self-describing.
func DecodeMapAny[K ~string, V any](r *Reader, d int) map[K]V {
	return decodeMap[K, V](r, d, true)
}

func decodeMap[K ~string, V any](r *Reader, d int, valuesAny bool) map[K]V {
	k, err := CodecFor[K]()
	if err != nil {
		r.Fail(err)
		return nil
	}
	c, err := CodecFor[V]()
	if err != nil {
		r.Fail(err)
		return nil
	}
	if !r.Enter(d) {
		return nil
	}
	n := r.Len()
	m := make(map[K]V, n)
	for i := 0; i < n && r.Err() == nil; i++ {
		key := k.Decode(r, d+1)
		if valuesAny {
			m[key] = c.DecodeAny(r, d+1)
		} else {
			m[key] = c.Decode(r, d+1)
		}
	}
	return m
}

// EncodeOptional writes an optional (one presence byte, also over a
// nullable E).
func EncodeOptional[E any](w *Writer, v *E, d int) {
	c, err := CodecFor[*E]()
	if err != nil {
		w.Fail(err)
		return
	}
	c.Encode(w, v, d)
}

// DecodeOptional reads an optional.
func DecodeOptional[E any](r *Reader, d int) *E {
	c, err := CodecFor[*E]()
	if err != nil {
		r.Fail(err)
		return nil
	}
	return c.Decode(r, d)
}

// DecodeOptionalAny reads a presence byte and a self-describing value (a
// generic class instance's field `T?` in the self-describing form).
func DecodeOptionalAny[E any](r *Reader, d int) *E {
	if !r.Present() {
		return nil
	}
	x := DecodeAny[E](r, d+1)
	return &x
}

// ArmOf is the union arm of Go type T (see UnionOf).
func ArmOf[T any]() UnionArm {
	c, err := CodecFor[T]()
	if err != nil {
		return UnionArm{t: reflect.TypeFor[T](), err: err}
	}
	a := Arm(c)
	a.t = reflect.TypeFor[T]()
	if any(c) == any(unknownCodec) {
		// Go `any`: the member `unknown`, the only type a call can state
		// for it (its values cross self-describing).
		a.typ = func(*Program) (any, error) { return map[string]any{"kind": "unknown"}, nil }
	}
	return a
}

type unionKey struct {
	nullable bool
	arms     string
}

var unions sync.Map // unionKey → *Codec[any] or codecErr

// UnionFor is the codec of a union whose arms include a type parameter
// (UnionOf), made once per arm types.
func UnionFor(p *Program, nullable bool, arms ...func() UnionArm) (*Codec[any], error) {
	built := make([]UnionArm, len(arms))
	key := unionKey{nullable: nullable}
	for i, a := range arms {
		built[i] = a()
		if built[i].err != nil {
			return nil, built[i].err
		}
		key.arms += built[i].t.String() + "|" + fmt.Sprintf("%p", built[i].t) + ";"
	}
	if v, ok := unions.Load(key); ok {
		if e, failed := v.(codecErr); failed {
			return nil, e.err
		}
		return v.(*Codec[any]), nil
	}
	c, err := UnionOf(p, nullable, built...)
	if err != nil {
		unions.Store(key, codecErr{err})
		return nil, err
	}
	unions.Store(key, c)
	return c, nil
}

// EncodeUnion writes v, a value of a union with a type-parameter arm.
func EncodeUnion(w *Writer, p *Program, v any, d int, nullable bool, arms ...func() UnionArm) {
	c, err := UnionFor(p, nullable, arms...)
	if err != nil {
		w.Fail(err)
		return
	}
	c.Encode(w, v, d)
}

// EncodeUnionAny writes v self-describing.
func EncodeUnionAny(w *Writer, p *Program, v any, d int, nullable bool, arms ...func() UnionArm) {
	c, err := UnionFor(p, nullable, arms...)
	if err != nil {
		w.Fail(err)
		return
	}
	c.EncodeAny(w, v, d)
}

// DecodeUnion reads a value of a union with a type-parameter arm.
func DecodeUnion(r *Reader, p *Program, d int, nullable bool, arms ...func() UnionArm) any {
	c, err := UnionFor(p, nullable, arms...)
	if err != nil {
		r.Fail(err)
		return nil
	}
	return c.Decode(r, d)
}

// BeginInstance starts a call of a prepared function (see Prepare), as
// Begin does for an exported one.
func (p *Program) BeginInstance(ctx context.Context, in *Instance, timeout time.Duration, cancel ...any) (*Call, error) {
	if ctx == nil {
		return nil, errors.New("BAML call: nil context")
	}
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	c := p.newCall(ctx, timeout)
	c.kind, c.target, c.mayWait = targetExport, in.id, in.mayWait
	c.discard = in.discard
	if err := c.cancelTokens(cancel); err != nil {
		c.release()
		return nil, err
	}
	return c, nil
}

// ---------------------------------------------------------------- helpers for generated codecs

// CheckDepth fails w when a value is nested deeper than the library takes.
func CheckDepth(w *Writer, d int) bool {
	if d >= MaxDepth {
		w.Failf("value is nested deeper than %d levels", MaxDepth)
		return false
	}
	return true
}
