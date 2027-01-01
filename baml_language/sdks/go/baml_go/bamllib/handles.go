package bamllib

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"reflect"
	"time"

	baml_go "github.com/boundaryml/baml-go"
)

// handleCarrier is implemented by ObjectHandle and all generated class / container handles.
type handleCarrier interface {
	Handle() *Handle
}

// RefHandle is implemented by every live Bridge3 handle (*ObjectHandle,
// *Person, *Box[T], *Named, *Container[T], *ListRef[T], *MapRef[K, V],
// *Tuple2Ref[T0, T1], *TupleRef, *FutureRef[T]).
type RefHandle interface {
	Program() *Program
	Handle() *Handle
}

// IsNilInput reports whether v is either an untyped nil interface or a typed
// nil pointer (e.g., `var t *Team = nil` passed as a union interface).
func IsNilInput(v any) bool {
	if v == nil {
		return true
	}
	rv := reflect.ValueOf(v)
	return rv.Kind() == reflect.Ptr && rv.IsNil()
}

// MakeThrownError wraps a *baml_go.BamlError and typed *Foo handle value in a
// *baml_go.ThrownError[T] for errors.As matching.
func MakeThrownError[T any](bamlErr error, val any) error {
	typed, ok := val.(T)
	if !ok {
		return bamlErr
	}
	be, _ := bamlErr.(*baml_go.BamlError)
	return &baml_go.ThrownError[T]{Baml: be, Value: typed}
}

// ObjectHandle is the common base handle embedded by every generated class and
// container handle.
type ObjectHandle struct {
	prog *Program
	h    *Handle
}

// NewObjectHandle constructs an ObjectHandle for prog and h.
func NewObjectHandle(prog *Program, h *Handle) ObjectHandle {
	return ObjectHandle{prog: prog, h: h}
}

// WrapObjectHandle interns a dynamic *ObjectHandle wrapper for h.
func WrapObjectHandle(prog *Program, h *Handle) *ObjectHandle {
	if h == nil {
		return nil
	}
	return InternWrapper(h, func(h *Handle) *ObjectHandle {
		oh := NewObjectHandle(prog, h)
		return &oh
	})
}

// RealizedType returns the canonical *RealizedTy describing this live BAML
// heap object (cached on the handle after the first lookup).
func (o *ObjectHandle) RealizedType() (*RealizedTy, error) {
	if o == nil || o.h == nil || o.prog == nil || o.prog.lib == nil {
		return nil, staleError("handle_type")
	}
	if rt := o.h.CachedRealizedType(); rt != nil {
		return rt, nil
	}
	if !o.h.pin() {
		return nil, staleError("handle_type")
	}
	defer o.h.unpin()
	raw, err := o.prog.lib.handleTypeRaw(o.h.id)
	if err != nil {
		return nil, err
	}
	rt, err := DecodeRealizedTy(raw)
	if err != nil {
		return nil, err
	}
	rt = rt.Canonicalize()
	o.h.SetRealizedType(rt)
	return rt, nil
}

// BAMLCodec makes *ObjectHandle usable as a dynamic handle codec.
func (*ObjectHandle) BAMLCodec() (*Codec[*ObjectHandle], error) {
	return &Codec[*ObjectHandle]{
		Type:          kind("unknown"),
		RealizedTy:    constRT(RTUnknown()),
		MatchesHandle: func(*Program, *RealizedTy) bool { return true },
		FromHandle: func(r *Reader, h *Handle, actual *RealizedTy) (*ObjectHandle, error) {
			if actual != nil {
				h.SetRealizedType(actual)
			}
			return WrapObjectHandle(r.prog, h), nil
		},
		Encode: func(w *Writer, v *ObjectHandle, _ int) {
			if v == nil {
				w.WriteSlotNull()
				return
			}
			w.WriteSlotHandle(v.Handle())
		},
		Decode: func(r *Reader, _ int) *ObjectHandle {
			if r.PeekSlotTag() == int(SlotNull) {
				r.U8()
				return nil
			}
			h, _ := r.ReadSlotRefHandleTyped(0xFF, nil)
			if r.Err() != nil || h == nil {
				return nil
			}
			return WrapObjectHandle(r.prog, h)
		},
	}, nil
}

func (o *ObjectHandle) Program() *Program {
	if o == nil {
		return nil
	}
	return o.prog
}

func (o *ObjectHandle) Handle() *Handle {
	if o == nil {
		return nil
	}
	return o.h
}

// IsType reports whether this live BAML heap object satisfies typeJSON
// (including interface conformance) via baml_lib_handle_is_type.
func (o *ObjectHandle) IsType(typeJSON []byte) (bool, error) {
	if o == nil || o.h == nil || o.prog == nil || o.prog.lib == nil {
		return false, staleError("handle_is_type")
	}
	if !o.h.pin() {
		return false, staleError("handle_is_type")
	}
	defer o.h.unpin()
	return o.prog.HandleIsType(o.h.id, ^uint32(0), typeJSON)
}

// Downcast attempts to downcast/cast any live Bridge3 handle src to target
// handle type T (e.g. *Dog, *Box[int64], *Labeled, *ListRef[int64]).
//
// For concrete classes and containers, matching is zero-FFI when src's
// RealizedTy is already cached. For interfaces, conformance is checked via
// baml_lib_handle_is_type. Returns (zero, false) if src is nil, released, or
// does not satisfy T.
func Downcast[T any](src RefHandle) (T, bool) {
	var zero T
	if IsNilInput(src) {
		return zero, false
	}
	p := src.Program()
	h := src.Handle()
	if p == nil || h == nil || !h.pin() {
		return zero, false
	}
	defer h.unpin()
	c, err := CodecFor[T]()
	if err != nil || c == nil || c.FromHandle == nil {
		return zero, false
	}
	actual := h.CachedRealizedType()
	if actual == nil && !c.IsInterface {
		if p.lib == nil {
			return zero, false
		}
		raw, err := p.lib.handleTypeRaw(h.id)
		if err != nil {
			return zero, false
		}
		decoded, err := DecodeRealizedTy(raw)
		if err != nil {
			return zero, false
		}
		actual = decoded.Canonicalize()
		h.SetRealizedType(actual)
	}
	if !CodecMatchesHandleID(c, p, h.id, ^uint32(0), actual) {
		return zero, false
	}
	r := &Reader{prog: p}
	out, err := c.FromHandle(r, h, actual)
	if err != nil {
		return zero, false
	}
	return out, true
}

// Equal reports whether o and other point to the same live BAML heap object.
func (o *ObjectHandle) Equal(other *ObjectHandle) bool {
	if o == nil || other == nil {
		return o == other
	}
	if o.h == nil || other.h == nil {
		return o.h == other.h
	}
	return o.h.SameReference(other.h)
}

// Repr returns a cycle-safe debug string for the live BAML object.
func (o *ObjectHandle) Repr(ctx context.Context) (string, error) {
	if o == nil || o.h == nil || o.prog == nil {
		return "", staleError("repr")
	}
	return o.prog.lib.Repr(ctx, o.h)
}

// Release frees the handle immediately instead of waiting for Go GC.
func (o *ObjectHandle) Release() {
	if o != nil && o.h != nil {
		o.h.Release()
	}
}

// Close implements io.Closer by releasing the handle immediately.
func (o *ObjectHandle) Close() error {
	o.Release()
	return nil
}

// WeakRef is a typed non-owning weak reference to a live BAML heap object.
type WeakRef[T any] struct {
	w    *WeakHandle
	wrap func(*Handle) T
}

// NewWeakRef wraps a WeakHandle with a typed promoter function.
func NewWeakRef[T any](w *WeakHandle, wrap func(*Handle) T) *WeakRef[T] {
	return &WeakRef[T]{w: w, wrap: wrap}
}

// Upgrade promotes the weak reference to a live handle, returning (zero, false, nil)
// if the target object has been garbage-collected by BAML.
func (w *WeakRef[T]) Upgrade(ctx context.Context) (T, bool, error) {
	var zero T
	if w == nil || w.w == nil {
		return zero, false, staleError("handle_upgrade")
	}
	h, ok, err := w.w.Upgrade(ctx)
	if err != nil || !ok {
		return zero, false, err
	}
	return w.wrap(h), true, nil
}

func (w *WeakRef[T]) Release() {
	if w != nil && w.w != nil {
		w.w.Release()
	}
}

func (w *WeakRef[T]) Close() error {
	w.Release()
	return nil
}

// ---------------------------------------------------------------- ListRef[T]

// ListOps supplies typed flat-slot operations for *ListRef[T].
type ListOps[T any] struct {
	DecodeElem func(r *Reader) T
	EncodeElem func(w *Writer, v T)
}

// ListRef is a live handle to a BAML list.
// Note: ObjectHandle is held as a named field rather than embedded so Go 1.26's
// compiler does not ICE on recursive defined pointer types like
// `type Nested *bamllib.ListRef[Nested]` (fixed upstream in Go 1.27).
type ListRef[T any] struct {
	obj ObjectHandle
	ops ListOps[T]
}

// WrapListRef interns a *ListRef[T] for h.
func WrapListRef[T any](prog *Program, h *Handle, ops ListOps[T]) *ListRef[T] {
	if h == nil {
		return nil
	}
	return InternWrapper(h, func(h *Handle) *ListRef[T] {
		return &ListRef[T]{obj: NewObjectHandle(prog, h), ops: ops}
	})
}

func (l *ListRef[T]) RealizedType() (*RealizedTy, error) {
	if l == nil {
		return nil, staleError("handle_type")
	}
	return l.obj.RealizedType()
}

func (l *ListRef[T]) Program() *Program {
	if l == nil {
		return nil
	}
	return l.obj.Program()
}

func (l *ListRef[T]) Handle() *Handle {
	if l == nil {
		return nil
	}
	return l.obj.Handle()
}

func (l *ListRef[T]) Repr(ctx context.Context) (string, error) {
	if l == nil {
		return "", staleError("repr")
	}
	return l.obj.Repr(ctx)
}

func (l *ListRef[T]) Release() {
	if l != nil {
		l.obj.Release()
	}
}

func (l *ListRef[T]) Close() error {
	l.Release()
	return nil
}

// isAnyType reports whether T is the empty interface `any`.
func isAnyType[T any]() bool {
	return reflect.TypeFor[T]() == reflect.TypeFor[any]()
}

// jsonAnyCodec returns the `baml.json.json` element codec used exclusively for
// `any` elements inside ListRef, OptionalListRef, MapRef, and OptionalMapRef
// codecs and allocators (leaving global CodecFor[any]() as unknownCodec).
func jsonAnyCodec[T any]() *Codec[T] {
	return &Codec[T]{
		Type:       AliasType("baml.json.json"),
		RealizedTy: constRT(RTJson()),
		Encode: func(w *Writer, v T, d int) {
			w.JSON(w.program(), v, d)
		},
		Decode: func(r *Reader, d int) T {
			v := r.ReadSlotJSON(d)
			if v == nil {
				var zero T
				return zero
			}
			return v.(T)
		},
	}
}

func containerElemCodec[T any]() (*Codec[T], bool, error) {
	if isAnyType[T]() {
		return jsonAnyCodec[T](), true, nil
	}
	c, err := CodecFor[T]()
	return c, false, err
}

