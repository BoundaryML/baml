package bamllib

import (
	"encoding/binary"
	"errors"
	"fmt"
	"math"
	"math/big"
	"unicode/utf8"
)

const MaxDepth = 256

const (
	TagNull         = 0
	TagBool         = 1
	TagInt          = 2
	TagFloat        = 3
	TagString       = 4
	TagBytes        = 5
	TagBigint       = 6
	TagList         = 7
	TagMap          = 8
	TagTuple        = 9
	TagInstance     = 10
	TagEnum         = 11
	TagHandle       = 12
	TagForeignClass = 13
	TagForeignEnum  = 14
	TagHostFn       = 15
	TagMember       = 16
	TagHostValue    = 17
	TagType         = 18
	TagTypedTuple   = 19
	TagOmitted      = 20
)

// Writer appends values in the byte format. Its buffer belongs to the call
// that hands it out; never keep a Writer after the call returns.
//
// What a write hands to the library (host functions, host value counts,
// handles) is recorded, so that bytes which never reach it (an encoding
// error, a call that does not start) give it back (rollback).
type Writer struct {
	B   []byte
	err error
	arg string

	lib    *Library
	prog   *Program
	fns    []uint64
	tokens []uint64
	pins   []*Handle

	paramTypes []ParamDesc
	paramIndex int
}

// TryOmitted consumes an omitted optional argument tag (TagOmitted) if present.
func (r *Reader) TryOmitted() bool {
	if r.err == nil && r.P < len(r.B) && r.B[r.P] == TagOmitted {
		r.P++
		return true
	}
	return false
}

// TupleTag reads TagTuple or TagTypedTuple (skipping any carried type
// descriptor) and reports whether one was present.
func (r *Reader) TupleTag() bool {
	switch r.PeekTag() {
	case TagTuple:
		r.P++
		return true
	case TagTypedTuple:
		r.P++
		_ = r.Bytes()
		return r.err == nil
	default:
		r.Tag(TagTuple)
		return false
	}
}

// HostFn writes a Go function for a function-typed parameter: kind 1 and
// the id it is registered under.
func (w *Writer) HostFn(p *Program, fn HostFn) {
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
	w.U8(1)
	w.B = binary.LittleEndian.AppendUint64(w.B, id)
}

// FuncHandle writes a function value the library issued, for a function
// type at any depth: kind 0, then its handle.
func (w *Writer) FuncHandle(h *Handle) {
	w.U8(0)
	w.Handle(h)
}

// Handle writes a handle the library issued (an instance of an opaque
// class), and keeps it valid until the call ends.
func (w *Writer) Handle(h *Handle) {
	if h == nil {
		w.Failf("uninitialized BAML opaque handle")
		return
	}
	if h.ID() == 0 || h.lib != w.lib || !h.pin() {
		w.Failf("only a value the BAML library returned (and that is not released) can be sent back")
		return
	}
	w.pins = append(w.pins, h)
	w.B = binary.LittleEndian.AppendUint64(w.B, h.id)
}

// pinHandle pins a handle whose id is already present in forwarded reply
// bytes, keeping it valid until the reply is accepted or rolled back.
func (w *Writer) pinHandle(h *Handle) bool {
	if h == nil || h.ID() == 0 || h.lib != w.lib || !h.pin() {
		return false
	}
	w.pins = append(w.pins, h)
	return true
}

// HostValue writes a host value: tag 17 and its token (the same 9 bytes in
// the typed and the self-describing form). key is its identity: one key
// keeps one token while BAML holds it (nil: a fresh token).
func (w *Writer) HostValue(key, value any) {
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
	w.U8(TagHostValue)
	w.B = binary.LittleEndian.AppendUint64(w.B, token)
}

// retainToken writes nothing: it counts one more send of a token that bytes
// already written carry (a BAML error thrown on).
func (w *Writer) retainToken(token uint64, value any) {
	w.lib.hv.retain(token, value)
	w.tokens = append(w.tokens, token)
}

// Member writes tag 16 and the library's index of generated arm `arm` of
// union site `site`: the member is named, so the library never has to
// guess it. The member's value follows in its typed form.
func (w *Writer) Member(p *Program, site, arm int) {
	s := &p.sites[site]
	if arm < 0 || arm >= len(s.libIndex) {
		w.Failf("union member %d out of range", arm)
		return
	}
	w.U8(TagMember)
	w.U32(uint32(s.libIndex[arm]))
}

