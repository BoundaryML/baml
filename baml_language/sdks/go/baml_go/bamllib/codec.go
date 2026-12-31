package bamllib

// Writer and Reader for the Format v7 flat handles-only wire protocol
// (`bex2_boundary/src/format.rs`). Every value crossing the boundary in either
// direction is a single flat tagged slot: scalars and leaves (`null`, `bool`,
// `int`, `float`, `string`, `bytes`, `bigint`, `enum`) cross inline in both
// directions, and composite/stateful heap objects (`Instance`, `List`, `Map`,
// `Tuple`, `Opaque`, `Function`, `Future`) cross strictly as live handles.

import (
	"context"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"math/big"
	"sort"
	"strconv"
	"unicode/utf8"
)

// MaxDepth bounds recursive Go-side checks.
const MaxDepth = 256

// Unified Format v7 flat wire slot tags (strictly non-recursive).
const (
	SlotNull         uint8 = 0
	SlotBool         uint8 = 1
	SlotInt          uint8 = 2
	SlotFloat        uint8 = 3
	SlotString       uint8 = 4
	SlotBytes        uint8 = 5
	SlotBigInt       uint8 = 6
	SlotEnum         uint8 = 7
	SlotUnlistedEnum uint8 = 8
	SlotHandle       uint8 = 9
	SlotRefHandle    uint8 = 10
	SlotHostFunction uint8 = 11
	SlotHostValue    uint8 = 12
	SlotType         uint8 = 13
	SlotOmitted      uint8 = 14
	SlotPanicRecord  uint8 = 15
)

// Writer appends flat Format v7 slots. Its buffer belongs to the call or op
// that created it; never keep a Writer after the call/op returns.
//
// Everything handed to the library (host functions, host value counts,
// handles) is recorded so rollback gives it back cleanly on error, and
// unpinAll releases pins once the library has accepted the bytes.
type Writer struct {
	B   []byte
	err error
	arg string

	ctx    context.Context
	lib    *Library
	prog   *Program
	fns    []uint64  // host functions registered by this write
	tokens []uint64  // host value sends counted by this write
	pins   []*Handle // user handles pinned until bytes are accepted

	// Effective instantiated parameter types when a generic call supplies
	// WithTypeArg overrides.
	paramTypes []ParamDesc
	paramIndex int
}

// TryOmitted consumes an omitted optional argument tag (SlotOmitted) if present.
func (r *Reader) TryOmitted() bool {
	if r.err == nil && r.P < len(r.B) && r.B[r.P] == SlotOmitted {
		r.P++
		return true
	}
	return false
}

// Context returns the context for this write.
func (w *Writer) Context() context.Context {
	if w.ctx != nil {
		return w.ctx
	}
	return context.Background()
}

func (w *Writer) subWriter() Writer {
	return Writer{ctx: w.ctx, lib: w.lib, prog: w.prog}
}

// WriteSlotNull writes SlotNull (0).
func (w *Writer) WriteSlotNull() { w.U8(SlotNull) }

// WriteSlotBool writes SlotBool (1) + u8.
func (w *Writer) WriteSlotBool(v bool) {
	w.U8(SlotBool)
	w.Bool(v)
}

// WriteSlotInt writes SlotInt (2) + i64 LE.
func (w *Writer) WriteSlotInt(v int64) {
	w.U8(SlotInt)
	w.I64(v)
}

// WriteSlotFloat writes SlotFloat (3) + f64 LE.
func (w *Writer) WriteSlotFloat(v float64) {
	w.U8(SlotFloat)
	w.F64(v)
}

// WriteSlotString writes SlotString (4) + u32 len + UTF-8.
func (w *Writer) WriteSlotString(s string) {
	w.U8(SlotString)
	w.String(s)
}

// WriteSlotBytes writes SlotBytes (5) + u32 len + raw bytes.
func (w *Writer) WriteSlotBytes(b []byte) {
	w.U8(SlotBytes)
	w.Bytes(b)
}

// WriteSlotBigInt writes SlotBigInt (6) + u8 neg + u32 len + LE mag bytes.
func (w *Writer) WriteSlotBigInt(x *big.Int) {
	w.U8(SlotBigInt)
	w.Bigint(x)
}

// WriteSlotEnum writes SlotEnum (7) + u32 typeID + u32 variantIdx.
func (w *Writer) WriteSlotEnum(typeID, variantIdx uint32) {
	w.U8(SlotEnum)
	w.U32(typeID)
	w.U32(variantIdx)
}

// WriteSlotUnlistedEnum writes SlotUnlistedEnum (8) + str enumName + str variantName.
func (w *Writer) WriteSlotUnlistedEnum(enumName, variantName string) {
	w.U8(SlotUnlistedEnum)
	w.String(enumName)
	w.String(variantName)
}

// WriteSlotHandle writes SlotHandle (9) + u64 handleID and pins h until the
// bytes are accepted or rolled back.
func (w *Writer) WriteSlotHandle(h *Handle) {
	w.U8(SlotHandle)
	w.Handle(h)
}

