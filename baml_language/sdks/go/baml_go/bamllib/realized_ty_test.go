package bamllib

import (
	"encoding/binary"
	"math"
	"math/big"
	"testing"
)

// Minimal Borsh wire encoder used solely by unit tests to build golden
// RealizedTy byte fixtures matching `baml_type::realized_wire`.
type borshEnc struct{ b []byte }

func (e *borshEnc) u8(v byte)      { e.b = append(e.b, v) }
func (e *borshEnc) u32(v uint32)   { e.b = binary.LittleEndian.AppendUint32(e.b, v) }
func (e *borshEnc) u64(v uint64)   { e.b = binary.LittleEndian.AppendUint64(e.b, v) }
func (e *borshEnc) i64(v int64)    { e.u64(uint64(v)) }
func (e *borshEnc) raw(p []byte)   { e.b = append(e.b, p...) }
func (e *borshEnc) bytes(p []byte) { e.u32(uint32(len(p))); e.b = append(e.b, p...) }
func (e *borshEnc) str(s string)   { e.bytes([]byte(s)) }

func (e *borshEnc) head(typeTag uint64, descID *uint32, qn string) {
	e.u64(typeTag)
	if descID == nil {
		e.u8(0)
	} else {
		e.u8(1)
		e.u32(*descID)
	}
	e.str(qn)
}

func borshSignedBigIntLE(x *big.Int) []byte {
	if x.Sign() == 0 {
		return []byte{0}
	}
	be := x.Bytes()
	le := make([]byte, len(be))
	for i := range be {
		le[len(be)-1-i] = be[i]
	}
	if x.Sign() > 0 {
		if le[len(le)-1]&0x80 != 0 {
			le = append(le, 0x00)
		}
		return le
	}
	// Negative: two's complement of magnitude.
	carry := uint16(1)
	for i := range le {
		sum := uint16(^le[i]) + carry
		le[i] = byte(sum)
		carry = sum >> 8
	}
	if le[len(le)-1]&0x80 == 0 {
		le = append(le, 0xFF)
	}
	return le
}

func borshFreshnessByte(f Freshness) byte {
	if f == FreshnessFresh {
		return 0
	}
	return 1
}

