package bamllib

// Format v7 flat-slot codecs for generic Go functions, generic classes, and
// explicit container constructors (`AllocListRef`, `AllocMapRef`, `AllocTuple2Ref`).
//
// Because Format v7 has ONE unified flat slot format in every position
// (function args, return values, class fields, container elements, callback
// args/returns), each Codec[T] needs only a single Type + Encode + Decode pair!
// Composite heap objects (`*Class`, `*ListRef[T]`, `*MapRef[K, V]`,
// `*Tuple2Ref[T0, T1]`, `*FutureRef[T]`) cross strictly as live handles.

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
	// RealizedTy returns T's canonical *RealizedTy for deterministic handle
	// matching and union dispatch.
	RealizedTy func(p *Program) (*RealizedTy, error)
	// MatchesHandle reports whether a live handle whose runtime type is actual
	// inhabits T.
	MatchesHandle func(p *Program, actual *RealizedTy) bool
	// MatchesHandleID optionally checks a live handle by raw (hid, rtid, actual)
	// (used by interface codecs that check conformance via baml_lib_handle_is_type).
	MatchesHandleID func(p *Program, hid uint64, rtid uint32, actual *RealizedTy) bool
	// IsInterface marks interface handle codecs so union dispatch tries
	// concrete classes/containers before interface arms.
	IsInterface bool
	// FromHandle wraps an already-adopted handle whose runtime type matched T.
	FromHandle func(r *Reader, h *Handle, actual *RealizedTy) (T, error)
	// Encode writes v as one flat Format v7 slot into w.
	Encode func(w *Writer, v T, d int)
	// Decode reads one flat Format v7 slot from r into T.
	Decode func(r *Reader, d int) T
}

// CodecMatchesHandle reports whether c accepts a live handle of runtime type actual.
func CodecMatchesHandle[T any](c *Codec[T], p *Program, actual *RealizedTy) bool {
	if c == nil || actual == nil {
		return false
	}
	if c.MatchesHandle != nil {
		return c.MatchesHandle(p, actual)
	}
	if c.RealizedTy != nil {
		expected, err := c.RealizedTy(p)
		if err == nil && expected != nil {
			return actual.MatchesExpected(expected)
		}
	}
	return false
}

// CodecMatchesHandleID reports whether c accepts live handle (hid, rtid, actual).
func CodecMatchesHandleID[T any](c *Codec[T], p *Program, hid uint64, rtid uint32, actual *RealizedTy) bool {
	if c == nil {
		return false
	}
	if c.MatchesHandleID != nil {
		return c.MatchesHandleID(p, hid, rtid, actual)
	}
	return CodecMatchesHandle(c, p, actual)
}

// RealizedTyOf returns the canonical *RealizedTy for Go type T.
func RealizedTyOf[T any](p *Program) (*RealizedTy, error) {
	c, err := CodecFor[T]()
	if err != nil {
		return nil, err
	}
	if c.RealizedTy == nil {
		return nil, fmt.Errorf("Go type %s has no RealizedTy provider", reflect.TypeFor[T]())
	}
	return c.RealizedTy(p)
}

// MustRealizedTyOf returns the canonical *RealizedTy for Go type T, or RTUnknown on error.
func MustRealizedTyOf[T any](p *Program) *RealizedTy {
	rt, err := RealizedTyOf[T](p)
	if err != nil || rt == nil {
		return RTUnknown()
	}
	return rt
}

// InterfaceRealizedTyFromCodecs builds RTInterface for slot using codec RealizedTy providers.
func InterfaceRealizedTyFromCodecs(p *Program, slot int, args ...func(*Program) (*RealizedTy, error)) (*RealizedTy, error) {
	argRTs := make([]*RealizedTy, len(args))
	for i, fn := range args {
		rt, err := fn(p)
		if err != nil {
			return nil, err
		}
		argRTs[i] = rt
	}
	return p.InterfaceRealizedTy(slot, argRTs...)
}

// ClassRealizedTyFromCodecs builds RTClass for slot using codec RealizedTy providers.
func ClassRealizedTyFromCodecs(p *Program, slot int, args ...func(*Program) (*RealizedTy, error)) (*RealizedTy, error) {
	argRTs := make([]*RealizedTy, len(args))
	for i, fn := range args {
		rt, err := fn(p)
		if err != nil {
			return nil, err
		}
		argRTs[i] = rt
	}
	return p.ClassRealizedTy(slot, argRTs...)
}

// UnionRealizedTyFromCodecs builds RTUnion using codec RealizedTy providers.
func UnionRealizedTyFromCodecs(p *Program, members ...func(*Program) (*RealizedTy, error)) (*RealizedTy, error) {
	list := make([]*RealizedTy, len(members))
	for i, fn := range members {
		rt, err := fn(p)
		if err != nil {
			return nil, err
		}
		list[i] = rt
	}
	return RTUnion(list...), nil
}

// NativeCodec is implemented by generated classes, enums, and unions.
type NativeCodec[T any] interface {
	BAMLCodec() (*Codec[T], error)
}

// TypeOf returns the describe JSON value of codec c.
func (c *Codec[T]) TypeOf(p *Program) (any, error) { return c.Type(p) }

type erased struct {
	typ             func(p *Program) (any, error)
	realizedTy      func(p *Program) (*RealizedTy, error)
	matchesHandle   func(p *Program, actual *RealizedTy) bool
	matchesHandleID func(p *Program, hid uint64, rtid uint32, actual *RealizedTy) bool
	isInterface     bool
	fromHandle      func(r *Reader, h *Handle, actual *RealizedTy) (any, error)
	encode          func(w *Writer, v any, d int)
	decode          func(r *Reader, d int) any
}