func containerElemBAMLType[T any](optional bool) baml_go.BAMLType {
	if isAnyType[T]() {
		return baml_go.TypeAliasBAMLType("baml.json.json")
	}
	et := baml_go.TypeOf[T]()
	if optional {
		return baml_go.OptionalBAMLType(et)
	}
	return et
}

// BAMLCodec makes *ListRef[T] usable as an element of nested containers and
// generic type arguments.
func (*ListRef[T]) BAMLCodec() (*Codec[*ListRef[T]], error) {
	elem, _, err := containerElemCodec[T]()
	if err != nil {
		return nil, err
	}
	ops := ListOps[T]{
		DecodeElem: func(r *Reader) T { return elem.Decode(r, 0) },
		EncodeElem: func(w *Writer, v T) { elem.Encode(w, v, 0) },
	}
	var rtFn func(*Program) (*RealizedTy, error)
	if elem.RealizedTy != nil {
		rtFn = func(p *Program) (*RealizedTy, error) {
			et, err := elem.RealizedTy(p)
			if err != nil {
				return nil, err
			}
			return RTList(et), nil
		}
	}
	return &Codec[*ListRef[T]]{
		Type: func(p *Program) (any, error) {
			of, err := elem.Type(p)
			if err != nil {
				return nil, err
			}
			return map[string]any{"kind": "list", "of": of}, nil
		},
		RealizedTy: rtFn,
		MatchesHandle: func(p *Program, actual *RealizedTy) bool {
			if actual == nil || actual.Kind != RealizedTyList {
				return false
			}
			if rtFn == nil {
				return true
			}
			expected, err := rtFn(p)
			return err == nil && actual.MatchesExpected(expected)
		},
		FromHandle: func(r *Reader, h *Handle, actual *RealizedTy) (*ListRef[T], error) {
			if actual != nil {
				h.SetRealizedType(actual)
			}
			return WrapListRef(r.prog, h, ops), nil
		},
		Encode: func(w *Writer, v *ListRef[T], _ int) {
			if v == nil {
				w.WriteSlotNull()
				return
			}
			w.WriteSlotHandle(v.Handle())
		},
		Decode: func(r *Reader, _ int) *ListRef[T] {
			if r.PeekSlotTag() == int(SlotNull) {
				r.U8()
				return nil
			}
			var expected *RealizedTy
			if rtFn != nil && r.prog != nil {
				if et, err := rtFn(r.prog); err == nil {
					expected = et
				}
			}
			h, _ := r.ReadSlotRefHandleTyped(HandleKindList, expected)
			if r.Err() != nil || h == nil {
				return nil
			}
			return WrapListRef(r.prog, h, ops)
		},
	}, nil
}

// BAMLType makes *ListRef[T] work with baml_go.TypeOf.
func (*ListRef[T]) BAMLType() baml_go.BAMLType {
	return baml_go.ListBAMLType(containerElemBAMLType[T](false))
}

// descAllowsNull reports whether a describe JSON type descriptor accepts null.
func descAllowsNull(desc any) bool {
	dm, ok := desc.(map[string]any)
	if !ok {
		return false
	}
	switch dm["kind"] {
	case "optional", "null", "unknown":
		return true
	case "alias":
		qn, _ := dm["qualified_name"].(string)
		return qn == "baml.json.json"
	case "union":
		members, _ := dm["members"].([]any)
		for _, m := range members {
			if descAllowsNull(m) {
				return true
			}
		}
		return false
	default:
		return false
	}
}

func optionalDesc(desc any) any {
	if dm, ok := desc.(map[string]any); ok && dm["kind"] == "optional" {
		return desc
	}
	return map[string]any{"kind": "optional", "of": desc}
}

// AllocListRef explicitly allocates a live BAML list on the heap containing elems.
// The runtime element type always matches CodecFor[T]() (or `baml.json.json`
// when T is `any`); nil elements are rejected when T's declared codec is
// non-optional (use AllocOptionalListRef for optional elements of nillable
// pointer types such as *Class, *big.Int, or *ListRef).
func AllocListRef[T any](ctx context.Context, prog *Program, elems ...T) (*ListRef[T], error) {
	if err := prog.Ensure(); err != nil {
		return nil, err
	}
	elemCodec, _, err := containerElemCodec[T]()
	if err != nil {
		return nil, err
	}
	elemDesc, err := elemCodec.Type(prog)
	if err != nil {
		return nil, err
	}
	for _, el := range elems {
		if IsNilInput(el) && !descAllowsNull(elemDesc) {
			return nil, fmt.Errorf("AllocListRef[%s]: nil element is not valid for non-optional element type; use AllocOptionalListRef for optional elements", reflect.TypeFor[T]())
		}
	}
	typeJSON, err := json.Marshal(map[string]any{"kind": "list", "of": elemDesc})
	if err != nil {
		return nil, err
	}
	h, err := AllocTypedContainer(ctx, prog, typeJSON, len(elems), func(w *Writer) {
		for _, el := range elems {
			elemCodec.Encode(w, el, 0)
		}
	})
	if err != nil {
		return nil, err
	}
	ops := ListOps[T]{
		DecodeElem: func(r *Reader) T { return elemCodec.Decode(r, 0) },
		EncodeElem: func(w *Writer, v T) { elemCodec.Encode(w, v, 0) },
	}
	return WrapListRef(prog, h, ops), nil
}

// AllocOptionalListRef explicitly allocates a live BAML list whose runtime
// element type is `T?` (wrapping T's descriptor in `optional` unless already
// optional, or `baml.json.json` directly when T is `any`), even when elems is
// empty or contains no nil values.
func AllocOptionalListRef[T any](ctx context.Context, prog *Program, elems ...T) (*OptionalListRef[T], error) {
	if err := prog.Ensure(); err != nil {
		return nil, err
	}
	elemCodec, isJSONAny, err := containerElemCodec[T]()
	if err != nil {
		return nil, err
	}
	elemDesc, err := elemCodec.Type(prog)
	if err != nil {
		return nil, err
	}
	if !isJSONAny {
		elemDesc = optionalDesc(elemDesc)
	}
	typeJSON, err := json.Marshal(map[string]any{"kind": "list", "of": elemDesc})
	if err != nil {
		return nil, err
	}
	h, err := AllocTypedContainer(ctx, prog, typeJSON, len(elems), func(w *Writer) {
		for _, el := range elems {
			elemCodec.Encode(w, el, 0)
		}
	})
	if err != nil {
		return nil, err
	}
	ops := ListOps[T]{
		DecodeElem: func(r *Reader) T { return elemCodec.Decode(r, 0) },
		EncodeElem: func(w *Writer, v T) { elemCodec.Encode(w, v, 0) },
	}
	return WrapOptionalListRef(prog, h, ops), nil
}

func (l *ListRef[T]) encodeElem(ctx context.Context, val T) ([]byte, *Writer, error) {
	w := &Writer{ctx: ctx, lib: l.obj.prog.lib, prog: l.obj.prog}
	l.ops.EncodeElem(w, val)
	if w.Err() != nil {
		err := w.Err()
		w.rollback()
		return nil, nil, err
	}
	return w.B, w, nil
}

func (l *ListRef[T]) Len(ctx context.Context) (int, error) {
	if l == nil || l.obj.h == nil || l.obj.prog == nil {
		return 0, staleError("list_len")
	}
	return l.obj.prog.lib.ListLen(ctx, l.obj.h)
}

func (l *ListRef[T]) Get(ctx context.Context, index int) (T, error) {
	var zero T
	if l == nil || l.obj.h == nil || l.obj.prog == nil {
		return zero, staleError("list_get")
	}
	read := l.obj.prog.lib.hv.beginRead()
	defer l.obj.prog.lib.hv.endRead(read)
	raw, err := l.obj.prog.lib.ListGet(ctx, l.obj.h, index)
	if err != nil {
		return zero, err
	}
	r := Reader{B: raw, ctx: ctx, prog: l.obj.prog}
	r.trackWireHandles(1)
	defer r.releaseUnclaimedWireHandles()
	out := l.ops.DecodeElem(&r)
	if err := r.Done(); err != nil {
		return zero, err
	}
	return out, nil
}

func (l *ListRef[T]) Set(ctx context.Context, index int, val T) error {
	if l == nil || l.obj.h == nil || l.obj.prog == nil {
		return staleError("list_set")
	}
	data, w, err := l.encodeElem(ctx, val)
	if err != nil {
		return err
	}
	err = l.obj.prog.lib.ListSet(ctx, l.obj.h, index, data)
	if err != nil {
		w.rollback()
		return err
	}
	w.commit()
	w.unpinAll()
	return nil
}

func (l *ListRef[T]) Insert(ctx context.Context, index int, val T) error {
	if l == nil || l.obj.h == nil || l.obj.prog == nil {
		return staleError("list_insert")
	}
	data, w, err := l.encodeElem(ctx, val)
	if err != nil {
		return err
	}
	err = l.obj.prog.lib.ListInsert(ctx, l.obj.h, index, data)
	if err != nil {
		w.rollback()
		return err
	}
	w.commit()
	w.unpinAll()
	return nil
}

func (l *ListRef[T]) Push(ctx context.Context, val T) error {
	if l == nil || l.obj.h == nil || l.obj.prog == nil {
		return staleError("list_push")
	}
	data, w, err := l.encodeElem(ctx, val)
	if err != nil {
		return err
	}
	err = l.obj.prog.lib.ListPush(ctx, l.obj.h, data)
	if err != nil {
		w.rollback()
		return err
	}
	w.commit()
	w.unpinAll()
	return nil
}

func (l *ListRef[T]) Pop(ctx context.Context) (T, bool, error) {
	var zero T
	if l == nil || l.obj.h == nil || l.obj.prog == nil {
		return zero, false, staleError("list_pop")
	}
	read := l.obj.prog.lib.hv.beginRead()
	defer l.obj.prog.lib.hv.endRead(read)
	raw, ok, err := l.obj.prog.lib.ListPop(ctx, l.obj.h)
	if err != nil || !ok {
		return zero, false, err
	}
	r := Reader{B: raw, ctx: ctx, prog: l.obj.prog}
	r.trackWireHandles(1)
	defer r.releaseUnclaimedWireHandles()
	out := l.ops.DecodeElem(&r)
	if err := r.Done(); err != nil {
		return zero, false, err
	}
	return out, true, nil
}

func (l *ListRef[T]) Remove(ctx context.Context, index int) (T, error) {
	var zero T
	if l == nil || l.obj.h == nil || l.obj.prog == nil {
		return zero, staleError("list_remove")
	}
	read := l.obj.prog.lib.hv.beginRead()
	defer l.obj.prog.lib.hv.endRead(read)
	raw, err := l.obj.prog.lib.ListRemove(ctx, l.obj.h, index)
	if err != nil {
		return zero, err
	}
	r := Reader{B: raw, ctx: ctx, prog: l.obj.prog}
	r.trackWireHandles(1)
	defer r.releaseUnclaimedWireHandles()
	out := l.ops.DecodeElem(&r)
	if err := r.Done(); err != nil {
		return zero, err
	}
	return out, nil
}