func TestDecodeRealizedTyAll24Variants(t *testing.T) {
	u32 := func(v uint32) *uint32 { return &v }
	strPtr := func(s string) *string { return &s }

	// 12 unit variants: exact Borsh discriminants matching baml_type::family::Ty.
	unitCases := []struct {
		name string
		tag  byte
		want RealizedTyKind
	}{
		{"int", 0, RealizedTyInt},
		{"bigint", 1, RealizedTyBigint},
		{"float", 2, RealizedTyFloat},
		{"string", 3, RealizedTyString},
		{"bool", 4, RealizedTyBool},
		{"null", 5, RealizedTyNull},
		{"uint8_array", 6, RealizedTyUint8Array},
		{"type", 19, RealizedTyType},
		{"resource", 20, RealizedTyResource},
		{"prompt_ast", 21, RealizedTyPromptAst},
		{"unknown", 27, RealizedTyUnknown},
		{"never", 28, RealizedTyNever},
	}
	for _, tc := range unitCases {
		t.Run("unit_"+tc.name, func(t *testing.T) {
			got, err := DecodeRealizedTy([]byte{tc.tag})
			if err != nil {
				t.Fatalf("decode %s: %v", tc.name, err)
			}
			if got.Kind != tc.want {
				t.Fatalf("kind = %v, want %v", got.Kind, tc.want)
			}
		})
	}

	// Literal variants (int, i64::MIN, i64::MAX, bigint zero/edge/huge pos/neg, float, string, bool) + Freshness.
	t.Run("literals_and_freshness", func(t *testing.T) {
		for _, iv := range []int64{-42, 0, math.MinInt64, math.MaxInt64} {
			var e borshEnc
			e.u8(8) // Literal
			e.u8(0) // Literal::Int
			e.i64(iv)
			e.u8(borshFreshnessByte(FreshnessFresh))
			got, err := DecodeRealizedTy(e.b)
			if err != nil {
				t.Fatalf("decode int lit %d: %v", iv, err)
			}
			if got.Kind != RealizedTyLiteral || got.Literal.Kind != LiteralInt || got.Literal.Int != iv || got.Freshness != FreshnessFresh {
				t.Fatalf("int lit %d mismatch: %+v", iv, got)
			}
			canon := got.Canonicalize()
			if canon.Freshness != FreshnessRegular || !got.Equal(canon) {
				t.Fatalf("canonicalize freshness failed: %+v", canon)
			}
		}

		// BigInt zero, boundary sign-bit cases (-128, -129, 127, 128, -256), huge positive, huge negative
		hugePos, _ := new(big.Int).SetString("12345678901234567890123456789012345678901234567890", 10)
		hugeNeg := new(big.Int).Neg(hugePos)
		for _, bi := range []*big.Int{
			big.NewInt(0), big.NewInt(1), big.NewInt(-1),
			big.NewInt(127), big.NewInt(128), big.NewInt(-128), big.NewInt(-129), big.NewInt(-256),
			hugePos, hugeNeg,
		} {
			var e borshEnc
			e.u8(8) // Literal
			e.u8(1) // Literal::Bigint
			e.bytes(borshSignedBigIntLE(bi))
			e.u8(borshFreshnessByte(FreshnessRegular))
			got, err := DecodeRealizedTy(e.b)
			if err != nil {
				t.Fatalf("decode bigint %s: %v", bi, err)
			}
			if got.Kind != RealizedTyLiteral || got.Literal.Kind != LiteralBigint || got.Literal.Bigint.Cmp(bi) != 0 {
				t.Fatalf("bigint %s mismatch: got %v", bi, got.Literal.Bigint)
			}
		}

		// Float literal
		{
			var e borshEnc
			e.u8(8)
			e.u8(2)
			e.str("-0.0e5")
			e.u8(borshFreshnessByte(FreshnessRegular))
			got, err := DecodeRealizedTy(e.b)
			if err != nil || got.Literal.Kind != LiteralFloat || got.Literal.Float != "-0.0e5" {
				t.Fatalf("float lit: %+v, %v", got, err)
			}
		}

		// String literal
		{
			var e borshEnc
			e.u8(8)
			e.u8(3)
			e.str("hello\nworld")
			e.u8(borshFreshnessByte(FreshnessRegular))
			got, err := DecodeRealizedTy(e.b)
			if err != nil || got.Literal.Kind != LiteralString || got.Literal.String != "hello\nworld" {
				t.Fatalf("string lit: %+v, %v", got, err)
			}
		}

		// Bool literal (true + Fresh)
		{
			var e borshEnc
			e.u8(8)
			e.u8(4)
			e.u8(1)
			e.u8(borshFreshnessByte(FreshnessFresh))
			got, err := DecodeRealizedTy(e.b)
			if err != nil || got.Literal.Kind != LiteralBool || !got.Literal.Bool || got.Freshness != FreshnessFresh {
				t.Fatalf("bool lit: %+v, %v", got, err)
			}
		}
	})

	// Class (simple, generic, anonymous, describe_type_id == 0)
	t.Run("class_variants", func(t *testing.T) {
		var e borshEnc
		e.u8(9) // Class
		e.head(0x1111222233334444, u32(7), "user.Box")
		e.u32(2)
		e.u8(0) // Int
		e.u8(3) // String
		got, err := DecodeRealizedTy(e.b)
		if err != nil {
			t.Fatalf("decode class: %v", err)
		}
		if got.Kind != RealizedTyClass || got.Head.TypeTag != 0x1111222233334444 ||
			got.Head.DescribeTypeID == nil || *got.Head.DescribeTypeID != 7 ||
			got.Head.QualifiedName != "user.Box" || len(got.TypeArgs) != 2 ||
			!got.TypeArgs[0].Equal(RTInt()) || !got.TypeArgs[1].Equal(RTString()) {
			t.Fatalf("class mismatch: %+v", got)
		}

		var zeroCls borshEnc
		zeroCls.u8(9)
		zeroCls.head(0, u32(0), "user.Zero")
		zeroCls.u32(0)
		gotZero, err := DecodeRealizedTy(zeroCls.b)
		if err != nil || gotZero.Head.DescribeTypeID == nil || *gotZero.Head.DescribeTypeID != 0 {
			t.Fatalf("zero describe_type_id lost presence: %+v, %v", gotZero, err)
		}

		var anonCls borshEnc
		anonCls.u8(9)
		anonCls.head(0xDEADBEEFCAFEBABE, nil, "")
		anonCls.u32(0)
		gotAnon, err := DecodeRealizedTy(anonCls.b)
		if err != nil || gotAnon.Head.DescribeTypeID != nil || gotAnon.Head.TypeTag != 0xDEADBEEFCAFEBABE {
			t.Fatalf("anon class mismatch: %+v, %v", gotAnon, err)
		}
	})

	// Interface (with generics & unsorted associated types)
	t.Run("interface", func(t *testing.T) {
		var e borshEnc
		e.u8(10) // Interface
		e.head(0x2222333344445555, u32(12), "user.Iterator")
		e.u32(1)
		e.u8(3) // String
		e.u32(2)
		e.str("Item")
		e.u8(0) // Int
		e.str("Error")
		e.u8(28) // Never
		got, err := DecodeRealizedTy(e.b)
		if err != nil {
			t.Fatalf("decode interface: %v", err)
		}
		if got.Kind != RealizedTyInterface || len(got.Generics) != 1 || len(got.AssociatedTypes) != 2 {
			t.Fatalf("interface mismatch: %+v", got)
		}
		canon := got.Canonicalize()
		if canon.AssociatedTypes[0].Name != "Error" || canon.AssociatedTypes[1].Name != "Item" {
			t.Fatalf("interface assoc types not sorted: %+v", canon.AssociatedTypes)
		}
	})

	// Enum & EnumVariant & TypeAlias
	t.Run("enum_enumvariant_typealias", func(t *testing.T) {
		var en borshEnc
		en.u8(11)
		en.head(0x3333, u32(3), "user.Color")
		gotEnum, err := DecodeRealizedTy(en.b)
		if err != nil || gotEnum.Kind != RealizedTyEnum || gotEnum.Head.QualifiedName != "user.Color" {
			t.Fatalf("enum: %+v, %v", gotEnum, err)
		}

		var ev borshEnc
		ev.u8(12)
		ev.head(0x3333, u32(3), "user.Color")
		ev.str("Red")
		gotEV, err := DecodeRealizedTy(ev.b)
		if err != nil || gotEV.Kind != RealizedTyEnumVariant || gotEV.Variant != "Red" {
			t.Fatalf("enum variant: %+v, %v", gotEV, err)
		}

		var al borshEnc
		al.u8(24)
		al.head(0x4444, nil, "user.JsonValue")
		gotAlias, err := DecodeRealizedTy(al.b)
		if err != nil || gotAlias.Kind != RealizedTyTypeAlias || gotAlias.Head.QualifiedName != "user.JsonValue" {
			t.Fatalf("type alias: %+v, %v", gotAlias, err)
		}
	})

	// List, Map, Union, Function (with None vs "" vs "limit" param names!), Future, Tuple
	t.Run("containers_fn_future_tuple", func(t *testing.T) {
		// List(Int)
		gotList, err := DecodeRealizedTy([]byte{13, 0})
		if err != nil || !gotList.Equal(RTList(RTInt())) {
			t.Fatalf("list: %+v, %v", gotList, err)
		}

		// Map(String, List(Bool))
		gotMap, err := DecodeRealizedTy([]byte{14, 3, 13, 4})
		if err != nil || !gotMap.Equal(RTMap(RTString(), RTList(RTBool()))) {
			t.Fatalf("map: %+v, %v", gotMap, err)
		}

		// Union(Int, String, Null)
		var u borshEnc
		u.u8(15)
		u.u32(3)
		u.u8(0)
		u.u8(3)
		u.u8(5)
		gotUnion, err := DecodeRealizedTy(u.b)
		if err != nil || !gotUnion.Equal(RTUnion(RTNull(), RTString(), RTInt())) {
			t.Fatalf("union: %+v, %v", gotUnion, err)
		}

		// Function with 3 params: name=nil, name="", name="limit" (optional)
		var fn borshEnc
		fn.u8(16)
		fn.u32(3)
		// param 0: None, Int, Required
		fn.u8(0)
		fn.u8(0)
		fn.u8(0)
		// param 1: Some(""), String, Required
		fn.u8(1)
		fn.str("")
		fn.u8(3)
		fn.u8(0)
		// param 2: Some("limit"), Int, Optional
		fn.u8(1)
		fn.str("limit")
		fn.u8(0)
		fn.u8(1)
		// ret: Float, throws: Never
		fn.u8(2)
		fn.u8(28)
		gotFn, err := DecodeRealizedTy(fn.b)
		if err != nil || gotFn.Kind != RealizedTyFunction || len(gotFn.Params) != 3 {
			t.Fatalf("function: %+v, %v", gotFn, err)
		}
		if gotFn.Params[0].Name != nil {
			t.Fatalf("param 0 expected nil name, got %q", *gotFn.Params[0].Name)
		}
		if gotFn.Params[1].Name == nil || *gotFn.Params[1].Name != "" {
			t.Fatalf("param 1 expected empty string name, got %v", gotFn.Params[1].Name)
		}
		if gotFn.Params[2].Name == nil || *gotFn.Params[2].Name != "limit" || gotFn.Params[2].Mode != FunctionParamOptional {
			t.Fatalf("param 2 mismatch: %+v", gotFn.Params[2])
		}
		wantFn := RTFunction([]FunctionParamTy{
			{Name: nil, Ty: RTInt(), Mode: FunctionParamRequired},
			{Name: strPtr(""), Ty: RTString(), Mode: FunctionParamRequired},
			{Name: strPtr("limit"), Ty: RTInt(), Mode: FunctionParamOptional},
		}, RTFloat(), RTNever())
		if !gotFn.Equal(wantFn) {
			t.Fatalf("function Equal failed: got %s, want %s", gotFn, wantFn)
		}

		// Future(String, Never)
		gotFut, err := DecodeRealizedTy([]byte{17, 3, 28})
		if err != nil || !gotFut.Equal(RTFuture(RTString(), RTNever())) {
			t.Fatalf("future: %+v, %v", gotFut, err)
		}

		// Tuple(Int, Bool, Uint8Array)
		var tup borshEnc
		tup.u8(38)
		tup.u32(3)
		tup.u8(0)
		tup.u8(4)
		tup.u8(6)
		gotTup, err := DecodeRealizedTy(tup.b)
		if err != nil || !gotTup.Equal(RTTuple(RTInt(), RTBool(), RTUint8Array())) {
			t.Fatalf("tuple: %+v, %v", gotTup, err)
		}
	})
}

