package bamllib

// Writer and Reader for the byte format of `bex2_boundary/README.md`. The
// generated package writes arguments and reads results with them, in
// straight-line code per type.

import (
	"encoding/binary"
	"errors"
	"fmt"
	"math"
	"math/big"
	"unicode/utf8"
)

// MaxDepth is how deep values may nest (README, "Conventions").
const MaxDepth = 256

// Tags of the self-describing form.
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
)

// Writer appends values in the byte format. Its buffer belongs to the call
// that hands it out; never keep a Writer after the call returns.
type Writer struct {
	B   []byte
	err error
	arg string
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

// Len writes a count. A count over u32 is an error.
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

// Bigint writes a sign byte and the magnitude, little-endian. A nil
// *big.Int is an error, as with the default back end.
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

// UnionNull writes null at an encode site: an absent optional, or the
// self-describing null when the library's type there is a union.
func (w *Writer) UnionNull(p *Program, site int) {
	if p.sites[site].optional {
		w.U8(0)
	} else {
		w.U8(TagNull)
	}
}

// UnionPresent starts a non-null value at an encode site: the presence byte
// when the library's type there is an optional; the self-describing value
// follows.
func (w *Writer) UnionPresent(p *Program, site int) {
	if p.sites[site].optional {
		w.U8(1)
	}
}

// Present writes the presence byte of an argument or an optional.
func (w *Writer) Present(p bool) { w.Bool(p) }

// Arg names the argument written next, for encoding errors.
func (w *Writer) Arg(name string) { w.arg = name }

// Fail records the first encoding error; the call then returns it without
// reaching the library.
func (w *Writer) Fail(err error) {
	if w.err == nil {
		if w.arg != "" {
			err = fmt.Errorf("argument %q: %w", w.arg, err)
		}
		w.err = err
	}
}

// MismatchError is an argument whose value does not have the declared type
// (a literal parameter given another value). The call reports it as a BAML
// TypeMismatch error, as the other back end does.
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
}

// Reader reads values in the byte format with a sticky error: after the
// first problem every read returns a zero value, and Err reports it.
type Reader struct {
	B   []byte
	P   int
	err error
	// P is the program, for values that need type ids (self-describing
	// instances and enums) and union member orders.
	prog *Program
	// generic reads self-describing classes as maps and enums as names
	// even where the package has a decoder for them (thrown values).
	generic bool
}

// NewReader reads b. prog may be nil when no self-describing value with type
// ids occurs.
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

// Present reads a presence byte.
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

// Variant reads an enum's variant index and checks it against the count.
func (r *Reader) Variant(count int) int {
	i := r.U32()
	if uint64(i) >= uint64(count) {
		r.Failf("enum variant %d out of range", i)
		return 0
	}
	return int(i)
}

// Arm reads a union's member index at a union site and returns the index of
// the generated member it maps to, or -1 for null. The library may nest
// unions and optional unions inside a union (`(int | string)? | bool` keeps
// `(int | string)?` as one member): Arm then reads the inner presence bytes
// and member indices too, so what is left is the value of the member.
func (r *Reader) Arm(site int) int {
	arm := r.prog.sites[site].tree.read(r, 0)
	if r.err != nil {
		return 0
	}
	return arm
}

// SiteOptional reports whether the library writes the union at this site
// inside an optional (a presence byte first).
func (r *Reader) SiteOptional(site int) bool { return r.prog.sites[site].optional }

// SiteCollapsed reports whether the library writes the union at this site
// as the one type all its members share (no member index).
func (r *Reader) SiteCollapsed(site int) bool { return r.prog.sites[site].collapsed }

// Enter counts one nesting level; a value deeper than MaxDepth is an error.
func (r *Reader) Enter(depth int) bool {
	if depth >= MaxDepth {
		r.Failf("value is nested deeper than %d levels", MaxDepth)
		return false
	}
	return true
}

// ErrNoValue is returned when a never-returning function returned.
var ErrNoValue = errors.New("BAML function declared never to return returned")
