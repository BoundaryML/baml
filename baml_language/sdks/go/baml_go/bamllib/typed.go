package bamllib

// Format v7 flat-slot codecs for generic Go functions and generic classes.
//
// Because Format v7 has ONE unified flat slot format in every position
// (function args, return values, struct fields, container elements, callback
// args/returns), each Codec[T] needs only a single Type + Encode + Decode pair!
// Composite Go values ([]E, map[K]V, generic structs) allocate bottom-up via
// AllocTyped and emit SlotHandle; decoding walks handles via ListSlice,
// MapEntries, InstanceFields, etc., releasing temporary child handles.

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"math/big"
	"reflect"
	"sort"
	"strconv"
	"strings"
	"sync"
	"time"

	baml_go "github.com/boundaryml/baml-go"
)

// Codec is how values of Go type T cross the Format v7 boundary as one flat slot.
type Codec[T any] struct {
	// Type is T's type as `describe` writes it (for baml_lib_instantiate and
	// baml_lib_alloc_typed).
	Type func(p *Program) (any, error)
	// Encode writes v as one flat Format v7 slot into w.
	Encode func(w *Writer, v T, d int)
	// Decode reads one flat Format v7 slot from r into T.
	Decode func(r *Reader, d int) T
}

// NativeCodec is implemented by generated classes, enums, and unions.
type NativeCodec[T any] interface {
	BAMLCodec() (*Codec[T], error)
}

// TypeOf returns the describe JSON value of codec c.
func (c *Codec[T]) TypeOf(p *Program) (any, error) { return c.Type(p) }

type erased struct {
	typ    func(p *Program) (any, error)
	encode func(w *Writer, v any, d int)
	decode func(r *Reader, d int) any
}

func (c *Codec[T]) erase() *erased {
	return &erased{
		typ:    c.Type,
		encode: func(w *Writer, v any, d int) { c.Encode(w, v.(T), d) },
		decode: func(r *Reader, d int) any { return c.Decode(r, d) },
	}
}

type eraser interface{ erase() *erased }

// ---------------------------------------------------------------- built-ins

func kind(k string) func(*Program) (any, error) {
	return func(*Program) (any, error) { return map[string]any{"kind": k}, nil }
}

var IntCodec = &Codec[int64]{
	Type:   kind("int"),
	Encode: func(w *Writer, v int64, _ int) { w.WriteSlotInt(v) },
	Decode: func(r *Reader, _ int) int64 { return r.ReadSlotInt() },
}

var FloatCodec = &Codec[float64]{
	Type:   kind("float"),
	Encode: func(w *Writer, v float64, _ int) { w.WriteSlotFloat(v) },
	Decode: func(r *Reader, _ int) float64 { return r.ReadSlotFloat() },
}

var StringCodec = &Codec[string]{
	Type:   kind("string"),
	Encode: func(w *Writer, v string, _ int) { w.WriteSlotString(v) },
	Decode: func(r *Reader, _ int) string { return r.ReadSlotStringValue() },
}

var BoolCodec = &Codec[bool]{
	Type:   kind("bool"),
	Encode: func(w *Writer, v bool, _ int) { w.WriteSlotBool(v) },
	Decode: func(r *Reader, _ int) bool { return r.ReadSlotBool() },
}

var BytesCodec = &Codec[[]byte]{
	Type:   kind("bytes"),
	Encode: func(w *Writer, v []byte, _ int) { w.WriteSlotBytes(v) },
	Decode: func(r *Reader, _ int) []byte { return r.ReadSlotBytesValue() },
}

var BigintCodec = &Codec[*big.Int]{
	Type:   kind("bigint"),
	Encode: func(w *Writer, v *big.Int, _ int) { w.WriteSlotBigInt(v) },
	Decode: func(r *Reader, _ int) *big.Int { return r.ReadSlotBigIntValue() },
}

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
		Type:   kind("int"),
		Encode: func(w *Writer, v T, _ int) { w.WriteSlotInt(to(w, v)) },
		Decode: func(r *Reader, _ int) T { return from(r, r.ReadSlotInt()) },
	}
}

var float32Codec = &Codec[float32]{
	Type:   kind("float"),
	Encode: func(w *Writer, v float32, _ int) { w.WriteSlotFloat(float64(v)) },
	Decode: func(r *Reader, _ int) float32 { return float32(r.ReadSlotFloat()) },
}

var unknownCodec = &Codec[any]{
	Type: func(*Program) (any, error) {
		return nil, errors.New("unsupported Go type token interface {}: Go cannot state an interface type as a BAML type argument (state it with WithTypeArg)")
	},
	Encode: func(w *Writer, v any, d int) { writeUnknown(w, v, d) },
	Decode: func(r *Reader, d int) any { return r.ReadSlotMaterialized(d) },
}

func writeUnknown(w *Writer, v any, d int) {
	p := w.program()
	if p == nil {
		w.Failf("a value of BAML type unknown cannot be written here")
		return
	}
	w.Any(p, v, d)
}