func TestRealizedTyCanonicalizeEqualAndInvariance(t *testing.T) {
	// Union flattening, dedup, and order-insensitivity
	u1 := RTUnion(RTString(), RTUnion(RTInt(), RTString()), RTNull())
	u2 := RTUnion(RTNull(), RTInt(), RTString())
	if !u1.Equal(u2) {
		t.Fatalf("canonical unions not equal: %s vs %s", u1, u2)
	}
	if len(u1.Members) != 3 {
		t.Fatalf("expected 3 deduped union members, got %d", len(u1.Members))
	}

	// Exact structural invariance for containers & generic classes (H8)
	listInt := RTList(RTInt())
	listStr := RTList(RTString())
	listIntOrStr := RTList(RTUnion(RTInt(), RTString()))
	if listInt.MatchesExpected(listStr) {
		t.Fatal("int[] must not match string[]")
	}
	if listInt.MatchesExpected(listIntOrStr) {
		t.Fatal("int[] must not match (int | string)[] (container invariance)")
	}
	if !listInt.MatchesExpected(RTList(RTInt())) {
		t.Fatal("int[] must match int[]")
	}
	if !listInt.MatchesExpected(RTUnion(RTList(RTString()), RTList(RTInt()))) {
		t.Fatal("int[] must match union arm in string[] | int[]")
	}

	// Map invariance
	mapInt := RTMap(RTString(), RTInt())
	mapStr := RTMap(RTString(), RTString())
	if mapInt.MatchesExpected(mapStr) {
		t.Fatal("map<string, int> must not match map<string, string>")
	}

	// Tuple invariance
	tupInt := RTTuple(RTInt(), RTInt())
	tupStr := RTTuple(RTString(), RTString())
	if tupInt.MatchesExpected(tupStr) {
		t.Fatal("(int, int) must not match (string, string)")
	}

	// Generic class invariance + WireHead identity matching
	id := uint32(5)
	runtimeBoxInt := RTClass(WireHead{TypeTag: 0xABCD, DescribeTypeID: &id, QualifiedName: "user.Box"}, RTInt())
	hostBoxInt := RTClassByID(5, "user.Box", RTInt())
	hostBoxStr := RTClassByID(5, "user.Box", RTString())
	if !runtimeBoxInt.MatchesExpected(hostBoxInt) {
		t.Fatal("Box<int> must match host Box<int> via DescribeTypeID")
	}
	if runtimeBoxInt.MatchesExpected(hostBoxStr) {
		t.Fatal("Box<int> must not match host Box<string>")
	}

	// TypeAlias matching by QualifiedName when runtime has TypeTag and host only has QualifiedName
	runtimeAlias := RTTypeAlias(WireHead{TypeTag: 0x9999, QualifiedName: "user.Tree"})
	hostAlias := RTTypeAliasByName("user.Tree")
	if !runtimeAlias.Equal(hostAlias) {
		t.Fatal("TypeAlias should match by QualifiedName")
	}

	// Json inhabitation
	if !RTList(RTInt()).InhabitsJson() {
		t.Fatal("int[] should inhabit Json")
	}
	if !RTMap(RTString(), RTJson()).InhabitsJson() {
		t.Fatal("map<string, json> should inhabit Json")
	}
	if runtimeBoxInt.InhabitsJson() {
		t.Fatal("Box<int> must not inhabit Json")
	}
	if !runtimeBoxInt.MatchesExpected(RTUnknown()) {
		t.Fatal("any handle must match unknown")
	}

	// Future wildcard throws (top-level and nested inside composite types)
	futRuntime := RTFuture(RTString(), RTNever())
	if !futRuntime.MatchesExpected(RTFuture(RTString(), nil)) {
		t.Fatal("Future<string, never> should match Future<string, nil>")
	}
	if futRuntime.MatchesExpected(RTFuture(RTInt(), nil)) {
		t.Fatal("Future<string, never> must not match Future<int, nil>")
	}

	futIntNever := RTFuture(RTInt(), RTNever())
	futIntErased := RTFuture(RTInt(), nil)
	futStrErased := RTFuture(RTString(), nil)
	if !RTList(futIntNever).MatchesExpected(RTList(futIntErased)) {
		t.Fatal("List(Future<int, never>) should match List(Future<int, nil>)")
	}
	if RTList(futIntNever).MatchesExpected(RTList(futStrErased)) {
		t.Fatal("List(Future<int, never>) must not match List(Future<string, nil>)")
	}
	if !RTMap(RTString(), futIntNever).MatchesExpected(RTMap(RTString(), futIntErased)) {
		t.Fatal("Map(string, Future<int, never>) should match Map(string, Future<int, nil>)")
	}
	if !RTTuple(futIntNever, RTString()).MatchesExpected(RTTuple(futIntErased, RTString())) {
		t.Fatal("Tuple(Future<int, never>, string) should match Tuple(Future<int, nil>, string)")
	}
	if !RTClassByID(5, "user.Box", futIntNever).MatchesExpected(RTClassByID(5, "user.Box", futIntErased)) {
		t.Fatal("Box<Future<int, never>> should match Box<Future<int, nil>>")
	}
	if !RTList(RTUnion(futIntNever, RTString())).MatchesExpected(RTList(RTUnion(futIntErased, RTString()))) {
		t.Fatal("List(Future<int, never> | string) should match List(Future<int, nil> | string)")
	}
	if !RTFuture(futIntNever, RTNever()).MatchesExpected(RTFuture(futIntErased, nil)) {
		t.Fatal("Future<Future<int, never>, never> should match Future<Future<int, nil>, nil>")
	}
	// Nested Unknown must remain invariant (not a general wildcard inside containers).
	if RTList(RTInt()).MatchesExpected(RTList(RTUnknown())) {
		t.Fatal("List(int) must not match List(unknown)")
	}
	if RTMap(RTString(), RTInt()).MatchesExpected(RTMap(RTString(), RTUnknown())) {
		t.Fatal("Map(string, int) must not match Map(string, unknown)")
	}
}

