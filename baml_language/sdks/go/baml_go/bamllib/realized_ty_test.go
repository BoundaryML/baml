package bamllib

import (
	"encoding/hex"
	"math"
	"math/big"
	"testing"
)

// Minimal proto3 wire encoder used solely by unit tests to build golden
// RealizedTyPb byte fixtures matching `proto/realized_ty.proto`.
type pbEnc struct{ b []byte }

func (e *pbEnc) varint(v uint64) {
	for v >= 0x80 {
		e.b = append(e.b, byte(v)|0x80)
		v >>= 7
	}
	e.b = append(e.b, byte(v))
}

func (e *pbEnc) tag(fn uint32, wt uint8) { e.varint(uint64(fn)<<3 | uint64(wt)) }

func (e *pbEnc) fieldVarint(fn uint32, v uint64) {
	e.tag(fn, 0)
	e.varint(v)
}

func (e *pbEnc) fieldBytes(fn uint32, sub []byte) {
	e.tag(fn, 2)
	e.varint(uint64(len(sub)))
	e.b = append(e.b, sub...)
}

func (e *pbEnc) fieldString(fn uint32, s string) { e.fieldBytes(fn, []byte(s)) }

func pbUnit(fieldNum uint32) []byte {
	var e pbEnc
	e.fieldBytes(fieldNum, nil)
	return e.b
}

func pbHead(typeTag uint64, descID *uint32, qn string) []byte {
	var e pbEnc
	if typeTag != 0 {
		e.fieldVarint(1, typeTag)
	}
	if descID != nil {
		e.fieldVarint(2, uint64(*descID))
	}
	if qn != "" {
		e.fieldString(3, qn)
	}
	return e.b
}

func pbMsg(fn uint32, sub []byte) []byte {
	var e pbEnc
	e.fieldBytes(fn, sub)
	return e.b
}

func pbBigInt(x *big.Int) []byte {
	var e pbEnc
	if x.Sign() < 0 {
		e.fieldVarint(1, 1)
	}
	be := x.Bytes()
	if len(be) > 0 {
		le := make([]byte, len(be))
		for i := range be {
			le[len(be)-1-i] = be[i]
		}
		e.fieldBytes(2, le)
	}
	return e.b
}