func (w *Writer) program() *Program {
	if w.prog != nil {
		return w.prog
	}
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

func codecTypeJSON(p *Program, typ func(*Program) (any, error)) ([]byte, error) {
	v, err := typ(p)
	if err != nil {
		return nil, err
	}
	return json.Marshal(v)
}

// ---------------------------------------------------------------- containers

// ListOf builds a flat-slot Codec[[]E] from E's codec.
func ListOf[E any](e *Codec[E]) *Codec[[]E] {
	typ := func(p *Program) (any, error) {
		of, err := e.Type(p)
		return map[string]any{"kind": "list", "of": of}, err
	}
	return &Codec[[]E]{
		Type: typ,
		Encode: func(w *Writer, v []E, d int) {
			if !CheckDepth(w, d) {
				return
			}
			tj, err := codecTypeJSON(w.program(), typ)
			if err != nil {
				w.Fail(err)
				return
			}
			w.AllocTypedSlot(tj, len(v), func(ew *Writer) {
				for _, x := range v {
					e.Encode(ew, x, d+1)
				}
			})
		},
		Decode: func(r *Reader, d int) []E {
			if !r.Enter(d) {
				return nil
			}
			rawID := r.ReadRawSlotRefHandle(HandleKindList, -1)
			if r.Err() != nil || rawID == 0 {
				return nil
			}
			defer r.releaseSlotRaw(rawID)
			out, err := SnapshotListRaw(r.Context(), r.prog, rawID, r.Visiting(), func(sr *Reader) E {
				return e.Decode(sr, d+1)
			})
			if err != nil {
				r.Fail(err)
				return nil
			}
			return out
		},
	}
}

// MapOf builds a flat-slot Codec[map[K]V] from K and V's codecs.
func MapOf[K ~string, V any](k *Codec[K], v *Codec[V]) *Codec[map[K]V] {
	typ := func(p *Program) (any, error) {
		key, err := k.Type(p)
		if err != nil {
			return nil, err
		}
		value, err := v.Type(p)
		return map[string]any{"kind": "map", "key": key, "value": value}, err
	}
	return &Codec[map[K]V]{
		Type: typ,
		Encode: func(w *Writer, m map[K]V, d int) {
			if !CheckDepth(w, d) {
				return
			}
			tj, err := codecTypeJSON(w.program(), typ)
			if err != nil {
				w.Fail(err)
				return
			}
			w.AllocTypedSlot(tj, len(m), func(ew *Writer) {
				for key, value := range m {
					k.Encode(ew, key, d+1)
					v.Encode(ew, value, d+1)
				}
			})
		},
		Decode: func(r *Reader, d int) map[K]V {
			if !r.Enter(d) {
				return nil
			}
			rawID := r.ReadRawSlotRefHandle(HandleKindMap, -1)
			if r.Err() != nil || rawID == 0 {
				return nil
			}
			defer r.releaseSlotRaw(rawID)
			out, err := SnapshotMapRaw(r.Context(), r.prog, rawID, r.Visiting(),
				func(sr *Reader) K { return k.Decode(sr, d+1) },
				func(sr *Reader) V { return v.Decode(sr, d+1) },
			)
			if err != nil {
				r.Fail(err)
				return nil
			}
			return out
		},
	}
}

// OptionalOf builds a flat-slot Codec[*E]: nil encodes as SlotNull, non-nil
// encodes as E's flat slot.
func OptionalOf[E any](e *Codec[E]) *Codec[*E] {
	return &Codec[*E]{
		Type: func(p *Program) (any, error) {
			of, err := e.Type(p)
			return map[string]any{"kind": "optional", "of": of}, err
		},
		Encode: func(w *Writer, v *E, d int) {
			if v == nil {
				w.WriteSlotNull()
				return
			}
			e.Encode(w, *v, d+1)
		},
		Decode: func(r *Reader, d int) *E {
			if r.PeekSlotTag() == int(SlotNull) {
				r.U8()
				return nil
			}
			x := e.Decode(r, d+1)
			return &x
		},
	}
}

// ---------------------------------------------------------------- CodecFor

var codecs sync.Map // reflect.Type → *Codec[T] (or codecErr)

type codecErr struct{ err error }

// CodecFor returns the cached flat-slot codec for Go type T.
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
	case uintptr:
		c = intCodec[uintptr]()
	case float32:
		c = float32Codec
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
		Type:   e.typ,
		Encode: func(w *Writer, v T, d int) { e.encode(w, v, d) },
		Decode: func(r *Reader, d int) T { return e.decode(r, d).(T) },
	}, nil
}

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
		reflect.Uint, reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64, reflect.Uintptr:
		return reflectIntCodec(t), nil
	case reflect.Float64, reflect.Float32:
		return convertCodec(t, reflect.TypeFor[float64](), FloatCodec.erase()), nil
	case reflect.String:
		return convertCodec(t, reflect.TypeFor[string](), StringCodec.erase()), nil
	case reflect.Bool:
		return convertCodec(t, reflect.TypeFor[bool](), BoolCodec.erase()), nil
	case reflect.Slice:
		if t.Elem().Kind() == reflect.Uint8 && t.ConvertibleTo(reflect.TypeFor[[]byte]()) {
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

func reflectIntCodec(t reflect.Type) *erased {
	if t == reflect.TypeFor[int64]() {
		return IntCodec.erase()
	}
	unsigned := isUnsignedKind(t.Kind())
	zero := reflect.Zero(t)
	to := func(w *Writer, v any) int64 {
		rv := reflect.ValueOf(v)
		if unsigned {
			u := rv.Uint()
			if u > math.MaxInt64 {
				w.Failf("the Go %s %d does not fit in a BAML int", t, u)
				return 0
			}
			return int64(u)
		}
		return rv.Int()
	}
	from := func(r *Reader, x int64) any {
		if r.Err() != nil {
			return zero.Interface()
		}
		if unsigned {
			if x < 0 || zero.OverflowUint(uint64(x)) {
				r.Failf("the BAML int %d does not fit in a Go %s", x, t)
				return zero.Interface()
			}
			out := reflect.New(t).Elem()
			out.SetUint(uint64(x))
			return out.Interface()
		}
		if zero.OverflowInt(x) {
			r.Failf("the BAML int %d does not fit in a Go %s", x, t)
			return zero.Interface()
		}
		out := reflect.New(t).Elem()
		out.SetInt(x)
		return out.Interface()
	}
	return &erased{
		typ:    kind("int"),
		encode: func(w *Writer, v any, _ int) { w.WriteSlotInt(to(w, v)) },
		decode: func(r *Reader, _ int) any { return from(r, r.ReadSlotInt()) },
	}
}

func isUnsignedKind(k reflect.Kind) bool {
	switch k {
	case reflect.Uint, reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64, reflect.Uintptr:
		return true
	}
	return false
}

func convertCodec(t, base reflect.Type, b *erased) *erased {
	if t == base {
		return b
	}
	to := func(v any) any { return reflect.ValueOf(v).Convert(base).Interface() }
	from := func(v any) any { return reflect.ValueOf(v).Convert(t).Interface() }
	return &erased{
		typ:    b.typ,
		encode: func(w *Writer, v any, d int) { b.encode(w, to(v), d) },
		decode: func(r *Reader, d int) any { return from(b.decode(r, d)) },
	}
}

func reflectList(t reflect.Type, e *erased) *erased {
	typ := func(p *Program) (any, error) {
		of, err := e.typ(p)
		return map[string]any{"kind": "list", "of": of}, err
	}
	return &erased{
		typ: typ,
		encode: func(w *Writer, v any, d int) {
			if !CheckDepth(w, d) {
				return
			}
			tj, err := codecTypeJSON(w.program(), typ)
			if err != nil {
				w.Fail(err)
				return
			}
			s := reflect.ValueOf(v)
			w.AllocTypedSlot(tj, s.Len(), func(ew *Writer) {
				for i := 0; i < s.Len(); i++ {
					e.encode(ew, s.Index(i).Interface(), d+1)
				}
			})
		},
		decode: func(r *Reader, d int) any {
			if !r.Enter(d) {
				return reflect.Zero(t).Interface()
			}
			rawID := r.ReadRawSlotRefHandle(HandleKindList, -1)
			if r.Err() != nil || rawID == 0 {
				return reflect.Zero(t).Interface()
			}
			defer r.releaseSlotRaw(rawID)
			items, err := SnapshotListRaw(r.Context(), r.prog, rawID, r.Visiting(), func(sr *Reader) any {
				return e.decode(sr, d+1)
			})
			if err != nil {
				r.Fail(err)
				return reflect.Zero(t).Interface()
			}
			out := reflect.MakeSlice(t, len(items), len(items))
			for i, x := range items {
				if x != nil {
					out.Index(i).Set(reflect.ValueOf(x))
				}
			}
			return out.Interface()
		},
	}
}

func reflectMap(t reflect.Type, k, e *erased) *erased {
	typ := func(p *Program) (any, error) {
		key, err := k.typ(p)
		if err != nil {
			return nil, err
		}
		value, err := e.typ(p)
		return map[string]any{"kind": "map", "key": key, "value": value}, err
	}
	return &erased{
		typ: typ,
		encode: func(w *Writer, v any, d int) {
			if !CheckDepth(w, d) {
				return
			}
			tj, err := codecTypeJSON(w.program(), typ)
			if err != nil {
				w.Fail(err)
				return
			}
			m := reflect.ValueOf(v)
			w.AllocTypedSlot(tj, m.Len(), func(ew *Writer) {
				for it := m.MapRange(); it.Next(); {
					k.encode(ew, it.Key().Interface(), d+1)
					e.encode(ew, it.Value().Interface(), d+1)
				}
			})
		},
		decode: func(r *Reader, d int) any {
			if !r.Enter(d) {
				return reflect.Zero(t).Interface()
			}
			rawID := r.ReadRawSlotRefHandle(HandleKindMap, -1)
			if r.Err() != nil || rawID == 0 {
				return reflect.Zero(t).Interface()
			}
			defer r.releaseSlotRaw(rawID)
			visiting := r.Visiting()
			if _, seen := visiting[rawID]; seen {
				r.Fail(cycleError())
				return reflect.Zero(t).Interface()
			}
			visiting[rawID] = struct{}{}
			defer delete(visiting, rawID)
			raw, err := r.prog.lib.rawMapEntries(r.Context(), rawID)
			if err != nil {
				r.Fail(err)
				return reflect.Zero(t).Interface()
			}
			sr := Reader{B: raw, ctx: r.Context(), prog: r.prog, visiting: visiting}
			defer sr.ReleaseRemainingRawHandles(r.prog.lib)
			n := sr.Len()
			m := reflect.MakeMapWithSize(t, n)
			for i := 0; i < n && sr.Err() == nil; i++ {
				kv, xv := k.decode(&sr, d+1), e.decode(&sr, d+1)
				if sr.Err() == nil && kv != nil && xv != nil {
					m.SetMapIndex(reflect.ValueOf(kv), reflect.ValueOf(xv))
				}
			}
			if err := sr.Done(); err != nil {
				r.Fail(err)
				return reflect.Zero(t).Interface()
			}
			return m.Interface()
		},
	}
}

func reflectOptional(t reflect.Type, e *erased) *erased {
	wrap := func(x any) any {
		p := reflect.New(t.Elem())
		if x != nil {
			p.Elem().Set(reflect.ValueOf(x))
		}
		return p.Convert(t).Interface()
	}
	return &erased{
		typ: func(p *Program) (any, error) {
			of, err := e.typ(p)
			return map[string]any{"kind": "optional", "of": of}, err
		},
		encode: func(w *Writer, v any, d int) {
			p := reflect.ValueOf(v)
			if p.IsNil() {
				w.WriteSlotNull()
				return
			}
			e.encode(w, p.Elem().Interface(), d+1)
		},
		decode: func(r *Reader, d int) any {
			if r.PeekSlotTag() == int(SlotNull) {
				r.U8()
				return reflect.Zero(t).Interface()
			}
			return wrap(e.decode(r, d+1))
		},
	}
}

// ---------------------------------------------------------------- generated type descriptors

func ClassType(p *Program, slot int, args ...func(*Program) (any, error)) (any, error) {
	return namedType(p, slot, "class", args)
}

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

// ---------------------------------------------------------------- generic unions (flat slots!)

// UnionArm is one arm of a union whose arms include a type parameter (`T | string`).
type UnionArm struct {
	t      reflect.Type
	err    error
	typ    func(*Program) (any, error)
	is     func(v any) bool
	encode func(w *Writer, v any, d int)
	decode func(r *Reader, d int) any
	none   any
}

// Arm builds a UnionArm for codec c.
func Arm[T any](c *Codec[T]) UnionArm {
	var zero T
	return UnionArm{
		t:      reflect.TypeFor[T](),
		typ:    c.Type,
		is:     func(v any) bool { _, ok := v.(T); return ok },
		encode: func(w *Writer, v any, d int) { c.Encode(w, v.(T), d) },
		decode: func(r *Reader, d int) any { return c.Decode(r, d) },
		none:   zero,
	}
}

// UnionOf builds a flat-slot Codec[any] for a union whose arms include a type
// parameter. In Format v7 there are no union member indices on the wire:
// encoding writes the matching arm's flat slot directly, and decoding tries
// arms non-destructively against the flat slot tag/kind.
func UnionOf(p *Program, nullable bool, arms ...UnionArm) (*Codec[any], error) {
	arms = append([]UnionArm(nil), arms...)
	var none any
	var memberList []any
	for _, a := range arms {
		if a.err != nil {
			return nil, a.err
		}
		raw, err := a.typ(p)
		if err != nil {
			return nil, err
		}
		text, _ := json.Marshal(raw)
		n := new(TypeNode)
		if err := json.Unmarshal(text, n); err != nil {
			return nil, err
		}
		for n.Kind == "optional" && n.Of != nil {
			nullable = true
			n = n.Of
			raw = field(raw, "of")
			if none == nil && a.t != nil && a.t.Kind() == reflect.Pointer {
				none = reflect.Zero(a.t).Interface()
			}
		}
		memberList = append(memberList, raw)
	}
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
			var u any = map[string]any{"kind": "union", "members": memberList}
			if len(memberList) == 1 {
				u = memberList[0]
			}
			if nullable {
				u = map[string]any{"kind": "optional", "of": u}
			}
			return u, nil
		},
		Encode: func(w *Writer, v any, d int) {
			if v == nil || isTypedNil(v) {
				if nullable {
					w.WriteSlotNull()
					return
				}
				w.FailMismatch("null is not a member of the union")
				return
			}
			if i := pick(w, v); i >= 0 {
				arms[i].encode(w, v, d+1)
			}
		},
		Decode: func(r *Reader, d int) any {
			if r.PeekSlotTag() == int(SlotNull) {
				if nullable {
					r.U8()
					return none
				}
				r.Failf("null is not a member of the union")
				return nil
			}
			defer r.BeginTrial()()
			for _, a := range arms {
				mark := r.Mark()
				val := a.decode(r, d+1)
				if r.Err() == nil {
					return val
				}
				r.Reset(mark)
			}
			r.Failf("value did not match any arm of the union")
			return nil
		},
	}, nil
}