func (c *Codec[T]) erase() *erased {
	var fh func(r *Reader, h *Handle, actual *RealizedTy) (any, error)
	if c.FromHandle != nil {
		fh = func(r *Reader, h *Handle, actual *RealizedTy) (any, error) {
			return c.FromHandle(r, h, actual)
		}
	}
	return &erased{
		typ:             c.Type,
		realizedTy:      c.RealizedTy,
		matchesHandle:   c.MatchesHandle,
		matchesHandleID: c.MatchesHandleID,
		isInterface:     c.IsInterface,
		fromHandle:      fh,
		encode:          func(w *Writer, v any, d int) { c.Encode(w, v.(T), d) },
		decode:          func(r *Reader, d int) any { return c.Decode(r, d) },
	}
}

type eraser interface{ erase() *erased }

// ---------------------------------------------------------------- built-ins

func kind(k string) func(*Program) (any, error) {
	return func(*Program) (any, error) { return map[string]any{"kind": k}, nil }
}

func constRT(rt *RealizedTy) func(*Program) (*RealizedTy, error) {
	return func(*Program) (*RealizedTy, error) { return rt, nil }
}

var IntCodec = &Codec[int64]{
	Type:       kind("int"),
	RealizedTy: constRT(RTInt()),
	Encode:     func(w *Writer, v int64, _ int) { w.WriteSlotInt(v) },
	Decode:     func(r *Reader, _ int) int64 { return r.ReadSlotInt() },
}

var FloatCodec = &Codec[float64]{
	Type:       kind("float"),
	RealizedTy: constRT(RTFloat()),
	Encode:     func(w *Writer, v float64, _ int) { w.WriteSlotFloat(v) },
	Decode:     func(r *Reader, _ int) float64 { return r.ReadSlotFloat() },
}

var StringCodec = &Codec[string]{
	Type:       kind("string"),
	RealizedTy: constRT(RTString()),
	Encode:     func(w *Writer, v string, _ int) { w.WriteSlotString(v) },
	Decode:     func(r *Reader, _ int) string { return r.ReadSlotString() },
}

var BoolCodec = &Codec[bool]{
	Type:       kind("bool"),
	RealizedTy: constRT(RTBool()),
	Encode:     func(w *Writer, v bool, _ int) { w.WriteSlotBool(v) },
	Decode:     func(r *Reader, _ int) bool { return r.ReadSlotBool() },
}

var BytesCodec = &Codec[[]byte]{
	Type:       kind("bytes"),
	RealizedTy: constRT(RTUint8Array()),
	Encode:     func(w *Writer, v []byte, _ int) { w.WriteSlotBytes(v) },
	Decode:     func(r *Reader, _ int) []byte { return r.ReadSlotBytes() },
}

var BigintCodec = &Codec[*big.Int]{
	Type:       kind("bigint"),
	RealizedTy: constRT(RTBigint()),
	Encode: func(w *Writer, v *big.Int, _ int) {
		if v == nil {
			w.WriteSlotNull()
			return
		}
		w.WriteSlotBigInt(v)
	},
	Decode: func(r *Reader, _ int) *big.Int {
		if r.PeekSlotTag() == int(SlotNull) {
			r.U8()
			return nil
		}
		return r.ReadSlotBigInt()
	},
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
		Type:       kind("int"),
		RealizedTy: constRT(RTInt()),
		Encode:     func(w *Writer, v T, _ int) { w.WriteSlotInt(to(w, v)) },
		Decode:     func(r *Reader, _ int) T { return from(r, r.ReadSlotInt()) },
	}
}

var float32Codec = &Codec[float32]{
	Type:       kind("float"),
	RealizedTy: constRT(RTFloat()),
	Encode:     func(w *Writer, v float32, _ int) { w.WriteSlotFloat(float64(v)) },
	Decode:     func(r *Reader, _ int) float32 { return float32(r.ReadSlotFloat()) },
}