func TestDecodeRealizedTyErrorsAndDepthLimit(t *testing.T) {
	// Empty payload -> truncated
	if _, err := DecodeRealizedTy(nil); err == nil {
		t.Fatal("expected error for empty RealizedTy")
	}
	// Unknown discriminant (7 = Media, excluded from RealizedTy)
	if _, err := DecodeRealizedTy([]byte{7}); err == nil {
		t.Fatal("expected error for unknown discriminant")
	}
	// Trailing bytes after Int (0)
	if _, err := DecodeRealizedTy([]byte{0, 0}); err == nil {
		t.Fatal("expected error for trailing bytes")
	}
	// Truncated List
	if _, err := DecodeRealizedTy([]byte{13}); err == nil {
		t.Fatal("expected error for truncated list")
	}
	// Oversized length prefix must fail without OOM
	if _, err := DecodeRealizedTy([]byte{15, 0xFF, 0xFF, 0xFF, 0xFF}); err == nil {
		t.Fatal("expected error for oversized length prefix")
	}
	// Invalid bool byte
	if _, err := DecodeRealizedTy([]byte{8, 4, 2, 1}); err == nil {
		t.Fatal("expected error for invalid bool byte")
	}
	// Invalid UTF-8
	if _, err := DecodeRealizedTy([]byte{11, 1, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0xFF, 0xFE}); err == nil {
		t.Fatal("expected error for invalid UTF-8")
	}
	// Depth boundary: maxRealizedTyWireDepth - 1 List wrappers around Int succeeds; one more fails.
	atLimit := make([]byte, maxRealizedTyWireDepth)
	for i := 0; i < maxRealizedTyWireDepth-1; i++ {
		atLimit[i] = 13
	}
	atLimit[maxRealizedTyWireDepth-1] = 0
	if _, err := DecodeRealizedTy(atLimit); err != nil {
		t.Fatalf("at-limit depth failed: %v", err)
	}
	overLimit := append([]byte{13}, atLimit...)
	if _, err := DecodeRealizedTy(overLimit); err == nil {
		t.Fatal("expected error for over-limit depth")
	}
}