func field(raw any, key string) any {
	m, _ := raw.(map[string]any)
	return m[key]
}

// ---------------------------------------------------------------- generic instantiation & calls

func TypeArgOf[T any](p *Program) (any, error) {
	c, err := CodecFor[T]()
	if err != nil {
		return nil, err
	}
	return c.Type(p)
}

type TypeArg struct {
	name string
	of   func(*Program) (any, error)
}

func TypeArgFor[T any](name string) TypeArg { return TypeArg{name, TypeArgOf[T]} }

func UnknownTypeArg(name string) TypeArg {
	return TypeArg{name, func(*Program) (any, error) { return map[string]any{"kind": "unknown"}, nil }}
}

type Instance struct {
	id          uint64
	mayWait     bool
	discard     func(uint32, []byte)
	desc        *FuncDesc
	hasStated   bool
	returnSlots []*TypeNode
}

type instanceKey struct {
	fn     int
	args   reflect.Type
	stated string
}

type instanceEntry struct {
	lib      *Library
	instance *Instance
	err      error
}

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
	e.instance, e.err = p.instantiateWith(fn, typeArgs, len(stated) > 0)
	p.instances.Store(key, e)
	return e.instance, e.err
}

func (p *Program) instantiateWith(fn int, typeArgs []func(*Program) (any, error), hasStated bool) (*Instance, error) {
	if fn < 0 || fn >= len(p.funcs) {
		return nil, fmt.Errorf("function index %d out of range", fn)
	}
	slot := &p.funcs[fn]
	if slot.err != nil {
		return nil, slot.err
	}
	fd := &p.lib.desc.Functions[slot.id]
	if fd.TypeParams == 0 {
		return &Instance{id: uint64(slot.id), mayWait: slot.mayWait, discard: p.discardResult}, nil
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
	var returnSlots []*TypeNode
	if hasStated && fd.Returns != nil && fd.Returns.Kind == "tuple" &&
		d.desc != nil && d.desc.Returns != nil && d.desc.Returns.Kind == "tuple" &&
		len(fd.Returns.Items) == len(d.desc.Returns.Items) {
		for i, tmpl := range fd.Returns.Items {
			if tmpl.needsDynamicCodec() {
				returnSlots = append(returnSlots, d.desc.Returns.Items[i])
			}
		}
	}
	return &Instance{
		id:          d.id,
		mayWait:     d.desc.MayWait,
		discard:     d.discard,
		desc:        d.desc,
		hasStated:   hasStated,
		returnSlots: returnSlots,
	}, nil
}

// BeginInstance starts a call of an instantiated generic function.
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
	if in.hasStated && in.desc != nil {
		c.args.paramTypes = in.desc.Params
		c.args.paramIndex = -1
		c.returnType = in.desc.Returns
		c.returnSlots = in.returnSlots
	}
	if err := c.cancelTokens(cancel); err != nil {
		c.Abort()
		return nil, err
	}
	return c, nil
}

