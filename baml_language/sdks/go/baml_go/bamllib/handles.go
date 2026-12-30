package bamllib

import (
	"context"
	"fmt"
	"math/big"
	"strings"
	"time"

	baml_go "github.com/boundaryml/baml-go"
)

// MakeThrownError wraps a *baml_go.BamlError and typed *FooRef value in a
// *baml_go.ThrownError[T] for errors.As matching (Decision 8).
func MakeThrownError[T any](bamlErr error, val any) error {
	typed, ok := val.(T)
	if !ok {
		return bamlErr
	}
	be, _ := bamlErr.(*baml_go.BamlError)
	return &baml_go.ThrownError[T]{Baml: be, Value: typed}
}

// ObjectHandle is the common base handle embedded by every generated *FooRef.
type ObjectHandle struct {
	prog *Program
	h    *Handle
}

// NewObjectHandle constructs an ObjectHandle for prog and h.
func NewObjectHandle(prog *Program, h *Handle) ObjectHandle {
	return ObjectHandle{prog: prog, h: h}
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

// ---------------------------------------------------------------- StringRef & StringInput

// StringInput accepts either a native Go string (via Str("...")) or a live *StringRef.
type StringInput interface {
	EncodeStringArg(w *Writer)
	EncodeStringMixed(w *Writer)
	EncodeStringAny(w *Writer)
}

// StringVal adapts a native Go string to StringInput.
type StringVal string

// Str wraps a Go string as a StringInput.
func Str(s string) StringInput { return StringVal(s) }

func (s StringVal) EncodeStringArg(w *Writer) {
	w.ArgMode(ArgPresent)
	w.String(string(s))
}

func (s StringVal) EncodeStringMixed(w *Writer) {
	w.MixedInline()
	w.String(string(s))
}

func (s StringVal) EncodeStringAny(w *Writer) {
	w.U8(TagString)
	w.String(string(s))
}

// StringRef is a live handle to a BAML string (small or heap string).
type StringRef struct {
	ObjectHandle
}

// WrapStringRef interns a *StringRef for h.
func WrapStringRef(prog *Program, h *Handle) *StringRef {
	if h == nil {
		return nil
	}
	return InternWrapper(h, func(h *Handle) *StringRef {
		return &StringRef{ObjectHandle: NewObjectHandle(prog, h)}
	})
}

func (s *StringRef) EncodeStringArg(w *Writer) {
	if s == nil {
		w.Failf("nil *StringRef")
		return
	}
	w.ArgMode(ArgHandle)
	w.Handle(s.h)
}

func (s *StringRef) EncodeStringMixed(w *Writer) {
	if s == nil {
		w.Failf("nil *StringRef")
		return
	}
	w.MixedHandle(s.h)
}

func (s *StringRef) EncodeStringAny(w *Writer) {
	if s == nil {
		w.Failf("nil *StringRef")
		return
	}
	w.RefHandle(s.h, HandleKindString, ^uint32(0))
}

func (s *StringRef) Len(ctx context.Context) (int, error) {
	if s == nil || s.h == nil || s.prog == nil {
		return 0, staleError("string_len")
	}
	return s.prog.lib.StringLen(ctx, s.h)
}

func (s *StringRef) Snapshot(ctx context.Context) (string, error) {
	if s == nil || s.h == nil || s.prog == nil {
		return "", staleError("string_read_utf8")
	}
	return s.prog.lib.StringReadUTF8(ctx, s.h)
}

func (s *StringRef) Downgrade(ctx context.Context) (*WeakRef[*StringRef], error) {
	if s == nil || s.h == nil || s.prog == nil {
		return nil, staleError("handle_downgrade")
	}
	wh, err := s.prog.lib.Downgrade(ctx, s.h)
	if err != nil {
		return nil, err
	}
	prog := s.prog
	return NewWeakRef(wh, func(h *Handle) *StringRef { return WrapStringRef(prog, h) }), nil
}

func (s *StringRef) Equal(other *StringRef) bool {
	if s == nil || other == nil {
		return s == other
	}
	return s.ObjectHandle.Equal(&other.ObjectHandle)
}

// ---------------------------------------------------------------- BytesRef & BytesInput

// BytesInput accepts either a native []byte (via Bytes(...)) or a live *BytesRef.
type BytesInput interface {
	EncodeBytesArg(w *Writer)
	EncodeBytesMixed(w *Writer)
	EncodeBytesAny(w *Writer)
}

// BytesVal adapts a []byte to BytesInput.
type BytesVal []byte

// Bytes wraps a []byte as a BytesInput.
func Bytes(b []byte) BytesInput { return BytesVal(b) }

func (b BytesVal) EncodeBytesArg(w *Writer) {
	w.ArgMode(ArgPresent)
	w.Bytes([]byte(b))
}

func (b BytesVal) EncodeBytesMixed(w *Writer) {
	w.MixedInline()
	w.Bytes([]byte(b))
}

func (b BytesVal) EncodeBytesAny(w *Writer) {
	w.U8(TagBytes)
	w.Bytes([]byte(b))
}

// BytesRef is a live handle to a BAML uint8array.
type BytesRef struct {
	ObjectHandle
}

// WrapBytesRef interns a *BytesRef for h.
func WrapBytesRef(prog *Program, h *Handle) *BytesRef {
	if h == nil {
		return nil
	}
	return InternWrapper(h, func(h *Handle) *BytesRef {
		return &BytesRef{ObjectHandle: NewObjectHandle(prog, h)}
	})
}

func (b *BytesRef) EncodeBytesArg(w *Writer) {
	if b == nil {
		w.Failf("nil *BytesRef")
		return
	}
	w.ArgMode(ArgHandle)
	w.Handle(b.h)
}

func (b *BytesRef) EncodeBytesMixed(w *Writer) {
	if b == nil {
		w.Failf("nil *BytesRef")
		return
	}
	w.MixedHandle(b.h)
}

func (b *BytesRef) EncodeBytesAny(w *Writer) {
	if b == nil {
		w.Failf("nil *BytesRef")
		return
	}
	w.RefHandle(b.h, HandleKindBytes, ^uint32(0))
}

func (b *BytesRef) Len(ctx context.Context) (int, error) {
	if b == nil || b.h == nil || b.prog == nil {
		return 0, staleError("bytes_len")
	}
	return b.prog.lib.BytesLen(ctx, b.h)
}

func (b *BytesRef) ReadAt(ctx context.Context, offset, length int) ([]byte, error) {
	if b == nil || b.h == nil || b.prog == nil {
		return nil, staleError("bytes_read_at")
	}
	return b.prog.lib.BytesReadAt(ctx, b.h, offset, length)
}

func (b *BytesRef) WriteAt(ctx context.Context, offset int, data []byte) error {
	if b == nil || b.h == nil || b.prog == nil {
		return staleError("bytes_write_at")
	}
	return b.prog.lib.BytesWriteAt(ctx, b.h, offset, data)
}

func (b *BytesRef) Snapshot(ctx context.Context) ([]byte, error) {
	if b == nil || b.h == nil || b.prog == nil {
		return nil, staleError("snapshot")
	}
	raw, err := b.prog.lib.Snapshot(ctx, b.h)
	if err != nil {
		return nil, err
	}
	r := NewReader(raw, b.prog)
	out := r.SDBytes()
	if err := r.Done(); err != nil {
		return nil, err
	}
	return out, nil
}

func (b *BytesRef) Downgrade(ctx context.Context) (*WeakRef[*BytesRef], error) {
	if b == nil || b.h == nil || b.prog == nil {
		return nil, staleError("handle_downgrade")
	}
	wh, err := b.prog.lib.Downgrade(ctx, b.h)
	if err != nil {
		return nil, err
	}
	prog := b.prog
	return NewWeakRef(wh, func(h *Handle) *BytesRef { return WrapBytesRef(prog, h) }), nil
}

func (b *BytesRef) Equal(other *BytesRef) bool {
	if b == nil || other == nil {
		return b == other
	}
	return b.ObjectHandle.Equal(&other.ObjectHandle)
}

// ---------------------------------------------------------------- BigIntRef & BigIntInput

// BigIntInput accepts either a native *big.Int (via BigIntArg(...)) or a live *BigIntRef.
type BigIntInput interface {
	EncodeBigIntArg(w *Writer)
	EncodeBigIntMixed(w *Writer)
	EncodeBigIntAny(w *Writer)
}

// BigIntVal adapts *big.Int to BigIntInput.
type BigIntVal struct{ V *big.Int }

// BigIntArg wraps a *big.Int as a BigIntInput.
func BigIntArg(n *big.Int) BigIntInput { return BigIntVal{V: n} }

func (n BigIntVal) EncodeBigIntArg(w *Writer) {
	w.ArgMode(ArgPresent)
	w.Bigint(n.V)
}

func (n BigIntVal) EncodeBigIntMixed(w *Writer) {
	w.MixedInline()
	w.Bigint(n.V)
}

func (n BigIntVal) EncodeBigIntAny(w *Writer) {
	w.U8(TagBigint)
	w.Bigint(n.V)
}

// BigIntRef is a live handle to a BAML bigint.
type BigIntRef struct {
	ObjectHandle
}

// WrapBigIntRef interns a *BigIntRef for h.
func WrapBigIntRef(prog *Program, h *Handle) *BigIntRef {
	if h == nil {
		return nil
	}
	return InternWrapper(h, func(h *Handle) *BigIntRef {
		return &BigIntRef{ObjectHandle: NewObjectHandle(prog, h)}
	})
}

func (n *BigIntRef) EncodeBigIntArg(w *Writer) {
	if n == nil {
		w.Failf("nil *BigIntRef")
		return
	}
	w.ArgMode(ArgHandle)
	w.Handle(n.h)
}

func (n *BigIntRef) EncodeBigIntMixed(w *Writer) {
	if n == nil {
		w.Failf("nil *BigIntRef")
		return
	}
	w.MixedHandle(n.h)
}

func (n *BigIntRef) EncodeBigIntAny(w *Writer) {
	if n == nil {
		w.Failf("nil *BigIntRef")
		return
	}
	w.RefHandle(n.h, HandleKindBigInt, ^uint32(0))
}

func (n *BigIntRef) Snapshot(ctx context.Context) (*big.Int, error) {
	if n == nil || n.h == nil || n.prog == nil {
		return nil, staleError("bigint_to_words")
	}
	neg, leMag, err := n.prog.lib.BigIntToWords(ctx, n.h)
	if err != nil {
		return nil, err
	}
	be := make([]byte, len(leMag))
	for i := range leMag {
		be[len(leMag)-1-i] = leMag[i]
	}
	x := new(big.Int).SetBytes(be)
	if neg {
		x.Neg(x)
	}
	return x, nil
}

func (n *BigIntRef) Downgrade(ctx context.Context) (*WeakRef[*BigIntRef], error) {
	if n == nil || n.h == nil || n.prog == nil {
		return nil, staleError("handle_downgrade")
	}
	wh, err := n.prog.lib.Downgrade(ctx, n.h)
	if err != nil {
		return nil, err
	}
	prog := n.prog
	return NewWeakRef(wh, func(h *Handle) *BigIntRef { return WrapBigIntRef(prog, h) }), nil
}

func (n *BigIntRef) Equal(other *BigIntRef) bool {
	if n == nil || other == nil {
		return n == other
	}
	return n.ObjectHandle.Equal(&other.ObjectHandle)
}

// ---------------------------------------------------------------- ListRef & ListInput

// ListOps supplies typed element encoding/decoding for a *ListRef[Ref, In, Snap].
type ListOps[Ref, In, Snap any] struct {
	DecodeRef  func(r *Reader, d int) Ref
	EncodeIn   func(w *Writer, v In, d int)
	DecodeSnap func(r *Reader, d int) Snap
}

// ListInput accepts either a native/mixed slice (via Slice(...) / Strings(...))
// or a live *ListRef[Ref, In, Snap].
type ListInput[In any] interface {
	EncodeListArg(w *Writer, encMixed func(*Writer, In, int), d int)
	EncodeListMixed(w *Writer, encMixed func(*Writer, In, int), d int)
	EncodeListAny(w *Writer, encAny func(*Writer, In, int), d int)
}

// SliceInput adapts a Go slice of In elements to ListInput[In].
type SliceInput[In any] []In

// Slice builds a ListInput[In] from zero or more element inputs.
func Slice[In any](elems ...In) ListInput[In] { return SliceInput[In](elems) }

// Strings builds a ListInput[StringInput] from native Go strings.
func Strings(elems ...string) ListInput[StringInput] {
	out := make(SliceInput[StringInput], len(elems))
	for i, s := range elems {
		out[i] = StringVal(s)
	}
	return out
}

func (s SliceInput[In]) EncodeListArg(w *Writer, encMixed func(*Writer, In, int), d int) {
	w.ArgMode(ArgMixed)
	w.MixedInline()
	w.Len(len(s))
	for _, elem := range s {
		encMixed(w, elem, d+1)
	}
}

func (s SliceInput[In]) EncodeListMixed(w *Writer, encMixed func(*Writer, In, int), d int) {
	w.MixedInline()
	w.Len(len(s))
	for _, elem := range s {
		encMixed(w, elem, d+1)
	}
}

func (s SliceInput[In]) EncodeListAny(w *Writer, encAny func(*Writer, In, int), d int) {
	w.U8(TagList)
	w.Len(len(s))
	for _, elem := range s {
		encAny(w, elem, d+1)
	}
}

// ListRef is a live handle to a BAML list.
type ListRef[Ref, In, Snap any] struct {
	ObjectHandle
	ops ListOps[Ref, In, Snap]
}

// WrapListRef interns a *ListRef[Ref, In, Snap] for h.
func WrapListRef[Ref, In, Snap any](prog *Program, h *Handle, ops ListOps[Ref, In, Snap]) *ListRef[Ref, In, Snap] {
	if h == nil {
		return nil
	}
	return InternWrapper(h, func(h *Handle) *ListRef[Ref, In, Snap] {
		return &ListRef[Ref, In, Snap]{ObjectHandle: NewObjectHandle(prog, h), ops: ops}
	})
}

func (l *ListRef[Ref, In, Snap]) EncodeListArg(w *Writer, _ func(*Writer, In, int), _ int) {
	if l == nil {
		w.Failf("nil *ListRef")
		return
	}
	w.ArgMode(ArgHandle)
	w.Handle(l.h)
}

func (l *ListRef[Ref, In, Snap]) EncodeListMixed(w *Writer, _ func(*Writer, In, int), _ int) {
	if l == nil {
		w.Failf("nil *ListRef")
		return
	}
	w.MixedHandle(l.h)
}

func (l *ListRef[Ref, In, Snap]) EncodeListAny(w *Writer, _ func(*Writer, In, int), _ int) {
	if l == nil {
		w.Failf("nil *ListRef")
		return
	}
	w.RefHandle(l.h, HandleKindList, ^uint32(0))
}

func (l *ListRef[Ref, In, Snap]) encodeElem(val In) ([]byte, *Writer, error) {
	w := &Writer{lib: l.prog.lib, prog: l.prog}
	l.ops.EncodeIn(w, val, 0)
	if w.Err() != nil {
		err := w.Err()
		w.rollback()
		return nil, nil, err
	}
	return w.B, w, nil
}

func (l *ListRef[Ref, In, Snap]) Len(ctx context.Context) (int, error) {
	if l == nil || l.h == nil || l.prog == nil {
		return 0, staleError("list_len")
	}
	return l.prog.lib.ListLen(ctx, l.h)
}

func (l *ListRef[Ref, In, Snap]) Get(ctx context.Context, index int) (Ref, error) {
	var zero Ref
	if l == nil || l.h == nil || l.prog == nil {
		return zero, staleError("list_get")
	}
	raw, err := l.prog.lib.ListGet(ctx, l.h, index)
	if err != nil {
		return zero, err
	}
	r := NewReader(raw, l.prog)
	out := l.ops.DecodeRef(r, 0)
	if err := r.Done(); err != nil {
		return zero, err
	}
	return out, nil
}

func (l *ListRef[Ref, In, Snap]) Set(ctx context.Context, index int, val In) error {
	if l == nil || l.h == nil || l.prog == nil {
		return staleError("list_set")
	}
	data, w, err := l.encodeElem(val)
	if err != nil {
		return err
	}
	err = l.prog.lib.ListSet(ctx, l.h, index, data)
	if err != nil {
		w.rollback()
		return err
	}
	w.commit()
	w.unpinAll()
	return nil
}

func (l *ListRef[Ref, In, Snap]) Insert(ctx context.Context, index int, val In) error {
	if l == nil || l.h == nil || l.prog == nil {
		return staleError("list_insert")
	}
	data, w, err := l.encodeElem(val)
	if err != nil {
		return err
	}
	err = l.prog.lib.ListInsert(ctx, l.h, index, data)
	if err != nil {
		w.rollback()
		return err
	}
	w.commit()
	w.unpinAll()
	return nil
}

func (l *ListRef[Ref, In, Snap]) Push(ctx context.Context, val In) error {
	if l == nil || l.h == nil || l.prog == nil {
		return staleError("list_push")
	}
	data, w, err := l.encodeElem(val)
	if err != nil {
		return err
	}
	err = l.prog.lib.ListPush(ctx, l.h, data)
	if err != nil {
		w.rollback()
		return err
	}
	w.commit()
	w.unpinAll()
	return nil
}

func (l *ListRef[Ref, In, Snap]) Pop(ctx context.Context) (Ref, bool, error) {
	var zero Ref
	if l == nil || l.h == nil || l.prog == nil {
		return zero, false, staleError("list_pop")
	}
	raw, ok, err := l.prog.lib.ListPop(ctx, l.h)
	if err != nil || !ok {
		return zero, false, err
	}
	r := NewReader(raw, l.prog)
	out := l.ops.DecodeRef(r, 0)
	if err := r.Done(); err != nil {
		return zero, false, err
	}
	return out, true, nil
}

func (l *ListRef[Ref, In, Snap]) Remove(ctx context.Context, index int) (Ref, error) {
	var zero Ref
	if l == nil || l.h == nil || l.prog == nil {
		return zero, staleError("list_remove")
	}
	raw, err := l.prog.lib.ListRemove(ctx, l.h, index)
	if err != nil {
		return zero, err
	}
	r := NewReader(raw, l.prog)
	out := l.ops.DecodeRef(r, 0)
	if err := r.Done(); err != nil {
		return zero, err
	}
	return out, nil
}

func (l *ListRef[Ref, In, Snap]) Slice(ctx context.Context, start, end int) ([]Ref, error) {
	if l == nil || l.h == nil || l.prog == nil {
		return nil, staleError("list_slice")
	}
	raw, err := l.prog.lib.ListSlice(ctx, l.h, start, end)
	if err != nil {
		return nil, err
	}
	r := NewReader(raw, l.prog)
	n := r.Len()
	out := make([]Ref, n)
	for i := range out {
		out[i] = l.ops.DecodeRef(r, 0)
	}
	if err := r.Done(); err != nil {
		return nil, err
	}
	return out, nil
}

func (l *ListRef[Ref, In, Snap]) Clear(ctx context.Context) error {
	if l == nil || l.h == nil || l.prog == nil {
		return staleError("list_clear")
	}
	return l.prog.lib.ListClear(ctx, l.h)
}

func (l *ListRef[Ref, In, Snap]) Snapshot(ctx context.Context) ([]Snap, error) {
	if l == nil || l.h == nil || l.prog == nil {
		return nil, staleError("snapshot")
	}
	raw, err := l.prog.lib.Snapshot(ctx, l.h)
	if err != nil {
		return nil, err
	}
	r := NewReader(raw, l.prog)
	if r.Tag(TagList) != TagList {
		return nil, r.Err()
	}
	n := r.Len()
	out := make([]Snap, n)
	for i := range out {
		out[i] = l.ops.DecodeSnap(r, 0)
	}
	if err := r.Done(); err != nil {
		return nil, err
	}
	return out, nil
}

func (l *ListRef[Ref, In, Snap]) Downgrade(ctx context.Context) (*WeakRef[*ListRef[Ref, In, Snap]], error) {
	if l == nil || l.h == nil || l.prog == nil {
		return nil, staleError("handle_downgrade")
	}
	wh, err := l.prog.lib.Downgrade(ctx, l.h)
	if err != nil {
		return nil, err
	}
	prog, ops := l.prog, l.ops
	return NewWeakRef(wh, func(h *Handle) *ListRef[Ref, In, Snap] { return WrapListRef(prog, h, ops) }), nil
}

func (l *ListRef[Ref, In, Snap]) Equal(other *ListRef[Ref, In, Snap]) bool {
	if l == nil || other == nil {
		return l == other
	}
	return l.ObjectHandle.Equal(&other.ObjectHandle)
}

// ---------------------------------------------------------------- MapRef & MapInput

// MapEntry is one (Key, Value) pair returned by MapRef.Entries.
type MapEntry[K comparable, V any] struct {
	Key   K
	Value V
}

// MapOps supplies typed key/value encoding and decoding for *MapRef[K, Ref, In, Snap].
type MapOps[K comparable, Ref, In, Snap any] struct {
	EncodeKey  func(w *Writer, k K, d int)
	DecodeKey  func(r *Reader, d int) K
	DecodeRef  func(r *Reader, d int) Ref
	EncodeIn   func(w *Writer, v In, d int)
	DecodeSnap func(r *Reader, d int) Snap
}

// MapInput accepts either a native/mixed Go map (via MapVal(...)) or a live *MapRef.
type MapInput[K comparable, In any] interface {
	EncodeMapArg(w *Writer, encKey func(*Writer, K, int), encMixed func(*Writer, In, int), d int)
	EncodeMapMixed(w *Writer, encKey func(*Writer, K, int), encMixed func(*Writer, In, int), d int)
	EncodeMapAny(w *Writer, encKeyAny func(*Writer, K, int), encAny func(*Writer, In, int), d int)
}

// MapEntriesInput adapts a Go map[K]In to MapInput[K, In].
type MapEntriesInput[K comparable, In any] map[K]In

// MapVal wraps a Go map as a MapInput[K, In].
func MapVal[K comparable, In any](m map[K]In) MapInput[K, In] { return MapEntriesInput[K, In](m) }

func (m MapEntriesInput[K, In]) EncodeMapArg(w *Writer, encKey func(*Writer, K, int), encMixed func(*Writer, In, int), d int) {
	w.ArgMode(ArgMixed)
	w.MixedInline()
	w.Len(len(m))
	for k, v := range m {
		encKey(w, k, d+1)
		encMixed(w, v, d+1)
	}
}

func (m MapEntriesInput[K, In]) EncodeMapMixed(w *Writer, encKey func(*Writer, K, int), encMixed func(*Writer, In, int), d int) {
	w.MixedInline()
	w.Len(len(m))
	for k, v := range m {
		encKey(w, k, d+1)
		encMixed(w, v, d+1)
	}
}

func (m MapEntriesInput[K, In]) EncodeMapAny(w *Writer, encKeyAny func(*Writer, K, int), encAny func(*Writer, In, int), d int) {
	w.U8(TagMap)
	w.Len(len(m))
	for k, v := range m {
		encKeyAny(w, k, d+1)
		encAny(w, v, d+1)
	}
}

// MapRef is a live handle to a BAML map.
type MapRef[K comparable, Ref, In, Snap any] struct {
	ObjectHandle
	ops MapOps[K, Ref, In, Snap]
}

// WrapMapRef interns a *MapRef[K, Ref, In, Snap] for h.
func WrapMapRef[K comparable, Ref, In, Snap any](prog *Program, h *Handle, ops MapOps[K, Ref, In, Snap]) *MapRef[K, Ref, In, Snap] {
	if h == nil {
		return nil
	}
	return InternWrapper(h, func(h *Handle) *MapRef[K, Ref, In, Snap] {
		return &MapRef[K, Ref, In, Snap]{ObjectHandle: NewObjectHandle(prog, h), ops: ops}
	})
}

func (m *MapRef[K, Ref, In, Snap]) EncodeMapArg(w *Writer, _ func(*Writer, K, int), _ func(*Writer, In, int), _ int) {
	if m == nil {
		w.Failf("nil *MapRef")
		return
	}
	w.ArgMode(ArgHandle)
	w.Handle(m.h)
}

func (m *MapRef[K, Ref, In, Snap]) EncodeMapMixed(w *Writer, _ func(*Writer, K, int), _ func(*Writer, In, int), _ int) {
	if m == nil {
		w.Failf("nil *MapRef")
		return
	}
	w.MixedHandle(m.h)
}

func (m *MapRef[K, Ref, In, Snap]) EncodeMapAny(w *Writer, _ func(*Writer, K, int), _ func(*Writer, In, int), _ int) {
	if m == nil {
		w.Failf("nil *MapRef")
		return
	}
	w.RefHandle(m.h, HandleKindMap, ^uint32(0))
}

func (m *MapRef[K, Ref, In, Snap]) encodeKey(key K) ([]byte, error) {
	w := &Writer{lib: m.prog.lib, prog: m.prog}
	m.ops.EncodeKey(w, key, 0)
	if w.Err() != nil {
		return nil, w.Err()
	}
	return w.B, nil
}

func (m *MapRef[K, Ref, In, Snap]) Len(ctx context.Context) (int, error) {
	if m == nil || m.h == nil || m.prog == nil {
		return 0, staleError("map_len")
	}
	return m.prog.lib.MapLen(ctx, m.h)
}

func (m *MapRef[K, Ref, In, Snap]) Has(ctx context.Context, key K) (bool, error) {
	if m == nil || m.h == nil || m.prog == nil {
		return false, staleError("map_has")
	}
	kb, err := m.encodeKey(key)
	if err != nil {
		return false, err
	}
	return m.prog.lib.MapHas(ctx, m.h, kb)
}

// Get looks up key, returning (val, true, nil) when present (even if val is
// nil for optional value types) and (zero, false, nil) when absent (Decision 7).
func (m *MapRef[K, Ref, In, Snap]) Get(ctx context.Context, key K) (Ref, bool, error) {
	var zero Ref
	if m == nil || m.h == nil || m.prog == nil {
		return zero, false, staleError("map_get")
	}
	kb, err := m.encodeKey(key)
	if err != nil {
		return zero, false, err
	}
	raw, ok, err := m.prog.lib.MapGet(ctx, m.h, kb)
	if err != nil || !ok {
		return zero, false, err
	}
	r := NewReader(raw, m.prog)
	out := m.ops.DecodeRef(r, 0)
	if err := r.Done(); err != nil {
		return zero, false, err
	}
	return out, true, nil
}

func (m *MapRef[K, Ref, In, Snap]) Set(ctx context.Context, key K, val In) error {
	if m == nil || m.h == nil || m.prog == nil {
		return staleError("map_set")
	}
	kb, err := m.encodeKey(key)
	if err != nil {
		return err
	}
	vw := &Writer{lib: m.prog.lib, prog: m.prog}
	m.ops.EncodeIn(vw, val, 0)
	if vw.Err() != nil {
		err := vw.Err()
		vw.rollback()
		return err
	}
	if err := m.prog.lib.MapSet(ctx, m.h, kb, vw.B); err != nil {
		vw.rollback()
		return err
	}
	vw.commit()
	vw.unpinAll()
	return nil
}

func (m *MapRef[K, Ref, In, Snap]) Delete(ctx context.Context, key K) (Ref, bool, error) {
	var zero Ref
	if m == nil || m.h == nil || m.prog == nil {
		return zero, false, staleError("map_delete")
	}
	kb, err := m.encodeKey(key)
	if err != nil {
		return zero, false, err
	}
	raw, ok, err := m.prog.lib.MapDelete(ctx, m.h, kb)
	if err != nil || !ok {
		return zero, false, err
	}
	r := NewReader(raw, m.prog)
	out := m.ops.DecodeRef(r, 0)
	if err := r.Done(); err != nil {
		return zero, false, err
	}
	return out, true, nil
}

func (m *MapRef[K, Ref, In, Snap]) Keys(ctx context.Context) ([]K, error) {
	if m == nil || m.h == nil || m.prog == nil {
		return nil, staleError("map_keys")
	}
	raw, err := m.prog.lib.MapKeys(ctx, m.h)
	if err != nil {
		return nil, err
	}
	r := NewReader(raw, m.prog)
	n := r.Len()
	out := make([]K, n)
	for i := range out {
		out[i] = m.ops.DecodeKey(r, 0)
	}
	if err := r.Done(); err != nil {
		return nil, err
	}
	return out, nil
}

func (m *MapRef[K, Ref, In, Snap]) Entries(ctx context.Context) ([]MapEntry[K, Ref], error) {
	if m == nil || m.h == nil || m.prog == nil {
		return nil, staleError("map_entries")
	}
	raw, err := m.prog.lib.MapEntries(ctx, m.h)
	if err != nil {
		return nil, err
	}
	r := NewReader(raw, m.prog)
	n := r.Len()
	out := make([]MapEntry[K, Ref], n)
	for i := range out {
		k := m.ops.DecodeKey(r, 0)
		v := m.ops.DecodeRef(r, 0)
		out[i] = MapEntry[K, Ref]{Key: k, Value: v}
	}
	if err := r.Done(); err != nil {
		return nil, err
	}
	return out, nil
}

func (m *MapRef[K, Ref, In, Snap]) Clear(ctx context.Context) error {
	if m == nil || m.h == nil || m.prog == nil {
		return staleError("map_clear")
	}
	return m.prog.lib.MapClear(ctx, m.h)
}

func (m *MapRef[K, Ref, In, Snap]) Snapshot(ctx context.Context) (map[K]Snap, error) {
	if m == nil || m.h == nil || m.prog == nil {
		return nil, staleError("snapshot")
	}
	raw, err := m.prog.lib.Snapshot(ctx, m.h)
	if err != nil {
		return nil, err
	}
	r := NewReader(raw, m.prog)
	if r.Tag(TagMap) != TagMap {
		return nil, r.Err()
	}
	n := r.Len()
	out := make(map[K]Snap, n)
	for i := 0; i < n && r.Err() == nil; i++ {
		k := m.ops.DecodeKey(r, 0)
		v := m.ops.DecodeSnap(r, 0)
		out[k] = v
	}
	if err := r.Done(); err != nil {
		return nil, err
	}
	return out, nil
}

func (m *MapRef[K, Ref, In, Snap]) Downgrade(ctx context.Context) (*WeakRef[*MapRef[K, Ref, In, Snap]], error) {
	if m == nil || m.h == nil || m.prog == nil {
		return nil, staleError("handle_downgrade")
	}
	wh, err := m.prog.lib.Downgrade(ctx, m.h)
	if err != nil {
		return nil, err
	}
	prog, ops := m.prog, m.ops
	return NewWeakRef(wh, func(h *Handle) *MapRef[K, Ref, In, Snap] { return WrapMapRef(prog, h, ops) }), nil
}

func (m *MapRef[K, Ref, In, Snap]) Equal(other *MapRef[K, Ref, In, Snap]) bool {
	if m == nil || other == nil {
		return m == other
	}
	return m.ObjectHandle.Equal(&other.ObjectHandle)
}

// ---------------------------------------------------------------- TupleRef (typed 2/3 + generic)

// Tuple2Ref is a live handle to a 2-element BAML tuple.
type Tuple2Ref[R0, R1, S0, S1 any] struct {
	ObjectHandle
	decode0 func(*Reader, int) R0
	decode1 func(*Reader, int) R1
	snap0   func(*Reader, int) S0
	snap1   func(*Reader, int) S1
}

func WrapTuple2Ref[R0, R1, S0, S1 any](
	prog *Program,
	h *Handle,
	d0 func(*Reader, int) R0,
	d1 func(*Reader, int) R1,
	s0 func(*Reader, int) S0,
	s1 func(*Reader, int) S1,
) *Tuple2Ref[R0, R1, S0, S1] {
	if h == nil {
		return nil
	}
	return InternWrapper(h, func(h *Handle) *Tuple2Ref[R0, R1, S0, S1] {
		return &Tuple2Ref[R0, R1, S0, S1]{
			ObjectHandle: NewObjectHandle(prog, h),
			decode0:      d0,
			decode1:      d1,
			snap0:        s0,
			snap1:        s1,
		}
	})
}

func (t *Tuple2Ref[R0, R1, S0, S1]) Len(ctx context.Context) (int, error) {
	if t == nil || t.h == nil || t.prog == nil {
		return 0, staleError("tuple_len")
	}
	return t.prog.lib.TupleLen(ctx, t.h)
}

func (t *Tuple2Ref[R0, R1, S0, S1]) Item0(ctx context.Context) (R0, error) {
	var zero R0
	if t == nil || t.h == nil || t.prog == nil {
		return zero, staleError("tuple_get")
	}
	raw, err := t.prog.lib.TupleGet(ctx, t.h, 0)
	if err != nil {
		return zero, err
	}
	r := NewReader(raw, t.prog)
	out := t.decode0(r, 0)
	if err := r.Done(); err != nil {
		return zero, err
	}
	return out, nil
}

func (t *Tuple2Ref[R0, R1, S0, S1]) Item1(ctx context.Context) (R1, error) {
	var zero R1
	if t == nil || t.h == nil || t.prog == nil {
		return zero, staleError("tuple_get")
	}
	raw, err := t.prog.lib.TupleGet(ctx, t.h, 1)
	if err != nil {
		return zero, err
	}
	r := NewReader(raw, t.prog)
	out := t.decode1(r, 0)
	if err := r.Done(); err != nil {
		return zero, err
	}
	return out, nil
}

func (t *Tuple2Ref[R0, R1, S0, S1]) Snapshot(ctx context.Context) (S0, S1, error) {
	var z0 S0
	var z1 S1
	if t == nil || t.h == nil || t.prog == nil {
		return z0, z1, staleError("snapshot")
	}
	raw, err := t.prog.lib.Snapshot(ctx, t.h)
	if err != nil {
		return z0, z1, err
	}
	r := NewReader(raw, t.prog)
	if r.Tag(TagTuple) != TagTuple {
		return z0, z1, r.Err()
	}
	if !r.Count(2) {
		return z0, z1, r.Err()
	}
	v0 := t.snap0(r, 0)
	v1 := t.snap1(r, 0)
	if err := r.Done(); err != nil {
		return z0, z1, err
	}
	return v0, v1, nil
}

// TupleRef is a general live handle for arbitrary-arity BAML tuples.
type TupleRef struct {
	ObjectHandle
	decoders []func(*Reader, int) any
	snaps    []func(*Reader, int) any
}

func WrapTupleRef(prog *Program, h *Handle, decoders, snaps []func(*Reader, int) any) *TupleRef {
	if h == nil {
		return nil
	}
	return InternWrapper(h, func(h *Handle) *TupleRef {
		return &TupleRef{ObjectHandle: NewObjectHandle(prog, h), decoders: decoders, snaps: snaps}
	})
}

func (t *TupleRef) Len(ctx context.Context) (int, error) {
	if t == nil || t.h == nil || t.prog == nil {
		return 0, staleError("tuple_len")
	}
	return t.prog.lib.TupleLen(ctx, t.h)
}

func (t *TupleRef) Get(ctx context.Context, index int) (any, error) {
	if t == nil || t.h == nil || t.prog == nil {
		return nil, staleError("tuple_get")
	}
	raw, err := t.prog.lib.TupleGet(ctx, t.h, index)
	if err != nil {
		return nil, err
	}
	r := NewReader(raw, t.prog)
	var out any
	if index >= 0 && index < len(t.decoders) && t.decoders[index] != nil {
		out = t.decoders[index](r, 0)
	} else {
		out = r.Any(0)
	}
	if err := r.Done(); err != nil {
		return nil, err
	}
	return out, nil
}

func (t *TupleRef) Snapshot(ctx context.Context) ([]any, error) {
	if t == nil || t.h == nil || t.prog == nil {
		return nil, staleError("snapshot")
	}
	raw, err := t.prog.lib.Snapshot(ctx, t.h)
	if err != nil {
		return nil, err
	}
	r := NewReader(raw, t.prog)
	if r.Tag(TagTuple) != TagTuple {
		return nil, r.Err()
	}
	n := r.Len()
	out := make([]any, n)
	for i := 0; i < n; i++ {
		if i < len(t.snaps) && t.snaps[i] != nil {
			out[i] = t.snaps[i](r, 0)
		} else {
			out[i] = r.Any(0)
		}
	}
	if err := r.Done(); err != nil {
		return nil, err
	}
	return out, nil
}

// ---------------------------------------------------------------- FutureRef

// FutureRef is a live handle to an in-flight BAML Future<T, E>.
type FutureRef[Ref any] struct {
	ObjectHandle
	decodeRef func(*Reader, int) Ref
}

// WrapFutureRef interns a *FutureRef[Ref] for h.
func WrapFutureRef[Ref any](prog *Program, h *Handle, decodeRef func(*Reader, int) Ref) *FutureRef[Ref] {
	if h == nil {
		return nil
	}
	return InternWrapper(h, func(h *Handle) *FutureRef[Ref] {
		return &FutureRef[Ref]{ObjectHandle: NewObjectHandle(prog, h), decodeRef: decodeRef}
	})
}

// Await waits for the future to resolve, returning its Ref(T) result or an
// error. Respects ctx cancellation and deadline mid-flight.
func (f *FutureRef[Ref]) Await(ctx context.Context) (Ref, error) {
	var zero Ref
	if f == nil || f.h == nil || f.prog == nil {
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
	status, data, err := f.prog.lib.FutureAwait(ctx, f.h, f.prog, timeoutMs)
	if err != nil {
		return zero, err
	}
	if status != StatusReturned {
		return zero, f.prog.statusError(ctx, status, data)
	}
	r := NewReader(data, f.prog)
	out := f.decodeRef(r, 0)
	if err := r.Done(); err != nil {
		return zero, err
	}
	return out, nil
}

// Cancel requests cancellation of the BAML future.
func (f *FutureRef[Ref]) Cancel(ctx context.Context) (bool, error) {
	if f == nil || f.h == nil || f.prog == nil {
		return false, staleError("future_cancel")
	}
	return f.prog.lib.FutureCancel(ctx, f.h)
}

func (f *FutureRef[Ref]) Downgrade(ctx context.Context) (*WeakRef[*FutureRef[Ref]], error) {
	if f == nil || f.h == nil || f.prog == nil {
		return nil, staleError("handle_downgrade")
	}
	wh, err := f.prog.lib.Downgrade(ctx, f.h)
	if err != nil {
		return nil, err
	}
	prog, dec := f.prog, f.decodeRef
	return NewWeakRef(wh, func(h *Handle) *FutureRef[Ref] { return WrapFutureRef(prog, h, dec) }), nil
}

func (f *FutureRef[Ref]) Equal(other *FutureRef[Ref]) bool {
	if f == nil || other == nil {
		return f == other
	}
	return f.ObjectHandle.Equal(&other.ObjectHandle)
}

// ---------------------------------------------------------------- Alloc & Field helpers for generated *FooRef

// AllocClass allocates a live class instance for type slot t using inline
// mixed field bytes written by writeFields.
func AllocClass(ctx context.Context, prog *Program, slot int, writeFields func(w *Writer)) (*Handle, error) {
	if err := prog.Ensure(); err != nil {
		return nil, err
	}
	w := &Writer{lib: prog.lib, prog: prog}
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

// ReadClassField reads field fieldIdx of class slot from h and decodes it with decode.
func ReadClassField[T any](ctx context.Context, prog *Program, h *Handle, slot int, fieldIdx uint32, decode func(*Reader, int) T) (T, error) {
	var zero T
	if prog == nil || h == nil {
		return zero, staleError("field_get")
	}
	raw, err := prog.lib.FieldGet(ctx, h, prog.TypeID(slot), fieldIdx)
	if err != nil {
		return zero, err
	}
	r := NewReader(raw, prog)
	out := decode(r, 0)
	if err := r.Done(); err != nil {
		return zero, err
	}
	return out, nil
}

// WriteClassField encodes a mixed field value with encode and writes it to
// field fieldIdx of class slot on h.
func WriteClassField(ctx context.Context, prog *Program, h *Handle, slot int, fieldIdx uint32, encode func(*Writer)) error {
	if prog == nil || h == nil {
		return staleError("field_set")
	}
	w := &Writer{lib: prog.lib, prog: prog}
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

// SnapshotClass reads the eager snapshot of class slot from h and decodes it
// with decode (after verifying TagInstance and TypeID(slot)).
func SnapshotClass[T any](ctx context.Context, prog *Program, h *Handle, slot int, decode func(*Reader, int) T) (T, error) {
	var zero T
	if prog == nil || h == nil {
		return zero, staleError("snapshot")
	}
	raw, err := prog.lib.Snapshot(ctx, h)
	if err != nil {
		return zero, err
	}
	r := NewReader(raw, prog)
	if r.Tag(TagInstance) != TagInstance || !r.TypeID(slot) {
		return zero, r.Err()
	}
	out := decode(r, 0)
	if err := r.Done(); err != nil {
		return zero, err
	}
	return out, nil
}

// DecodeMapStringKey reads a self-describing string key from map_keys /
// map_entries / snapshot output.
func DecodeMapStringKey(r *Reader, _ int) string {
	return r.SDString()
}

// EncodeMapStringKey writes a mixed-encoded inline string key for
// baml_lib_map_{has,get,set,delete}.
func EncodeMapStringKey(w *Writer, k string, _ int) {
	w.MixedInline()
	w.String(k)
}

// ReadRefHandle reads a self-describing TagRefHandle (19), checks that its
// handle kind matches expectedKind (and if expectedSlot >= 0, checks typeID),
// and adopts the handle ONLY after validation succeeds (safe for union trials).
func (r *Reader) ReadRefHandle(expectedKind uint8, expectedSlot int) *Handle {
	hid, kind, tid, ok := r.PeekRefHandle()
	if !ok {
		r.Failf("expected TagRefHandle (19), got tag %d", r.PeekTag())
		return nil
	}
	if kind != expectedKind {
		r.Failf("expected handle kind %d, got %d", expectedKind, kind)
		return nil
	}
	if expectedSlot >= 0 && r.prog != nil {
		want := r.prog.TypeID(expectedSlot)
		if tid != want {
			r.Failf("expected class type id %d, got %d", want, tid)
			return nil
		}
	}
	r.P += 14
	return r.AdoptHandle(hid)
}

// TryReadRefInstance peeks at a TagRefHandle (19) and returns (h, true) iff it
// is a HandleKindInstance matching expectedSlot (consuming 14 bytes and
// adopting the handle only on match).
func (r *Reader) TryReadRefInstance(expectedSlot int) (*Handle, bool) {
	hid, kind, tid, ok := r.PeekRefHandle()
	if !ok || kind != HandleKindInstance || r.prog == nil {
		return nil, false
	}
	if tid != r.prog.TypeID(expectedSlot) {
		return nil, false
	}
	r.P += 14
	return r.AdoptHandle(hid), true
}

// ReadRefString reads a self-describing TagRefHandle (19) for a StringRef.
func (r *Reader) ReadRefString() *StringRef {
	h := r.ReadRefHandle(HandleKindString, -1)
	if r.Err() != nil || h == nil {
		return nil
	}
	return WrapStringRef(r.prog, h)
}

// ReadRefBytes reads a self-describing TagRefHandle (19) for a BytesRef.
func (r *Reader) ReadRefBytes() *BytesRef {
	h := r.ReadRefHandle(HandleKindBytes, -1)
	if r.Err() != nil || h == nil {
		return nil
	}
	return WrapBytesRef(r.prog, h)
}

// ReadRefBigInt reads a self-describing TagRefHandle (19) for a BigIntRef.
func (r *Reader) ReadRefBigInt() *BigIntRef {
	h := r.ReadRefHandle(HandleKindBigInt, -1)
	if r.Err() != nil || h == nil {
		return nil
	}
	return WrapBigIntRef(r.prog, h)
}

// VerifyFormat checks a non-zero error message when a generated wrapper gets an unexpected type.
func UnexpectedRefType(expected string, got any) error {
	return fmt.Errorf("expected %s, got %T", expected, got)
}

// ---------------------------------------------------------------- Generics & Interfaces (PR #2)

// ElemOps supplies runtime type-descriptor and ref/input/snapshot codecs for
// generic class handle type arguments (e.g. *BoxRef[Ref, In, Snap]).
type ElemOps[Ref, In, Snap any] struct {
	DecodeRef  func(r *Reader, d int) Ref
	EncodeIn   func(w *Writer, v In, d int)
	EncodeSnap func(w *Writer, v Snap, d int)
	DecodeSnap func(r *Reader, d int) Snap
	TypeDesc   func(prog *Program) (string, error)
}

// IntOps returns ElemOps for BAML `int`.
func IntOps() ElemOps[int64, int64, int64] {
	return ElemOps[int64, int64, int64]{
		DecodeRef:  func(r *Reader, _ int) int64 { return r.SDInt() },
		EncodeIn:   func(w *Writer, v int64, _ int) { w.I64(v) },
		EncodeSnap: func(w *Writer, v int64, _ int) { w.I64(v) },
		DecodeSnap: func(r *Reader, _ int) int64 { return r.SDInt() },
		TypeDesc:   func(_ *Program) (string, error) { return `{"kind":"int"}`, nil },
	}
}

// FloatOps returns ElemOps for BAML `float`.
func FloatOps() ElemOps[float64, float64, float64] {
	return ElemOps[float64, float64, float64]{
		DecodeRef:  func(r *Reader, _ int) float64 { return r.SDFloat() },
		EncodeIn:   func(w *Writer, v float64, _ int) { w.F64(v) },
		EncodeSnap: func(w *Writer, v float64, _ int) { w.F64(v) },
		DecodeSnap: func(r *Reader, _ int) float64 { return r.SDFloat() },
		TypeDesc:   func(_ *Program) (string, error) { return `{"kind":"float"}`, nil },
	}
}

// BoolOps returns ElemOps for BAML `bool`.
func BoolOps() ElemOps[bool, bool, bool] {
	return ElemOps[bool, bool, bool]{
		DecodeRef:  func(r *Reader, _ int) bool { return r.SDBool() },
		EncodeIn:   func(w *Writer, v bool, _ int) { w.Bool(v) },
		EncodeSnap: func(w *Writer, v bool, _ int) { w.Bool(v) },
		DecodeSnap: func(r *Reader, _ int) bool { return r.SDBool() },
		TypeDesc:   func(_ *Program) (string, error) { return `{"kind":"bool"}`, nil },
	}
}

// StringOps returns ElemOps for BAML `string`.
func StringOps() ElemOps[*StringRef, StringInput, string] {
	return ElemOps[*StringRef, StringInput, string]{
		DecodeRef: func(r *Reader, _ int) *StringRef { return r.ReadRefString() },
		EncodeIn: func(w *Writer, v StringInput, _ int) {
			if v == nil {
				w.Failf("nil StringInput")
				return
			}
			v.EncodeStringMixed(w)
		},
		EncodeSnap: func(w *Writer, v string, _ int) {
			w.MixedInline()
			w.String(v)
		},
		DecodeSnap: func(r *Reader, _ int) string { return r.SDString() },
		TypeDesc:   func(_ *Program) (string, error) { return `{"kind":"string"}`, nil },
	}
}

// BytesOps returns ElemOps for BAML `uint8array`.
func BytesOps() ElemOps[*BytesRef, BytesInput, []byte] {
	return ElemOps[*BytesRef, BytesInput, []byte]{
		DecodeRef: func(r *Reader, _ int) *BytesRef { return r.ReadRefBytes() },
		EncodeIn: func(w *Writer, v BytesInput, _ int) {
			if v == nil {
				w.Failf("nil BytesInput")
				return
			}
			v.EncodeBytesMixed(w)
		},
		EncodeSnap: func(w *Writer, v []byte, _ int) {
			w.MixedInline()
			w.Bytes(v)
		},
		DecodeSnap: func(r *Reader, _ int) []byte { return r.SDBytes() },
		TypeDesc:   func(_ *Program) (string, error) { return `{"kind":"bytes"}`, nil },
	}
}

// BigIntOps returns ElemOps for BAML `bigint`.
func BigIntOps() ElemOps[*BigIntRef, BigIntInput, *big.Int] {
	return ElemOps[*BigIntRef, BigIntInput, *big.Int]{
		DecodeRef: func(r *Reader, _ int) *BigIntRef { return r.ReadRefBigInt() },
		EncodeIn: func(w *Writer, v BigIntInput, _ int) {
			if v == nil {
				w.Failf("nil BigIntInput")
				return
			}
			v.EncodeBigIntMixed(w)
		},
		EncodeSnap: func(w *Writer, v *big.Int, _ int) {
			w.MixedInline()
			w.Bigint(v)
		},
		DecodeSnap: func(r *Reader, _ int) *big.Int { return r.SDBigint() },
		TypeDesc:   func(_ *Program) (string, error) { return `{"kind":"bigint"}`, nil },
	}
}

// ClassTypeDesc returns the JSON type descriptor for a non-generic class slot.
func ClassTypeDesc(prog *Program, slot int) (string, error) {
	if err := prog.Ensure(); err != nil {
		return "", err
	}
	return fmt.Sprintf(`{"kind":"class","id":%d}`, prog.TypeID(slot)), nil
}

// GenericClassTypeDesc returns the JSON type descriptor for an instantiated
// generic class slot with argDescs.
func GenericClassTypeDesc(prog *Program, slot int, argDescs []string) (string, error) {
	if err := prog.Ensure(); err != nil {
		return "", err
	}
	return fmt.Sprintf(`{"kind":"class","id":%d,"args":[%s]}`, prog.TypeID(slot), strings.Join(argDescs, ",")), nil
}

// AllocTypedClass allocates a live generic class instance described by typeJSON
// using inline mixed field bytes written by writeFields.
func AllocTypedClass(ctx context.Context, prog *Program, typeJSON string, writeFields func(w *Writer)) (*Handle, error) {
	if err := prog.Ensure(); err != nil {
		return nil, err
	}
	w := &Writer{lib: prog.lib, prog: prog}
	writeFields(w)
	if w.Err() != nil {
		err := w.Err()
		w.rollback()
		return nil, err
	}
	h, err := prog.lib.AllocTyped(ctx, []byte(typeJSON), w.B)
	if err != nil {
		w.rollback()
		return nil, err
	}
	w.commit()
	w.unpinAll()
	return h, nil
}

// ReadNamedField reads a field by name dynamically on h (`baml_lib_field_get_by_name`).
func ReadNamedField[T any](ctx context.Context, prog *Program, h *Handle, fieldName string, decode func(*Reader, int) T) (T, error) {
	var zero T
	if prog == nil || h == nil {
		return zero, staleError("field_get_by_name")
	}
	raw, err := prog.lib.FieldGetByName(ctx, h, fieldName)
	if err != nil {
		return zero, err
	}
	r := NewReader(raw, prog)
	out := decode(r, 0)
	if err := r.Done(); err != nil {
		return zero, err
	}
	return out, nil
}

// WriteNamedField writes a field by name dynamically on h (`baml_lib_field_set_by_name`).
func WriteNamedField(ctx context.Context, prog *Program, h *Handle, fieldName string, encode func(*Writer)) error {
	if prog == nil || h == nil {
		return staleError("field_set_by_name")
	}
	w := &Writer{lib: prog.lib, prog: prog}
	encode(w)
	if w.Err() != nil {
		err := w.Err()
		w.rollback()
		return err
	}
	if err := prog.lib.FieldSetByName(ctx, h, fieldName, w.B); err != nil {
		w.rollback()
		return err
	}
	w.commit()
	w.unpinAll()
	return nil
}

// DowncastHandle checks whether h's runtime class type id matches slot.
func DowncastHandle(ctx context.Context, prog *Program, h *Handle, slot int) (*Handle, bool, error) {
	if prog == nil || h == nil {
		return nil, false, staleError("handle_type_id")
	}
	tid, err := prog.lib.HandleTypeID(ctx, h)
	if err != nil {
		return nil, false, err
	}
	if tid != prog.TypeID(slot) {
		return nil, false, nil
	}
	return h, true, nil
}