func TestNoMutablePrimitiveSingletons(t *testing.T) {
	// Mutating a decoded primitive must not affect subsequent constructs or decodes.
	dec1, err := DecodeRealizedTy([]byte{0})
	if err != nil || dec1.Kind != RealizedTyInt {
		t.Fatalf("decode int: %+v, %v", dec1, err)
	}
	dec1.Kind = RealizedTyString
	dec1.Head.QualifiedName = "mutated"

	if got := RTInt(); got.Kind != RealizedTyInt || got.Head.QualifiedName != "" {
		t.Fatalf("RTInt() corrupted after mutating decoded node: %+v", got)
	}
	dec2, err := DecodeRealizedTy([]byte{0})
	if err != nil || dec2.Kind != RealizedTyInt || dec2.Head.QualifiedName != "" {
		t.Fatalf("DecodeRealizedTy corrupted after mutating decoded node: %+v, %v", dec2, err)
	}

	// Mutating each primitive constructor must not affect subsequent calls.
	ctors := []struct {
		name string
		fn   func() *RealizedTy
		kind RealizedTyKind
	}{
		{"int", RTInt, RealizedTyInt},
		{"bigint", RTBigint, RealizedTyBigint},
		{"float", RTFloat, RealizedTyFloat},
		{"string", RTString, RealizedTyString},
		{"bool", RTBool, RealizedTyBool},
		{"null", RTNull, RealizedTyNull},
		{"uint8array", RTUint8Array, RealizedTyUint8Array},
		{"type", RTType, RealizedTyType},
		{"resource", RTResource, RealizedTyResource},
		{"prompt_ast", RTPromptAst, RealizedTyPromptAst},
		{"unknown", RTUnknown, RealizedTyUnknown},
		{"never", RTNever, RealizedTyNever},
		{"json", RTJson, RealizedTyTypeAlias},
	}
	for _, tc := range ctors {
		t.Run(tc.name, func(t *testing.T) {
			a := tc.fn()
			a.Kind = RealizedTyNever
			if tc.kind == RealizedTyNever {
				a.Kind = RealizedTyInt
			}
			a.Head.QualifiedName = "corrupted"
			b := tc.fn()
			if a == b {
				t.Fatalf("%s returned shared pointer", tc.name)
			}
			if b.Kind != tc.kind {
				t.Fatalf("%s kind corrupted: got %v, want %v", tc.name, b.Kind, tc.kind)
			}
			if tc.name == "json" && b.Head.QualifiedName != "baml.json.json" {
				t.Fatalf("RTJson() head corrupted: %q", b.Head.QualifiedName)
			}
		})
	}
}