// ---------------------------------------------------------------- generated-code helpers

// Encode writes v as one flat Format v7 slot via CodecFor[T] (or the
// WithTypeArg override when active).
func Encode[T any](w *Writer, v T, d int) {
	if d == 0 {
		if n := w.currentParamType(); n != nil {
			writeSlotForTypeNode(w, w.program(), n, v, 0)
			return
		}
	}
	c, err := CodecFor[T]()
	if err != nil {
		w.Fail(err)
		return
	}
	c.Encode(w, v, d)
}

// Decode reads one flat Format v7 slot into T via CodecFor[T] (or the
// WithTypeArg override when active).
func Decode[T any](r *Reader, d int) T {
	if d == 0 {
		if n := r.nextExpectedType(); n != nil {
			return decodeSlotAs[T](r, n, 0)
		}
	}
	c, err := CodecFor[T]()
	if err != nil {
		r.Fail(err)
		var zero T
		return zero
	}
	return c.Decode(r, d)
}

func EncodeList[E any](w *Writer, v []E, d int) {
	Encode(w, v, d)
}

func DecodeList[E any](r *Reader, d int) []E {
	return Decode[[]E](r, d)
}

func EncodeMap[K ~string, V any](w *Writer, m map[K]V, d int) {
	Encode(w, m, d)
}