func TestDecodeRealizedTyPbAll24Variants(t *testing.T) {
	u32 := func(v uint32) *uint32 { return &v }
	strPtr := func(s string) *string { return &s }

	// 12 unit variants: exact proto field numbers = Ty discriminant + 1.
	unitCases := []struct {
		name     string
		fieldNum uint32
		want     RealizedTyKind
	}{
		{"int", 1, RealizedTyInt},
		{"bigint", 2, RealizedTyBigint},
		{"float", 3, RealizedTyFloat},
		{"string", 4, RealizedTyString},
		{"bool", 5, RealizedTyBool},
		{"null", 6, RealizedTyNull},
		{"uint8_array", 7, RealizedTyUint8Array},
		{"type", 20, RealizedTyType},
		{"resource", 21, RealizedTyResource},
		{"prompt_ast", 22, RealizedTyPromptAst},
		{"unknown", 28, RealizedTyUnknown},
		{"never", 29, RealizedTyNever},
	}
	for _, tc := range unitCases {
		t.Run("unit_"+tc.name, func(t *testing.T) {
			got, err := DecodeRealizedTyPb(pbUnit(tc.fieldNum))
			if err != nil {
				t.Fatalf("decode %s: %v", tc.name, err)
			}
			if got.Kind != tc.want {
				t.Fatalf("kind = %v, want %v", got.Kind, tc.want)
			}
		})
	}

	// Literal variants (int, i64::MIN, i64::MAX, bigint zero/huge pos/neg, float, string, bool) + Freshness.
	t.Run("literals_and_freshness", func(t *testing.T) {
		encodeLit := func(valSub []byte, fresh Freshness) []byte {
			var lt pbEnc
			lt.fieldBytes(1, valSub)
			if fresh != FreshnessRegular {
				lt.fieldVarint(2, uint64(fresh))
			}
			return pbMsg(9, lt.b)
		}

		// Negative int64 (-42) & MinInt64 / MaxInt64
		for _, iv := range []int64{-42, 0, math.MinInt64, math.MaxInt64} {
			var lv pbEnc
			lv.fieldVarint(1, uint64(iv))
			got, err := DecodeRealizedTyPb(encodeLit(lv.b, FreshnessFresh))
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

		// BigInt zero (0-byte BigIntPb!), huge positive, huge negative
		hugePos, _ := new(big.Int).SetString("12345678901234567890123456789012345678901234567890", 10)
		hugeNeg := new(big.Int).Neg(hugePos)
		for _, bi := range []*big.Int{big.NewInt(0), big.NewInt(1), big.NewInt(-1), hugePos, hugeNeg} {
			var lv pbEnc
			lv.fieldBytes(2, pbBigInt(bi))
			got, err := DecodeRealizedTyPb(encodeLit(lv.b, FreshnessRegular))
			if err != nil {
				t.Fatalf("decode bigint %s: %v", bi, err)
			}
			if got.Kind != RealizedTyLiteral || got.Literal.Kind != LiteralBigint || got.Literal.Bigint.Cmp(bi) != 0 {
				t.Fatalf("bigint %s mismatch: got %v", bi, got.Literal.Bigint)
			}
		}

		// Float literal
		{
			var lv pbEnc
			lv.fieldString(3, "-0.0e5")
			got, err := DecodeRealizedTyPb(encodeLit(lv.b, FreshnessRegular))
			if err != nil || got.Literal.Kind != LiteralFloat || got.Literal.Float != "-0.0e5" {
				t.Fatalf("float lit: %+v, %v", got, err)
			}
		}

		// String literal
		{
			var lv pbEnc
			lv.fieldString(4, "hello\nworld")
			got, err := DecodeRealizedTyPb(encodeLit(lv.b, FreshnessRegular))
			if err != nil || got.Literal.Kind != LiteralString || got.Literal.String != "hello\nworld" {
				t.Fatalf("string lit: %+v, %v", got, err)
			}
		}

		// Bool literal (true + Fresh)
		{
			var lv pbEnc
			lv.fieldVarint(5, 1)
			got, err := DecodeRealizedTyPb(encodeLit(lv.b, FreshnessFresh))
			if err != nil || got.Literal.Kind != LiteralBool || !got.Literal.Bool || got.Freshness != FreshnessFresh {
				t.Fatalf("bool lit: %+v, %v", got, err)
			}
		}
	})

	// Class (simple, generic, anonymous, describe_type_id == 0)
	t.Run("class_variants", func(t *testing.T) {
		var cls pbEnc
		cls.fieldBytes(1, pbHead(0x1111222233334444, u32(7), "user.Box"))
		cls.fieldBytes(2, pbUnit(1)) // Int
		cls.fieldBytes(2, pbUnit(4)) // String
		got, err := DecodeRealizedTyPb(pbMsg(10, cls.b))
		if err != nil {
			t.Fatalf("decode class: %v", err)
		}
		if got.Kind != RealizedTyClass || got.Head.TypeTag != 0x1111222233334444 ||
			got.Head.DescribeTypeID == nil || *got.Head.DescribeTypeID != 7 ||
			got.Head.QualifiedName != "user.Box" || len(got.TypeArgs) != 2 ||
			!got.TypeArgs[0].Equal(RTInt()) || !got.TypeArgs[1].Equal(RTString()) {
			t.Fatalf("class mismatch: %+v", got)
		}

		// describe_type_id explicitly 0 vs absent (nil)
		var zeroCls pbEnc
		zeroCls.fieldBytes(1, pbHead(0, u32(0), "user.Zero"))
		gotZero, err := DecodeRealizedTyPb(pbMsg(10, zeroCls.b))
		if err != nil || gotZero.Head.DescribeTypeID == nil || *gotZero.Head.DescribeTypeID != 0 {
			t.Fatalf("zero describe_type_id lost presence: %+v, %v", gotZero, err)
		}

		var anonCls pbEnc
		anonCls.fieldBytes(1, pbHead(0xDEADBEEFCAFEBABE, nil, ""))
		gotAnon, err := DecodeRealizedTyPb(pbMsg(10, anonCls.b))
		if err != nil || gotAnon.Head.DescribeTypeID != nil || gotAnon.Head.TypeTag != 0xDEADBEEFCAFEBABE {
			t.Fatalf("anon class mismatch: %+v, %v", gotAnon, err)
		}
	})

	// Interface (with generics & unsorted associated types)
	t.Run("interface", func(t *testing.T) {
		var b1, b2 pbEnc
		b1.fieldString(1, "Item")
		b1.fieldBytes(2, pbUnit(1))
		b2.fieldString(1, "Error")
		b2.fieldBytes(2, pbUnit(29))
		var iface pbEnc
		iface.fieldBytes(1, pbHead(0x2222333344445555, u32(12), "user.Iterator"))
		iface.fieldBytes(2, pbUnit(4))
		iface.fieldBytes(3, b1.b)
		iface.fieldBytes(3, b2.b)
		got, err := DecodeRealizedTyPb(pbMsg(11, iface.b))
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
		gotEnum, err := DecodeRealizedTyPb(pbMsg(12, pbHead(0x3333, u32(3), "user.Color")))
		if err != nil || gotEnum.Kind != RealizedTyEnum || gotEnum.Head.QualifiedName != "user.Color" {
			t.Fatalf("enum: %+v, %v", gotEnum, err)
		}

		var ev pbEnc
		ev.fieldBytes(1, pbHead(0x3333, u32(3), "user.Color"))
		ev.fieldString(2, "Red")
		gotEV, err := DecodeRealizedTyPb(pbMsg(13, ev.b))
		if err != nil || gotEV.Kind != RealizedTyEnumVariant || gotEV.Variant != "Red" {
			t.Fatalf("enum variant: %+v, %v", gotEV, err)
		}

		gotAlias, err := DecodeRealizedTyPb(pbMsg(25, pbHead(0x4444, nil, "user.JsonValue")))
		if err != nil || gotAlias.Kind != RealizedTyTypeAlias || gotAlias.Head.QualifiedName != "user.JsonValue" {
			t.Fatalf("type alias: %+v, %v", gotAlias, err)
		}
	})

	// List, Map, Union, Function (with None vs "" vs "limit" param names!), Future, Tuple
	t.Run("containers_fn_future_tuple", func(t *testing.T) {
		// List(Int)
		gotList, err := DecodeRealizedTyPb(pbMsg(14, pbUnit(1)))
		if err != nil || !gotList.Equal(RTList(RTInt())) {
			t.Fatalf("list: %+v, %v", gotList, err)
		}

		// Map(String, List(Bool))
		var mp pbEnc
		mp.fieldBytes(1, pbUnit(4))
		mp.fieldBytes(2, pbMsg(14, pbUnit(5)))
		gotMap, err := DecodeRealizedTyPb(pbMsg(15, mp.b))
		if err != nil || !gotMap.Equal(RTMap(RTString(), RTList(RTBool()))) {
			t.Fatalf("map: %+v, %v", gotMap, err)
		}

		// Union(Int, String, Null)
		var u pbEnc
		u.fieldBytes(1, pbUnit(1))
		u.fieldBytes(1, pbUnit(4))
		u.fieldBytes(1, pbUnit(6))
		gotUnion, err := DecodeRealizedTyPb(pbMsg(16, u.b))
		if err != nil || !gotUnion.Equal(RTUnion(RTNull(), RTString(), RTInt())) {
			t.Fatalf("union: %+v, %v", gotUnion, err)
		}

		// Function with 3 params: name=nil, name="", name="limit" (optional)
		var p0, p1, p2, fn pbEnc
		p0.fieldBytes(2, pbUnit(1))
		p1.fieldString(1, "")
		p1.fieldBytes(2, pbUnit(4))
		p2.fieldString(1, "limit")
		p2.fieldBytes(2, pbUnit(1))
		p2.fieldVarint(3, uint64(FunctionParamOptional))
		fn.fieldBytes(1, p0.b)
		fn.fieldBytes(1, p1.b)
		fn.fieldBytes(1, p2.b)
		fn.fieldBytes(2, pbUnit(3))  // Float
		fn.fieldBytes(3, pbUnit(29)) // Never
		gotFn, err := DecodeRealizedTyPb(pbMsg(17, fn.b))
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
		var fut pbEnc
		fut.fieldBytes(1, pbUnit(4))
		fut.fieldBytes(2, pbUnit(29))
		gotFut, err := DecodeRealizedTyPb(pbMsg(18, fut.b))
		if err != nil || !gotFut.Equal(RTFuture(RTString(), RTNever())) {
			t.Fatalf("future: %+v, %v", gotFut, err)
		}

		// Tuple(Int, Bool, Uint8Array)
		var tup pbEnc
		tup.fieldBytes(1, pbUnit(1))
		tup.fieldBytes(1, pbUnit(5))
		tup.fieldBytes(1, pbUnit(7))
		gotTup, err := DecodeRealizedTyPb(pbMsg(39, tup.b))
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

func TestDecodeRealizedTyPbErrorsAndUnknownFields(t *testing.T) {
	// Empty payload -> missing oneof
	if _, err := DecodeRealizedTyPb(nil); err == nil {
		t.Fatal("expected error for empty RealizedTyPb")
	}
	// Truncated varint
	if _, err := DecodeRealizedTyPb([]byte{0x80}); err == nil {
		t.Fatal("expected error for truncated varint")
	}
	// Unknown field before valid field should be skipped cleanly
	raw, _ := hex.DecodeString("f8072a0a00") // field 127 varint 42, then field 1 (int_ty) empty UnitPb
	got, err := DecodeRealizedTyPb(raw)
	if err != nil || got.Kind != RealizedTyInt {
		t.Fatalf("expected unknown field skip -> Int, got %+v, %v", got, err)
	}
}

func TestNoMutablePrimitiveSingletons(t *testing.T) {
	// Mutating a decoded primitive must not affect subsequent constructs or decodes.
	dec1, err := DecodeRealizedTyPb([]byte{0x0a, 0x00})
	if err != nil || dec1.Kind != RealizedTyInt {
		t.Fatalf("decode int: %+v, %v", dec1, err)
	}
	dec1.Kind = RealizedTyString
	dec1.Head.QualifiedName = "mutated"

	if got := RTInt(); got.Kind != RealizedTyInt || got.Head.QualifiedName != "" {
		t.Fatalf("RTInt() corrupted after mutating decoded node: %+v", got)
	}
	dec2, err := DecodeRealizedTyPb([]byte{0x0a, 0x00})
	if err != nil || dec2.Kind != RealizedTyInt || dec2.Head.QualifiedName != "" {
		t.Fatalf("DecodeRealizedTyPb corrupted after mutating decoded node: %+v, %v", dec2, err)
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

func TestDecodeUnitValidation(t *testing.T) {
	// Malformed UnitPb payloads on int_ty: truncated varint (0a 01 80) and field-0 tag (0a 01 00).
	if _, err := DecodeRealizedTyPb([]byte{0x0a, 0x01, 0x80}); err == nil {
		t.Fatal("expected error for truncated varint inside UnitPb")
	}
	if _, err := DecodeRealizedTyPb([]byte{0x0a, 0x01, 0x00}); err == nil {
		t.Fatal("expected error for field-0 tag inside UnitPb")
	}

	// Every unit variant must reject malformed UnitPb and accept unknown fields inside UnitPb.
	unitFields := []uint32{1, 2, 3, 4, 5, 6, 7, 20, 21, 22, 28, 29}
	for _, fn := range unitFields {
		var badTrunc pbEnc
		badTrunc.fieldBytes(fn, []byte{0x80})
		if _, err := DecodeRealizedTyPb(badTrunc.b); err == nil {
			t.Fatalf("unit field %d accepted truncated UnitPb varint", fn)
		}

		var badZero pbEnc
		badZero.fieldBytes(fn, []byte{0x00})
		if _, err := DecodeRealizedTyPb(badZero.b); err == nil {
			t.Fatalf("unit field %d accepted field-0 tag inside UnitPb", fn)
		}

		var withUnknown pbEnc
		withUnknown.fieldBytes(fn, []byte{0x08, 0x2a}) // unknown field 1 = varint 42
		if _, err := DecodeRealizedTyPb(withUnknown.b); err != nil {
			t.Fatalf("unit field %d rejected valid unknown field inside UnitPb: %v", fn, err)
		}
	}
}

func TestDecodeProto3MessageMergingAndOneofReplacement(t *testing.T) {
	// 1. Repeated union_ty merges members: Union(int, string).
	rawMergedUnion := []byte{
		0x82, 0x01, 0x04, 0x0a, 0x02, 0x0a, 0x00,
		0x82, 0x01, 0x04, 0x0a, 0x02, 0x22, 0x00,
	}
	gotUnion, err := DecodeRealizedTyPb(rawMergedUnion)
	if err != nil {
		t.Fatalf("merged union_ty failed: %v", err)
	}
	if !gotUnion.Equal(RTUnion(RTInt(), RTString())) {
		t.Fatalf("merged union_ty = %s, want (int | string)", gotUnion)
	}

	// 2. Split map_ty across two occurrences: first has key only, second has value only.
	var mapPart1, mapPart2, splitMap pbEnc
	mapPart1.fieldBytes(1, pbUnit(4)) // key = string
	mapPart2.fieldBytes(2, pbUnit(1)) // value = int
	splitMap.fieldBytes(15, mapPart1.b)
	splitMap.fieldBytes(15, mapPart2.b)
	gotMap, err := DecodeRealizedTyPb(splitMap.b)
	if err != nil {
		t.Fatalf("split map_ty failed: %v", err)
	}
	if !gotMap.Equal(RTMap(RTString(), RTInt())) {
		t.Fatalf("split map_ty = %s, want map<string, int>", gotMap)
	}

	// 3. Split nested singular submessages: class_ty with split head + split type_args.
	var cls1, cls2, splitCls pbEnc
	cls1.fieldBytes(1, pbHead(0xCAFE, nil, ""))
	cls1.fieldBytes(2, pbUnit(1))
	cls2.fieldBytes(1, pbHead(0, nil, "user.Pair"))
	cls2.fieldBytes(2, pbUnit(4))
	splitCls.fieldBytes(10, cls1.b)
	splitCls.fieldBytes(10, cls2.b)
	gotCls, err := DecodeRealizedTyPb(splitCls.b)
	if err != nil {
		t.Fatalf("split class_ty failed: %v", err)
	}
	if gotCls.Kind != RealizedTyClass || gotCls.Head.TypeTag != 0xCAFE || gotCls.Head.QualifiedName != "user.Pair" ||
		len(gotCls.TypeArgs) != 2 || !gotCls.TypeArgs[0].Equal(RTInt()) || !gotCls.TypeArgs[1].Equal(RTString()) {
		t.Fatalf("split class_ty mismatch: %+v", gotCls)
	}

	// 4. Split LiteralValuePb.bigint_val across two literal_ty occurrences.
	var bi1, bi2, lv1, lv2, lt1, lt2, splitLit pbEnc
	bi1.fieldVarint(1, 1) // negative = true
	bi2.fieldBytes(2, []byte{42})
	lv1.fieldBytes(2, bi1.b)
	lv2.fieldBytes(2, bi2.b)
	lt1.fieldBytes(1, lv1.b)
	lt2.fieldBytes(1, lv2.b)
	splitLit.fieldBytes(9, lt1.b)
	splitLit.fieldBytes(9, lt2.b)
	gotLit, err := DecodeRealizedTyPb(splitLit.b)
	if err != nil {
		t.Fatalf("split bigint literal failed: %v", err)
	}
	if !gotLit.Equal(RTLiteralBigint(big.NewInt(-42))) {
		t.Fatalf("split bigint literal = %s, want -42n", gotLit)
	}

	// 5. Different oneof member replaces previous one (even if previous was incomplete).
	var replaced pbEnc
	replaced.fieldBytes(15, mapPart1.b) // incomplete map_ty (missing value)
	replaced.fieldBytes(4, nil)         // replaced by string_ty
	gotReplaced, err := DecodeRealizedTyPb(replaced.b)
	if err != nil {
		t.Fatalf("oneof replacement failed: %v", err)
	}
	if !gotReplaced.Equal(RTString()) {
		t.Fatalf("oneof replacement = %s, want string", gotReplaced)
	}

	// 6. Switching oneof away and back resets the prior builder (no stale merge).
	var u1, u2, resetOneof pbEnc
	u1.fieldBytes(1, pbUnit(1)) // int
	u2.fieldBytes(1, pbUnit(4)) // string
	resetOneof.fieldBytes(16, u1.b)
	resetOneof.fieldBytes(5, nil) // bool_ty clears union_ty
	resetOneof.fieldBytes(16, u2.b)
	gotReset, err := DecodeRealizedTyPb(resetOneof.b)
	if err != nil {
		t.Fatalf("oneof reset failed: %v", err)
	}
	if gotReset.Kind != RealizedTyUnion || len(gotReset.Members) != 1 || !gotReset.Members[0].Equal(RTString()) {
		t.Fatalf("expected fresh single-member Union(string) after oneof reset, got %+v", gotReset)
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