func TestOrderIndependentUnionEqualAndDedup(t *testing.T) {
	// ID-bearing heads sort by DescribeTypeID (1 < 2 -> Z, A), whereas name-only
	// heads sort by QualifiedName ("A" < "Z"). Equal must still return true.
	uByID := RTUnion(RTClassByID(1, "Z"), RTClassByID(2, "A"))
	uByName := RTUnion(
		RTClass(WireHead{QualifiedName: "A"}),
		RTClass(WireHead{QualifiedName: "Z"}),
	)
	if !uByID.Equal(uByName) {
		t.Fatalf("expected %s == %s", uByID, uByName)
	}
	if !uByName.Equal(uByID) {
		t.Fatalf("expected symmetric %s == %s", uByName, uByID)
	}
	if !RTList(uByID).Equal(RTList(uByName)) {
		t.Fatalf("expected List(%s) == List(%s)", uByID, uByName)
	}

	// Lists of such unions compare equal across ID-bearing vs name-only heads,
	// and unions of identical lists deduplicate cleanly.
	if !RTList(uByID).Equal(RTList(uByName)) || !RTList(uByName).Equal(RTList(uByID)) {
		t.Fatal("List(uByID) and List(uByName) must compare Equal")
	}
	deduped := RTUnion(RTList(uByID), RTList(RTUnion(RTClassByID(2, "A"), RTClassByID(1, "Z"))))
	if deduped.Kind != RealizedTyList {
		t.Fatalf("expected identical List(Union(...)) members to deduplicate to a single List, got %s", deduped)
	}
	withExtra := RTUnion(RTList(uByID), RTList(RTUnion(RTClassByID(2, "A"), RTClassByID(1, "Z"))), RTInt())
	if withExtra.Kind != RealizedTyUnion || len(withExtra.Members) != 2 {
		t.Fatalf("expected 2 deduplicated union members, got %d (%s)", len(withExtra.Members), withExtra)
	}
}

func TestOrderIndependentUnionMatchingWithFutureUnknownThrows(t *testing.T) {
	futNever := RTFuture(RTInt(), RTNever())
	futStr := RTFuture(RTInt(), RTString())
	futBool := RTFuture(RTInt(), RTBool())
	futUnknown := RTFuture(RTInt(), RTUnknown())

	// Exact symmetric Equal must NOT collapse Future<int, unknown> with Future<int, never>.
	if futNever.Equal(futUnknown) || futUnknown.Equal(futNever) {
		t.Fatal("Equal must distinguish Future<int, never> from Future<int, unknown>")
	}
	if !futNever.MatchesExpected(futUnknown) {
		t.Fatal("Future<int, never> must match Future<int, unknown>")
	}

	actualA := RTUnion(futNever, futStr)
	actualB := &RealizedTy{Kind: RealizedTyUnion, Members: []*RealizedTy{futNever, futStr}}
	expectedOrder1 := &RealizedTy{Kind: RealizedTyUnion, Members: []*RealizedTy{futUnknown, futNever}}
	expectedOrder2 := &RealizedTy{Kind: RealizedTyUnion, Members: []*RealizedTy{futNever, futUnknown}}
	expectedCanon := RTUnion(futUnknown, futNever)

	if len(expectedCanon.Members) != 2 {
		t.Fatalf("Canonicalize must keep both Future<int, unknown> and Future<int, never>; got %s", expectedCanon)
	}

	for _, tc := range []struct {
		name     string
		actual   *RealizedTy
		expected *RealizedTy
	}{
		{"canon_vs_unknown_first", actualA, expectedOrder1},
		{"canon_vs_never_first", actualA, expectedOrder2},
		{"raw_vs_unknown_first", actualB, expectedOrder1},
		{"raw_vs_never_first", actualB, expectedOrder2},
		{"canon_vs_canon", actualA, expectedCanon},
		{"list_unknown_first", RTList(actualA), RTList(expectedOrder1)},
		{"list_never_first", RTList(actualA), RTList(expectedOrder2)},
	} {
		t.Run(tc.name, func(t *testing.T) {
			if !tc.actual.MatchesExpected(tc.expected) {
				t.Fatalf("expected %s to match %s", tc.actual, tc.expected)
			}
		})
	}

	// Negative check: neither member matches Future<int, never>.
	actualNoNever := RTUnion(futStr, futBool)
	if actualNoNever.MatchesExpected(expectedOrder1) {
		t.Fatal("[Future<int, string>, Future<int, bool>] must not match [Future<int, unknown>, Future<int, never>]")
	}
	if actualNoNever.MatchesExpected(expectedOrder2) {
		t.Fatal("[Future<int, string>, Future<int, bool>] must not match [Future<int, never>, Future<int, unknown>]")
	}

	// Function throws: Unknown wildcard as well.
	fnNever := RTFunction(nil, RTInt(), RTNever())
	fnUnknown := RTFunction(nil, RTInt(), RTUnknown())
	if !fnNever.MatchesExpected(fnUnknown) {
		t.Fatal("() -> int throws never must match () -> int throws unknown")
	}
}