func DecodeMap[K ~string, V any](r *Reader, d int) map[K]V {
	return Decode[map[K]V](r, d)
}

func EncodeOptional[E any](w *Writer, v *E, d int) {
	Encode(w, v, d)
}

func DecodeOptional[E any](r *Reader, d int) *E {
	return Decode[*E](r, d)
}

func ArmOf[T any]() UnionArm {
	c, err := CodecFor[T]()
	if err != nil {
		return UnionArm{t: reflect.TypeFor[T](), err: err}
	}
	a := Arm(c)
	if any(c) == any(unknownCodec) {
		a.typ = func(*Program) (any, error) { return map[string]any{"kind": "unknown"}, nil }
	}
	return a
}

type unionKey struct {
	nullable bool
	arms     string
}

var unions sync.Map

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

func EncodeUnion(w *Writer, p *Program, v any, d int, nullable bool, arms ...func() UnionArm) {
	if d == 0 {
		if n := w.currentParamType(); n != nil {
			writeSlotForTypeNode(w, p, n, v, 0)
			return
		}
	}
	c, err := UnionFor(p, nullable, arms...)
	if err != nil {
		w.Fail(err)
		return
	}
	c.Encode(w, v, d)
}

func DecodeUnion(r *Reader, p *Program, d int, nullable bool, arms ...func() UnionArm) any {
	if d == 0 {
		if n := r.nextExpectedType(); n != nil {
			return decodeSlotAs[any](r, n, 0)
		}
	}
	c, err := UnionFor(p, nullable, arms...)
	if err != nil {
		r.Fail(err)
		return nil
	}
	return c.Decode(r, d)
}

// ---------------------------------------------------------------- WithTypeArg slot helpers