// WriteSlotMedia allocates a live BAML media class instance (5 optional fields:
// url, bytes, base64, mime_type, file_name) and writes it as SlotHandle.
func (w *Writer) WriteSlotMedia(p *Program, slot int, url *string, rawBytes []byte, b64, mimeType, fileName *string) {
	if w.err != nil {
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
	h, err := p.Library().Alloc(w.Context(), p.TypeID(slot), sw.B)
	if err != nil {
		w.Fail(err)
		return
	}
	w.WriteSlotHandle(h)
	h.Release()
}

// ReadSlotMedia reads a live BAML media class handle slot and extracts its 5
// optional fields (url, bytes, base64, mime_type, file_name).
func (r *Reader) ReadSlotMedia(p *Program, slot int) (url *string, rawBytes []byte, b64, mimeType, fileName *string) {
	h := r.ReadSlotRefHandle(HandleKindInstance, slot)
	if r.err != nil || h == nil {
		return nil, nil, nil, nil, nil
	}
	return r.ReadMediaHandle(p, slot, h)
}

// ReadMediaHandle extracts the 5 optional fields from an already-adopted media
// class handle h and releases h.
func (r *Reader) ReadMediaHandle(p *Program, slot int, h *Handle) (url *string, rawBytes []byte, b64, mimeType, fileName *string) {
	if h == nil {
		return nil, nil, nil, nil, nil
	}
	defer h.Release()
	ctx := r.ctx
	if ctx == nil {
		ctx = context.Background()
	}
	tid := p.TypeID(slot)
	readOptStr := func(idx uint32) *string {
		if r.err != nil {
			return nil
		}
		b, err := p.Library().FieldGet(ctx, h, tid, idx)
		if err != nil {
			r.Fail(err)
			return nil
		}
		fr := Reader{B: b, ctx: ctx, prog: p}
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
	url = readOptStr(0)
	if r.err == nil {
		b, err := p.Library().FieldGet(ctx, h, tid, 1)
		if err != nil {
			r.Fail(err)
		} else {
			fr := Reader{B: b, ctx: ctx, prog: p}
			if fr.PeekSlotTag() != int(SlotNull) {
				rawBytes = fr.ReadSlotBytes()
				if fr.err != nil {
					r.Fail(fr.err)
				}
			}
		}
	}
	b64 = readOptStr(2)
	mimeType = readOptStr(3)
	fileName = readOptStr(4)
	return url, rawBytes, b64, mimeType, fileName
}

// WriteSlotHostFn registers fn and writes SlotHostFunction (11) + u64 id.
func (w *Writer) WriteSlotHostFn(p *Program, fn HostFn) {
	if fn == nil {
		w.Failf("host callable is nil")
		return
	}
	if w.lib == nil {
		w.Failf("a Go function can only be passed in a call")
		return
	}
	if err := w.lib.startPump(); err != nil {
		w.Fail(err)
		return
	}
	id := w.lib.registerHostFn(p, fn)
	w.fns = append(w.fns, id)
	w.U8(SlotHostFunction)
	w.U64(id)
}

// WriteSlotHostValue registers/retains a host value token and writes
// SlotHostValue (12) + u64 token.
func (w *Writer) WriteSlotHostValue(key, value any) {
	if w.lib == nil {
		w.Failf("a host value can only be sent in a call")
		return
	}
	if err := w.lib.startPump(); err != nil {
		w.Fail(err)
		return
	}
	token := w.lib.hv.send(key, value)
	w.tokens = append(w.tokens, token)
	w.U8(SlotHostValue)
	w.U64(token)
}

// WriteSlotType writes SlotType (13) + u32 len + UTF-8 JSON.
func (w *Writer) WriteSlotType(typeJSON string) {
	w.U8(SlotType)
	w.String(typeJSON)
}

// WriteSlotOmitted writes SlotOmitted (14) for an omitted default export arg.
func (w *Writer) WriteSlotOmitted() { w.U8(SlotOmitted) }

// Handle writes a raw u64 handle id (used for cancel tokens and SlotHandle)
// and pins h until the call/op accepts the bytes.
func (w *Writer) Handle(h *Handle) {
	if h == nil {
		w.Failf("uninitialized BAML handle")
		return
	}
	if h.ID() == 0 || h.lib != w.lib || !h.pin() {
		w.Failf("only a value the BAML library returned (and that is not released) can be sent back")
		return
	}
	w.pins = append(w.pins, h)
	w.U64(h.id)
}

// Type JSON helpers for baml_lib_alloc_typed.

func ClassTypeJSON(p *Program, slot int) []byte {
	return []byte(`{"kind":"class","id":` + strconv.FormatUint(uint64(p.TypeID(slot)), 10) + `}`)
}

func EnumTypeJSON(p *Program, slot int) []byte {
	return []byte(`{"kind":"enum","id":` + strconv.FormatUint(uint64(p.TypeID(slot)), 10) + `}`)
}

func ListTypeJSON(of []byte) []byte {
	out := make([]byte, 0, len(of)+22)
	out = append(out, `{"kind":"list","of":`...)
	out = append(out, of...)
	out = append(out, '}')
	return out
}

func MapTypeJSON(key, val []byte) []byte {
	out := make([]byte, 0, len(key)+len(val)+32)
	out = append(out, `{"kind":"map","key":`...)
	out = append(out, key...)
	out = append(out, `,"value":`...)
	out = append(out, val...)
	out = append(out, '}')
	return out
}

func OptionalTypeJSON(of []byte) []byte {
	out := make([]byte, 0, len(of)+26)
	out = append(out, `{"kind":"optional","of":`...)
	out = append(out, of...)
	out = append(out, '}')
	return out
}

func TupleTypeJSON(items ...[]byte) []byte {
	out := append([]byte(nil), `{"kind":"tuple","items":[`...)
	for i, it := range items {
		if i > 0 {
			out = append(out, ',')
		}
		out = append(out, it...)
	}
	out = append(out, "]}"...)
	return out
}

func UnionTypeJSON(members ...[]byte) []byte {
	out := append([]byte(nil), `{"kind":"union","members":[`...)
	for i, m := range members {
		if i > 0 {
			out = append(out, ',')
		}
		out = append(out, m...)
	}
	out = append(out, "]}"...)
	return out
}

func MarshalTypeJSON(v any) ([]byte, error) { return json.Marshal(v) }

// pinHandle pins a handle whose id is present in forwarded reply bytes.
func (w *Writer) pinHandle(h *Handle) bool {
	if h == nil || h.ID() == 0 || h.lib != w.lib || !h.pin() {
		return false
	}
	w.pins = append(w.pins, h)
	return true
}

// retainToken counts one more send of a token carried by forwarded bytes.
func (w *Writer) retainToken(token uint64, value any) {
	w.lib.hv.retain(token, value)
	w.tokens = append(w.tokens, token)
}

// commit keeps what the write handed over (the bytes reached the library).
func (w *Writer) commit() {
	w.fns = w.fns[:0]
	w.tokens = w.tokens[:0]
}

// rollback gives back what the write handed over (the bytes never reached
// the library).
func (w *Writer) rollback() {
	if w.lib != nil {
		w.lib.unregisterHostFns(w.fns)
		for _, token := range w.tokens {
			w.lib.hv.drop(token)
		}
	}
	w.fns = w.fns[:0]
	w.tokens = w.tokens[:0]
	w.unpinAll()
}

func (w *Writer) unpinAll() {
	for i, h := range w.pins {
		h.unpin()
		w.pins[i] = nil
	}
	w.pins = w.pins[:0]
}

// discard drops what was written so far (a reply being replaced).
func (w *Writer) discard() {
	lib, prog, ctx := w.lib, w.prog, w.ctx
	w.rollback()
	w.B = w.B[:0]
	w.err = nil
	w.lib, w.prog, w.ctx = lib, prog, ctx
}

func (w *Writer) U8(x uint8)    { w.B = append(w.B, x) }
func (w *Writer) U32(x uint32)  { w.B = binary.LittleEndian.AppendUint32(w.B, x) }
func (w *Writer) U64(x uint64)  { w.B = binary.LittleEndian.AppendUint64(w.B, x) }
func (w *Writer) I64(x int64)   { w.B = binary.LittleEndian.AppendUint64(w.B, uint64(x)) }
func (w *Writer) F64(x float64) { w.B = binary.LittleEndian.AppendUint64(w.B, math.Float64bits(x)) }

func (w *Writer) Bool(x bool) {
	if x {
		w.B = append(w.B, 1)
	} else {
		w.B = append(w.B, 0)
	}
}

// Len writes a u32 count. A count over u32 is an error.
func (w *Writer) Len(n int) {
	if uint64(n) > math.MaxUint32 {
		w.Fail(errors.New("value too long for the byte format"))
		n = 0
	}
	w.U32(uint32(n))
}

func (w *Writer) String(s string) {
	w.Len(len(s))
	w.B = append(w.B, s...)
}

func (w *Writer) Bytes(b []byte) {
	w.Len(len(b))
	w.B = append(w.B, b...)
}

// Bigint writes a sign byte and the magnitude, little-endian.
func (w *Writer) Bigint(x *big.Int) {
	if x == nil {
		w.Fail(errors.New("*big.Int is uninitialized (nil)"))
		return
	}
	if x.Sign() < 0 {
		w.U8(1)
	} else {
		w.U8(0)
	}
	be := x.Bytes() // big-endian magnitude, shortest
	w.Len(len(be))
	for i := len(be) - 1; i >= 0; i-- {
		w.B = append(w.B, be[i])
	}
}

// Arg names the argument written next, for encoding errors.
func (w *Writer) Arg(name string) {
	w.arg = name
	if w.paramTypes != nil {
		w.paramIndex++
	}
}

func (w *Writer) currentParamType() *TypeNode {
	if w.paramTypes != nil && w.paramIndex >= 0 && w.paramIndex < len(w.paramTypes) {
		return w.paramTypes[w.paramIndex].Type
	}
	return nil
}

// Fail records the first encoding error.
func (w *Writer) Fail(err error) {
	if w.err == nil {
		if w.arg != "" {
			err = fmt.Errorf("argument %q: %w", w.arg, err)
		}
		w.err = err
	}
}

// MismatchError is an argument whose value does not have the declared type.
type MismatchError struct{ Message string }

func (e *MismatchError) Error() string { return e.Message }

// FailMismatch records a type mismatch of the argument being written.
func (w *Writer) FailMismatch(format string, args ...any) {
	w.Fail(&MismatchError{Message: fmt.Sprintf(format, args...)})
}

// Failf records a formatted encoding error.
func (w *Writer) Failf(format string, args ...any) { w.Fail(fmt.Errorf(format, args...)) }

func (w *Writer) Err() error { return w.err }

func (w *Writer) reset() {
	w.B = w.B[:0]
	w.err = nil
	w.arg = ""
	w.fns = w.fns[:0]
	w.tokens = w.tokens[:0]
	for i := range w.pins {
		w.pins[i] = nil
	}
	w.pins = w.pins[:0]
	w.ctx = nil
	w.lib = nil
	w.prog = nil
	w.paramTypes = nil
	w.paramIndex = -1
}

// wireHandleSlot records one transferred SlotRefHandle wire count at a
// specific byte offset in a Reader buffer so cleanup ownership is tracked
// independently of reader progress.
type wireHandleSlot struct {
	offset  int
	hid     uint64
	claimed bool
}

// Reader reads flat Format v7 slots with a sticky error.
type Reader struct {
	B   []byte
	P   int
	err error

	ctx              context.Context
	prog             *Program
	generic          bool
	held             []heldValue
	handles          []*Handle
	discard          bool
	wireHandles      []wireHandleSlot
	wireHandleCursor int

	// expectedType and expectedSlots carry the instantiated return type when a
	// generic call supplies WithTypeArg overrides.
	expectedType  *TypeNode
	expectedSlots []*TypeNode
	slotIndex     int
}

// NewReader reads b.
func NewReader(b []byte, prog *Program) *Reader { return &Reader{B: b, prog: prog} }

func (r *Reader) Program() *Program { return r.prog }

// Context returns the context for this reader.
func (r *Reader) Context() context.Context {
	if r.ctx != nil {
		return r.ctx
	}
	return context.Background()
}

func (r *Reader) Fail(err error) {
	if r.err == nil {
		r.err = err
	}
	r.P = len(r.B)
}

func (r *Reader) Failf(format string, args ...any) { r.Fail(fmt.Errorf(format, args...)) }

func (r *Reader) short() { r.Fail(errors.New("result bytes end early")) }

// Err is the first decoding error, or nil.
func (r *Reader) Err() error { return r.err }

// Done reports an error if bytes are left over.
func (r *Reader) Done() error {
	if r.err == nil && r.P != len(r.B) {
		r.err = fmt.Errorf("%d result bytes left over", len(r.B)-r.P)
	}
	return r.err
}

func (r *Reader) U8() uint8 {
	if r.P >= len(r.B) {
		r.short()
		return 0
	}
	x := r.B[r.P]
	r.P++
	return x
}

func (r *Reader) U32() uint32 {
	if len(r.B)-r.P < 4 {
		r.short()
		return 0
	}
	x := binary.LittleEndian.Uint32(r.B[r.P:])
	r.P += 4
	return x
}

func (r *Reader) U64() uint64 {
	if len(r.B)-r.P < 8 {
		r.short()
		return 0
	}
	x := binary.LittleEndian.Uint64(r.B[r.P:])
	r.P += 8
	return x
}

func (r *Reader) I64() int64   { return int64(r.U64()) }
func (r *Reader) F64() float64 { return math.Float64frombits(r.U64()) }

func (r *Reader) Bool() bool {
	switch r.U8() {
	case 0:
		return false
	case 1:
		return true
	default:
		r.Failf("a bool byte is neither 0 nor 1")
		return false
	}
}

// Len reads a u32 count of flat slots (bounded by remaining bytes).
func (r *Reader) Len() int {
	n := uint64(r.U32())
	if n > uint64(len(r.B)-r.P) {
		r.Failf("a count of %d exceeds the result bytes", n)
		return 0
	}
	return int(n)
}

func (r *Reader) blob() []byte {
	n := uint64(r.U32())
	if n > uint64(len(r.B)-r.P) {
		r.short()
		return nil
	}
	b := r.B[r.P : r.P+int(n)]
	r.P += int(n)
	return b
}

// String copies a UTF-8 string out of the buffer.
func (r *Reader) String() string {
	b := r.blob()
	if !utf8.Valid(b) {
		r.Failf("a string is not valid UTF-8")
		return ""
	}
	return string(b)
}

func (r *Reader) Bytes() []byte {
	b := r.blob()
	if b == nil {
		return []byte{}
	}
	return append([]byte(nil), b...)
}

func (r *Reader) Bigint() *big.Int {
	sign := r.U8()
	mag := r.blob()
	return BigIntFromLE(sign != 0, mag, r)
}

// BigIntFromLE builds a *big.Int from (negative, little-endian magnitude bytes).
func BigIntFromLE(negative bool, mag []byte, _ *Reader) *big.Int {
	be := make([]byte, len(mag))
	for i := range mag {
		be[len(mag)-1-i] = mag[i]
	}
	x := new(big.Int).SetBytes(be)
	if negative {
		x.Neg(x)
	}
	return x
}

// Variant reads an enum's variant index and checks it against count.
func (r *Reader) Variant(count int) int {
	i := r.U32()
	if uint64(i) >= uint64(count) {
		r.Failf("enum variant %d out of range", i)
		return 0
	}
	return int(i)
}

// Count reads the u32 count of a slot sequence and checks it equals want.
func (r *Reader) Count(want int) bool {
	n := r.U32()
	if r.err == nil && int(n) != want {
		r.Failf("%d items, expected %d", n, want)
	}
	return r.err == nil
}

// PeekSlotTag returns the tag of the next flat slot without advancing, or -1.
func (r *Reader) PeekSlotTag() int {
	if r.err != nil || r.P >= len(r.B) {
		return -1
	}
	return int(r.B[r.P])
}

// ExpectSlot reads one slot tag and verifies it is in want.
func (r *Reader) ExpectSlot(want ...uint8) uint8 {
	t := r.U8()
	if r.err != nil {
		return 0
	}
	for _, w := range want {
		if t == w {
			return t
		}
	}
	r.Failf("wire slot tag %d where %v was expected", t, want)
	return 0
}

// Mark and Reset let trial decoders rewind without side effects.
func (r *Reader) Mark() int { return r.P }

func (r *Reader) Reset(mark int) {
	r.P = mark
	r.err = nil
}

// TypeID reads a u32 type id and checks it matches manifest slot t.
func (r *Reader) TypeID(t int) bool {
	id := r.U32()
	if r.err != nil {
		return false
	}
	if want := r.prog.typeIDs[t]; id != want {
		r.Failf("type id %d where type %d was expected", id, want)
		return false
	}
	return true
}

// ---- Flat slot readers ----

func (r *Reader) ReadSlotNull() { r.ExpectSlot(SlotNull) }

func (r *Reader) ReadSlotBool() bool {
	if r.ExpectSlot(SlotBool) != SlotBool {
		return false
	}
	return r.Bool()
}

func (r *Reader) ReadSlotInt() int64 {
	if r.ExpectSlot(SlotInt) != SlotInt {
		return 0
	}
	return r.I64()
}

// ReadSlotFloat reads SlotFloat (or SlotInt, promoted to float64).
func (r *Reader) ReadSlotFloat() float64 {
	switch r.ExpectSlot(SlotFloat, SlotInt) {
	case SlotFloat:
		return r.F64()
	case SlotInt:
		return float64(r.I64())
	}
	return 0
}

// ReadSlotString reads an inline SlotString (4).
func (r *Reader) ReadSlotString() string {
	if r.ExpectSlot(SlotString) != SlotString {
		return ""
	}
	return r.String()
}

// ReadSlotStringLeaf is an alias for ReadSlotString.
func (r *Reader) ReadSlotStringLeaf() string { return r.ReadSlotString() }

// ReadSlotStringValue is an alias for ReadSlotString.
func (r *Reader) ReadSlotStringValue() string { return r.ReadSlotString() }

// ReadSlotBytes reads an inline SlotBytes (5).
func (r *Reader) ReadSlotBytes() []byte {
	if r.ExpectSlot(SlotBytes) != SlotBytes {
		return nil
	}
	return r.Bytes()
}

// ReadSlotBytesValue is an alias for ReadSlotBytes.
func (r *Reader) ReadSlotBytesValue() []byte { return r.ReadSlotBytes() }

// ReadSlotBigInt reads an inline SlotBigInt (6).
func (r *Reader) ReadSlotBigInt() *big.Int {
	if r.ExpectSlot(SlotBigInt) != SlotBigInt {
		return nil
	}
	return r.Bigint()
}

// ReadSlotBigIntValue is an alias for ReadSlotBigInt.
func (r *Reader) ReadSlotBigIntValue() *big.Int { return r.ReadSlotBigInt() }

// ReadSlotStringLiteral reads an inline SlotString and checks it equals want.
func (r *Reader) ReadSlotStringLiteral(want string) string {
	x := r.ReadSlotString()
	if r.err == nil && x != want {
		r.Failf("%q is not the literal %q", x, want)
	}
	return x
}

// ReadSlotIntLiteral reads an int slot and checks it equals want.
func (r *Reader) ReadSlotIntLiteral(want int64) int64 {
	x := r.ReadSlotInt()
	if r.err == nil && x != want {
		r.Failf("%d is not the literal %d", x, want)
	}
	return x
}

// ReadSlotBoolLiteral reads a bool slot and checks it equals want.
func (r *Reader) ReadSlotBoolLiteral(want bool) bool {
	x := r.ReadSlotBool()
	if r.err == nil && x != want {
		r.Failf("%t is not the literal %t", x, want)
	}
	return x
}

// ReadSlotFloatLiteral reads a float slot and checks it equals want.
func (r *Reader) ReadSlotFloatLiteral(want float64) float64 {
	x := r.ReadSlotFloat()
	if r.err == nil && x != want {
		r.Failf("%v is not the literal %v", x, want)
	}
	return x
}

// ReadSlotBigIntLiteral reads an inline SlotBigInt and checks it equals want.
func (r *Reader) ReadSlotBigIntLiteral(want *big.Int) *big.Int {
	x := r.ReadSlotBigInt()
	if r.err == nil && (x == nil || x.Cmp(want) != 0) {
		r.Failf("bigint %v is not the literal %s", x, want)
	}
	return x
}

// PeekSlotEnumTypeID peeks a SlotEnum header's u32 type id without advancing.
func (r *Reader) PeekSlotEnumTypeID() (uint32, bool) {
	if r.err != nil || len(r.B)-r.P < 9 || r.B[r.P] != SlotEnum {
		return 0, false
	}
	return binary.LittleEndian.Uint32(r.B[r.P+1:]), true
}

// PeekSlotRefHandle peeks a SlotRefHandle (10) record (14 bytes) without advancing.
func (r *Reader) PeekSlotRefHandle() (hid uint64, kind uint8, typeID uint32, ok bool) {
	if r.err != nil || len(r.B)-r.P < 14 || r.B[r.P] != SlotRefHandle {
		return 0, 0, 0, false
	}
	hid = binary.LittleEndian.Uint64(r.B[r.P+1:])
	kind = r.B[r.P+9]
	typeID = binary.LittleEndian.Uint32(r.B[r.P+10:])
	return hid, kind, typeID, true
}

// AdoptHandle adopts an already-read non-zero handle id into Go ownership.
func (r *Reader) AdoptHandle(id uint64) *Handle {
	if id == 0 {
		r.Failf("a zero handle")
		return nil
	}
	r.claimWireHandle(r.P-14, id)
	if r.discard {
		r.prog.lib.releaseRaw(id)
		return nil
	}
	h := r.prog.lib.newHandle(id)
	if r.generic {
		r.handles = append(r.handles, h)
	}
	return h
}

// ResolveHandleType resolves the canonical *RealizedTy for a peeked
// SlotRefHandle without advancing r or adopting hid.
func (r *Reader) ResolveHandleType(hid uint64, rtid uint32) (*RealizedTy, bool) {
	if r == nil || r.prog == nil {
		return nil, false
	}
	rt, err := r.prog.ResolveRealizedType(hid, rtid)
	if err != nil {
		return nil, false
	}
	return rt, true
}

// ReadSlotRefHandle reads a SlotRefHandle, validates kind and optional class
// slot, and adopts it into interned Go ownership.
func (r *Reader) ReadSlotRefHandle(expectedKind uint8, expectedSlot int) *Handle {
	hid, kind, rtid, ok := r.PeekSlotRefHandle()
	if !ok {
		r.Failf("expected SlotRefHandle (10), got tag %d", r.PeekSlotTag())
		return nil
	}
	if kind != expectedKind {
		r.Failf("expected handle kind %d, got %d", expectedKind, kind)
		return nil
	}
	var resolved *RealizedTy
	if expectedSlot >= 0 && r.prog != nil {
		want := r.prog.TypeID(expectedSlot)
		if rtid != want {
			// Generic classes have dynamically interned rtid >= len(desc.Types);
			// resolve RealizedTy and verify Head.DescribeTypeID matches want.
			actual, rok := r.ResolveHandleType(hid, rtid)
			if !rok || actual.Kind != RealizedTyClass || actual.Head.DescribeTypeID == nil || *actual.Head.DescribeTypeID != want {
				r.Failf("expected class type id %d, got %v (rtid %d)", want, actual, rtid)
				return nil
			}
			resolved = actual
		}
	}
	if hid == 0 {
		r.Failf("a zero handle")
		return nil
	}
	r.P += 14
	h := r.AdoptHandle(hid)
	if h != nil && resolved != nil {
		h.SetRealizedType(resolved)
	}
	return h
}

// ReadSlotRefHandleTyped deterministically validates a SlotRefHandle against
// expectedKind (pass 0xFF to accept any kind) and expected *RealizedTy before
// advancing or adopting hid.
func (r *Reader) ReadSlotRefHandleTyped(expectedKind uint8, expected *RealizedTy) (*Handle, *RealizedTy) {
	hid, kind, rtid, ok := r.PeekSlotRefHandle()
	if !ok {
		r.Failf("expected SlotRefHandle (10), got tag %d", r.PeekSlotTag())
		return nil, nil
	}
	if expectedKind != 0xFF && kind != expectedKind {
		r.Failf("expected handle kind %d, got %d", expectedKind, kind)
		return nil, nil
	}
	if hid == 0 {
		r.Failf("a zero handle")
		return nil, nil
	}
	var actual *RealizedTy
	if expected != nil {
		var rok bool
		actual, rok = r.ResolveHandleType(hid, rtid)
		if !rok {
			r.Failf("failed to resolve runtime type for handle (rtid %d), expected %s", rtid, expected)
			return nil, nil
		}
		if !actual.MatchesExpected(expected) {
			r.Failf("handle type mismatch: expected %s, got %s", expected, actual)
			return nil, nil
		}
	} else {
		actual, _ = r.ResolveHandleType(hid, rtid)
	}
	r.P += 14
	h := r.AdoptHandle(hid)
	if h != nil && actual != nil {
		h.SetRealizedType(actual)
	}
	return h, actual
}

// ReadSlotRefInterface validates a SlotRefHandle against an interface typeJSON
// via session-cached baml_lib_handle_is_type before advancing or adopting hid.
func (r *Reader) ReadSlotRefInterface(typeJSON []byte) (*Handle, *RealizedTy) {
	hid, _, rtid, ok := r.PeekSlotRefHandle()
	if !ok {
		r.Failf("expected SlotRefHandle (10) for interface, got tag %d", r.PeekSlotTag())
		return nil, nil
	}
	if hid == 0 {
		r.Failf("a zero handle")
		return nil, nil
	}
	if r.prog == nil {
		r.Failf("interface handle decode requires a loaded program")
		return nil, nil
	}
	matched, err := r.prog.HandleIsType(hid, rtid, typeJSON)
	if err != nil {
		r.Fail(err)
		return nil, nil
	}
	if !matched {
		actual, _ := r.ResolveHandleType(hid, rtid)
		r.Failf("handle of type %v does not implement interface %s", actual, string(typeJSON))
		return nil, nil
	}
	actual, _ := r.ResolveHandleType(hid, rtid)
	r.P += 14
	h := r.AdoptHandle(hid)
	if h != nil && actual != nil {
		h.SetRealizedType(actual)
	}
	return h, actual
}

// MatchHandleIsType reports whether peeked SlotRefHandle (hid, rtid) satisfies
// typeJSON via session-cached baml_lib_handle_is_type.
func (r *Reader) MatchHandleIsType(hid uint64, rtid uint32, typeJSON []byte) bool {
	if r == nil || r.prog == nil || hid == 0 {
		return false
	}
	ok, err := r.prog.HandleIsType(hid, rtid, typeJSON)
	return err == nil && ok
}

// TryReadSlotRefInstance peeks a SlotRefHandle and returns (h, true) iff it is
// a HandleKindInstance matching non-generic expectedSlot (adopting only on match).
func (r *Reader) TryReadSlotRefInstance(expectedSlot int) (*Handle, bool) {
	hid, kind, rtid, ok := r.PeekSlotRefHandle()
	if !ok || kind != HandleKindInstance || r.prog == nil {
		return nil, false
	}
	if rtid != r.prog.TypeID(expectedSlot) {
		return nil, false
	}
	r.P += 14
	return r.AdoptHandle(hid), true
}

// ReadSlotHostValue reads SlotHostValue (12) + u64 token.
func (r *Reader) ReadSlotHostValue() any {
	if r.ExpectSlot(SlotHostValue) != SlotHostValue {
		return nil
	}
	return r.hostValueToken()
}

// ReadSlotType reads SlotType (13) + UTF-8 JSON string.
func (r *Reader) ReadSlotType() string {
	if r.ExpectSlot(SlotType) != SlotType {
		return ""
	}
	return r.String()
}

func (r *Reader) hostValueToken() any {
	token := r.U64()
	if r.err != nil {
		return nil
	}
	if r.prog == nil {
		r.Failf("host value %d without a program", token)
		return nil
	}
	v, ok := r.prog.lib.hv.lookup(token)
	if !ok {
		r.Failf("BAML returned host value %d, which this process does not hold", token)
		return nil
	}
	r.held = append(r.held, heldValue{token: token, value: v})
	if r.prog.m.HostValue != nil {
		return r.prog.m.HostValue(v)
	}
	return v
}

// SkipSlot skips one flat Format v7 slot. When r.discard is true and the slot
// is SlotRefHandle, its raw handle is immediately released.
func (r *Reader) SkipSlot() {
	tag := r.U8()
	if r.err != nil {
		return
	}
	switch tag {
	case SlotNull, SlotOmitted:
	case SlotBool:
		r.U8()
	case SlotInt, SlotFloat, SlotEnum, SlotHandle, SlotHostFunction, SlotHostValue:
		r.U64()
	case SlotString, SlotBytes, SlotType:
		_ = r.blob()
	case SlotBigInt:
		r.U8()
		_ = r.blob()
	case SlotUnlistedEnum:
		_ = r.blob()
		_ = r.blob()
	case SlotRefHandle:
		offset := r.P - 1
		hid := r.U64()
		_ = r.U8()
		_ = r.U32()
		if r.err == nil && r.discard && r.prog != nil && r.prog.lib != nil {
			if r.claimWireHandle(offset, hid) {
				r.prog.lib.releaseRaw(hid)
			}
		}
	case SlotPanicRecord:
		_ = r.blob()
		n := r.Len()
		for i := 0; i < n && r.err == nil; i++ {
			_ = r.blob()
			r.SkipSlot()
		}
	default:
		r.Failf("unknown wire slot tag %d", tag)
	}
}

func (r *Reader) nextExpectedType() *TypeNode {
	if r.expectedSlots != nil {
		if r.slotIndex < len(r.expectedSlots) {
			n := r.expectedSlots[r.slotIndex]
			r.slotIndex++
			return n
		}
		return nil
	}
	return r.expectedType
}

// Enter counts one nesting level; a value deeper than MaxDepth is an error.
func (r *Reader) Enter(depth int) bool {
	if depth >= MaxDepth {
		r.Failf("value is nested deeper than %d levels", MaxDepth)
		return false
	}
	return true
}

// trackWireHandles scans slotCount flat Format v7 slots starting at r.P and
// records every transferred SlotRefHandle wire count (keyed by byte offset so
// duplicate handle ids are tracked separately). Call defer
// r.releaseUnclaimedWireHandles() immediately after so any early error,
// truncated read, or depth-guard rejection releases every unread handle count
// exactly once.
func (r *Reader) trackWireHandles(slotCount int) {
	if r == nil || r.err != nil || r.prog == nil || r.prog.lib == nil || slotCount <= 0 {
		return
	}
	sr := Reader{B: r.B, P: r.P, prog: r.prog}
	for i := 0; i < slotCount && sr.err == nil && sr.P < len(sr.B); i++ {
		sr.walkSlotHandles(func(offset int, hid uint64) {
			if hid != 0 {
				r.wireHandles = append(r.wireHandles, wireHandleSlot{offset: offset, hid: hid})
			}
		})
	}
}

func (r *Reader) walkSlotHandles(fn func(offset int, hid uint64)) {
	r.walkSlotHandlesDepth(0, fn)
}

func (r *Reader) walkSlotHandlesDepth(depth int, fn func(offset int, hid uint64)) {
	if r.err != nil || depth >= MaxDepth {
		return
	}
	offset := r.P
	tag := r.U8()
	if r.err != nil {
		return
	}
	switch tag {
	case SlotNull, SlotOmitted:
	case SlotBool:
		r.U8()
	case SlotInt, SlotFloat, SlotEnum, SlotHandle, SlotHostFunction, SlotHostValue:
		r.U64()
	case SlotString, SlotBytes, SlotType:
		_ = r.blob()
	case SlotBigInt:
		r.U8()
		_ = r.blob()
	case SlotUnlistedEnum:
		_ = r.blob()
		_ = r.blob()
	case SlotRefHandle:
		hid := r.U64()
		_ = r.U8()
		_ = r.U32()
		if r.err == nil && hid != 0 {
			fn(offset, hid)
		}
	case SlotPanicRecord:
		_ = r.blob()
		n := r.Len()
		for i := 0; i < n && r.err == nil; i++ {
			_ = r.blob()
			r.walkSlotHandlesDepth(depth+1, fn)
		}
	default:
		r.Failf("unknown wire slot tag %d", tag)
	}
}

// claimWireHandle marks the tracked SlotRefHandle at offset as claimed by the
// decoder so releaseUnclaimedWireHandles will not double-release it. Returns
// false only if the slot was already claimed or hid == 0.
func (r *Reader) claimWireHandle(offset int, hid uint64) bool {
	if r == nil || hid == 0 {
		return false
	}
	if len(r.wireHandles) == 0 {
		return true
	}
	// Fast path: sequential decoding claims wire handles in strictly
	// increasing byte-offset order (amortized O(1)).
	for r.wireHandleCursor < len(r.wireHandles) && r.wireHandles[r.wireHandleCursor].claimed {
		r.wireHandleCursor++
	}
	if r.wireHandleCursor < len(r.wireHandles) && r.wireHandles[r.wireHandleCursor].offset == offset {
		slot := &r.wireHandles[r.wireHandleCursor]
		if slot.hid == hid {
			slot.claimed = true
			r.wireHandleCursor++
		}
		return true
	}
	// Fallback: binary search by strictly increasing byte offset for
	// out-of-order or duplicate claims (O(log N)).
	idx := sort.Search(len(r.wireHandles), func(i int) bool {
		return r.wireHandles[i].offset >= offset
	})
	if idx < len(r.wireHandles) && r.wireHandles[idx].offset == offset && r.wireHandles[idx].hid == hid {
		if r.wireHandles[idx].claimed {
			return false
		}
		r.wireHandles[idx].claimed = true
		if idx == r.wireHandleCursor {
			r.wireHandleCursor++
		}
		return true
	}
	return true
}

// releaseCurrentSlotHandles scans the single flat slot starting at r.P and
// releases any unclaimed SlotRefHandle wire counts within it (used when a
// depth guard rejects a slot before consuming it).
func (r *Reader) releaseCurrentSlotHandles() {
	if r == nil || r.err != nil || r.prog == nil || r.prog.lib == nil || r.P >= len(r.B) {
		return
	}
	sr := Reader{B: r.B, P: r.P, prog: r.prog}
	sr.walkSlotHandles(func(offset int, hid uint64) {
		if r.claimWireHandle(offset, hid) {
			r.prog.lib.releaseRaw(hid)
		}
	})
}

// releaseUnclaimedWireHandles releases every tracked SlotRefHandle wire count
// in r that was not consumed during decoding.
func (r *Reader) releaseUnclaimedWireHandles() {
	if r == nil || r.prog == nil || r.prog.lib == nil || len(r.wireHandles) == 0 {
		return
	}
	lib := r.prog.lib
	for i := range r.wireHandles {
		if !r.wireHandles[i].claimed && r.wireHandles[i].hid != 0 {
			r.wireHandles[i].claimed = true
			lib.releaseRaw(r.wireHandles[i].hid)
		}
	}
}

// ErrNoValue is returned when a never-returning function returned.
var ErrNoValue = errors.New("BAML function declared never to return returned")
