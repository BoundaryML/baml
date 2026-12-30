package bamllib

import (
	"encoding/json"
	"math/big"
	"testing"
)

func node(t *testing.T, text string) *TypeNode {
	t.Helper()
	n := new(TypeNode)
	if err := json.Unmarshal([]byte(text), n); err != nil {
		t.Fatal(err)
	}
	n.prepare()
	return n
}

func TestFlatSlotRoundTripScalars(t *testing.T) {
	var w Writer
	w.WriteSlotNull()
	w.WriteSlotBool(true)
	w.WriteSlotInt(-42)
	w.WriteSlotFloat(3.5)
	w.WriteSlotString("hello")
	w.WriteSlotBytes([]byte{1, 2, 3})
	w.WriteSlotBigInt(big.NewInt(-999999999999999999))
	w.WriteSlotType(`{"kind":"int"}`)
	if w.Err() != nil {
		t.Fatal(w.Err())
	}
	r := NewReader(w.B, nil)
	r.ReadSlotNull()
	if got := r.ReadSlotBool(); !got {
		t.Fatalf("bool = %v", got)
	}
	if got := r.ReadSlotInt(); got != -42 {
		t.Fatalf("int = %d", got)
	}
	if got := r.ReadSlotFloat(); got != 3.5 {
		t.Fatalf("float = %v", got)
	}
	if got := r.ReadSlotStringValue(); got != "hello" {
		t.Fatalf("string = %q", got)
	}
	if got := r.ReadSlotBytesValue(); len(got) != 3 || got[2] != 3 {
		t.Fatalf("bytes = %v", got)
	}
	if got := r.ReadSlotBigIntValue(); got.Cmp(big.NewInt(-999999999999999999)) != 0 {
		t.Fatalf("bigint = %v", got)
	}
	if got := r.ReadSlotType(); got != `{"kind":"int"}` {
		t.Fatalf("type = %q", got)
	}
	if err := r.Done(); err != nil {
		t.Fatal(err)
	}
}

func TestBigintLiteralSlot(t *testing.T) {
	var w Writer
	w.WriteSlotBigInt(big.NewInt(6))
	r := NewReader(w.B, nil)
	r.ReadSlotBigIntLiteral(big.NewInt(5))
	if r.Err() == nil {
		t.Fatal("6 accepted as the literal 5")
	}
	w.reset()
	w.WriteSlotBigInt(big.NewInt(5))
	r = NewReader(w.B, nil)
	if got := r.ReadSlotBigIntLiteral(big.NewInt(5)); got.Int64() != 5 || r.Done() != nil {
		t.Fatal(got, r.Err())
	}
}

func TestBigintLiteralCanonicalKey(t *testing.T) {
	five := node(t, `{"kind":"literal","value":"5","bigint":true}`)
	if got := five.canonicalKey(nil); got != "lit:n:5" {
		t.Fatalf("key = %s", got)
	}
	u := node(t, `{"kind":"union","members":[{"kind":"literal","value":"1","bigint":true},{"kind":"literal","value":"-2","bigint":true}]}`)
	if got := u.canonicalKey(nil); got != "union(lit:n:-2,lit:n:1)" {
		t.Fatalf("key = %s", got)
	}
}

func TestForwardSlotConvertsRefHandleToHandle(t *testing.T) {
	var w Writer
	w.U8(SlotRefHandle)
	w.U64(0x123456789abcdef0)
	w.U8(HandleKindInstance)
	w.U32(7)
	out, err := forwardSlot(w.B)
	if err != nil {
		t.Fatal(err)
	}
	if len(out) != 9 || out[0] != SlotHandle {
		t.Fatalf("forwarded = %x, want 9-byte SlotHandle", out)
	}
	r := NewReader(out[1:], nil)
	if got := r.U64(); got != 0x123456789abcdef0 {
		t.Fatalf("handle id = %#x", got)
	}

	// Panic record passes through unchanged.
	var pw Writer
	pw.PanicReply(nil, "baml.panics.SdkPanic", "boom")
	pout, err := forwardSlot(pw.B)
	if err != nil {
		t.Fatal(err)
	}
	if string(pout) != string(pw.B) {
		t.Fatalf("panic record mutated by forwardSlot")
	}
}