func (l *ListRef[T]) Slice(ctx context.Context, start, end int) ([]T, error) {
	if l == nil || l.obj.h == nil || l.obj.prog == nil {
		return nil, staleError("list_slice")
	}
	read := l.obj.prog.lib.hv.beginRead()
	defer l.obj.prog.lib.hv.endRead(read)
	raw, err := l.obj.prog.lib.ListSlice(ctx, l.obj.h, start, end)
	if err != nil {
		return nil, err
	}
	r := Reader{B: raw, ctx: ctx, prog: l.obj.prog}
	n := r.Len()
	r.trackWireHandles(n)
	defer r.releaseUnclaimedWireHandles()
	out := make([]T, n)
	for i := 0; i < n && r.Err() == nil; i++ {
		out[i] = l.ops.DecodeElem(&r)
	}
	if err := r.Done(); err != nil {
		return nil, err
	}
	return out, nil
}

func (l *ListRef[T]) Clear(ctx context.Context) error {
	if l == nil || l.obj.h == nil || l.obj.prog == nil {
		return staleError("list_clear")
	}
	return l.obj.prog.lib.ListClear(ctx, l.obj.h)
}

func (l *ListRef[T]) Downgrade(ctx context.Context) (*WeakRef[*ListRef[T]], error) {
	if l == nil || l.obj.h == nil || l.obj.prog == nil {
		return nil, staleError("handle_downgrade")
	}
	wh, err := l.obj.prog.lib.Downgrade(ctx, l.obj.h)
	if err != nil {
		return nil, err
	}
	prog, ops := l.obj.prog, l.ops
	return NewWeakRef(wh, func(h *Handle) *ListRef[T] { return WrapListRef(prog, h, ops) }), nil
}

func (l *ListRef[T]) Equal(other *ListRef[T]) bool {
	if l == nil || other == nil {
		return l == other
	}
	return l.obj.Equal(&other.obj)
}

// ---------------------------------------------------------------- OptionalListRef[T]

// OptionalListRef is a live handle to a BAML list with optional element type `T?`.
// Note: ObjectHandle is held as a named field rather than embedded so Go 1.26's
// compiler does not ICE on recursive defined pointer types (fixed upstream in Go 1.27).
type OptionalListRef[T any] struct {
	obj ObjectHandle
	ops ListOps[T]
}

// WrapOptionalListRef interns an *OptionalListRef[T] for h.
func WrapOptionalListRef[T any](prog *Program, h *Handle, ops ListOps[T]) *OptionalListRef[T] {
	if h == nil {
		return nil
	}
	return InternWrapper(h, func(h *Handle) *OptionalListRef[T] {
		return &OptionalListRef[T]{obj: NewObjectHandle(prog, h), ops: ops}
	})
}

func (l *OptionalListRef[T]) RealizedType() (*RealizedTy, error) {
	if l == nil {
		return nil, staleError("handle_type")
	}
	return l.obj.RealizedType()
}

func (l *OptionalListRef[T]) Program() *Program {
	if l == nil {
		return nil
	}
	return l.obj.Program()
}

func (l *OptionalListRef[T]) Handle() *Handle {
	if l == nil {
		return nil
	}
	return l.obj.Handle()
}

func (l *OptionalListRef[T]) Repr(ctx context.Context) (string, error) {
	if l == nil {
		return "", staleError("repr")
	}
	return l.obj.Repr(ctx)
}

func (l *OptionalListRef[T]) Release() {
	if l != nil {
		l.obj.Release()
	}
}

func (l *OptionalListRef[T]) Close() error {
	l.Release()
	return nil
}

// BAMLCodec makes *OptionalListRef[T] usable as an element of nested containers
// and generic type arguments while preserving the optional element type `T?`
// (or `baml.json.json` directly when T is `any`).
func (*OptionalListRef[T]) BAMLCodec() (*Codec[*OptionalListRef[T]], error) {
	elem, isJSONAny, err := containerElemCodec[T]()
	if err != nil {
		return nil, err
	}
	ops := ListOps[T]{
		DecodeElem: func(r *Reader) T { return elem.Decode(r, 0) },
		EncodeElem: func(w *Writer, v T) { elem.Encode(w, v, 0) },
	}
	var rtFn func(*Program) (*RealizedTy, error)
	if elem.RealizedTy != nil {
		rtFn = func(p *Program) (*RealizedTy, error) {
			et, err := elem.RealizedTy(p)
			if err != nil {
				return nil, err
			}
			if isJSONAny {
				return RTList(et), nil
			}
			return RTList(RTOptional(et)), nil
		}
	}
	return &Codec[*OptionalListRef[T]]{
		Type: func(p *Program) (any, error) {
			of, err := elem.Type(p)
			if err != nil {
				return nil, err
			}
			if isJSONAny {
				return map[string]any{"kind": "list", "of": of}, nil
			}
			return map[string]any{"kind": "list", "of": optionalDesc(of)}, nil
		},
		RealizedTy: rtFn,
		MatchesHandle: func(p *Program, actual *RealizedTy) bool {
			if actual == nil || actual.Kind != RealizedTyList {
				return false
			}
			if rtFn == nil {
				return true
			}
			expected, err := rtFn(p)
			return err == nil && actual.MatchesExpected(expected)
		},
		FromHandle: func(r *Reader, h *Handle, actual *RealizedTy) (*OptionalListRef[T], error) {
			if actual != nil {
				h.SetRealizedType(actual)
			}
			return WrapOptionalListRef(r.prog, h, ops), nil
		},
		Encode: func(w *Writer, v *OptionalListRef[T], _ int) {
			if v == nil {
				w.WriteSlotNull()
				return
			}
			w.WriteSlotHandle(v.Handle())
		},
		Decode: func(r *Reader, _ int) *OptionalListRef[T] {
			if r.PeekSlotTag() == int(SlotNull) {
				r.U8()
				return nil
			}
			var expected *RealizedTy
			if rtFn != nil && r.prog != nil {
				if et, err := rtFn(r.prog); err == nil {
					expected = et
				}
			}
			h, _ := r.ReadSlotRefHandleTyped(HandleKindList, expected)
			if r.Err() != nil || h == nil {
				return nil
			}
			return WrapOptionalListRef(r.prog, h, ops)
		},
	}, nil
}

// BAMLType makes *OptionalListRef[T] work with baml_go.TypeOf.
func (*OptionalListRef[T]) BAMLType() baml_go.BAMLType {
	return baml_go.ListBAMLType(containerElemBAMLType[T](true))
}

func (l *OptionalListRef[T]) encodeElem(ctx context.Context, val T) ([]byte, *Writer, error) {
	w := &Writer{ctx: ctx, lib: l.obj.prog.lib, prog: l.obj.prog}
	l.ops.EncodeElem(w, val)
	if w.Err() != nil {
		err := w.Err()
		w.rollback()
		return nil, nil, err
	}
	return w.B, w, nil
}

func (l *OptionalListRef[T]) Len(ctx context.Context) (int, error) {
	if l == nil || l.obj.h == nil || l.obj.prog == nil {
		return 0, staleError("list_len")
	}
	return l.obj.prog.lib.ListLen(ctx, l.obj.h)
}

func (l *OptionalListRef[T]) Get(ctx context.Context, index int) (T, error) {
	var zero T
	if l == nil || l.obj.h == nil || l.obj.prog == nil {
		return zero, staleError("list_get")
	}
	read := l.obj.prog.lib.hv.beginRead()
	defer l.obj.prog.lib.hv.endRead(read)
	raw, err := l.obj.prog.lib.ListGet(ctx, l.obj.h, index)
	if err != nil {
		return zero, err
	}
	r := Reader{B: raw, ctx: ctx, prog: l.obj.prog}
	r.trackWireHandles(1)
	defer r.releaseUnclaimedWireHandles()
	out := l.ops.DecodeElem(&r)
	if err := r.Done(); err != nil {
		return zero, err
	}
	return out, nil
}

func (l *OptionalListRef[T]) Set(ctx context.Context, index int, val T) error {
	if l == nil || l.obj.h == nil || l.obj.prog == nil {
		return staleError("list_set")
	}
	data, w, err := l.encodeElem(ctx, val)
	if err != nil {
		return err
	}
	err = l.obj.prog.lib.ListSet(ctx, l.obj.h, index, data)
	if err != nil {
		w.rollback()
		return err
	}
	w.commit()
	w.unpinAll()
	return nil
}

func (l *OptionalListRef[T]) Insert(ctx context.Context, index int, val T) error {
	if l == nil || l.obj.h == nil || l.obj.prog == nil {
		return staleError("list_insert")
	}
	data, w, err := l.encodeElem(ctx, val)
	if err != nil {
		return err
	}
	err = l.obj.prog.lib.ListInsert(ctx, l.obj.h, index, data)
	if err != nil {
		w.rollback()
		return err
	}
	w.commit()
	w.unpinAll()
	return nil
}

func (l *OptionalListRef[T]) Push(ctx context.Context, val T) error {
	if l == nil || l.obj.h == nil || l.obj.prog == nil {
		return staleError("list_push")
	}
	data, w, err := l.encodeElem(ctx, val)
	if err != nil {
		return err
	}
	err = l.obj.prog.lib.ListPush(ctx, l.obj.h, data)
	if err != nil {
		w.rollback()
		return err
	}
	w.commit()
	w.unpinAll()
	return nil
}

func (l *OptionalListRef[T]) Pop(ctx context.Context) (T, bool, error) {
	var zero T
	if l == nil || l.obj.h == nil || l.obj.prog == nil {
		return zero, false, staleError("list_pop")
	}
	read := l.obj.prog.lib.hv.beginRead()
	defer l.obj.prog.lib.hv.endRead(read)
	raw, ok, err := l.obj.prog.lib.ListPop(ctx, l.obj.h)
	if err != nil || !ok {
		return zero, false, err
	}
	r := Reader{B: raw, ctx: ctx, prog: l.obj.prog}
	r.trackWireHandles(1)
	defer r.releaseUnclaimedWireHandles()
	out := l.ops.DecodeElem(&r)
	if err := r.Done(); err != nil {
		return zero, false, err
	}
	return out, true, nil
}

func (l *OptionalListRef[T]) Remove(ctx context.Context, index int) (T, error) {
	var zero T
	if l == nil || l.obj.h == nil || l.obj.prog == nil {
		return zero, staleError("list_remove")
	}
	read := l.obj.prog.lib.hv.beginRead()
	defer l.obj.prog.lib.hv.endRead(read)
	raw, err := l.obj.prog.lib.ListRemove(ctx, l.obj.h, index)
	if err != nil {
		return zero, err
	}
	r := Reader{B: raw, ctx: ctx, prog: l.obj.prog}
	r.trackWireHandles(1)
	defer r.releaseUnclaimedWireHandles()
	out := l.ops.DecodeElem(&r)
	if err := r.Done(); err != nil {
		return zero, err
	}
	return out, nil
}

func (l *OptionalListRef[T]) Slice(ctx context.Context, start, end int) ([]T, error) {
	if l == nil || l.obj.h == nil || l.obj.prog == nil {
		return nil, staleError("list_slice")
	}
	read := l.obj.prog.lib.hv.beginRead()
	defer l.obj.prog.lib.hv.endRead(read)
	raw, err := l.obj.prog.lib.ListSlice(ctx, l.obj.h, start, end)
	if err != nil {
		return nil, err
	}
	r := Reader{B: raw, ctx: ctx, prog: l.obj.prog}
	n := r.Len()
	r.trackWireHandles(n)
	defer r.releaseUnclaimedWireHandles()
	out := make([]T, n)
	for i := 0; i < n && r.Err() == nil; i++ {
		out[i] = l.ops.DecodeElem(&r)
	}
	if err := r.Done(); err != nil {
		return nil, err
	}
	return out, nil
}

