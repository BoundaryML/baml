package bamllib

import (
	"context"
	"fmt"
	"math/big"
	"reflect"
	"time"

	baml_go "github.com/boundaryml/baml-go"
)

// IsNilInput reports whether v is either an untyped nil interface or a typed
// nil pointer (e.g., `var t *TeamRef = nil` passed as a `TeamInput` interface).
func IsNilInput(v any) bool {
	if v == nil {
		return true
	}
	rv := reflect.ValueOf(v)
	return rv.Kind() == reflect.Ptr && rv.IsNil()
}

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

func cycleError() error {
	return &baml_go.HandleError{
		Op:       "snapshot",
		Code:     rcErrCycle,
		Kind:     "cycle",
		Message:  "cyclic object graph cannot be snapshotted",
		Sentinel: baml_go.ErrCycle,
	}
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
	EncodeStringSlot(w *Writer)
}

// StringVal adapts a native Go string to StringInput.
type StringVal string

// Str wraps a Go string as a StringInput.
func Str(s string) StringInput { return StringVal(s) }

func (s StringVal) EncodeStringSlot(w *Writer) { w.WriteSlotString(string(s)) }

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

func (s *StringRef) EncodeStringSlot(w *Writer) {
	if s == nil {
		w.Failf("nil *StringRef")
		return
	}
	w.WriteSlotHandle(s.h)
}

func (s *StringRef) Len(ctx context.Context) (int, error) {
	if s == nil || s.h == nil || s.prog == nil {
		return 0, staleError("string_len")
	}
	return s.prog.lib.StringLen(ctx, s.h)
}

// AllocStringRef allocates a live BAML string on the heap from a Go string.
func AllocStringRef(ctx context.Context, prog *Program, s string) (*StringRef, error) {
	if err := prog.Ensure(); err != nil {
		return nil, err
	}
	h, err := prog.lib.StringAlloc(ctx, s)
	if err != nil {
		return nil, err
	}
	return WrapStringRef(prog, h), nil
}

func (s *StringRef) ToGo(ctx context.Context) (string, error) {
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
	EncodeBytesSlot(w *Writer)
}

// BytesVal adapts a []byte to BytesInput.
type BytesVal []byte

// Bytes wraps a []byte as a BytesInput.
func Bytes(b []byte) BytesInput { return BytesVal(b) }

func (b BytesVal) EncodeBytesSlot(w *Writer) { w.WriteSlotBytes([]byte(b)) }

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