// SiteCollapsed reports whether the library carries the union at an encode
// site as one type (no member index): its value is then written in that
// type's own form.
func (w *Writer) SiteCollapsed(p *Program, site int) bool { return p.sites[site].collapsed }

func (w *Writer) commit() {
	w.fns = w.fns[:0]
	w.tokens = w.tokens[:0]
}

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

func (w *Writer) discard() {
	lib := w.lib
	w.rollback()
	w.B = w.B[:0]
	w.err = nil
	w.lib = lib
}

func (w *Writer) U8(x uint8)   { w.B = append(w.B, x) }
func (w *Writer) U32(x uint32) { w.B = binary.LittleEndian.AppendUint32(w.B, x) }
func (w *Writer) I64(x int64)  { w.B = binary.LittleEndian.AppendUint64(w.B, uint64(x)) }
func (w *Writer) F64(x float64) {
	w.B = binary.LittleEndian.AppendUint64(w.B, math.Float64bits(x))
}

func (w *Writer) Bool(x bool) {
	if x {
		w.B = append(w.B, 1)
	} else {
		w.B = append(w.B, 0)
	}
}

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
	be := x.Bytes()
	w.Len(len(be))
	for i := len(be) - 1; i >= 0; i-- {
		w.B = append(w.B, be[i])
	}
}

func (w *Writer) Present(p bool) { w.Bool(p) }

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

func (w *Writer) Fail(err error) {
	if w.err == nil {
		if w.arg != "" {
			err = fmt.Errorf("argument %q: %w", w.arg, err)
		}
		w.err = err
	}
}

type MismatchError struct{ Message string }

func (e *MismatchError) Error() string { return e.Message }

func (w *Writer) FailMismatch(format string, args ...any) {
	w.Fail(&MismatchError{Message: fmt.Sprintf(format, args...)})
}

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
	w.lib = nil
	w.prog = nil
	w.paramTypes = nil
	w.paramIndex = -1
}

type Reader struct {
	B   []byte
	P   int
	err error
	prog *Program
	// generic reads self-describing classes as maps and enums as names
	// even where the package has a decoder for them (thrown values).
	generic bool
	held []heldValue
	// handles collects native handles read while decoding a thrown value so
	// forwarding that error can pin them until reply acceptance.
	handles []*Handle
	// discard releases handles immediately as they are read (for discarded
	// results and thrown payloads of cancelled calls).
	discard bool
	declared *TypeNode
	expectedType  *TypeNode
	expectedSlots []*TypeNode
	slotIndex     int
	// member is a union member number already read, plus one (see Member).
	member uint32
}

func NewReader(b []byte, prog *Program) *Reader { return &Reader{B: b, prog: prog} }

func (r *Reader) Program() *Program { return r.prog }

func (r *Reader) Fail(err error) {
	if r.err == nil {
		r.err = err
	}
	r.P = len(r.B)
}

func (r *Reader) Failf(format string, args ...any) { r.Fail(fmt.Errorf(format, args...)) }

func (r *Reader) short() { r.Fail(errors.New("result bytes end early")) }

func (r *Reader) Err() error { return r.err }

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

// Member reads a union's member number. A union with a type-parameter arm
// reads the number itself and, when the arm is instantiated as a union,
// leaves the arm's own number of that member here for the arm to read.
func (r *Reader) Member() uint32 {
	if r.member != 0 {
		m := r.member - 1
		r.member = 0
		return m
	}
	return r.U32()
}

func (r *Reader) I64() int64 {
	if len(r.B)-r.P < 8 {
		r.short()
		return 0
	}
	x := binary.LittleEndian.Uint64(r.B[r.P:])
	r.P += 8
	return int64(x)
}

func (r *Reader) F64() float64 { return math.Float64frombits(uint64(r.I64())) }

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

func (r *Reader) Present() bool { return r.Bool() }