func (l *OptionalListRef[T]) Clear(ctx context.Context) error {
	if l == nil || l.obj.h == nil || l.obj.prog == nil {
		return staleError("list_clear")
	}
	return l.obj.prog.lib.ListClear(ctx, l.obj.h)
}

func (l *OptionalListRef[T]) Downgrade(ctx context.Context) (*WeakRef[*OptionalListRef[T]], error) {
	if l == nil || l.obj.h == nil || l.obj.prog == nil {
		return nil, staleError("handle_downgrade")
	}
	wh, err := l.obj.prog.lib.Downgrade(ctx, l.obj.h)
	if err != nil {
		return nil, err
	}
	prog, ops := l.obj.prog, l.ops
	return NewWeakRef(wh, func(h *Handle) *OptionalListRef[T] { return WrapOptionalListRef(prog, h, ops) }), nil
}

func (l *OptionalListRef[T]) Equal(other *OptionalListRef[T]) bool {
	if l == nil || other == nil {
		return l == other
	}
	return l.obj.Equal(&other.obj)
}

// ---------------------------------------------------------------- MapRef[K, V]

// MapEntry is one (Key, Value) pair returned by MapRef.Entries or passed to AllocMapRef.
type MapEntry[K comparable, V any] struct {
	Key   K
	Value V
}

// MapOps supplies typed flat-slot key/value operations for *MapRef[K, V].
type MapOps[K comparable, V any] struct {
	EncodeKey func(w *Writer, k K)
	DecodeKey func(r *Reader) K
	DecodeVal func(r *Reader) V
	EncodeVal func(w *Writer, v V)
}

// MapRef is a live handle to a BAML map.
// Note: ObjectHandle is held as a named field rather than embedded so Go 1.26's
// compiler does not ICE on recursive defined pointer types like
// `type Tree *bamllib.MapRef[string, Tree]` (fixed upstream in Go 1.27).
type MapRef[K comparable, V any] struct {
	obj ObjectHandle
	ops MapOps[K, V]
}

// WrapMapRef interns a *MapRef[K, V] for h.
func WrapMapRef[K comparable, V any](prog *Program, h *Handle, ops MapOps[K, V]) *MapRef[K, V] {
	if h == nil {
		return nil
	}
	return InternWrapper(h, func(h *Handle) *MapRef[K, V] {
		return &MapRef[K, V]{obj: NewObjectHandle(prog, h), ops: ops}
	})
}

func (m *MapRef[K, V]) RealizedType() (*RealizedTy, error) {
	if m == nil {
		return nil, staleError("handle_type")
	}
	return m.obj.RealizedType()
}

func (m *MapRef[K, V]) Program() *Program {
	if m == nil {
		return nil
	}
	return m.obj.Program()
}

func (m *MapRef[K, V]) Handle() *Handle {
	if m == nil {
		return nil
	}
	return m.obj.Handle()
}

func (m *MapRef[K, V]) Repr(ctx context.Context) (string, error) {
	if m == nil {
		return "", staleError("repr")
	}
	return m.obj.Repr(ctx)
}

func (m *MapRef[K, V]) Release() {
	if m != nil {
		m.obj.Release()
	}
}

func (m *MapRef[K, V]) Close() error {
	m.Release()
	return nil
}

// BAMLCodec makes *MapRef[K, V] usable inside nested containers and generic type arguments.
func (*MapRef[K, V]) BAMLCodec() (*Codec[*MapRef[K, V]], error) {
	kc, err := CodecFor[K]()
	if err != nil {
		return nil, err
	}
	vc, _, err := containerElemCodec[V]()
	if err != nil {
		return nil, err
	}
	ops := MapOps[K, V]{
		EncodeKey: func(w *Writer, k K) { kc.Encode(w, k, 0) },
		DecodeKey: func(r *Reader) K { return kc.Decode(r, 0) },
		DecodeVal: func(r *Reader) V { return vc.Decode(r, 0) },
		EncodeVal: func(w *Writer, v V) { vc.Encode(w, v, 0) },
	}
	var rtFn func(*Program) (*RealizedTy, error)
	if kc.RealizedTy != nil && vc.RealizedTy != nil {
		rtFn = func(p *Program) (*RealizedTy, error) {
			kt, err := kc.RealizedTy(p)
			if err != nil {
				return nil, err
			}
			vt, err := vc.RealizedTy(p)
			if err != nil {
				return nil, err
			}
			return RTMap(kt, vt), nil
		}
	}
	return &Codec[*MapRef[K, V]]{
		Type: func(p *Program) (any, error) {
			kd, err := kc.Type(p)
			if err != nil {
				return nil, err
			}
			vd, err := vc.Type(p)
			if err != nil {
				return nil, err
			}
			return map[string]any{"kind": "map", "key": kd, "value": vd}, nil
		},
		RealizedTy: rtFn,
		MatchesHandle: func(p *Program, actual *RealizedTy) bool {
			if actual == nil || actual.Kind != RealizedTyMap {
				return false
			}
			if rtFn == nil {
				return true
			}
			expected, err := rtFn(p)
			return err == nil && actual.MatchesExpected(expected)
		},
		FromHandle: func(r *Reader, h *Handle, actual *RealizedTy) (*MapRef[K, V], error) {
			if actual != nil {
				h.SetRealizedType(actual)
			}
			return WrapMapRef(r.prog, h, ops), nil
		},
		Encode: func(w *Writer, v *MapRef[K, V], _ int) {
			if v == nil {
				w.WriteSlotNull()
				return
			}
			w.WriteSlotHandle(v.Handle())
		},
		Decode: func(r *Reader, _ int) *MapRef[K, V] {
			if r.PeekSlotTag() == int(SlotNull) {
				r.U8()
				return nil
			}
			var expected *RealizedTy
			if rtFn != nil && r.prog != nil {
				if mt, err := rtFn(r.prog); err == nil {
					expected = mt
				}
			}
			h, _ := r.ReadSlotRefHandleTyped(HandleKindMap, expected)
			if r.Err() != nil || h == nil {
				return nil
			}
			return WrapMapRef(r.prog, h, ops)
		},
	}, nil
}

// BAMLType makes *MapRef[K, V] work with baml_go.TypeOf.
func (*MapRef[K, V]) BAMLType() baml_go.BAMLType {
	return baml_go.MapBAMLType(baml_go.TypeOf[K](), containerElemBAMLType[V](false))
}

// AllocMapRef explicitly allocates a live BAML map on the heap from entries.
func AllocMapRef[K comparable, V any](ctx context.Context, prog *Program, entries ...MapEntry[K, V]) (*MapRef[K, V], error) {
	if err := prog.Ensure(); err != nil {
		return nil, err
	}
	kc, err := CodecFor[K]()
	if err != nil {
		return nil, err
	}
	vc, _, err := containerElemCodec[V]()
	if err != nil {
		return nil, err
	}
	kd, err := kc.Type(prog)
	if err != nil {
		return nil, err
	}
	vd, err := vc.Type(prog)
	if err != nil {
		return nil, err
	}
	for _, e := range entries {
		if IsNilInput(e.Value) && !descAllowsNull(vd) {
			return nil, fmt.Errorf("AllocMapRef[%s, %s]: nil value is not valid for non-optional value type; use AllocOptionalMapRef for optional values", reflect.TypeFor[K](), reflect.TypeFor[V]())
		}
	}
	typeJSON, err := json.Marshal(map[string]any{"kind": "map", "key": kd, "value": vd})
	if err != nil {
		return nil, err
	}
	h, err := AllocTypedContainer(ctx, prog, typeJSON, len(entries), func(w *Writer) {
		for _, e := range entries {
			kc.Encode(w, e.Key, 0)
			vc.Encode(w, e.Value, 0)
		}
	})
	if err != nil {
		return nil, err
	}
	ops := MapOps[K, V]{
		EncodeKey: func(w *Writer, k K) { kc.Encode(w, k, 0) },
		DecodeKey: func(r *Reader) K { return kc.Decode(r, 0) },
		DecodeVal: func(r *Reader) V { return vc.Decode(r, 0) },
		EncodeVal: func(w *Writer, v V) { vc.Encode(w, v, 0) },
	}
	return WrapMapRef(prog, h, ops), nil
}

// AllocMapRefFrom explicitly allocates a live BAML map on the heap from a Go map.
func AllocMapRefFrom[K comparable, V any](ctx context.Context, prog *Program, m map[K]V) (*MapRef[K, V], error) {
	entries := make([]MapEntry[K, V], 0, len(m))
	for k, v := range m {
		entries = append(entries, MapEntry[K, V]{Key: k, Value: v})
	}
	return AllocMapRef(ctx, prog, entries...)
}

// AllocOptionalMapRef explicitly allocates a live BAML map whose runtime value
// type is `V?` (wrapping V's descriptor in `optional` unless already optional,
// or `baml.json.json` directly when V is `any`), even when entries is empty or
// contains no nil values.
func AllocOptionalMapRef[K comparable, V any](ctx context.Context, prog *Program, entries ...MapEntry[K, V]) (*OptionalMapRef[K, V], error) {
	if err := prog.Ensure(); err != nil {
		return nil, err
	}
	kc, err := CodecFor[K]()
	if err != nil {
		return nil, err
	}
	vc, isJSONAny, err := containerElemCodec[V]()
	if err != nil {
		return nil, err
	}
	kd, err := kc.Type(prog)
	if err != nil {
		return nil, err
	}
	vd, err := vc.Type(prog)
	if err != nil {
		return nil, err
	}
	if !isJSONAny {
		vd = optionalDesc(vd)
	}
	typeJSON, err := json.Marshal(map[string]any{"kind": "map", "key": kd, "value": vd})
	if err != nil {
		return nil, err
	}
	h, err := AllocTypedContainer(ctx, prog, typeJSON, len(entries), func(w *Writer) {
		for _, e := range entries {
			kc.Encode(w, e.Key, 0)
			vc.Encode(w, e.Value, 0)
		}
	})
	if err != nil {
		return nil, err
	}
	ops := MapOps[K, V]{
		EncodeKey: func(w *Writer, k K) { kc.Encode(w, k, 0) },
		DecodeKey: func(r *Reader) K { return kc.Decode(r, 0) },
		DecodeVal: func(r *Reader) V { return vc.Decode(r, 0) },
		EncodeVal: func(w *Writer, v V) { vc.Encode(w, v, 0) },
	}
	return WrapOptionalMapRef(prog, h, ops), nil
}

// AllocOptionalMapRefFrom explicitly allocates a live BAML map with optional
// runtime value type `V?` from a Go map.
func AllocOptionalMapRefFrom[K comparable, V any](ctx context.Context, prog *Program, m map[K]V) (*OptionalMapRef[K, V], error) {
	entries := make([]MapEntry[K, V], 0, len(m))
	for k, v := range m {
		entries = append(entries, MapEntry[K, V]{Key: k, Value: v})
	}
	return AllocOptionalMapRef(ctx, prog, entries...)
}

func (m *MapRef[K, V]) encodeKey(ctx context.Context, key K) ([]byte, error) {
	w := &Writer{ctx: ctx, lib: m.obj.prog.lib, prog: m.obj.prog}
	m.ops.EncodeKey(w, key)
	if w.Err() != nil {
		err := w.Err()
		w.rollback()
		return nil, err
	}
	return w.B, nil
}