func TestInhabitsJsonStringKeyUnions(t *testing.T) {
	strLitUnion := RTUnion(RTLiteralString("a"), RTLiteralString("b"))
	mStrUnion := RTMap(strLitUnion, RTInt())
	if !mStrUnion.InhabitsJson() {
		t.Fatal(`map<"a" | "b", int> should inhabit Json`)
	}
	if !mStrUnion.MatchesExpected(RTJson()) {
		t.Fatal(`map<"a" | "b", int> should match RTJson()`)
	}

	nestedKeyUnion := &RealizedTy{
		Kind: RealizedTyUnion,
		Members: []*RealizedTy{
			RTLiteralString("a"),
			{Kind: RealizedTyUnion, Members: []*RealizedTy{RTLiteralString("b"), RTString()}},
		},
	}
	if !RTMap(nestedKeyUnion, RTString()).InhabitsJson() {
		t.Fatal(`map<"a" | ("b" | string), string> should inhabit Json`)
	}

	// Non-string union keys must be rejected.
	mixedKey := RTUnion(RTLiteralString("a"), RTInt())
	if RTMap(mixedKey, RTInt()).InhabitsJson() {
		t.Fatal(`map<"a" | int, int> must not inhabit Json`)
	}
	if RTMap(mixedKey, RTInt()).MatchesExpected(RTJson()) {
		t.Fatal(`map<"a" | int, int> must not match RTJson()`)
	}
	emptyUnionKey := &RealizedTy{Kind: RealizedTyUnion}
	if RTMap(emptyUnionKey, RTInt()).InhabitsJson() {
		t.Fatal("map with empty union key must not inhabit Json")
	}
	if RTMap(RTUnion(RTLiteralInt(1), RTLiteralBool(true)), RTInt()).InhabitsJson() {
		t.Fatal("map<1 | true, int> must not inhabit Json")
	}
}

func TestInterfaceAssociatedTypesOneToOneMatching(t *testing.T) {
	head := WireHead{QualifiedName: "user.Iter"}
	dup := RTInterface(head, nil, []AssociatedTypeBinding{
		{Name: "Item", Ty: RTInt()},
		{Name: "Item", Ty: RTInt()},
	})
	distinct := RTInterface(head, nil, []AssociatedTypeBinding{
		{Name: "Item", Ty: RTInt()},
		{Name: "Error", Ty: RTString()},
	})
	if dup.Equal(distinct) || distinct.Equal(dup) {
		t.Fatal("duplicate associated-type bindings must not equal distinct bindings")
	}
	if dup.MatchesExpected(distinct) || distinct.MatchesExpected(dup) {
		t.Fatal("duplicate associated-type bindings must not match distinct bindings")
	}
}

func TestFunctionOptionalParamsOrderIndependent(t *testing.T) {
	strPtr := func(s string) *string { return &s }
	fnAB := RTFunction(
		[]FunctionParamTy{
			{Name: strPtr("limit"), Ty: RTInt(), Mode: FunctionParamOptional},
			{Name: strPtr("label"), Ty: RTString(), Mode: FunctionParamOptional},
		},
		RTNull(),
		RTNever(),
	)
	fnBA := RTFunction(
		[]FunctionParamTy{
			{Name: strPtr("label"), Ty: RTString(), Mode: FunctionParamOptional},
			{Name: strPtr("limit"), Ty: RTInt(), Mode: FunctionParamOptional},
		},
		RTNull(),
		RTNever(),
	)
	fnDiffName := RTFunction(
		[]FunctionParamTy{
			{Name: strPtr("offset"), Ty: RTInt(), Mode: FunctionParamOptional},
			{Name: strPtr("label"), Ty: RTString(), Mode: FunctionParamOptional},
		},
		RTNull(),
		RTNever(),
	)
	if !fnAB.Equal(fnBA) || !fnBA.Equal(fnAB) {
		t.Fatal("optional params in swapped declaration order must compare Equal")
	}
	if !fnAB.MatchesExpected(fnBA) || !fnBA.MatchesExpected(fnAB) {
		t.Fatal("optional params in swapped declaration order must match MatchesExpected")
	}
	if fnAB.Equal(fnDiffName) || fnAB.MatchesExpected(fnDiffName) {
		t.Fatal("optional params with different names must not match")
	}
}