// Len reads a count of elements. A count of zero-byte values is bounded the
// way the library bounds it: by the bytes left plus 65,536.
func (r *Reader) Len() int {
	n := uint64(r.U32())
	if n > uint64(len(r.B)-r.P)+65536 {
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

// String copies a string out of the buffer (the buffer is reused after the call).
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
	be := make([]byte, len(mag))
	for i := range mag {
		be[len(mag)-1-i] = mag[i]
	}
	x := new(big.Int).SetBytes(be)
	if sign == 1 {
		x.Neg(x)
	} else if sign != 0 {
		r.Failf("a bigint sign byte is neither 0 nor 1")
	}
	return x
}

// BigintLiteral reads a bigint at a position typed as the bigint literal
// want (the library carries the literal as a bigint and does not check it).
func (r *Reader) BigintLiteral(want *big.Int) *big.Int {
	x := r.Bigint()
	if r.err == nil && x.Cmp(want) != 0 {
		r.Failf("bigint %s is not the literal %s", x, want)
	}
	return x
}

func (r *Reader) Variant(count int) int {
	i := r.U32()
	if uint64(i) >= uint64(count) {
		r.Failf("enum variant %d out of range", i)
		return 0
	}
	return int(i)
}

// Arm reads a union's member index at a union site and returns the index of
// the generated member it maps to. Unions cross flat (format 3): one index
// into the library's flat member list, which Program matched to the
// generated arms by key when the library loaded.
func (r *Reader) Arm(site int) int {
	i := r.U32()
	if r.err != nil {
		return 0
	}
	arms := r.prog.sites[site].arms
	if uint64(i) >= uint64(len(arms)) {
		r.Failf("union member %d out of range", i)
		return 0
	}
	return arms[i]
}

// SiteOptional reports whether the library writes the union at this site
// inside an optional (a presence byte first).
func (r *Reader) SiteOptional(site int) bool { return r.prog.sites[site].optional }

// SiteCollapsed reports whether the library writes the union at this site
// as the one type all its members share (no member index).
func (r *Reader) SiteCollapsed(site int) bool { return r.prog.sites[site].collapsed }

func (r *Reader) SDString() string {
	if r.Tag(TagString) != TagString {
		return ""
	}
	return r.String()
}

func (r *Reader) SDInt() int64 {
	if r.Tag(TagInt) != TagInt {
		return 0
	}
	return r.I64()
}

// SDFloat also takes an int (a float position may hold one).
func (r *Reader) SDFloat() float64 {
	switch r.Tag(TagFloat, TagInt) {
	case TagFloat:
		return r.F64()
	case TagInt:
		return float64(r.I64())
	}
	return 0
}

func (r *Reader) SDBool() bool {
	if r.Tag(TagBool) != TagBool {
		return false
	}
	return r.Bool()
}

func (r *Reader) SDBytes() []byte {
	if r.Tag(TagBytes) != TagBytes {
		return []byte{}
	}
	return r.Bytes()
}

func (r *Reader) SDBigint() *big.Int {
	if r.Tag(TagBigint) != TagBigint {
		return new(big.Int)
	}
	return r.Bigint()
}

func (r *Reader) Count(want int) bool {
	n := r.U32()
	if r.err == nil && int(n) != want {
		r.Failf("%d arguments, the function type has %d", n, want)
	}
	return r.err == nil
}

func (r *Reader) Tag(want ...uint8) uint8 {
	t := r.U8()
	if r.err != nil {
		return 0
	}
	for _, w := range want {
		if t == w {
			return t
		}
	}
	r.Failf("self-describing tag %d where %v was expected", t, want)
	return 0
}

func (r *Reader) PeekTag() int {
	if r.err != nil || r.P >= len(r.B) {
		return -1
	}
	return int(r.B[r.P])
}

func (r *Reader) Mark() int { return r.P }

func (r *Reader) Reset(mark int) {
	r.P = mark
	r.err = nil
}

func (r *Reader) TypeID(t int) bool {
	id := r.U32()
	if r.err != nil {
		return false
	}
	if want := r.prog.typeIDs[t]; id != want {
		r.Failf("an instance of type %d where type %d was expected", id, want)
		return false
	}
	return true
}

// Handle reads a handle the library issued (a function value, an opaque
// instance); Go owns it from here on.
func (r *Reader) Handle() *Handle {
	id := uint64(r.I64())
	if r.err != nil {
		return nil
	}
	if id == 0 {
		r.Failf("a zero handle")
		return nil
	}
	h := r.prog.lib.newHandle(id)
	if r.discard {
		h.Release()
	} else if r.generic {
		r.handles = append(r.handles, h)
	}
	return h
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

func (r *Reader) HostValue() any {
	if r.Tag(TagHostValue) != TagHostValue {
		return nil
	}
	return r.hostValueToken()
}

func (r *Reader) hostValueToken() any {
	token := uint64(r.I64())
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

func (r *Reader) Enter(depth int) bool {
	if depth >= MaxDepth {
		r.Failf("value is nested deeper than %d levels", MaxDepth)
		return false
	}
	return true
}

var ErrNoValue = errors.New("BAML function declared never to return returned")