var unknownCodec = &Codec[any]{
	Type: func(*Program) (any, error) {
		return nil, errors.New("unsupported Go type token interface {}: Go cannot state an interface type as a BAML type argument (state it with WithTypeArg)")
	},
	RealizedTy:    constRT(RTUnknown()),
	MatchesHandle: func(*Program, *RealizedTy) bool { return true },
	FromHandle: func(r *Reader, h *Handle, actual *RealizedTy) (any, error) {
		return r.WrapDynamicHandle(h, 0xFF, ^uint32(0), actual), nil
	},
	Encode: func(w *Writer, v any, d int) { writeUnknown(w, v, d) },
	Decode: func(r *Reader, d int) any { return r.ReadSlotAny(d) },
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

// ---------------------------------------------------------------- optionals

// OptionalOf builds a flat-slot Codec[*E]: nil encodes as SlotNull, non-nil
// encodes as E's flat slot.
func OptionalOf[E any](e *Codec[E]) *Codec[*E] {
	var rtFn func(*Program) (*RealizedTy, error)
	if e.RealizedTy != nil {
		rtFn = func(p *Program) (*RealizedTy, error) {
			inner, err := e.RealizedTy(p)
			if err != nil {
				return nil, err
			}
			return RTOptional(inner), nil
		}
	}
	var fh func(*Reader, *Handle, *RealizedTy) (*E, error)
	if e.FromHandle != nil {
		fh = func(r *Reader, h *Handle, actual *RealizedTy) (*E, error) {
			v, err := e.FromHandle(r, h, actual)
			if err != nil {
				return nil, err
			}
			return &v, nil
		}
	}
	return &Codec[*E]{
		Type: func(p *Program) (any, error) {
			of, err := e.Type(p)
			return map[string]any{"kind": "optional", "of": of}, err
		},
		RealizedTy: rtFn,
		MatchesHandle: func(p *Program, actual *RealizedTy) bool {
			return CodecMatchesHandle(e, p, actual)
		},
		FromHandle: fh,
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

// RegisterCodec registers a flat-slot codec for Go type T (used by generated
// sealed union interfaces so CodecFor[Union], AllocListRef[Union], etc. work).
func RegisterCodec[T any](c *Codec[T]) {
	if c == nil {
		return
	}
	codecs.Store(reflect.TypeFor[T](), c)
}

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
	case *int64:
		c = OptionalOf(IntCodec)
	case *string:
		c = OptionalOf(StringCodec)
	case *float64:
		c = OptionalOf(FloatCodec)
	case *bool:
		c = OptionalOf(BoolCodec)
	}
	if c != nil {
		return c.(*Codec[T]), nil
	}
	e, err := reflectCodec(reflect.TypeFor[T](), 0)
	if err != nil {
		return nil, err
	}
	var fh func(*Reader, *Handle, *RealizedTy) (T, error)
	if e.fromHandle != nil {
		fh = func(r *Reader, h *Handle, actual *RealizedTy) (T, error) {
			v, err := e.fromHandle(r, h, actual)
			if err != nil {
				var zero T
				return zero, err
			}
			return v.(T), nil
		}
	}
	return &Codec[T]{
		Type:            e.typ,
		RealizedTy:      e.realizedTy,
		MatchesHandle:   e.matchesHandle,
		MatchesHandleID: e.matchesHandleID,
		IsInterface:     e.isInterface,
		FromHandle:      fh,
		Encode:          func(w *Writer, v T, d int) { e.encode(w, v, d) },
		Decode:          func(r *Reader, d int) T { return e.decode(r, d).(T) },
	}, nil
}

// AliasType returns a Codec Type callback for a named recursive BAML alias.
func AliasType(qn string) func(*Program) (any, error) {
	return func(*Program) (any, error) {
		return map[string]any{"kind": "alias", "qualified_name": qn}, nil
	}
}

func classTypeByName(qn string) func(*Program) (any, error) {
	return func(p *Program) (any, error) {
		if err := p.Ensure(); err != nil {
			return nil, err
		}
		t, ok := p.lib.desc.typeByName(qn)
		if !ok || t == nil {
			return nil, fmt.Errorf("type %q is not listed by this native library", qn)
		}
		return map[string]any{"kind": "class", "id": t.ID, "qualified_name": t.QualifiedName}, nil
	}
}

func classRealizedTyByName(qn string) func(*Program) (*RealizedTy, error) {
	return func(p *Program) (*RealizedTy, error) {
		if err := p.Ensure(); err != nil {
			return nil, err
		}
		t, ok := p.lib.desc.typeByName(qn)
		if !ok || t == nil {
			return nil, fmt.Errorf("type %q is not listed by this native library", qn)
		}
		return RTClassByID(t.ID, t.QualifiedName), nil
	}
}

var nullCodec = &Codec[baml_go.Null]{
	Type:       kind("null"),
	RealizedTy: constRT(RTNull()),
	Encode:     func(w *Writer, _ baml_go.Null, _ int) { w.WriteSlotNull() },
	Decode:     func(r *Reader, _ int) baml_go.Null { r.ReadSlotNull(); return baml_go.Null{} },
}

var bamlTypeCodec = &Codec[baml_go.BAMLType]{
	Type:       kind("type"),
	RealizedTy: constRT(RTType()),
	Encode:     func(w *Writer, v baml_go.BAMLType, _ int) { w.WriteSlotReflectedType(v) },
	Decode:     func(r *Reader, _ int) baml_go.BAMLType { return r.SDReflectedType() },
}

func writeMediaSlotByName(w *Writer, qn string, url *string, rawBytes []byte, b64, mimeType, fileName *string, err error) {
	if err != nil {
		w.Fail(err)
		return
	}
	p := w.program()
	if p == nil || p.lib == nil {
		w.Failf("media type %q requires a loaded library", qn)
		return
	}
	t, ok := p.lib.desc.typeByName(qn)
	if !ok || t == nil {
		w.Failf("media type %q is not listed by this native library", qn)
		return
	}
	sw := w.subWriter()
	sw.U32(5)
	if url == nil {
		sw.WriteSlotNull()
	} else {
		sw.WriteSlotString(*url)
	}
	if rawBytes == nil {
		sw.WriteSlotNull()
	} else {
		sw.WriteSlotBytes(rawBytes)
	}
	if b64 == nil {
		sw.WriteSlotNull()
	} else {
		sw.WriteSlotString(*b64)
	}
	if mimeType == nil {
		sw.WriteSlotNull()
	} else {
		sw.WriteSlotString(*mimeType)
	}
	if fileName == nil {
		sw.WriteSlotNull()
	} else {
		sw.WriteSlotString(*fileName)
	}
	if sw.err != nil {
		w.Fail(sw.err)
		return
	}
	ctx := w.ctx
	if ctx == nil {
		ctx = context.Background()
	}
	h, aerr := p.lib.Alloc(ctx, t.ID, sw.B)
	if aerr != nil {
		w.Fail(aerr)
		return
	}
	w.WriteSlotHandle(h)
	h.Release()
}

func readMediaHandleByID(r *Reader, h *Handle, typeID uint32) (*string, []byte, *string, *string, *string) {
	if r.err != nil || h == nil {
		return nil, nil, nil, nil, nil
	}
	if r.prog == nil || r.prog.lib == nil {
		r.Failf("media handle decode requires a loaded library")
		return nil, nil, nil, nil, nil
	}
	ctx := r.ctx
	if ctx == nil {
		ctx = context.Background()
	}
	readOptStr := func(idx uint32) *string {
		if r.err != nil {
			return nil
		}
		b, err := r.prog.lib.FieldGet(ctx, h, typeID, idx)
		if err != nil {
			r.Fail(err)
			return nil
		}
		fr := Reader{B: b, ctx: ctx, prog: r.prog}
		if fr.PeekSlotTag() == int(SlotNull) {
			return nil
		}
		s := fr.ReadSlotString()
		if fr.err != nil {
			r.Fail(fr.err)
			return nil
		}
		return &s
	}
	readOptBytes := func(idx uint32) []byte {
		if r.err != nil {
			return nil
		}
		b, err := r.prog.lib.FieldGet(ctx, h, typeID, idx)
		if err != nil {
			r.Fail(err)
			return nil
		}
		fr := Reader{B: b, ctx: ctx, prog: r.prog}
		if fr.PeekSlotTag() == int(SlotNull) {
			return nil
		}
		raw := fr.ReadSlotBytes()
		if fr.err != nil {
			r.Fail(fr.err)
			return nil
		}
		return raw
	}
	return readOptStr(0), readOptBytes(1), readOptStr(2), readOptStr(3), readOptStr(4)
}

func readMediaHandleByName(r *Reader, h *Handle, qn string) (*string, []byte, *string, *string, *string) {
	if r.err != nil || h == nil {
		return nil, nil, nil, nil, nil
	}
	if r.prog == nil || r.prog.lib == nil {
		r.Failf("media type %q requires a loaded library", qn)
		return nil, nil, nil, nil, nil
	}
	t, ok := r.prog.lib.desc.typeByName(qn)
	if !ok || t == nil {
		r.Failf("media type %q is not listed by this native library", qn)
		return nil, nil, nil, nil, nil
	}
	return readMediaHandleByID(r, h, t.ID)
}

func readMediaSlotByName(r *Reader, qn string) (*string, []byte, *string, *string, *string) {
	hid, hkind, _, ok := r.PeekSlotRefHandle()
	if !ok {
		// Fall through to standard error path.
		_ = r.ReadSlotRefHandle(HandleKindInstance, -1)
		return nil, nil, nil, nil, nil
	}
	if hkind != HandleKindInstance {
		_ = r.ReadSlotRefHandle(HandleKindInstance, -1)
		return nil, nil, nil, nil, nil
	}
	r.P += 14 // consume SlotRefHandle (1+8+1+4)
	if r.prog == nil || r.prog.lib == nil {
		r.Failf("media type %q requires a loaded library", qn)
		return nil, nil, nil, nil, nil
	}
	r.claimWireHandle(r.P-14, hid)
	lib := r.prog.lib
	defer lib.releaseRaw(hid)
	t, ok := lib.desc.typeByName(qn)
	if !ok || t == nil {
		r.Failf("media type %q is not listed by this native library", qn)
		return nil, nil, nil, nil, nil
	}
	ctx := r.ctx
	if ctx == nil {
		ctx = context.Background()
	}
	readOptStr := func(idx uint32) *string {
		if r.err != nil {
			return nil
		}
		b, err := lib.fieldGetRaw(ctx, hid, t.ID, idx)
		if err != nil {
			r.Fail(err)
			return nil
		}
		fr := Reader{B: b, ctx: ctx, prog: r.prog}
		if fr.PeekSlotTag() == int(SlotNull) {
			return nil
		}
		s := fr.ReadSlotString()
		if fr.err != nil {
			r.Fail(fr.err)
			return nil
		}
		return &s
	}
	readOptBytes := func(idx uint32) []byte {
		if r.err != nil {
			return nil
		}
		b, err := lib.fieldGetRaw(ctx, hid, t.ID, idx)
		if err != nil {
			r.Fail(err)
			return nil
		}
		fr := Reader{B: b, ctx: ctx, prog: r.prog}
		if fr.PeekSlotTag() == int(SlotNull) {
			return nil
		}
		raw := fr.ReadSlotBytes()
		if fr.err != nil {
			r.Fail(fr.err)
			return nil
		}
		return raw
	}
	return readOptStr(0), readOptBytes(1), readOptStr(2), readOptStr(3), readOptStr(4)
}

var imageCodec = &Codec[baml_go.Image]{
	Type:       classTypeByName("baml.media.Image"),
	RealizedTy: classRealizedTyByName("baml.media.Image"),
	FromHandle: func(r *Reader, h *Handle, _ *RealizedTy) (baml_go.Image, error) {
		url, raw, b64, mime, name := readMediaHandleByName(r, h, "baml.media.Image")
		if r.Err() != nil {
			var zero baml_go.Image
			return zero, r.Err()
		}
		return baml_go.NewImageFromNativeFields(url, raw, b64, mime, name), nil
	},
	Encode: func(w *Writer, v baml_go.Image, _ int) {
		url, raw, b64, mime, name, err := v.NativeFields()
		writeMediaSlotByName(w, "baml.media.Image", url, raw, b64, mime, name, err)
	},
	Decode: func(r *Reader, _ int) baml_go.Image {
		url, raw, b64, mime, name := readMediaSlotByName(r, "baml.media.Image")
		return baml_go.NewImageFromNativeFields(url, raw, b64, mime, name)
	},
}

var audioCodec = &Codec[baml_go.Audio]{
	Type:       classTypeByName("baml.media.Audio"),
	RealizedTy: classRealizedTyByName("baml.media.Audio"),
	FromHandle: func(r *Reader, h *Handle, _ *RealizedTy) (baml_go.Audio, error) {
		url, raw, b64, mime, name := readMediaHandleByName(r, h, "baml.media.Audio")
		if r.Err() != nil {
			var zero baml_go.Audio
			return zero, r.Err()
		}
		return baml_go.NewAudioFromNativeFields(url, raw, b64, mime, name), nil
	},
	Encode: func(w *Writer, v baml_go.Audio, _ int) {
		url, raw, b64, mime, name, err := v.NativeFields()
		writeMediaSlotByName(w, "baml.media.Audio", url, raw, b64, mime, name, err)
	},
	Decode: func(r *Reader, _ int) baml_go.Audio {
		url, raw, b64, mime, name := readMediaSlotByName(r, "baml.media.Audio")
		return baml_go.NewAudioFromNativeFields(url, raw, b64, mime, name)
	},
}

var videoCodec = &Codec[baml_go.Video]{
	Type:       classTypeByName("baml.media.Video"),
	RealizedTy: classRealizedTyByName("baml.media.Video"),
	FromHandle: func(r *Reader, h *Handle, _ *RealizedTy) (baml_go.Video, error) {
		url, raw, b64, mime, name := readMediaHandleByName(r, h, "baml.media.Video")
		if r.Err() != nil {
			var zero baml_go.Video
			return zero, r.Err()
		}
		return baml_go.NewVideoFromNativeFields(url, raw, b64, mime, name), nil
	},
	Encode: func(w *Writer, v baml_go.Video, _ int) {
		url, raw, b64, mime, name, err := v.NativeFields()
		writeMediaSlotByName(w, "baml.media.Video", url, raw, b64, mime, name, err)
	},
	Decode: func(r *Reader, _ int) baml_go.Video {
		url, raw, b64, mime, name := readMediaSlotByName(r, "baml.media.Video")
		return baml_go.NewVideoFromNativeFields(url, raw, b64, mime, name)
	},
}

var pdfCodec = &Codec[baml_go.Pdf]{
	Type:       classTypeByName("baml.media.Pdf"),
	RealizedTy: classRealizedTyByName("baml.media.Pdf"),
	FromHandle: func(r *Reader, h *Handle, _ *RealizedTy) (baml_go.Pdf, error) {
		url, raw, b64, mime, name := readMediaHandleByName(r, h, "baml.media.Pdf")
		if r.Err() != nil {
			var zero baml_go.Pdf
			return zero, r.Err()
		}
		return baml_go.NewPdfFromNativeFields(url, raw, b64, mime, name), nil
	},
	Encode: func(w *Writer, v baml_go.Pdf, _ int) {
		url, raw, b64, mime, name, err := v.NativeFields()
		writeMediaSlotByName(w, "baml.media.Pdf", url, raw, b64, mime, name, err)
	},
	Decode: func(r *Reader, _ int) baml_go.Pdf {
		url, raw, b64, mime, name := readMediaSlotByName(r, "baml.media.Pdf")
		return baml_go.NewPdfFromNativeFields(url, raw, b64, mime, name)
	},
}

type opaqueBAMLInput interface {
	BAMLInput() baml_go.Input
}

type opaqueBAMLDecode interface {
	BAMLDecode(baml_go.Value) (any, error)
}

func opaqueClassCodec(t reflect.Type, qn string) *erased {
	rtFn := classRealizedTyByName(qn)
	return &erased{
		typ:        classTypeByName(qn),
		realizedTy: rtFn,
		matchesHandle: func(p *Program, actual *RealizedTy) bool {
			expected, err := rtFn(p)
			return err == nil && actual.MatchesExpected(expected)
		},
		fromHandle: func(_ *Reader, h *Handle, _ *RealizedTy) (any, error) {
			zero := reflect.Zero(t).Interface()
			dec, ok := zero.(opaqueBAMLDecode)
			if !ok {
				return zero, fmt.Errorf("cannot decode opaque %s: missing BAMLDecode", qn)
			}
			return dec.BAMLDecode(baml_go.NativeOpaqueValue(h))
		},
		encode: func(w *Writer, v any, _ int) {
			if IsNilInput(v) {
				w.WriteSlotNull()
				return
			}
			in, ok := v.(opaqueBAMLInput)
			if !ok {
				w.Failf("cannot encode opaque %s: missing BAMLInput", qn)
				return
			}
			owner, _ := baml_go.NativeOpaqueInputOwner(in.BAMLInput())
			h, _ := owner.(*Handle)
			w.WriteSlotHandle(h)
		},
		decode: func(r *Reader, _ int) any {
			if r.PeekSlotTag() == int(SlotNull) {
				r.U8()
				return reflect.Zero(t).Interface()
			}
			h := r.ReadSlotRefHandle(HandleKindObject, -1)
			if r.err != nil || h == nil {
				return reflect.Zero(t).Interface()
			}
			zero := reflect.Zero(t).Interface()
			dec, ok := zero.(opaqueBAMLDecode)
			if !ok {
				r.Failf("cannot decode opaque %s: missing BAMLDecode", qn)
				return zero
			}
			x, err := dec.BAMLDecode(baml_go.NativeOpaqueValue(h))
			if err != nil {
				r.Fail(err)
				return zero
			}
			return x
		},
	}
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
	switch t {
	case reflect.TypeFor[baml_go.Null]():
		return nullCodec.erase(), nil
	case reflect.TypeFor[baml_go.BAMLType]():
		return bamlTypeCodec.erase(), nil
	case reflect.TypeFor[baml_go.Image]():
		return imageCodec.erase(), nil
	case reflect.TypeFor[baml_go.Audio]():
		return audioCodec.erase(), nil
	case reflect.TypeFor[baml_go.Video]():
		return videoCodec.erase(), nil
	case reflect.TypeFor[baml_go.Pdf]():
		return pdfCodec.erase(), nil
	}
	// Check for BAMLCodec defined directly on t (either a value type like an
	// enum, or a pointer handle type like *Person / *ListRef[T] where t.Elem()
	// does NOT define a value-receiver BAMLCodec). Ignore promoted
	// ObjectHandle.BAMLCodec unless t is *ObjectHandle itself.
	if m, ok := t.MethodByName("BAMLCodec"); ok && m.Type.NumIn() == 1 && m.Type.NumOut() == 2 {
		isDirect := t.Kind() != reflect.Pointer
		if !isDirect {
			_, elemHas := t.Elem().MethodByName("BAMLCodec")
			isDirect = !elemHas
		}
		if isDirect && (t == reflect.TypeFor[*ObjectHandle]() || m.Type.Out(0) != reflect.TypeFor[*Codec[*ObjectHandle]]()) {
			out := m.Func.Call([]reflect.Value{reflect.Zero(t)})
			if err, _ := out[1].Interface().(error); err != nil {
				return nil, err
			}
			if er, ok := out[0].Interface().(eraser); ok {
				return er.erase(), nil
			}
		}
	}
	if t.Kind() == reflect.Struct &&
		t.Implements(reflect.TypeOf((*opaqueBAMLInput)(nil)).Elem()) &&
		t.Implements(reflect.TypeOf((*opaqueBAMLDecode)(nil)).Elem()) {
		if t.Implements(reflect.TypeOf((*baml_go.DynamicClass)(nil)).Elem()) {
			qn := reflect.Zero(t).Interface().(baml_go.DynamicClass).BAMLClassName()
			return opaqueClassCodec(t, qn), nil
		}
		if t.Implements(reflect.TypeOf((*baml_go.DynamicType)(nil)).Elem()) {
			if desc, err := baml_go.NativeTypeDesc(reflect.Zero(t).Interface().(baml_go.DynamicType).BAMLType()); err == nil && desc.Name != "" {
				return opaqueClassCodec(t, desc.Name), nil
			}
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
		return nil, fmt.Errorf("unsupported Go type token %s: use *bamllib.ListRef[T] for BAML lists", t)
	case reflect.Map:
		return nil, fmt.Errorf("unsupported Go type token %s: use *bamllib.MapRef[K, V] for BAML maps", t)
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
		typ:        kind("int"),
		realizedTy: constRT(RTInt()),
		encode:     func(w *Writer, v any, _ int) { w.WriteSlotInt(to(w, v)) },
		decode:     func(r *Reader, _ int) any { return from(r, r.ReadSlotInt()) },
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
		typ:           b.typ,
		realizedTy:    b.realizedTy,
		matchesHandle: b.matchesHandle,
		fromHandle:    b.fromHandle,
		encode:        func(w *Writer, v any, d int) { b.encode(w, to(v), d) },
		decode:        func(r *Reader, d int) any { return from(b.decode(r, d)) },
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
	var rtFn func(*Program) (*RealizedTy, error)
	if e.realizedTy != nil {
		rtFn = func(p *Program) (*RealizedTy, error) {
			inner, err := e.realizedTy(p)
			if err != nil {
				return nil, err
			}
			return RTOptional(inner), nil
		}
	}
	var fh func(*Reader, *Handle, *RealizedTy) (any, error)
	if e.fromHandle != nil {
		fh = func(r *Reader, h *Handle, actual *RealizedTy) (any, error) {
			v, err := e.fromHandle(r, h, actual)
			if err != nil {
				return nil, err
			}
			return wrap(v), nil
		}
	}
	return &erased{
		typ: func(p *Program) (any, error) {
			of, err := e.typ(p)
			return map[string]any{"kind": "optional", "of": of}, err
		},
		realizedTy:    rtFn,
		matchesHandle: e.matchesHandle,
		fromHandle:    fh,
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

func InterfaceType(p *Program, slot int, args ...func(*Program) (any, error)) (any, error) {
	return namedType(p, slot, "interface", args)
}

func InterfaceTypeJSON(p *Program, slot int, args ...func(*Program) (any, error)) ([]byte, error) {
	desc, err := InterfaceType(p, slot, args...)
	if err != nil {
		return nil, err
	}
	return json.Marshal(desc)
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

// TupleType is the type of a tuple of items, as `describe` writes it.
func TupleType(p *Program, items ...func(*Program) (any, error)) (any, error) {
	list := make([]any, len(items))
	for i, item := range items {
		v, err := item(p)
		if err != nil {
			return nil, err
		}
		list[i] = v
	}
	return map[string]any{"kind": "tuple", "items": list}, nil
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

// ---------------------------------------------------------------- generic unions (flat slots!)

// UnionArm is one arm of a union whose arms include a type parameter (`T | string`).
type UnionArm struct {
	t               reflect.Type
	err             error
	typ             func(*Program) (any, error)
	realizedTy      func(*Program) (*RealizedTy, error)
	matchesHandle   func(p *Program, actual *RealizedTy) bool
	matchesHandleID func(p *Program, hid uint64, rtid uint32, actual *RealizedTy) bool
	isInterface     bool
	fromHandle      func(r *Reader, h *Handle, actual *RealizedTy) (any, error)
	isCatchAll      bool
	is              func(v any) bool
	encode          func(w *Writer, v any, d int)
	decode          func(r *Reader, d int) any
	none            any
}

// Arm builds a UnionArm for codec c.
func Arm[T any](c *Codec[T]) UnionArm {
	var zero T
	var fh func(*Reader, *Handle, *RealizedTy) (any, error)
	if c.FromHandle != nil {
		fh = func(r *Reader, h *Handle, actual *RealizedTy) (any, error) {
			return c.FromHandle(r, h, actual)
		}
	}
	isCatchAll := any(c) == any(unknownCodec)
	return UnionArm{
		t:             reflect.TypeFor[T](),
		typ:           c.Type,
		realizedTy:    c.RealizedTy,
		matchesHandle: func(p *Program, actual *RealizedTy) bool { return CodecMatchesHandle(c, p, actual) },
		matchesHandleID: func(p *Program, hid uint64, rtid uint32, actual *RealizedTy) bool {
			return CodecMatchesHandleID(c, p, hid, rtid, actual)
		},
		isInterface: c.IsInterface,
		fromHandle:  fh,
		isCatchAll:  isCatchAll,
		is:          func(v any) bool { _, ok := v.(T); return ok },
		encode:      func(w *Writer, v any, d int) { c.Encode(w, v.(T), d) },
		decode:      func(r *Reader, d int) any { return c.Decode(r, d) },
		none:        zero,
	}
}

func typeNodeAcceptsExactInt(n *TypeNode) bool {
	if n == nil {
		return false
	}
	switch n.Kind {
	case "int":
		return true
	case "literal":
		return !n.Bigint && literalSort(n) == 1
	case "optional":
		return typeNodeAcceptsExactInt(n.Of)
	case "union":
		for _, m := range n.Members {
			if typeNodeAcceptsExactInt(m) {
				return true
			}
		}
		return false
	default:
		return false
	}
}

// UnionOf builds a flat-slot Codec[any] for a union whose arms include a type
// parameter. For SlotRefHandle it peeks (hid, kind, rtid), resolves actual
// RealizedTy ONCE, matches deterministically against arms (specific first,
// catch-all last), and adopts hid ONCE with zero rewind or speculative adoption.
func UnionOf(p *Program, nullable bool, arms ...UnionArm) (*Codec[any], error) {
	arms = append([]UnionArm(nil), arms...)
	var none any
	var memberList []any
	exactInt := make([]bool, len(arms))
	for i, a := range arms {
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
		exactInt[i] = typeNodeAcceptsExactInt(n)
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
	findHandleArm := func(prog *Program, hid uint64, rtid uint32, actual *RealizedTy) (UnionArm, bool) {
		// Tier 0: concrete non-interface, non-catch-all arms.
		for _, a := range arms {
			if a.isCatchAll || a.isInterface || a.fromHandle == nil || a.matchesHandle == nil {
				continue
			}
			if a.matchesHandle(prog, actual) {
				return a, true
			}
		}
		// Tier 1: interface arms (check runtime conformance via HandleIsType).
		for _, a := range arms {
			if a.isCatchAll || !a.isInterface || a.fromHandle == nil {
				continue
			}
			if hid != 0 && a.matchesHandleID != nil {
				if a.matchesHandleID(prog, hid, rtid, actual) {
					return a, true
				}
			} else if a.matchesHandle != nil && a.matchesHandle(prog, actual) {
				return a, true
			}
		}
		// Tier 2: catch-all arms (unknown / any).
		for _, a := range arms {
			if !a.isCatchAll || a.fromHandle == nil || a.matchesHandle == nil {
				continue
			}
			if a.matchesHandle(prog, actual) {
				return a, true
			}
		}
		return UnionArm{}, false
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
		RealizedTy: func(p *Program) (*RealizedTy, error) {
			var members []*RealizedTy
			for _, a := range arms {
				if a.realizedTy == nil {
					return RTUnknown(), nil
				}
				rt, err := a.realizedTy(p)
				if err != nil {
					return nil, err
				}
				members = append(members, rt)
			}
			if nullable {
				members = append(members, RTNull())
			}
			return RTUnion(members...), nil
		},
		MatchesHandle: func(p *Program, actual *RealizedTy) bool {
			_, ok := findHandleArm(p, 0, ^uint32(0), actual)
			return ok
		},
		MatchesHandleID: func(p *Program, hid uint64, rtid uint32, actual *RealizedTy) bool {
			_, ok := findHandleArm(p, hid, rtid, actual)
			return ok
		},
		FromHandle: func(r *Reader, h *Handle, actual *RealizedTy) (any, error) {
			var hid uint64
			if h != nil {
				hid = h.ID()
			}
			a, ok := findHandleArm(r.prog, hid, ^uint32(0), actual)
			if !ok {
				return nil, fmt.Errorf("handle of type %s did not match any arm of the union", actual)
			}
			return a.fromHandle(r, h, actual)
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
			switch r.PeekSlotTag() {
			case int(SlotNull):
				if nullable {
					r.U8()
					return none
				}
				r.Failf("null is not a member of the union")
				return nil
			case int(SlotRefHandle):
				hid, _, rtid, ok := r.PeekSlotRefHandle()
				if !ok {
					r.Failf("invalid SlotRefHandle in union")
					return nil
				}
				actual, rok := r.ResolveHandleType(hid, rtid)
				if !rok {
					r.Failf("failed to resolve runtime type for handle (rtid %d)", rtid)
					return nil
				}
				a, matched := findHandleArm(r.prog, hid, rtid, actual)
				if !matched {
					r.Failf("handle of type %s did not match any arm of the union", actual)
					return nil
				}
				r.P += 14
				h := r.AdoptHandle(hid)
				if r.Err() != nil || h == nil {
					return nil
				}
				h.SetRealizedType(actual)
				val, err := a.fromHandle(r, h, actual)
				if err != nil {
					r.Fail(err)
					return nil
				}
				return val
			}
			tag := r.PeekSlotTag()
			if tag == int(SlotInt) {
				// Prefer exact integer arms before widening arms (such as
				// float64, which widens SlotInt with precision loss > 2^53).
				for i, a := range arms {
					if a.isCatchAll || !exactInt[i] {
						continue
					}
					mark := r.Mark()
					val := a.decode(r, d+1)
					if r.Err() == nil {
						return val
					}
					r.Reset(mark)
				}
			}
			for i, a := range arms {
				if a.isCatchAll || (tag == int(SlotInt) && exactInt[i]) {
					continue
				}
				mark := r.Mark()
				val := a.decode(r, d+1)
				if r.Err() == nil {
					return val
				}
				r.Reset(mark)
			}
			for _, a := range arms {
				if !a.isCatchAll {
					continue
				}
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

// typeDescriptorProvider is implemented by live dynamic handles whose runtime
// shape is known only on the instance (such as *TupleRef).
type typeDescriptorProvider interface {
	TypeDescriptor() (any, error)
}

func TypeArgOf[T any](p *Program) (any, error) {
	c, err := CodecFor[T]()
	if err != nil {
		return nil, err
	}
	return c.Type(p)
}

// TypeArgOfValue returns the describe JSON type descriptor for T, using a live
// handle's runtime TypeDescriptor (such as *TupleRef) when present.
func TypeArgOfValue[T any](p *Program, v T) (any, error) {
	if tp, ok := any(v).(typeDescriptorProvider); ok && !IsNilInput(v) {
		return tp.TypeDescriptor()
	}
	return TypeArgOf[T](p)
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
			desc, _ := baml_go.NativeTypeDesc(stated[name])
			key.stated += name + "=" + desc.CacheKey() + ";"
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
				desc, err := baml_go.NativeTypeDesc(t)
				if err != nil {
					return nil, err
				}
				return p.typeArgJSON(desc)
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

func EncodeList[E any](w *Writer, v *ListRef[E], d int) {
	Encode(w, v, d)
}

func DecodeList[E any](r *Reader, d int) *ListRef[E] {
	return Decode[*ListRef[E]](r, d)
}

func EncodeMap[K comparable, V any](w *Writer, m *MapRef[K, V], d int) {
	Encode(w, m, d)
}

func DecodeMap[K comparable, V any](r *Reader, d int) *MapRef[K, V] {
	return Decode[*MapRef[K, V]](r, d)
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
	case "type":
		t, ok := v.(baml_go.BAMLType)
		if !ok {
			w.FailMismatch("expected BAMLType, got %T", v)
			return
		}
		w.WriteSlotReflectedType(t)
	case "literal":
		writeLiteralSlot(w, n, v)
	case "optional":
		inner, present := unwrapOptionalValue(v)
		if !present {
			w.WriteSlotNull()
			return
		}
		writeSlotForTypeNode(w, p, n.Of, inner, d+1)
	case "list", "map", "tuple", "function", "future":
		if h, ok := v.(*Handle); ok {
			w.WriteSlotHandle(h)
			return
		}
		if hc, ok := v.(handleCarrier); ok && !IsNilInput(hc) {
			w.WriteSlotHandle(hc.Handle())
			return
		}
		w.FailMismatch("expected %s handle, got %T", n.Kind, v)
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
	if h, ok := v.(*Handle); ok {
		w.WriteSlotHandle(h)
		return
	}
	if hc, ok := v.(handleCarrier); ok && !IsNilInput(hc) {
		w.WriteSlotHandle(hc.Handle())
		return
	}
	if t.Kind == "opaque" {
		if im, ok := v.(baml_go.InputMarshaler); ok {
			if owner, ok := baml_go.NativeOpaqueInputOwner(im.BAMLInput()); ok {
				if h, ok := owner.(*Handle); ok {
					w.WriteSlotHandle(h)
					return
				}
			}
		}
	}
	w.FailMismatch("expected %s handle, got %T", t.QualifiedName, v)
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
		if c, err := reflectCodec(target, 0); err == nil {
			v := c.decode(r, d)
			if r.Err() != nil || v == nil {
				return reflect.Zero(target)
			}
			return reflect.ValueOf(v)
		}
		v := r.ReadSlotAny(d)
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
	if c, err := reflectCodec(target, 0); err == nil {
		v := c.decode(r, d)
		if r.Err() != nil || v == nil {
			return reflect.Zero(target)
		}
		return reflect.ValueOf(v)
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
	v := r.ReadSlotAny(d)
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
	if hc, ok := v.(handleCarrier); ok {
		if IsNilInput(hc) {
			return nil, false
		}
		return hc, true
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