func (m *MapRef[K, V]) Len(ctx context.Context) (int, error) {
	if m == nil || m.obj.h == nil || m.obj.prog == nil {
		return 0, staleError("map_len")
	}
	return m.obj.prog.lib.MapLen(ctx, m.obj.h)
}

func (m *MapRef[K, V]) Has(ctx context.Context, key K) (bool, error) {
	if m == nil || m.obj.h == nil || m.obj.prog == nil {
		return false, staleError("map_has")
	}
	kb, err := m.encodeKey(ctx, key)
	if err != nil {
		return false, err
	}
	return m.obj.prog.lib.MapHas(ctx, m.obj.h, kb)
}

func (m *MapRef[K, V]) Get(ctx context.Context, key K) (V, bool, error) {
	var zero V
	if m == nil || m.obj.h == nil || m.obj.prog == nil {
		return zero, false, staleError("map_get")
	}
	kb, err := m.encodeKey(ctx, key)
	if err != nil {
		return zero, false, err
	}
	read := m.obj.prog.lib.hv.beginRead()
	defer m.obj.prog.lib.hv.endRead(read)
	raw, ok, err := m.obj.prog.lib.MapGet(ctx, m.obj.h, kb)
	if err != nil || !ok {
		return zero, false, err
	}
	r := Reader{B: raw, ctx: ctx, prog: m.obj.prog}
	r.trackWireHandles(1)
	defer r.releaseUnclaimedWireHandles()
	out := m.ops.DecodeVal(&r)
	if err := r.Done(); err != nil {
		return zero, false, err
	}
	return out, true, nil
}

func (m *MapRef[K, V]) Set(ctx context.Context, key K, val V) error {
	if m == nil || m.obj.h == nil || m.obj.prog == nil {
		return staleError("map_set")
	}
	kb, err := m.encodeKey(ctx, key)
	if err != nil {
		return err
	}
	vw := &Writer{ctx: ctx, lib: m.obj.prog.lib, prog: m.obj.prog}
	m.ops.EncodeVal(vw, val)
	if vw.Err() != nil {
		err := vw.Err()
		vw.rollback()
		return err
	}
	if err := m.obj.prog.lib.MapSet(ctx, m.obj.h, kb, vw.B); err != nil {
		vw.rollback()
		return err
	}
	vw.commit()
	vw.unpinAll()
	return nil
}

func (m *MapRef[K, V]) Delete(ctx context.Context, key K) (V, bool, error) {
	var zero V
	if m == nil || m.obj.h == nil || m.obj.prog == nil {
		return zero, false, staleError("map_delete")
	}
	kb, err := m.encodeKey(ctx, key)
	if err != nil {
		return zero, false, err
	}
	read := m.obj.prog.lib.hv.beginRead()
	defer m.obj.prog.lib.hv.endRead(read)
	raw, ok, err := m.obj.prog.lib.MapDelete(ctx, m.obj.h, kb)
	if err != nil || !ok {
		return zero, false, err
	}
	r := Reader{B: raw, ctx: ctx, prog: m.obj.prog}
	r.trackWireHandles(1)
	defer r.releaseUnclaimedWireHandles()
	out := m.ops.DecodeVal(&r)
	if err := r.Done(); err != nil {
		return zero, false, err
	}
	return out, true, nil
}

func (m *MapRef[K, V]) Keys(ctx context.Context) ([]K, error) {
	if m == nil || m.obj.h == nil || m.obj.prog == nil {
		return nil, staleError("map_keys")
	}
	raw, err := m.obj.prog.lib.MapKeys(ctx, m.obj.h)
	if err != nil {
		return nil, err
	}
	r := Reader{B: raw, ctx: ctx, prog: m.obj.prog}
	n := r.Len()
	r.trackWireHandles(n)
	defer r.releaseUnclaimedWireHandles()
	out := make([]K, n)
	for i := 0; i < n && r.Err() == nil; i++ {
		out[i] = m.ops.DecodeKey(&r)
	}
	if err := r.Done(); err != nil {
		return nil, err
	}
	return out, nil
}

func (m *MapRef[K, V]) Entries(ctx context.Context) ([]MapEntry[K, V], error) {
	if m == nil || m.obj.h == nil || m.obj.prog == nil {
		return nil, staleError("map_entries")
	}
	read := m.obj.prog.lib.hv.beginRead()
	defer m.obj.prog.lib.hv.endRead(read)
	raw, err := m.obj.prog.lib.MapEntries(ctx, m.obj.h)
	if err != nil {
		return nil, err
	}
	r := Reader{B: raw, ctx: ctx, prog: m.obj.prog}
	n := r.Len()
	r.trackWireHandles(2 * n)
	defer r.releaseUnclaimedWireHandles()
	out := make([]MapEntry[K, V], n)
	for i := 0; i < n && r.Err() == nil; i++ {
		k := m.ops.DecodeKey(&r)
		v := m.ops.DecodeVal(&r)
		out[i] = MapEntry[K, V]{Key: k, Value: v}
	}
	if err := r.Done(); err != nil {
		return nil, err
	}
	return out, nil
}

func (m *MapRef[K, V]) Clear(ctx context.Context) error {
	if m == nil || m.obj.h == nil || m.obj.prog == nil {
		return staleError("map_clear")
	}
	return m.obj.prog.lib.MapClear(ctx, m.obj.h)
}

func (m *MapRef[K, V]) Downgrade(ctx context.Context) (*WeakRef[*MapRef[K, V]], error) {
	if m == nil || m.obj.h == nil || m.obj.prog == nil {
		return nil, staleError("handle_downgrade")
	}
	wh, err := m.obj.prog.lib.Downgrade(ctx, m.obj.h)
	if err != nil {
		return nil, err
	}
	prog, ops := m.obj.prog, m.ops
	return NewWeakRef(wh, func(h *Handle) *MapRef[K, V] { return WrapMapRef(prog, h, ops) }), nil
}

func (m *MapRef[K, V]) Equal(other *MapRef[K, V]) bool {
	if m == nil || other == nil {
		return m == other
	}
	return m.obj.Equal(&other.obj)
}

// ---------------------------------------------------------------- OptionalMapRef[K, V]

// OptionalMapRef is a live handle to a BAML map with optional value type `V?`.
// Note: ObjectHandle is held as a named field rather than embedded so Go 1.26's
// compiler does not ICE on recursive defined pointer types (fixed upstream in Go 1.27).
type OptionalMapRef[K comparable, V any] struct {
	obj ObjectHandle
	ops MapOps[K, V]
}

// WrapOptionalMapRef interns an *OptionalMapRef[K, V] for h.
func WrapOptionalMapRef[K comparable, V any](prog *Program, h *Handle, ops MapOps[K, V]) *OptionalMapRef[K, V] {
	if h == nil {
		return nil
	}
	return InternWrapper(h, func(h *Handle) *OptionalMapRef[K, V] {
		return &OptionalMapRef[K, V]{obj: NewObjectHandle(prog, h), ops: ops}
	})
}

func (m *OptionalMapRef[K, V]) RealizedType() (*RealizedTy, error) {
	if m == nil {
		return nil, staleError("handle_type")
	}
	return m.obj.RealizedType()
}

func (m *OptionalMapRef[K, V]) Program() *Program {
	if m == nil {
		return nil
	}
	return m.obj.Program()
}

func (m *OptionalMapRef[K, V]) Handle() *Handle {
	if m == nil {
		return nil
	}
	return m.obj.Handle()
}

func (m *OptionalMapRef[K, V]) Repr(ctx context.Context) (string, error) {
	if m == nil {
		return "", staleError("repr")
	}
	return m.obj.Repr(ctx)
}

func (m *OptionalMapRef[K, V]) Release() {
	if m != nil {
		m.obj.Release()
	}
}

func (m *OptionalMapRef[K, V]) Close() error {
	m.Release()
	return nil
}

// BAMLCodec makes *OptionalMapRef[K, V] usable inside nested containers and
// generic type arguments while preserving the optional value type `V?`
// (or `baml.json.json` directly when V is `any`).
func (*OptionalMapRef[K, V]) BAMLCodec() (*Codec[*OptionalMapRef[K, V]], error) {
	kc, err := CodecFor[K]()
	if err != nil {
		return nil, err
	}
	vc, isJSONAny, err := containerElemCodec[V]()
	if err != nil {
		return nil, err
	}
	ops := MapOps[K, V]{
		EncodeKey: func(w *Writer, k K) { kc.Encode(w, k, 0) },
		DecodeKey: func(r *Reader) K { return kc.Decode(r, 0) },
		DecodeVal: func(r *Reader) V { return vc.Decode(r, 0) },
		EncodeVal: func(w *Writer, v V) { vc.Encode(w, v, 0) },
	}
	var rtFn func(*Program) (*RealizedTy, error)
	if kc.RealizedTy != nil && vc.RealizedTy != nil {
		rtFn = func(p *Program) (*RealizedTy, error) {
			kt, err := kc.RealizedTy(p)
			if err != nil {
				return nil, err
			}
			vt, err := vc.RealizedTy(p)
			if err != nil {
				return nil, err
			}
			if isJSONAny {
				return RTMap(kt, vt), nil
			}
			return RTMap(kt, RTOptional(vt)), nil
		}
	}
	return &Codec[*OptionalMapRef[K, V]]{
		Type: func(p *Program) (any, error) {
			kd, err := kc.Type(p)
			if err != nil {
				return nil, err
			}
			vd, err := vc.Type(p)
			if err != nil {
				return nil, err
			}
			if isJSONAny {
				return map[string]any{"kind": "map", "key": kd, "value": vd}, nil
			}
			return map[string]any{"kind": "map", "key": kd, "value": optionalDesc(vd)}, nil
		},
		RealizedTy: rtFn,
		MatchesHandle: func(p *Program, actual *RealizedTy) bool {
			if actual == nil || actual.Kind != RealizedTyMap {
				return false
			}
			if rtFn == nil {
				return true
			}
			expected, err := rtFn(p)
			return err == nil && actual.MatchesExpected(expected)
		},
		FromHandle: func(r *Reader, h *Handle, actual *RealizedTy) (*OptionalMapRef[K, V], error) {
			if actual != nil {
				h.SetRealizedType(actual)
			}
			return WrapOptionalMapRef(r.prog, h, ops), nil
		},
		Encode: func(w *Writer, v *OptionalMapRef[K, V], _ int) {
			if v == nil {
				w.WriteSlotNull()
				return
			}
			w.WriteSlotHandle(v.Handle())
		},
		Decode: func(r *Reader, _ int) *OptionalMapRef[K, V] {
			if r.PeekSlotTag() == int(SlotNull) {
				r.U8()
				return nil
			}
			var expected *RealizedTy
			if rtFn != nil && r.prog != nil {
				if mt, err := rtFn(r.prog); err == nil {
					expected = mt
				}
			}
			h, _ := r.ReadSlotRefHandleTyped(HandleKindMap, expected)
			if r.Err() != nil || h == nil {
				return nil
			}
			return WrapOptionalMapRef(r.prog, h, ops)
		},
	}, nil
}

// BAMLType makes *OptionalMapRef[K, V] work with baml_go.TypeOf.
func (*OptionalMapRef[K, V]) BAMLType() baml_go.BAMLType {
	return baml_go.MapBAMLType(baml_go.TypeOf[K](), containerElemBAMLType[V](true))
}