func (b *BytesRef) EncodeBytesSlot(w *Writer) {
	if b == nil {
		w.Failf("nil *BytesRef")
		return
	}
	w.WriteSlotHandle(b.h)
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

// AllocBytesRef allocates a live BAML uint8array on the heap from a Go []byte.
func AllocBytesRef(ctx context.Context, prog *Program, b []byte) (*BytesRef, error) {
	if err := prog.Ensure(); err != nil {
		return nil, err
	}
	h, err := prog.lib.BytesAlloc(ctx, b)
	if err != nil {
		return nil, err
	}
	return WrapBytesRef(prog, h), nil
}

func (b *BytesRef) ToGo(ctx context.Context) ([]byte, error) {
	if b == nil || b.h == nil || b.prog == nil {
		return nil, staleError("bytes_read_at")
	}
	if err := checkContextAndPin(ctx, b.h, "bytes_read_at"); err != nil {
		return nil, err
	}
	defer b.h.unpin()
	return b.prog.lib.rawBytesReadAll(ctx, b.h.id)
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
	EncodeBigIntSlot(w *Writer)
}

// BigIntVal adapts *big.Int to BigIntInput.
type BigIntVal struct{ V *big.Int }

// BigIntArg wraps a *big.Int as a BigIntInput.
func BigIntArg(n *big.Int) BigIntInput { return BigIntVal{V: n} }

func (n BigIntVal) EncodeBigIntSlot(w *Writer) { w.WriteSlotBigInt(n.V) }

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

func (n *BigIntRef) EncodeBigIntSlot(w *Writer) {
	if n == nil {
		w.Failf("nil *BigIntRef")
		return
	}
	w.WriteSlotHandle(n.h)
}

// AllocBigIntRef allocates a live BAML bigint on the heap from a Go *big.Int.
func AllocBigIntRef(ctx context.Context, prog *Program, n *big.Int) (*BigIntRef, error) {
	if n == nil {
		return nil, fmt.Errorf("*big.Int is uninitialized (nil)")
	}
	if err := prog.Ensure(); err != nil {
		return nil, err
	}
	neg := n.Sign() < 0
	be := n.Bytes()
	leMag := make([]byte, len(be))
	for i := range be {
		leMag[len(be)-1-i] = be[i]
	}
	h, err := prog.lib.BigIntFromWords(ctx, neg, leMag)
	if err != nil {
		return nil, err
	}
	return WrapBigIntRef(prog, h), nil
}

func (n *BigIntRef) ToGo(ctx context.Context) (*big.Int, error) {
	if n == nil || n.h == nil || n.prog == nil {
		return nil, staleError("bigint_to_words")
	}
	neg, leMag, err := n.prog.lib.BigIntToWords(ctx, n.h)
	if err != nil {
		return nil, err
	}
	return BigIntFromLE(neg, leMag, nil), nil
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

// ListOps supplies typed flat-slot operations for *ListRef[Ref, In, Snap].
type ListOps[Ref, In, Snap any] struct {
	DecodeRef  func(r *Reader) Ref
	EncodeIn   func(w *Writer, v In)
	DecodeSnap func(r *Reader) Snap
}

// ListInput accepts either a native/mixed slice (via Slice(...) / Strings(...))
// or a live *ListRef[Ref, In, Snap].
type ListInput[In any] interface {
	EncodeListSlot(w *Writer, typeJSON []byte, encElem func(*Writer, In))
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

func (s SliceInput[In]) EncodeListSlot(w *Writer, typeJSON []byte, encElem func(*Writer, In)) {
	w.AllocTypedSlot(typeJSON, len(s), func(ew *Writer) {
		for _, elem := range s {
			encElem(ew, elem)
		}
	})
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

func (l *ListRef[Ref, In, Snap]) EncodeListSlot(w *Writer, _ []byte, _ func(*Writer, In)) {
	if l == nil {
		w.Failf("nil *ListRef")
		return
	}
	w.WriteSlotHandle(l.h)
}

func (l *ListRef[Ref, In, Snap]) encodeElem(ctx context.Context, val In) ([]byte, *Writer, error) {
	w := &Writer{ctx: ctx, lib: l.prog.lib, prog: l.prog}
	l.ops.EncodeIn(w, val)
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
	read := l.prog.lib.hv.beginRead()
	defer l.prog.lib.hv.endRead(read)
	raw, err := l.prog.lib.ListGet(ctx, l.h, index)
	if err != nil {
		return zero, err
	}
	r := Reader{B: raw, ctx: ctx, prog: l.prog}
	out := l.ops.DecodeRef(&r)
	if err := r.Done(); err != nil {
		return zero, err
	}
	return out, nil
}

func (l *ListRef[Ref, In, Snap]) Set(ctx context.Context, index int, val In) error {
	if l == nil || l.h == nil || l.prog == nil {
		return staleError("list_set")
	}
	data, w, err := l.encodeElem(ctx, val)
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
	data, w, err := l.encodeElem(ctx, val)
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
	data, w, err := l.encodeElem(ctx, val)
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
	read := l.prog.lib.hv.beginRead()
	defer l.prog.lib.hv.endRead(read)
	raw, ok, err := l.prog.lib.ListPop(ctx, l.h)
	if err != nil || !ok {
		return zero, false, err
	}
	r := Reader{B: raw, ctx: ctx, prog: l.prog}
	out := l.ops.DecodeRef(&r)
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
	read := l.prog.lib.hv.beginRead()
	defer l.prog.lib.hv.endRead(read)
	raw, err := l.prog.lib.ListRemove(ctx, l.h, index)
	if err != nil {
		return zero, err
	}
	r := Reader{B: raw, ctx: ctx, prog: l.prog}
	out := l.ops.DecodeRef(&r)
	if err := r.Done(); err != nil {
		return zero, err
	}
	return out, nil
}

func (l *ListRef[Ref, In, Snap]) Slice(ctx context.Context, start, end int) ([]Ref, error) {
	if l == nil || l.h == nil || l.prog == nil {
		return nil, staleError("list_slice")
	}
	read := l.prog.lib.hv.beginRead()
	defer l.prog.lib.hv.endRead(read)
	raw, err := l.prog.lib.ListSlice(ctx, l.h, start, end)
	if err != nil {
		return nil, err
	}
	r := Reader{B: raw, ctx: ctx, prog: l.prog}
	n := r.Len()
	out := make([]Ref, n)
	for i := range out {
		out[i] = l.ops.DecodeRef(&r)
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

func (l *ListRef[Ref, In, Snap]) ToGo(ctx context.Context) ([]Snap, error) {
	if l == nil || l.h == nil || l.prog == nil {
		return nil, staleError("snapshot")
	}
	if err := checkContextAndPin(ctx, l.h, "snapshot"); err != nil {
		return nil, err
	}
	defer l.h.unpin()
	read := l.prog.lib.hv.beginRead()
	defer l.prog.lib.hv.endRead(read)
	return SnapshotListRaw(ctx, l.prog, l.h.id, map[uint64]struct{}{}, l.ops.DecodeSnap)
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

// MapOps supplies typed flat-slot key/value operations for *MapRef[K, Ref, In, Snap].
type MapOps[K comparable, Ref, In, Snap any] struct {
	EncodeKey  func(w *Writer, k K)
	DecodeKey  func(r *Reader) K
	DecodeRef  func(r *Reader) Ref
	EncodeIn   func(w *Writer, v In)
	DecodeSnap func(r *Reader) Snap
}

// MapInput accepts either a native/mixed Go map (via MapVal(...)) or a live *MapRef.
type MapInput[K comparable, In any] interface {
	EncodeMapSlot(w *Writer, typeJSON []byte, encKey func(*Writer, K), encVal func(*Writer, In))
}

// MapEntriesInput adapts a Go map[K]In to MapInput[K, In].
type MapEntriesInput[K comparable, In any] map[K]In

// MapVal wraps a Go map as a MapInput[K, In].
func MapVal[K comparable, In any](m map[K]In) MapInput[K, In] { return MapEntriesInput[K, In](m) }

func (m MapEntriesInput[K, In]) EncodeMapSlot(w *Writer, typeJSON []byte, encKey func(*Writer, K), encVal func(*Writer, In)) {
	w.AllocTypedSlot(typeJSON, len(m), func(ew *Writer) {
		for k, v := range m {
			encKey(ew, k)
			encVal(ew, v)
		}
	})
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

func (m *MapRef[K, Ref, In, Snap]) EncodeMapSlot(w *Writer, _ []byte, _ func(*Writer, K), _ func(*Writer, In)) {
	if m == nil {
		w.Failf("nil *MapRef")
		return
	}
	w.WriteSlotHandle(m.h)
}

func (m *MapRef[K, Ref, In, Snap]) encodeKey(ctx context.Context, key K) ([]byte, error) {
	w := &Writer{ctx: ctx, lib: m.prog.lib, prog: m.prog}
	m.ops.EncodeKey(w, key)
	if w.Err() != nil {
		err := w.Err()
		w.rollback()
		return nil, err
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
	kb, err := m.encodeKey(ctx, key)
	if err != nil {
		return false, err
	}
	return m.prog.lib.MapHas(ctx, m.h, kb)
}

func (m *MapRef[K, Ref, In, Snap]) Get(ctx context.Context, key K) (Ref, bool, error) {
	var zero Ref
	if m == nil || m.h == nil || m.prog == nil {
		return zero, false, staleError("map_get")
	}
	kb, err := m.encodeKey(ctx, key)
	if err != nil {
		return zero, false, err
	}
	read := m.prog.lib.hv.beginRead()
	defer m.prog.lib.hv.endRead(read)
	raw, ok, err := m.prog.lib.MapGet(ctx, m.h, kb)
	if err != nil || !ok {
		return zero, false, err
	}
	r := Reader{B: raw, ctx: ctx, prog: m.prog}
	out := m.ops.DecodeRef(&r)
	if err := r.Done(); err != nil {
		return zero, false, err
	}
	return out, true, nil
}

func (m *MapRef[K, Ref, In, Snap]) Set(ctx context.Context, key K, val In) error {
	if m == nil || m.h == nil || m.prog == nil {
		return staleError("map_set")
	}
	kb, err := m.encodeKey(ctx, key)
	if err != nil {
		return err
	}
	vw := &Writer{ctx: ctx, lib: m.prog.lib, prog: m.prog}
	m.ops.EncodeIn(vw, val)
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
	kb, err := m.encodeKey(ctx, key)
	if err != nil {
		return zero, false, err
	}
	read := m.prog.lib.hv.beginRead()
	defer m.prog.lib.hv.endRead(read)
	raw, ok, err := m.prog.lib.MapDelete(ctx, m.h, kb)
	if err != nil || !ok {
		return zero, false, err
	}
	r := Reader{B: raw, ctx: ctx, prog: m.prog}
	out := m.ops.DecodeRef(&r)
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
	r := Reader{B: raw, ctx: ctx, prog: m.prog}
	n := r.Len()
	out := make([]K, n)
	for i := range out {
		out[i] = m.ops.DecodeKey(&r)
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
	read := m.prog.lib.hv.beginRead()
	defer m.prog.lib.hv.endRead(read)
	raw, err := m.prog.lib.MapEntries(ctx, m.h)
	if err != nil {
		return nil, err
	}
	r := Reader{B: raw, ctx: ctx, prog: m.prog}
	n := r.Len()
	out := make([]MapEntry[K, Ref], n)
	for i := range out {
		k := m.ops.DecodeKey(&r)
		v := m.ops.DecodeRef(&r)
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

func (m *MapRef[K, Ref, In, Snap]) ToGo(ctx context.Context) (map[K]Snap, error) {
	if m == nil || m.h == nil || m.prog == nil {
		return nil, staleError("snapshot")
	}
	if err := checkContextAndPin(ctx, m.h, "snapshot"); err != nil {
		return nil, err
	}
	defer m.h.unpin()
	read := m.prog.lib.hv.beginRead()
	defer m.prog.lib.hv.endRead(read)
	return SnapshotMapRaw(ctx, m.prog, m.h.id, map[uint64]struct{}{}, m.ops.DecodeKey, m.ops.DecodeSnap)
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

// ---------------------------------------------------------------- TupleRef (typed 2 + generic)

// Tuple2Ref is a live handle to a 2-element BAML tuple.
type Tuple2Ref[R0, R1, S0, S1 any] struct {
	ObjectHandle
	decode0 func(*Reader) R0
	decode1 func(*Reader) R1
	snap0   func(*Reader) S0
	snap1   func(*Reader) S1
}

func WrapTuple2Ref[R0, R1, S0, S1 any](
	prog *Program,
	h *Handle,
	d0 func(*Reader) R0,
	d1 func(*Reader) R1,
	s0 func(*Reader) S0,
	s1 func(*Reader) S1,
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
	read := t.prog.lib.hv.beginRead()
	defer t.prog.lib.hv.endRead(read)
	raw, err := t.prog.lib.TupleGet(ctx, t.h, 0)
	if err != nil {
		return zero, err
	}
	r := Reader{B: raw, ctx: ctx, prog: t.prog}
	out := t.decode0(&r)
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
	read := t.prog.lib.hv.beginRead()
	defer t.prog.lib.hv.endRead(read)
	raw, err := t.prog.lib.TupleGet(ctx, t.h, 1)
	if err != nil {
		return zero, err
	}
	r := Reader{B: raw, ctx: ctx, prog: t.prog}
	out := t.decode1(&r)
	if err := r.Done(); err != nil {
		return zero, err
	}
	return out, nil
}

func (t *Tuple2Ref[R0, R1, S0, S1]) ToGo(ctx context.Context) (S0, S1, error) {
	var z0 S0
	var z1 S1
	if t == nil || t.h == nil || t.prog == nil {
		return z0, z1, staleError("snapshot")
	}
	if err := checkContextAndPin(ctx, t.h, "snapshot"); err != nil {
		return z0, z1, err
	}
	defer t.h.unpin()
	read := t.prog.lib.hv.beginRead()
	defer t.prog.lib.hv.endRead(read)
	return SnapshotTuple2Raw(ctx, t.prog, t.h.id, map[uint64]struct{}{}, t.snap0, t.snap1)
}

// TupleRef is a general live handle for arbitrary-arity BAML tuples.
type TupleRef struct {
	ObjectHandle
	decoders []func(*Reader) any
	snaps    []func(*Reader) any
}

func WrapTupleRef(
	prog *Program,
	h *Handle,
	decoders []func(*Reader) any,
	snaps []func(*Reader) any,
) *TupleRef {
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
	read := t.prog.lib.hv.beginRead()
	defer t.prog.lib.hv.endRead(read)
	raw, err := t.prog.lib.TupleGet(ctx, t.h, index)
	if err != nil {
		return nil, err
	}
	r := Reader{B: raw, ctx: ctx, prog: t.prog}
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

func (t *TupleRef) ToGo(ctx context.Context) ([]any, error) {
	if t == nil || t.h == nil || t.prog == nil {
		return nil, staleError("snapshot")
	}
	if err := checkContextAndPin(ctx, t.h, "snapshot"); err != nil {
		return nil, err
	}
	defer t.h.unpin()
	read := t.prog.lib.hv.beginRead()
	defer t.prog.lib.hv.endRead(read)
	visiting := map[uint64]struct{}{}
	return SnapshotTupleRaw(ctx, t.prog, t.h.id, visiting, t.snaps)
}

// ---------------------------------------------------------------- FutureRef

// FutureRef is a live handle to an in-flight BAML Future<T, E>.
type FutureRef[Ref any] struct {
	ObjectHandle
	decodeRef func(*Reader) Ref
}

// WrapFutureRef interns a *FutureRef[Ref] for h.
func WrapFutureRef[Ref any](prog *Program, h *Handle, decodeRef func(*Reader) Ref) *FutureRef[Ref] {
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
	status, data, doneRead, err := f.prog.lib.FutureAwait(ctx, f.h, f.prog, timeoutMs)
	defer doneRead()
	if err != nil {
		return zero, err
	}
	if status != StatusReturned {
		return zero, f.prog.statusError(ctx, status, data)
	}
	r := Reader{B: data, ctx: ctx, prog: f.prog}
	out := f.decodeRef(&r)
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

// ---------------------------------------------------------------- Alloc, Field & Go-side Snapshot helpers

// AllocClass allocates a live class instance for type slot from
// `u32 fieldCount + fieldCount flat slots`.
func AllocClass(ctx context.Context, prog *Program, slot int, fieldCount int, writeFields func(w *Writer)) (*Handle, error) {
	if err := prog.Ensure(); err != nil {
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

// ReadClassField reads field fieldIdx of class slot from h as one flat slot.
func ReadClassField[T any](ctx context.Context, prog *Program, h *Handle, slot int, fieldIdx uint32, decode func(*Reader) T) (T, error) {
	var zero T
	if prog == nil || h == nil {
		return zero, staleError("field_get")
	}
	read := prog.lib.hv.beginRead()
	defer prog.lib.hv.endRead(read)
	raw, err := prog.lib.FieldGet(ctx, h, prog.TypeID(slot), fieldIdx)
	if err != nil {
		return zero, err
	}
	r := Reader{B: raw, ctx: ctx, prog: prog}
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

// SnapshotClass walks a live class instance handle in Go via InstanceFields
// with cycle detection (ErrCycle) and immediate release of temporary child handles.
func SnapshotClass[T any](
	ctx context.Context,
	prog *Program,
	h *Handle,
	slot int,
	fieldCount int,
	decodeFields func(r *Reader) T,
) (T, error) {
	var zero T
	if prog == nil || h == nil {
		return zero, staleError("snapshot")
	}
	if err := checkContextAndPin(ctx, h, "snapshot"); err != nil {
		return zero, err
	}
	defer h.unpin()
	read := prog.lib.hv.beginRead()
	defer prog.lib.hv.endRead(read)
	return SnapshotClassRaw(ctx, prog, h.id, slot, fieldCount, map[uint64]struct{}{}, decodeFields)
}

// SnapshotClassRaw snapshots raw class instance handle rawID via InstanceFields,
// enforcing cycle detection in visiting and releasing any unread trailing child
// handles on early exit.
func SnapshotClassRaw[T any](
	ctx context.Context,
	prog *Program,
	rawID uint64,
	slot int,
	fieldCount int,
	visiting map[uint64]struct{},
	decodeFields func(r *Reader) T,
) (T, error) {
	var zero T
	if _, seen := visiting[rawID]; seen {
		return zero, cycleError()
	}
	visiting[rawID] = struct{}{}
	defer delete(visiting, rawID)
	raw, err := prog.lib.rawInstanceFields(ctx, rawID, prog.TypeID(slot))
	if err != nil {
		return zero, err
	}
	r := Reader{B: raw, ctx: ctx, prog: prog, visiting: visiting}
	defer r.ReleaseRemainingRawHandles(prog.lib)
	if !r.Count(fieldCount) {
		return zero, r.Err()
	}
	out := decodeFields(&r)
	if err := r.Done(); err != nil {
		return zero, err
	}
	return out, nil
}

// SnapshotListRaw snapshots raw list handle rawID via ListSlice(0, MaxUint64).
func SnapshotListRaw[Snap any](
	ctx context.Context,
	prog *Program,
	rawID uint64,
	visiting map[uint64]struct{},
	decElem func(r *Reader) Snap,
) ([]Snap, error) {
	if _, seen := visiting[rawID]; seen {
		return nil, cycleError()
	}
	visiting[rawID] = struct{}{}
	defer delete(visiting, rawID)
	raw, err := prog.lib.rawListSliceAll(ctx, rawID)
	if err != nil {
		return nil, err
	}
	r := Reader{B: raw, ctx: ctx, prog: prog, visiting: visiting}
	defer r.ReleaseRemainingRawHandles(prog.lib)
	n := r.Len()
	out := make([]Snap, n)
	for i := 0; i < n && r.Err() == nil; i++ {
		out[i] = decElem(&r)
	}
	if err := r.Done(); err != nil {
		return nil, err
	}
	return out, nil
}

// SnapshotMapRaw snapshots raw map handle rawID via MapEntries.
func SnapshotMapRaw[K comparable, Snap any](
	ctx context.Context,
	prog *Program,
	rawID uint64,
	visiting map[uint64]struct{},
	decKey func(*Reader) K,
	decVal func(*Reader) Snap,
) (map[K]Snap, error) {
	if _, seen := visiting[rawID]; seen {
		return nil, cycleError()
	}
	visiting[rawID] = struct{}{}
	defer delete(visiting, rawID)
	raw, err := prog.lib.rawMapEntries(ctx, rawID)
	if err != nil {
		return nil, err
	}
	r := Reader{B: raw, ctx: ctx, prog: prog, visiting: visiting}
	defer r.ReleaseRemainingRawHandles(prog.lib)
	n := r.Len()
	out := make(map[K]Snap, n)
	for i := 0; i < n && r.Err() == nil; i++ {
		k := decKey(&r)
		if r.Err() != nil {
			break
		}
		out[k] = decVal(&r)
	}
	if err := r.Done(); err != nil {
		return nil, err
	}
	return out, nil
}

// SnapshotTuple2Raw snapshots a 2-tuple raw handle via TupleElements.
func SnapshotTuple2Raw[S0, S1 any](
	ctx context.Context,
	prog *Program,
	rawID uint64,
	visiting map[uint64]struct{},
	snap0 func(*Reader) S0,
	snap1 func(*Reader) S1,
) (S0, S1, error) {
	var z0 S0
	var z1 S1
	if _, seen := visiting[rawID]; seen {
		return z0, z1, cycleError()
	}
	visiting[rawID] = struct{}{}
	defer delete(visiting, rawID)
	raw, err := prog.lib.rawTupleElements(ctx, rawID)
	if err != nil {
		return z0, z1, err
	}
	r := Reader{B: raw, ctx: ctx, prog: prog, visiting: visiting}
	defer r.ReleaseRemainingRawHandles(prog.lib)
	if !r.Count(2) {
		return z0, z1, r.Err()
	}
	v0 := snap0(&r)
	v1 := snap1(&r)
	if err := r.Done(); err != nil {
		return z0, z1, err
	}
	return v0, v1, nil
}

// SnapshotTupleRaw snapshots an arbitrary-arity tuple raw handle via TupleElements.
func SnapshotTupleRaw(
	ctx context.Context,
	prog *Program,
	rawID uint64,
	visiting map[uint64]struct{},
	snaps []func(*Reader) any,
) ([]any, error) {
	if _, seen := visiting[rawID]; seen {
		return nil, cycleError()
	}
	visiting[rawID] = struct{}{}
	defer delete(visiting, rawID)
	raw, err := prog.lib.rawTupleElements(ctx, rawID)
	if err != nil {
		return nil, err
	}
	r := Reader{B: raw, ctx: ctx, prog: prog, visiting: visiting}
	defer r.ReleaseRemainingRawHandles(prog.lib)
	n := r.Len()
	out := make([]any, n)
	for i := 0; i < n && r.Err() == nil; i++ {
		if i < len(snaps) && snaps[i] != nil {
			out[i] = snaps[i](&r)
		} else {
			out[i] = r.ReadSlotMaterialized(0)
		}
	}
	if err := r.Done(); err != nil {
		return nil, err
	}
	return out, nil
}

// DecodeMapStringKey reads a flat SlotString map key.
func DecodeMapStringKey(r *Reader) string { return r.ReadSlotStringLeaf() }

// EncodeMapStringKey writes a flat SlotString map key.
func EncodeMapStringKey(w *Writer, k string) { w.WriteSlotString(k) }

// ReadRefString reads SlotRefHandle(HandleKindString) and wraps it as *StringRef.
func (r *Reader) ReadRefString() *StringRef {
	h := r.ReadSlotRefHandle(HandleKindString, -1)
	if r.Err() != nil || h == nil {
		return nil
	}
	return WrapStringRef(r.prog, h)
}

// ReadRefBytes reads SlotRefHandle(HandleKindBytes) and wraps it as *BytesRef.
func (r *Reader) ReadRefBytes() *BytesRef {
	h := r.ReadSlotRefHandle(HandleKindBytes, -1)
	if r.Err() != nil || h == nil {
		return nil
	}
	return WrapBytesRef(r.prog, h)
}

// ReadRefBigInt reads SlotRefHandle(HandleKindBigInt) and wraps it as *BigIntRef.
func (r *Reader) ReadRefBigInt() *BigIntRef {
	h := r.ReadSlotRefHandle(HandleKindBigInt, -1)
	if r.Err() != nil || h == nil {
		return nil
	}
	return WrapBigIntRef(r.prog, h)
}

// UnexpectedRefType formats a type mismatch error for generated wrappers.
func UnexpectedRefType(expected string, got any) error {
	return fmt.Errorf("expected %s, got %T", expected, got)
}

// ---- Reader-based flat-slot container materializers (for plain Go values & generic codecs) ----

// ReadInstanceSlots reads a SlotRefHandle(HandleKindInstance, slot), fetches
// all fields via InstanceFields, checks count == fieldCount, invokes fn on the
// field Reader, and releases the temporary instance handle (plus any unread
// child handles on error) with cycle detection.
func ReadInstanceSlots(r *Reader, slot int, fieldCount int, fn func(fr *Reader)) {
	rawID := r.ReadRawSlotRefHandle(HandleKindInstance, slot)
	if r.Err() != nil || rawID == 0 {
		return
	}
	lib := r.prog.lib
	defer r.releaseSlotRaw(rawID)
	visiting := r.Visiting()
	if _, seen := visiting[rawID]; seen {
		r.Fail(cycleError())
		return
	}
	visiting[rawID] = struct{}{}
	defer delete(visiting, rawID)
	raw, err := lib.rawInstanceFields(r.Context(), rawID, r.prog.TypeID(slot))
	if err != nil {
		r.Fail(err)
		return
	}
	fr := Reader{B: raw, ctx: r.Context(), prog: r.prog, visiting: visiting}
	defer fr.ReleaseRemainingRawHandles(lib)
	if !fr.Count(fieldCount) {
		r.Fail(fr.Err())
		return
	}
	fn(&fr)
	if err := fr.Done(); err != nil {
		r.Fail(err)
	}
}

// ReadListSlots reads a SlotRefHandle(HandleKindList), fetches all elements
// via ListSlice(0, MaxUint64), decodes each element with decElem, and releases
// the temporary list handle with cycle detection.
func ReadListSlots[T any](r *Reader, decElem func(*Reader) T) []T {
	rawID := r.ReadRawSlotRefHandle(HandleKindList, -1)
	if r.Err() != nil || rawID == 0 {
		return nil
	}
	lib := r.prog.lib
	defer r.releaseSlotRaw(rawID)
	visiting := r.Visiting()
	if _, seen := visiting[rawID]; seen {
		r.Fail(cycleError())
		return nil
	}
	visiting[rawID] = struct{}{}
	defer delete(visiting, rawID)
	raw, err := lib.rawListSliceAll(r.Context(), rawID)
	if err != nil {
		r.Fail(err)
		return nil
	}
	lr := Reader{B: raw, ctx: r.Context(), prog: r.prog, visiting: visiting}
	defer lr.ReleaseRemainingRawHandles(lib)
	n := lr.Len()
	out := make([]T, n)
	for i := 0; i < n && lr.Err() == nil; i++ {
		out[i] = decElem(&lr)
	}
	if err := lr.Done(); err != nil {
		r.Fail(err)
		return nil
	}
	return out
}

// ReadMapSlots reads a SlotRefHandle(HandleKindMap), fetches all entries via
// MapEntries, decodes each (key, val) pair, and releases the temporary map
// handle with cycle detection.
func ReadMapSlots[K comparable, V any](r *Reader, decKey func(*Reader) K, decVal func(*Reader) V) map[K]V {
	rawID := r.ReadRawSlotRefHandle(HandleKindMap, -1)
	if r.Err() != nil || rawID == 0 {
		return nil
	}
	lib := r.prog.lib
	defer r.releaseSlotRaw(rawID)
	visiting := r.Visiting()
	if _, seen := visiting[rawID]; seen {
		r.Fail(cycleError())
		return nil
	}
	visiting[rawID] = struct{}{}
	defer delete(visiting, rawID)
	raw, err := lib.rawMapEntries(r.Context(), rawID)
	if err != nil {
		r.Fail(err)
		return nil
	}
	mr := Reader{B: raw, ctx: r.Context(), prog: r.prog, visiting: visiting}
	defer mr.ReleaseRemainingRawHandles(lib)
	n := mr.Len()
	out := make(map[K]V, n)
	for i := 0; i < n && mr.Err() == nil; i++ {
		k := decKey(&mr)
		if mr.Err() != nil {
			break
		}
		out[k] = decVal(&mr)
	}
	if err := mr.Done(); err != nil {
		r.Fail(err)
		return nil
	}
	return out
}

// ReadTupleSlots reads a SlotRefHandle(HandleKindTuple), fetches all elements
// via TupleElements, verifies count == n, invokes fn on the element Reader,
// and releases the temporary tuple handle with cycle detection.
func ReadTupleSlots(r *Reader, n int, fn func(tr *Reader)) {
	rawID := r.ReadRawSlotRefHandle(HandleKindTuple, -1)
	if r.Err() != nil || rawID == 0 {
		return
	}
	lib := r.prog.lib
	defer r.releaseSlotRaw(rawID)
	visiting := r.Visiting()
	if _, seen := visiting[rawID]; seen {
		r.Fail(cycleError())
		return
	}
	visiting[rawID] = struct{}{}
	defer delete(visiting, rawID)
	raw, err := lib.rawTupleElements(r.Context(), rawID)
	if err != nil {
		r.Fail(err)
		return
	}
	tr := Reader{B: raw, ctx: r.Context(), prog: r.prog, visiting: visiting}
	defer tr.ReleaseRemainingRawHandles(lib)
	if !tr.Count(n) {
		r.Fail(tr.Err())
		return
	}
	fn(&tr)
	if err := tr.Done(); err != nil {
		r.Fail(err)
	}
}

// AllocGenericClassSlot allocates a generic class instance described by typ
// via baml_lib_alloc_typed and emits SlotHandle into w.
func AllocGenericClassSlot(w *Writer, typ func(*Program) (any, error), fieldCount int, writeFields func(*Writer)) {
	tj, err := codecTypeJSON(w.program(), typ)
	if err != nil {
		w.Fail(err)
		return
	}
	w.AllocTypedSlot(tj, fieldCount, writeFields)
}