func writeSlotForTypeNode(w *Writer, p *Program, n *TypeNode, v any, d int) {
	if w.err != nil {
		return
	}
	if d >= MaxDepth {
		w.Failf("value is nested deeper than %d levels", MaxDepth)
		return
	}
	if n == nil {
		w.Failf("missing instantiated type")
		return
	}
	if p == nil {
		p = w.program()
	}
	switch n.Kind {
	case "null":
		if isTypedNil(v) {
			w.WriteSlotNull()
			return
		}
		if _, ok := v.(baml_go.Null); ok {
			w.WriteSlotNull()
			return
		}
		w.FailMismatch("expected null, got %T", v)
	case "bool":
		rv := reflect.ValueOf(v)
		if !rv.IsValid() || rv.Kind() != reflect.Bool {
			w.FailMismatch("expected bool, got %T", v)
			return
		}
		w.WriteSlotBool(rv.Bool())
	case "int":
		x, ok := toInt64Checked(w, v)
		if !ok {
			if w.err == nil {
				w.FailMismatch("expected int, got %T", v)
			}
			return
		}
		w.WriteSlotInt(x)
	case "float":
		rv := reflect.ValueOf(v)
		if !rv.IsValid() || (rv.Kind() != reflect.Float32 && rv.Kind() != reflect.Float64) {
			w.FailMismatch("expected float, got %T", v)
			return
		}
		w.WriteSlotFloat(rv.Float())
	case "string":
		rv := reflect.ValueOf(v)
		if !rv.IsValid() || rv.Kind() != reflect.String {
			w.FailMismatch("expected string, got %T", v)
			return
		}
		w.WriteSlotString(rv.String())
	case "bytes":
		rv := reflect.ValueOf(v)
		if !rv.IsValid() || rv.Kind() != reflect.Slice || rv.Type().Elem().Kind() != reflect.Uint8 {
			w.FailMismatch("expected bytes, got %T", v)
			return
		}
		w.WriteSlotBytes(rv.Bytes())
	case "bigint":
		switch x := v.(type) {
		case *big.Int:
			w.WriteSlotBigInt(x)
		case big.Int:
			w.WriteSlotBigInt(&x)
		default:
			w.FailMismatch("expected bigint, got %T", v)
		}
	case "literal":
		writeLiteralSlot(w, n, v)
	case "optional":
		inner, present := unwrapOptionalValue(v)
		if !present {
			w.WriteSlotNull()
			return
		}
		writeSlotForTypeNode(w, p, n.Of, inner, d+1)
	case "list":
		rv := reflect.ValueOf(v)
		if !rv.IsValid() || (rv.Kind() != reflect.Slice && rv.Kind() != reflect.Array) {
			w.FailMismatch("expected list, got %T", v)
			return
		}
		tj, err := json.Marshal(n)
		if err != nil {
			w.Fail(err)
			return
		}
		w.AllocTypedSlot(tj, rv.Len(), func(ew *Writer) {
			for i := 0; i < rv.Len() && ew.err == nil; i++ {
				writeSlotForTypeNode(ew, p, n.Of, rv.Index(i).Interface(), d+1)
			}
		})
	case "map":
		rv := reflect.ValueOf(v)
		if !rv.IsValid() || rv.Kind() != reflect.Map {
			w.FailMismatch("expected map, got %T", v)
			return
		}
		tj, err := json.Marshal(n)
		if err != nil {
			w.Fail(err)
			return
		}
		vt := n.MapValue()
		w.AllocTypedSlot(tj, rv.Len(), func(ew *Writer) {
			for it := rv.MapRange(); it.Next() && ew.err == nil; {
				writeSlotForTypeNode(ew, p, n.Key, it.Key().Interface(), d+1)
				writeSlotForTypeNode(ew, p, vt, it.Value().Interface(), d+1)
			}
		})
	case "tuple":
		rv := reflect.ValueOf(v)
		if !rv.IsValid() {
			w.FailMismatch("expected tuple, got nil")
			return
		}
		tj, err := json.Marshal(n)
		if err != nil {
			w.Fail(err)
			return
		}
		w.AllocTypedSlot(tj, len(n.Items), func(ew *Writer) {
			switch rv.Kind() {
			case reflect.Slice, reflect.Array:
				if rv.Len() != len(n.Items) {
					ew.FailMismatch("expected tuple of %d items, got %d", len(n.Items), rv.Len())
					return
				}
				for i, it := range n.Items {
					writeSlotForTypeNode(ew, p, it, rv.Index(i).Interface(), d+1)
				}
			case reflect.Struct:
				if rv.NumField() != len(n.Items) {
					ew.FailMismatch("expected tuple of %d items, got %T", len(n.Items), v)
					return
				}
				for i, it := range n.Items {
					writeSlotForTypeNode(ew, p, it, rv.Field(i).Interface(), d+1)
				}
			default:
				ew.FailMismatch("expected tuple, got %T", v)
			}
		})
	case "enum":
		if n.ID == nil || p == nil || p.lib == nil || int(*n.ID) >= len(p.lib.desc.Types) {
			w.Failf("enum without id")
			return
		}
		rv := reflect.ValueOf(v)
		if !rv.IsValid() || rv.Kind() != reflect.String {
			w.FailMismatch("expected enum %s, got %T", p.lib.desc.Types[*n.ID].QualifiedName, v)
			return
		}
		t := &p.lib.desc.Types[*n.ID]
		s := rv.String()
		for i, variant := range t.Variants {
			if variant == s {
				if n.Variant != nil && *n.Variant != i {
					w.FailMismatch("expected enum variant %s.%s, got %q", t.QualifiedName, t.Variants[*n.Variant], s)
					return
				}
				w.WriteSlotEnum(*n.ID, uint32(i))
				return
			}
		}
		w.FailMismatch("%q is not a variant of enum %s", s, t.QualifiedName)
	case "class":
		writeClassSlotForTypeNode(w, p, n, v, d)
	case "union":
		if v == nil || isTypedNil(v) {
			w.FailMismatch("null is not a member of the union")
			return
		}
		for _, m := range n.Members {
			if m.Kind == "unknown" || m.Kind == "interface" || m.Kind == "erased" {
				continue
			}
			scratch := w.subWriter()
			writeSlotForTypeNode(&scratch, p, m, v, d+1)
			if scratch.err == nil {
				w.B = append(w.B, scratch.B...)
				w.fns = append(w.fns, scratch.fns...)
				w.tokens = append(w.tokens, scratch.tokens...)
				w.pins = append(w.pins, scratch.pins...)
				w.tempIDs = append(w.tempIDs, scratch.tempIDs...)
				return
			}
			scratch.rollback()
		}
		w.Any(p, v, d+1)
	case "unknown", "interface", "erased":
		w.Any(p, v, d)
	case "host_value":
		if hv, ok := v.(baml_go.HostValue); ok {
			if hv == (baml_go.HostValue{}) {
				w.Failf("uninitialized BAML host value")
				return
			}
			w.WriteSlotHostValue(hv, hv)
			return
		}
		w.WriteSlotHostValue(nil, v)
	case "function", "future":
		if h, ok := v.(*Handle); ok {
			w.WriteSlotHandle(h)
			return
		}
		w.FailMismatch("expected %s handle, got %T", n.Kind, v)
	default:
		w.Failf("values of type %s cannot cross natively", n.Kind)
	}
}