func (m *OptionalMapRef[K, V]) encodeKey(ctx context.Context, key K) ([]byte, error) {
	w := &Writer{ctx: ctx, lib: m.obj.prog.lib, prog: m.obj.prog}
	m.ops.EncodeKey(w, key)
	if w.Err() != nil {
		err := w.Err()
		w.rollback()
		return nil, err
	}
	return w.B, nil
}

func (m *OptionalMapRef[K, V]) Len(ctx context.Context) (int, error) {
	if m == nil || m.obj.h == nil || m.obj.prog == nil {
		return 0, staleError("map_len")
	}
	return m.obj.prog.lib.MapLen(ctx, m.obj.h)
}

func (m *OptionalMapRef[K, V]) Has(ctx context.Context, key K) (bool, error) {
	if m == nil || m.obj.h == nil || m.obj.prog == nil {
		return false, staleError("map_has")
	}
	kb, err := m.encodeKey(ctx, key)
	if err != nil {
		return false, err
	}
	return m.obj.prog.lib.MapHas(ctx, m.obj.h, kb)
}

func (m *OptionalMapRef[K, V]) Get(ctx context.Context, key K) (V, bool, error) {
	var zero V
	if m == nil || m.obj.h == nil || m.obj.prog == nil {
		return zero, false, staleError("map_get")
	}
	kb, err := m.encodeKey(ctx, key)
	if err != nil {
		return zero, false, err
	}
	read := m.obj.prog.lib.hv.beginRead()
	defer m.obj.prog.lib.hv.endRead(read)
	raw, ok, err := m.obj.prog.lib.MapGet(ctx, m.obj.h, kb)
	if err != nil || !ok {
		return zero, false, err
	}
	r := Reader{B: raw, ctx: ctx, prog: m.obj.prog}
	r.trackWireHandles(1)
	defer r.releaseUnclaimedWireHandles()
	out := m.ops.DecodeVal(&r)
	if err := r.Done(); err != nil {
		return zero, false, err
	}
	return out, true, nil
}

func (m *OptionalMapRef[K, V]) Set(ctx context.Context, key K, val V) error {
	if m == nil || m.obj.h == nil || m.obj.prog == nil {
		return staleError("map_set")
	}
	kb, err := m.encodeKey(ctx, key)
	if err != nil {
		return err
	}
	vw := &Writer{ctx: ctx, lib: m.obj.prog.lib, prog: m.obj.prog}
	m.ops.EncodeVal(vw, val)
	if vw.Err() != nil {
		err := vw.Err()
		vw.rollback()
		return err
	}
	if err := m.obj.prog.lib.MapSet(ctx, m.obj.h, kb, vw.B); err != nil {
		vw.rollback()
		return err
	}
	vw.commit()
	vw.unpinAll()
	return nil
}

func (m *OptionalMapRef[K, V]) Delete(ctx context.Context, key K) (V, bool, error) {
	var zero V
	if m == nil || m.obj.h == nil || m.obj.prog == nil {
		return zero, false, staleError("map_delete")
	}
	kb, err := m.encodeKey(ctx, key)
	if err != nil {
		return zero, false, err
	}
	read := m.obj.prog.lib.hv.beginRead()
	defer m.obj.prog.lib.hv.endRead(read)
	raw, ok, err := m.obj.prog.lib.MapDelete(ctx, m.obj.h, kb)
	if err != nil || !ok {
		return zero, false, err
	}
	r := Reader{B: raw, ctx: ctx, prog: m.obj.prog}
	r.trackWireHandles(1)
	defer r.releaseUnclaimedWireHandles()
	out := m.ops.DecodeVal(&r)
	if err := r.Done(); err != nil {
		return zero, false, err
	}
	return out, true, nil
}

func (m *OptionalMapRef[K, V]) Keys(ctx context.Context) ([]K, error) {
	if m == nil || m.obj.h == nil || m.obj.prog == nil {
		return nil, staleError("map_keys")
	}
	raw, err := m.obj.prog.lib.MapKeys(ctx, m.obj.h)
	if err != nil {
		return nil, err
	}
	r := Reader{B: raw, ctx: ctx, prog: m.obj.prog}
	n := r.Len()
	r.trackWireHandles(n)
	defer r.releaseUnclaimedWireHandles()
	out := make([]K, n)
	for i := 0; i < n && r.Err() == nil; i++ {
		out[i] = m.ops.DecodeKey(&r)
	}
	if err := r.Done(); err != nil {
		return nil, err
	}
	return out, nil
}

func (m *OptionalMapRef[K, V]) Entries(ctx context.Context) ([]MapEntry[K, V], error) {
	if m == nil || m.obj.h == nil || m.obj.prog == nil {
		return nil, staleError("map_entries")
	}
	read := m.obj.prog.lib.hv.beginRead()
	defer m.obj.prog.lib.hv.endRead(read)
	raw, err := m.obj.prog.lib.MapEntries(ctx, m.obj.h)
	if err != nil {
		return nil, err
	}
	r := Reader{B: raw, ctx: ctx, prog: m.obj.prog}
	n := r.Len()
	r.trackWireHandles(2 * n)
	defer r.releaseUnclaimedWireHandles()
	out := make([]MapEntry[K, V], n)
	for i := 0; i < n && r.Err() == nil; i++ {
		k := m.ops.DecodeKey(&r)
		v := m.ops.DecodeVal(&r)
		out[i] = MapEntry[K, V]{Key: k, Value: v}
	}
	if err := r.Done(); err != nil {
		return nil, err
	}
	return out, nil
}

func (m *OptionalMapRef[K, V]) Clear(ctx context.Context) error {
	if m == nil || m.obj.h == nil || m.obj.prog == nil {
		return staleError("map_clear")
	}
	return m.obj.prog.lib.MapClear(ctx, m.obj.h)
}

func (m *OptionalMapRef[K, V]) Downgrade(ctx context.Context) (*WeakRef[*OptionalMapRef[K, V]], error) {
	if m == nil || m.obj.h == nil || m.obj.prog == nil {
		return nil, staleError("handle_downgrade")
	}
	wh, err := m.obj.prog.lib.Downgrade(ctx, m.obj.h)
	if err != nil {
		return nil, err
	}
	prog, ops := m.obj.prog, m.ops
	return NewWeakRef(wh, func(h *Handle) *OptionalMapRef[K, V] { return WrapOptionalMapRef(prog, h, ops) }), nil
}

func (m *OptionalMapRef[K, V]) Equal(other *OptionalMapRef[K, V]) bool {
	if m == nil || other == nil {
		return m == other
	}
	return m.obj.Equal(&other.obj)
}

// ---------------------------------------------------------------- Tuple2Ref[T0, T1] & TupleRef

// Tuple2Ref is a live handle to a 2-element BAML tuple.
type Tuple2Ref[T0, T1 any] struct {
	obj     ObjectHandle
	decode0 func(*Reader) T0
	decode1 func(*Reader) T1
}

// WrapTuple2Ref interns a *Tuple2Ref[T0, T1] for h.
func WrapTuple2Ref[T0, T1 any](
	prog *Program,
	h *Handle,
	d0 func(*Reader) T0,
	d1 func(*Reader) T1,
) *Tuple2Ref[T0, T1] {
	if h == nil {
		return nil
	}
	return InternWrapper(h, func(h *Handle) *Tuple2Ref[T0, T1] {
		return &Tuple2Ref[T0, T1]{
			obj:     NewObjectHandle(prog, h),
			decode0: d0,
			decode1: d1,
		}
	})
}

func (t *Tuple2Ref[T0, T1]) RealizedType() (*RealizedTy, error) {
	if t == nil {
		return nil, staleError("handle_type")
	}
	return t.obj.RealizedType()
}

func (t *Tuple2Ref[T0, T1]) Program() *Program {
	if t == nil {
		return nil
	}
	return t.obj.Program()
}

func (t *Tuple2Ref[T0, T1]) Handle() *Handle {
	if t == nil {
		return nil
	}
	return t.obj.Handle()
}

func (t *Tuple2Ref[T0, T1]) Repr(ctx context.Context) (string, error) {
	if t == nil {
		return "", staleError("repr")
	}
	return t.obj.Repr(ctx)
}

func (t *Tuple2Ref[T0, T1]) Release() {
	if t != nil {
		t.obj.Release()
	}
}

func (t *Tuple2Ref[T0, T1]) Close() error {
	t.Release()
	return nil
}

// BAMLType makes *Tuple2Ref[T0, T1] work with baml_go.TypeOf.
func (*Tuple2Ref[T0, T1]) BAMLType() baml_go.BAMLType {
	return baml_go.TupleBAMLType(baml_go.TypeOf[T0](), baml_go.TypeOf[T1]())
}

// BAMLCodec makes *Tuple2Ref[T0, T1] usable inside containers and generic type arguments.
func (*Tuple2Ref[T0, T1]) BAMLCodec() (*Codec[*Tuple2Ref[T0, T1]], error) {
	c0, err := CodecFor[T0]()
	if err != nil {
		return nil, err
	}
	c1, err := CodecFor[T1]()
	if err != nil {
		return nil, err
	}
	d0 := func(r *Reader) T0 { return c0.Decode(r, 0) }
	d1 := func(r *Reader) T1 { return c1.Decode(r, 0) }
	var rtFn func(*Program) (*RealizedTy, error)
	if c0.RealizedTy != nil && c1.RealizedTy != nil {
		rtFn = func(p *Program) (*RealizedTy, error) {
			t0, err := c0.RealizedTy(p)
			if err != nil {
				return nil, err
			}
			t1, err := c1.RealizedTy(p)
			if err != nil {
				return nil, err
			}
			return RTTuple(t0, t1), nil
		}
	}
	return &Codec[*Tuple2Ref[T0, T1]]{
		Type: func(p *Program) (any, error) {
			t0, err := c0.Type(p)
			if err != nil {
				return nil, err
			}
			t1, err := c1.Type(p)
			return map[string]any{"kind": "tuple", "items": []any{t0, t1}}, err
		},
		RealizedTy: rtFn,
		MatchesHandle: func(p *Program, actual *RealizedTy) bool {
			if actual == nil || actual.Kind != RealizedTyTuple || len(actual.Elements) != 2 {
				return false
			}
			if rtFn == nil {
				return true
			}
			expected, err := rtFn(p)
			return err == nil && actual.MatchesExpected(expected)
		},
		FromHandle: func(r *Reader, h *Handle, actual *RealizedTy) (*Tuple2Ref[T0, T1], error) {
			if actual != nil {
				h.SetRealizedType(actual)
			}
			return WrapTuple2Ref(r.prog, h, d0, d1), nil
		},
		Encode: func(w *Writer, v *Tuple2Ref[T0, T1], _ int) {
			if v == nil {
				w.WriteSlotNull()
				return
			}
			w.WriteSlotHandle(v.Handle())
		},
		Decode: func(r *Reader, _ int) *Tuple2Ref[T0, T1] {
			if r.PeekSlotTag() == int(SlotNull) {
				r.U8()
				return nil
			}
			var expected *RealizedTy
			if rtFn != nil && r.prog != nil {
				if tt, err := rtFn(r.prog); err == nil {
					expected = tt
				}
			}
			h, _ := r.ReadSlotRefHandleTyped(HandleKindTuple, expected)
			if r.Err() != nil || h == nil {
				return nil
			}
			return WrapTuple2Ref(r.prog, h, d0, d1)
		},
	}, nil
}