func TestUnionCanonicalizeOrderIndependentWithTaglessCollision(t *testing.T) {
	tagless := RTClass(WireHead{QualifiedName: "Foo"})
	tag1 := RTClass(WireHead{TypeTag: 1, QualifiedName: "Foo"})
	tag2 := RTClass(WireHead{TypeTag: 2, QualifiedName: "Foo"})

	u1 := RTUnion(tagless, tag1, tag2)
	u2 := RTUnion(tag1, tag2, tagless)
	u3 := RTUnion(tag2, tagless, tag1)
	uNestedLeft := RTUnion(RTUnion(tagless, tag1), tag2)
	uNestedRight := RTUnion(tagless, RTUnion(tag1, tag2))
	for name, u := range map[string]*RealizedTy{
		"flat1":       u1,
		"flat2":       u2,
		"flat3":       u3,
		"nestedLeft":  uNestedLeft,
		"nestedRight": uNestedRight,
	} {
		if len(u.Members) != 3 {
			t.Fatalf("%s: expected 3 members, got %d (%s)", name, len(u.Members), u)
		}
		if u.canonicalKey() != u1.canonicalKey() {
			t.Fatalf("%s: canonical form diverged: %s vs %s", name, u.canonicalKey(), u1.canonicalKey())
		}
	}

	// Unambiguous runtime-vs-host matching still works via Equal / MatchesExpected.
	if !tag1.Equal(tagless) || !tagless.Equal(tag1) || !tag1.MatchesExpected(tagless) {
		t.Fatal("unambiguous tagged vs tagless head must still compare Equal and match")
	}

	// Deep T_n = Union(List(T_{n-1}), List(int)) canonicalizes linearly without exponential blowup.
	deep := RTString()
	for i := 0; i < 30; i++ {
		deep = &RealizedTy{
			Kind:    RealizedTyUnion,
			Members: []*RealizedTy{RTList(deep), RTList(RTInt())},
		}
	}
	canonDeep := deep.Canonicalize()
	if !canonDeep.Equal(canonDeep) {
		t.Fatal("deeply nested union-of-list must equal itself")
	}

	// List of union parenthesizes element in String().
	if got := RTList(RTUnion(RTInt(), RTString())).String(); got != "(int | string)[]" {
		t.Fatalf("List(Union) String() = %q, want %q", got, "(int | string)[]")
	}

	// Deterministic representative for equivalent functions in opposite union orders.
	strPtr := func(s string) *string { return &s }
	fnF := RTFunction([]FunctionParamTy{
		{Name: strPtr("a"), Ty: RTInt(), Mode: FunctionParamOptional},
		{Name: strPtr("b"), Ty: RTString(), Mode: FunctionParamOptional},
	}, RTNull(), RTNever())
	fnG := RTFunction([]FunctionParamTy{
		{Name: strPtr("b"), Ty: RTString(), Mode: FunctionParamOptional},
		{Name: strPtr("a"), Ty: RTInt(), Mode: FunctionParamOptional},
	}, RTNull(), RTNever())
	uFG := RTUnion(fnF, fnG, RTNull())
	uGF := RTUnion(fnG, fnF, RTNull())
	if uFG.canonicalKey() != uGF.canonicalKey() {
		t.Fatalf("equivalent function union representative depended on input order: %s vs %s", uFG.canonicalKey(), uGF.canonicalKey())
	}

	// Redundant unambiguous host/runtime union still compares equal to the single type.
	byID := RTClassByID(1, "Foo")
	byID2 := RTClassByID(2, "Foo")
	byName := RTClass(WireHead{QualifiedName: "Foo"})
	uRedundant := RTUnion(byID, byName)
	if !uRedundant.Equal(byID) || !byID.Equal(uRedundant) {
		t.Fatalf("expected Union(ClassByID(1,Foo), Class(Foo)) to Equal ClassByID(1,Foo)")
	}
	if !RTList(uRedundant).MatchesExpected(RTList(byID)) {
		t.Fatalf("expected List(Union(ClassByID(1,Foo), Class(Foo))) to match List(ClassByID(1,Foo))")
	}

	// Valid 1:1 assignment across both unions (`A -> A`, `B -> H`) is preserved.
	uAB := RTUnion(byID, byID2)
	if !uAB.Equal(uRedundant) || !uRedundant.Equal(uAB) {
		t.Fatalf("expected Union(id=1, id=2) to Equal Union(id=1, name-only)")
	}
	if !RTList(uAB).MatchesExpected(RTList(uRedundant)) {
		t.Fatalf("expected List(Union(id=1, id=2)) to match List(Union(id=1, name-only))")
	}

	// Deep 20-level nested union comparison with redundant name-only Foo members
	// at every level (both equal and mismatched) finishes rapidly via pair memoization.
	deepA := RTClassByID(1, "Leaf")
	deepB := RTClassByID(2, "Other")
	for i := 0; i < 20; i++ {
		deepA = RTUnion(RTList(deepA), RTClassByID(1, "Foo"), RTClass(WireHead{QualifiedName: "Foo"}))
		deepB = RTUnion(RTList(deepB), RTClassByID(1, "Foo"), RTClass(WireHead{QualifiedName: "Foo"}))
	}
	if !deepA.Equal(deepA.Canonicalize()) {
		t.Fatal("deep nested union must equal its canonical copy")
	}
	if deepA.Equal(deepB) {
		t.Fatal("distinct deep nested unions must not compare equal")
	}
	if deepA.MatchesExpected(deepB) {
		t.Fatal("distinct deep nested unions must not match")
	}

	// `unknown`, `list<unknown>`, and empty `Union([])` do not inhabit `json` (matching Rust).
	if RTUnknown().InhabitsJson() || RTUnknown().MatchesExpected(RTJson()) {
		t.Fatal("unknown must not inhabit json")
	}
	if RTList(RTUnknown()).InhabitsJson() || RTList(RTUnknown()).MatchesExpected(RTJson()) {
		t.Fatal("list<unknown> must not inhabit json")
	}
	if (&RealizedTy{Kind: RealizedTyUnion}).InhabitsJson() {
		t.Fatal("empty union must not inhabit json")
	}
}