func writeLiteralSlot(w *Writer, n *TypeNode, v any) {
	if n.Bigint {
		var text string
		_ = json.Unmarshal(n.Value, &text)
		want, ok := new(big.Int).SetString(text, 10)
		if !ok {
			w.Failf("invalid bigint literal %s", n.Value)
			return
		}
		var got *big.Int
		switch x := v.(type) {
		case *big.Int:
			got = x
		case big.Int:
			got = &x
		default:
			w.FailMismatch("expected bigint literal %s, got %T", text, v)
			return
		}
		if got == nil || got.Cmp(want) != 0 {
			w.FailMismatch("expected bigint literal %s, got %v", text, got)
			return
		}
		w.WriteSlotBigInt(got)
		return
	}
	text := strings.TrimSpace(string(n.Value))
	switch literalSort(n) {
	case 0: // bool
		want := text == "true"
		rv := reflect.ValueOf(v)
		if !rv.IsValid() || rv.Kind() != reflect.Bool || rv.Bool() != want {
			w.FailMismatch("expected bool literal %v, got %v", want, v)
			return
		}
		w.WriteSlotBool(want)
	case 1: // int
		want, err := strconv.ParseInt(text, 10, 64)
		if err != nil {
			w.Failf("invalid int literal %s", n.Value)
			return
		}
		got, ok := toInt64Checked(w, v)
		if !ok {
			if w.err == nil {
				w.FailMismatch("expected int literal %d, got %T", want, v)
			}
			return
		}
		if got != want {
			w.FailMismatch("expected int literal %d, got %d", want, got)
			return
		}
		w.WriteSlotInt(want)
	case 2: // float
		want, err := strconv.ParseFloat(text, 64)
		if err != nil {
			w.Failf("invalid float literal %s", n.Value)
			return
		}
		rv := reflect.ValueOf(v)
		if !rv.IsValid() || (rv.Kind() != reflect.Float32 && rv.Kind() != reflect.Float64) || rv.Float() != want {
			w.FailMismatch("expected float literal %s, got %v", text, v)
			return
		}
		w.WriteSlotFloat(want)
	case 3: // string
		var want string
		if err := json.Unmarshal(n.Value, &want); err != nil {
			w.Failf("invalid string literal %s", n.Value)
			return
		}
		rv := reflect.ValueOf(v)
		if !rv.IsValid() || rv.Kind() != reflect.String || rv.String() != want {
			w.FailMismatch("expected string literal %q, got %v", want, v)
			return
		}
		w.WriteSlotString(want)
	default:
		w.Failf("unsupported literal %s", n.Value)
	}
}

func writeClassSlotForTypeNode(w *Writer, p *Program, n *TypeNode, v any, d int) {
	if n.ID == nil || p == nil || p.lib == nil || int(*n.ID) >= len(p.lib.desc.Types) {
		w.Failf("class without id")
		return
	}
	t := &p.lib.desc.Types[*n.ID]
	if t.Kind == "opaque" {
		if h, ok := v.(*Handle); ok {
			w.WriteSlotHandle(h)
			return
		}
		if im, ok := v.(baml_go.InputMarshaler); ok {
			if owner, ok := baml_go.NativeOpaqueInputOwner(im.BAMLInput()); ok {
				if h, ok := owner.(*Handle); ok {
					w.WriteSlotHandle(h)
					return
				}
			}
		}
		w.FailMismatch("expected %s, got %T", t.QualifiedName, v)
		return
	}
	rv := reflect.ValueOf(v)
	if !rv.IsValid() {
		w.FailMismatch("expected %s, got nil", t.QualifiedName)
		return
	}
	tj, err := json.Marshal(n)
	if err != nil {
		w.Fail(err)
		return
	}
	bigIntPtr := reflect.TypeFor[*big.Int]()
	if rv.Kind() == reflect.Struct && rv.NumField() == len(t.Fields) {
		w.AllocTypedSlot(tj, len(t.Fields), func(ew *Writer) {
			for i, f := range t.Fields {
				if ew.err != nil {
					return
				}
				ft := f.Type
				if len(n.Args) > 0 {
					ft = substituteTypeNode(p, ft, n.Args)
				}
				fv := rv.Field(i)
				if ft != nil && ft.Kind != "optional" && fv.Kind() == reflect.Pointer && fv.Type() != bigIntPtr {
					if fv.IsNil() {
						ew.Failf("required field %s of %s is nil", f.Name, t.QualifiedName)
						return
					}
					fv = fv.Elem()
				}
				writeSlotForTypeNode(ew, p, ft, fv.Interface(), d+1)
			}
		})
		return
	}
	if rv.Kind() == reflect.Map && rv.Type().Key().Kind() == reflect.String {
		w.AllocTypedSlot(tj, len(t.Fields), func(ew *Writer) {
			for _, f := range t.Fields {
				if ew.err != nil {
					return
				}
				ft := f.Type
				if len(n.Args) > 0 {
					ft = substituteTypeNode(p, ft, n.Args)
				}
				mv := rv.MapIndex(reflect.ValueOf(f.Name))
				var fv any
				if mv.IsValid() {
					fv = mv.Interface()
				}
				writeSlotForTypeNode(ew, p, ft, fv, d+1)
			}
		})
		return
	}
	w.FailMismatch("expected %s, got %T", t.QualifiedName, v)
}