// AllocTuple2Ref explicitly allocates a live 2-element BAML tuple on the heap.
func AllocTuple2Ref[T0, T1 any](ctx context.Context, prog *Program, v0 T0, v1 T1) (*Tuple2Ref[T0, T1], error) {
	if err := prog.Ensure(); err != nil {
		return nil, err
	}
	c0, err := CodecFor[T0]()
	if err != nil {
		return nil, err
	}
	c1, err := CodecFor[T1]()
	if err != nil {
		return nil, err
	}
	t0, err := c0.Type(prog)
	if err != nil {
		return nil, err
	}
	t1, err := c1.Type(prog)
	if err != nil {
		return nil, err
	}
	typeJSON, err := json.Marshal(map[string]any{"kind": "tuple", "items": []any{t0, t1}})
	if err != nil {
		return nil, err
	}
	h, err := AllocTypedContainer(ctx, prog, typeJSON, 2, func(w *Writer) {
		c0.Encode(w, v0, 0)
		c1.Encode(w, v1, 0)
	})
	if err != nil {
		return nil, err
	}
	return WrapTuple2Ref(prog, h, func(r *Reader) T0 { return c0.Decode(r, 0) }, func(r *Reader) T1 { return c1.Decode(r, 0) }), nil
}

func (t *Tuple2Ref[T0, T1]) Len(ctx context.Context) (int, error) {
	if t == nil || t.obj.h == nil || t.obj.prog == nil {
		return 0, staleError("tuple_len")
	}
	return t.obj.prog.lib.TupleLen(ctx, t.obj.h)
}

func (t *Tuple2Ref[T0, T1]) Item0(ctx context.Context) (T0, error) {
	var zero T0
	if t == nil || t.obj.h == nil || t.obj.prog == nil {
		return zero, staleError("tuple_get")
	}
	read := t.obj.prog.lib.hv.beginRead()
	defer t.obj.prog.lib.hv.endRead(read)
	raw, err := t.obj.prog.lib.TupleGet(ctx, t.obj.h, 0)
	if err != nil {
		return zero, err
	}
	r := Reader{B: raw, ctx: ctx, prog: t.obj.prog}
	r.trackWireHandles(1)
	defer r.releaseUnclaimedWireHandles()
	out := t.decode0(&r)
	if err := r.Done(); err != nil {
		return zero, err
	}
	return out, nil
}

func (t *Tuple2Ref[T0, T1]) Item1(ctx context.Context) (T1, error) {
	var zero T1
	if t == nil || t.obj.h == nil || t.obj.prog == nil {
		return zero, staleError("tuple_get")
	}
	read := t.obj.prog.lib.hv.beginRead()
	defer t.obj.prog.lib.hv.endRead(read)
	raw, err := t.obj.prog.lib.TupleGet(ctx, t.obj.h, 1)
	if err != nil {
		return zero, err
	}
	r := Reader{B: raw, ctx: ctx, prog: t.obj.prog}
	r.trackWireHandles(1)
	defer r.releaseUnclaimedWireHandles()
	out := t.decode1(&r)
	if err := r.Done(); err != nil {
		return zero, err
	}
	return out, nil
}

func (t *Tuple2Ref[T0, T1]) Downgrade(ctx context.Context) (*WeakRef[*Tuple2Ref[T0, T1]], error) {
	if t == nil || t.obj.h == nil || t.obj.prog == nil {
		return nil, staleError("handle_downgrade")
	}
	wh, err := t.obj.prog.lib.Downgrade(ctx, t.obj.h)
	if err != nil {
		return nil, err
	}
	prog, d0, d1 := t.obj.prog, t.decode0, t.decode1
	return NewWeakRef(wh, func(h *Handle) *Tuple2Ref[T0, T1] { return WrapTuple2Ref(prog, h, d0, d1) }), nil
}

func (t *Tuple2Ref[T0, T1]) Equal(other *Tuple2Ref[T0, T1]) bool {
	if t == nil || other == nil {
		return t == other
	}
	return t.obj.Equal(&other.obj)
}

// TupleRef is a general live handle for arbitrary-arity BAML tuples.
type TupleRef struct {
	obj       ObjectHandle
	decoders  []func(*Reader) any
	itemDescs []any
}

func WrapTupleRef(
	prog *Program,
	h *Handle,
	decoders []func(*Reader) any,
) *TupleRef {
	if h == nil {
		return nil
	}
	return InternWrapper(h, func(h *Handle) *TupleRef {
		return &TupleRef{obj: NewObjectHandle(prog, h), decoders: decoders}
	})
}

// TypeDescriptor returns the describe JSON descriptor
// `{"kind":"tuple","items":[...]}` for this live *TupleRef, derived from its
// canonical RealizedType (falling back to the allocation descriptor if cached).
func (t *TupleRef) TypeDescriptor() (any, error) {
	if t == nil {
		return nil, errors.New("nil *bamllib.TupleRef has no runtime tuple shape")
	}
	rt, err := t.RealizedType()
	if err == nil && rt != nil {
		if rt.Kind != RealizedTyTuple {
			return nil, fmt.Errorf("*bamllib.TupleRef handle has non-tuple realized type %s", rt)
		}
		return rt.DescribeJSON(t.obj.prog)
	}
	if t.itemDescs != nil {
		items := make([]any, len(t.itemDescs))
		copy(items, t.itemDescs)
		return map[string]any{"kind": "tuple", "items": items}, nil
	}
	if err != nil {
		return nil, fmt.Errorf("cannot determine tuple shape for *bamllib.TupleRef: %w", err)
	}
	return nil, errors.New("*bamllib.TupleRef has no known tuple item types")
}

func (t *TupleRef) RealizedType() (*RealizedTy, error) {
	if t == nil {
		return nil, staleError("handle_type")
	}
	return t.obj.RealizedType()
}

func (t *TupleRef) Program() *Program {
	if t == nil {
		return nil
	}
	return t.obj.Program()
}

func (t *TupleRef) Handle() *Handle {
	if t == nil {
		return nil
	}
	return t.obj.Handle()
}

func (t *TupleRef) Repr(ctx context.Context) (string, error) {
	if t == nil {
		return "", staleError("repr")
	}
	return t.obj.Repr(ctx)
}

func (t *TupleRef) Release() {
	if t != nil {
		t.obj.Release()
	}
}

func (t *TupleRef) Close() error {
	t.Release()
	return nil
}

// AllocTupleRef explicitly allocates an arbitrary-arity live BAML tuple on the heap.
func AllocTupleRef(ctx context.Context, prog *Program, elems ...any) (*TupleRef, error) {
	if err := prog.Ensure(); err != nil {
		return nil, err
	}
	itemDescs := make([]any, len(elems))
	itemCodecs := make([]*erased, len(elems))
	decoders := make([]func(*Reader) any, len(elems))
	for i, el := range elems {
		if el == nil {
			itemDescs[i] = map[string]any{"kind": "null"}
			itemCodecs[i] = nullCodec.erase()
			decoders[i] = func(r *Reader) any { r.ReadSlotNull(); return nil }
			continue
		}
		ec, err := reflectCodec(reflect.TypeOf(el), 0)
		if err != nil {
			return nil, err
		}
		var desc any
		if tp, ok := el.(typeDescriptorProvider); ok && !IsNilInput(el) {
			desc, err = tp.TypeDescriptor()
		} else {
			desc, err = ec.typ(prog)
		}
		if err != nil {
			return nil, err
		}
		itemDescs[i] = desc
		itemCodecs[i] = ec
		c := ec
		decoders[i] = func(r *Reader) any { return c.decode(r, 0) }
	}
	typeJSON, err := json.Marshal(map[string]any{"kind": "tuple", "items": itemDescs})
	if err != nil {
		return nil, err
	}
	h, err := AllocTypedContainer(ctx, prog, typeJSON, len(elems), func(w *Writer) {
		for i, el := range elems {
			itemCodecs[i].encode(w, el, 0)
		}
	})
	if err != nil {
		return nil, err
	}
	tr := WrapTupleRef(prog, h, decoders)
	if tr != nil && tr.itemDescs == nil {
		tr.itemDescs = itemDescs
	}
	return tr, nil
}

// BAMLCodec makes *TupleRef usable as a dynamic tuple handle codec.
func (*TupleRef) BAMLCodec() (*Codec[*TupleRef], error) {
	return &Codec[*TupleRef]{
		Type: func(*Program) (any, error) {
			return nil, errors.New("unsupported Go type token *bamllib.TupleRef: arbitrary-arity tuple has no static item types (use *bamllib.Tuple2Ref[T0, T1], TypeArgOfValue with a live *TupleRef, or WithTypeArg)")
		},
		RealizedTy:    constRT(RTUnknown()),
		MatchesHandle: func(_ *Program, actual *RealizedTy) bool { return actual != nil && actual.Kind == RealizedTyTuple },
		FromHandle: func(r *Reader, h *Handle, actual *RealizedTy) (*TupleRef, error) {
			if actual != nil {
				h.SetRealizedType(actual)
			}
			return WrapTupleRef(r.prog, h, nil), nil
		},
		Encode: func(w *Writer, v *TupleRef, _ int) {
			if v == nil {
				w.WriteSlotNull()
				return
			}
			w.WriteSlotHandle(v.Handle())
		},
		Decode: func(r *Reader, _ int) *TupleRef {
			if r.PeekSlotTag() == int(SlotNull) {
				r.U8()
				return nil
			}
			h, _ := r.ReadSlotRefHandleTyped(HandleKindTuple, nil)
			if r.Err() != nil || h == nil {
				return nil
			}
			return WrapTupleRef(r.prog, h, nil)
		},
	}, nil
}

// MatchListHandle deterministically checks whether the handle (hid, rtid) has
// runtime type `List(expectedElem)` via RealizedTy (zero mutation probing).
func MatchListHandle(r *Reader, hid uint64, rtid uint32, expectedElem *RealizedTy) bool {
	actual, ok := r.ResolveHandleType(hid, rtid)
	if !ok {
		return false
	}
	return actual.MatchesExpected(RTList(expectedElem))
}

// MatchMapHandle deterministically checks whether the handle (hid, rtid) has
// runtime type `Map(expectedKey, expectedVal)` via RealizedTy (zero mutation probing).
func MatchMapHandle(r *Reader, hid uint64, rtid uint32, expectedKey, expectedVal *RealizedTy) bool {
	actual, ok := r.ResolveHandleType(hid, rtid)
	if !ok {
		return false
	}
	return actual.MatchesExpected(RTMap(expectedKey, expectedVal))
}

// MatchTupleHandle deterministically checks whether the handle (hid, rtid) has
// runtime type `Tuple(expectedElems...)` via RealizedTy (zero element probing).
func MatchTupleHandle(r *Reader, hid uint64, rtid uint32, expectedElems ...*RealizedTy) bool {
	actual, ok := r.ResolveHandleType(hid, rtid)
	if !ok {
		return false
	}
	return actual.MatchesExpected(RTTuple(expectedElems...))
}

func (t *TupleRef) Len(ctx context.Context) (int, error) {
	if t == nil || t.obj.h == nil || t.obj.prog == nil {
		return 0, staleError("tuple_len")
	}
	return t.obj.prog.lib.TupleLen(ctx, t.obj.h)
}