func decodeSlotAs[T any](r *Reader, n *TypeNode, d int) T {
	var zero T
	target := reflect.TypeFor[T]()
	rv := decodeSlotReflect(r, n, target, d)
	if r.Err() != nil || !rv.IsValid() {
		return zero
	}
	return rv.Interface().(T)
}

func decodeSlotReflect(r *Reader, n *TypeNode, target reflect.Type, d int) reflect.Value {
	if r.Err() != nil || !r.Enter(d) {
		return reflect.Zero(target)
	}
	if r.PeekSlotTag() == int(SlotNull) {
		r.U8()
		return reflect.Zero(target)
	}
	if target.Kind() == reflect.Interface {
		v := r.ReadSlotMaterialized(d)
		if r.Err() != nil || v == nil {
			return reflect.Zero(target)
		}
		rv := reflect.ValueOf(v)
		if rv.Type().AssignableTo(target) {
			return rv
		}
		r.Failf("cannot assign BAML value %T to Go %s", v, target)
		return reflect.Zero(target)
	}
	bigIntPtr := reflect.TypeFor[*big.Int]()
	if target.Kind() == reflect.Pointer && target != bigIntPtr {
		innerNode := n
		if innerNode != nil && innerNode.Kind == "optional" {
			innerNode = innerNode.Of
		}
		inner := decodeSlotReflect(r, innerNode, target.Elem(), d+1)
		ptr := reflect.New(target.Elem())
		if inner.IsValid() {
			ptr.Elem().Set(inner)
		}
		return ptr
	}
	if c, err := reflectCodec(target, 0); err == nil {
		v := c.decode(r, d)
		if r.Err() != nil || v == nil {
			return reflect.Zero(target)
		}
		return reflect.ValueOf(v)
	}
	v := r.ReadSlotMaterialized(d)
	if r.Err() != nil || v == nil {
		return reflect.Zero(target)
	}
	return convertDecodedValue(r, v, target)
}

func isTypedNil(v any) bool {
	if v == nil {
		return true
	}
	rv := reflect.ValueOf(v)
	return rv.Kind() == reflect.Pointer && rv.IsNil()
}

func unwrapOptionalValue(v any) (any, bool) {
	if v == nil {
		return nil, false
	}
	rv := reflect.ValueOf(v)
	bigIntPtr := reflect.TypeFor[*big.Int]()
	for {
		switch rv.Kind() {
		case reflect.Interface:
			if rv.IsNil() {
				return nil, false
			}
			rv = rv.Elem()
		case reflect.Pointer:
			if rv.IsNil() {
				return nil, false
			}
			if rv.Type() == bigIntPtr {
				return rv.Interface(), true
			}
			rv = rv.Elem()
		default:
			return rv.Interface(), true
		}
	}
}

func toInt64Checked(w *Writer, v any) (int64, bool) {
	rv := reflect.ValueOf(v)
	if !rv.IsValid() {
		return 0, false
	}
	switch rv.Kind() {
	case reflect.Int, reflect.Int8, reflect.Int16, reflect.Int32, reflect.Int64:
		return rv.Int(), true
	case reflect.Uint, reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64, reflect.Uintptr:
		u := rv.Uint()
		if u > math.MaxInt64 {
			w.Failf("the Go %s %d does not fit in a BAML int", rv.Type(), u)
			return 0, false
		}
		return int64(u), true
	default:
		return 0, false
	}
}

func convertDecodedValue(r *Reader, v any, target reflect.Type) reflect.Value {
	rv := reflect.ValueOf(v)
	if rv.Type().AssignableTo(target) {
		return rv
	}
	if x, ok := v.(int64); ok {
		zero := reflect.Zero(target)
		switch target.Kind() {
		case reflect.Int, reflect.Int8, reflect.Int16, reflect.Int32, reflect.Int64:
			if zero.OverflowInt(x) {
				r.Failf("the BAML int %d does not fit in a Go %s", x, target)
				return zero
			}
			out := reflect.New(target).Elem()
			out.SetInt(x)
			return out
		case reflect.Uint, reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64, reflect.Uintptr:
			if x < 0 || zero.OverflowUint(uint64(x)) {
				r.Failf("the BAML int %d does not fit in a Go %s", x, target)
				return zero
			}
			out := reflect.New(target).Elem()
			out.SetUint(uint64(x))
			return out
		}
	}
	if rv.Type().ConvertibleTo(target) {
		if rv.Kind() == target.Kind() || (rv.Kind() == reflect.Float64 && target.Kind() == reflect.Float32) {
			return rv.Convert(target)
		}
	}
	r.Failf("cannot decode BAML value %T into Go %s", v, target)
	return reflect.Zero(target)
}

// CheckDepth fails w when a value is nested deeper than the library takes.
func CheckDepth(w *Writer, d int) bool {
	if d >= MaxDepth {
		w.Failf("value is nested deeper than %d levels", MaxDepth)
		return false
	}
	return true
}