func (t *TupleRef) Get(ctx context.Context, index int) (any, error) {
	if t == nil || t.obj.h == nil || t.obj.prog == nil {
		return nil, staleError("tuple_get")
	}
	read := t.obj.prog.lib.hv.beginRead()
	defer t.obj.prog.lib.hv.endRead(read)
	raw, err := t.obj.prog.lib.TupleGet(ctx, t.obj.h, index)
	if err != nil {
		return nil, err
	}
	r := Reader{B: raw, ctx: ctx, prog: t.obj.prog}
	r.trackWireHandles(1)
	defer r.releaseUnclaimedWireHandles()
	var out any
	if index >= 0 && index < len(t.decoders) && t.decoders[index] != nil {
		out = t.decoders[index](&r)
	} else {
		out = r.ReadSlotAny(0)
	}
	if err := r.Done(); err != nil {
		return nil, err
	}
	return out, nil
}

func (t *TupleRef) Downgrade(ctx context.Context) (*WeakRef[*TupleRef], error) {
	if t == nil || t.obj.h == nil || t.obj.prog == nil {
		return nil, staleError("handle_downgrade")
	}
	wh, err := t.obj.prog.lib.Downgrade(ctx, t.obj.h)
	if err != nil {
		return nil, err
	}
	prog, decs := t.obj.prog, t.decoders
	return NewWeakRef(wh, func(h *Handle) *TupleRef { return WrapTupleRef(prog, h, decs) }), nil
}

func (t *TupleRef) Equal(other *TupleRef) bool {
	if t == nil || other == nil {
		return t == other
	}
	return t.obj.Equal(&other.obj)
}

// ---------------------------------------------------------------- FutureRef[T]

// FutureRef is a live handle to an in-flight BAML Future<T, E>.
type FutureRef[T any] struct {
	obj        ObjectHandle
	decodeElem func(*Reader) T
}

// WrapFutureRef interns a *FutureRef[T] for h.
func WrapFutureRef[T any](prog *Program, h *Handle, decodeElem func(*Reader) T) *FutureRef[T] {
	if h == nil {
		return nil
	}
	return InternWrapper(h, func(h *Handle) *FutureRef[T] {
		return &FutureRef[T]{obj: NewObjectHandle(prog, h), decodeElem: decodeElem}
	})
}

func (f *FutureRef[T]) RealizedType() (*RealizedTy, error) {
	if f == nil {
		return nil, staleError("handle_type")
	}
	return f.obj.RealizedType()
}

func (f *FutureRef[T]) Program() *Program {
	if f == nil {
		return nil
	}
	return f.obj.Program()
}

func (f *FutureRef[T]) Handle() *Handle {
	if f == nil {
		return nil
	}
	return f.obj.Handle()
}

func (f *FutureRef[T]) Repr(ctx context.Context) (string, error) {
	if f == nil {
		return "", staleError("repr")
	}
	return f.obj.Repr(ctx)
}

func (f *FutureRef[T]) Release() {
	if f != nil {
		f.obj.Release()
	}
}

func (f *FutureRef[T]) Close() error {
	f.Release()
	return nil
}

// BAMLCodec makes *FutureRef[T] usable inside containers and generic type arguments.
func (*FutureRef[T]) BAMLCodec() (*Codec[*FutureRef[T]], error) {
	elem, err := CodecFor[T]()
	if err != nil {
		return nil, err
	}
	dec := func(r *Reader) T { return elem.Decode(r, 0) }
	var rtFn func(*Program) (*RealizedTy, error)
	if elem.RealizedTy != nil {
		rtFn = func(p *Program) (*RealizedTy, error) {
			et, err := elem.RealizedTy(p)
			if err != nil {
				return nil, err
			}
			return RTFuture(et, nil), nil
		}
	}
	return &Codec[*FutureRef[T]]{
		Type: func(p *Program) (any, error) {
			of, err := elem.Type(p)
			if err != nil {
				return nil, err
			}
			return map[string]any{"kind": "future", "of": of}, nil
		},
		RealizedTy: rtFn,
		MatchesHandle: func(p *Program, actual *RealizedTy) bool {
			if actual == nil || actual.Kind != RealizedTyFuture {
				return false
			}
			if rtFn == nil {
				return true
			}
			expected, err := rtFn(p)
			return err == nil && actual.MatchesExpected(expected)
		},
		FromHandle: func(r *Reader, h *Handle, actual *RealizedTy) (*FutureRef[T], error) {
			if actual != nil {
				h.SetRealizedType(actual)
			}
			return WrapFutureRef(r.prog, h, dec), nil
		},
		Encode: func(w *Writer, v *FutureRef[T], _ int) {
			if v == nil {
				w.WriteSlotNull()
				return
			}
			w.WriteSlotHandle(v.Handle())
		},
		Decode: func(r *Reader, _ int) *FutureRef[T] {
			if r.PeekSlotTag() == int(SlotNull) {
				r.U8()
				return nil
			}
			var expected *RealizedTy
			if rtFn != nil && r.prog != nil {
				if ft, err := rtFn(r.prog); err == nil {
					expected = ft
				}
			}
			h, _ := r.ReadSlotRefHandleTyped(HandleKindFuture, expected)
			if r.Err() != nil || h == nil {
				return nil
			}
			return WrapFutureRef(r.prog, h, dec)
		},
	}, nil
}

// Await waits for the future to resolve, returning its T result or an
// error. Respects ctx cancellation and deadline mid-flight.
func (f *FutureRef[T]) Await(ctx context.Context) (T, error) {
	var zero T
	if f == nil || f.obj.h == nil || f.obj.prog == nil {
		return zero, staleError("future_await")
	}
	var timeoutMs uint64
	if deadline, ok := ctx.Deadline(); ok {
		left := time.Until(deadline)
		if left <= 0 {
			return zero, context.DeadlineExceeded
		}
		m := (left + time.Millisecond - 1) / time.Millisecond
		if m < 1 {
			m = 1
		}
		timeoutMs = uint64(m)
	}
	status, data, doneRead, err := f.obj.prog.lib.FutureAwait(ctx, f.obj.h, f.obj.prog, timeoutMs)
	defer doneRead()
	if err != nil {
		return zero, err
	}
	if status != StatusReturned {
		return zero, f.obj.prog.statusError(ctx, status, data)
	}
	r := Reader{B: data, ctx: ctx, prog: f.obj.prog}
	r.trackWireHandles(1)
	defer r.releaseUnclaimedWireHandles()
	out := f.decodeElem(&r)
	if err := r.Done(); err != nil {
		return zero, err
	}
	return out, nil
}

// Cancel requests cancellation of the BAML future.
func (f *FutureRef[T]) Cancel(ctx context.Context) (bool, error) {
	if f == nil || f.obj.h == nil || f.obj.prog == nil {
		return false, staleError("future_cancel")
	}
	return f.obj.prog.lib.FutureCancel(ctx, f.obj.h)
}

func (f *FutureRef[T]) Downgrade(ctx context.Context) (*WeakRef[*FutureRef[T]], error) {
	if f == nil || f.obj.h == nil || f.obj.prog == nil {
		return nil, staleError("handle_downgrade")
	}
	wh, err := f.obj.prog.lib.Downgrade(ctx, f.obj.h)
	if err != nil {
		return nil, err
	}
	prog, dec := f.obj.prog, f.decodeElem
	return NewWeakRef(wh, func(h *Handle) *FutureRef[T] { return WrapFutureRef(prog, h, dec) }), nil
}

func (f *FutureRef[T]) Equal(other *FutureRef[T]) bool {
	if f == nil || other == nil {
		return f == other
	}
	return f.obj.Equal(&other.obj)
}

// ---------------------------------------------------------------- Alloc & Field helpers

// AllocClass explicitly allocates a live non-generic class instance for type
// slot from `u32 fieldCount + fieldCount flat slots`.
func AllocClass(ctx context.Context, prog *Program, slot int, fieldCount int, writeFields func(w *Writer)) (*Handle, error) {
	if err := prog.Ensure(); err != nil {
		return nil, err
	}
	if err := prog.checkTypeSlot(slot); err != nil {
		return nil, err
	}
	w := &Writer{ctx: ctx, lib: prog.lib, prog: prog}
	w.Len(fieldCount)
	writeFields(w)
	if w.Err() != nil {
		err := w.Err()
		w.rollback()
		return nil, err
	}
	h, err := prog.lib.Alloc(ctx, prog.TypeID(slot), w.B)
	if err != nil {
		w.rollback()
		return nil, err
	}
	w.commit()
	w.unpinAll()
	return h, nil
}

// AllocTypedContainer explicitly allocates a live composite heap object (List,
// Map, Tuple, or Generic Class) via baml_lib_alloc_typed from
// `u32 count + body flat slots`.
func AllocTypedContainer(ctx context.Context, prog *Program, typeJSON []byte, count int, writeBody func(w *Writer)) (*Handle, error) {
	if err := prog.Ensure(); err != nil {
		return nil, err
	}
	w := &Writer{ctx: ctx, lib: prog.lib, prog: prog}
	w.Len(count)
	writeBody(w)
	if w.Err() != nil {
		err := w.Err()
		w.rollback()
		return nil, err
	}
	h, err := prog.lib.AllocTyped(ctx, typeJSON, w.B)
	if err != nil {
		w.rollback()
		return nil, err
	}
	w.commit()
	w.unpinAll()
	return h, nil
}

// ReadClassField reads field fieldIdx of class slot from h as one flat slot.
func ReadClassField[T any](ctx context.Context, prog *Program, h *Handle, slot int, fieldIdx uint32, decode func(*Reader) T) (T, error) {
	var zero T
	if prog == nil || h == nil {
		return zero, staleError("field_get")
	}
	if err := prog.checkTypeSlot(slot); err != nil {
		return zero, err
	}
	if prog.lib == nil {
		return zero, staleError("field_get")
	}
	read := prog.lib.hv.beginRead()
	defer prog.lib.hv.endRead(read)
	raw, err := prog.lib.FieldGet(ctx, h, prog.TypeID(slot), fieldIdx)
	if err != nil {
		return zero, err
	}
	r := Reader{B: raw, ctx: ctx, prog: prog}
	r.trackWireHandles(1)
	defer r.releaseUnclaimedWireHandles()
	out := decode(&r)
	if err := r.Done(); err != nil {
		return zero, err
	}
	return out, nil
}

// WriteClassField encodes one flat slot and writes it to field fieldIdx of class slot on h.
func WriteClassField(ctx context.Context, prog *Program, h *Handle, slot int, fieldIdx uint32, encode func(*Writer)) error {
	if prog == nil || h == nil {
		return staleError("field_set")
	}
	if err := prog.checkTypeSlot(slot); err != nil {
		return err
	}
	if prog.lib == nil {
		return staleError("field_set")
	}
	w := &Writer{ctx: ctx, lib: prog.lib, prog: prog}
	encode(w)
	if w.Err() != nil {
		err := w.Err()
		w.rollback()
		return err
	}
	if err := prog.lib.FieldSet(ctx, h, prog.TypeID(slot), fieldIdx, w.B); err != nil {
		w.rollback()
		return err
	}
	w.commit()
	w.unpinAll()
	return nil
}

// DecodeMapStringKey reads a flat SlotString map key.
func DecodeMapStringKey(r *Reader) string { return r.ReadSlotString() }

// EncodeMapStringKey writes a flat SlotString map key.
func EncodeMapStringKey(w *Writer, k string) { w.WriteSlotString(k) }

// UnexpectedRefType formats a type mismatch error for generated wrappers.
func UnexpectedRefType(expected string, got any) error {
	return fmt.Errorf("expected %s, got %T", expected, got)
}
