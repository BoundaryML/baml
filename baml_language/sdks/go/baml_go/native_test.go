package baml_go

import (
	"math"
	"math/big"
	"testing"
	"time"
)

func TestTypeOfAndDescriptors(t *testing.T) {
	desc, err := NativeTypeDesc(TypeOf[[]*int64]())
	if err != nil {
		t.Fatal(err)
	}
	if desc.Kind != "list" || desc.Item == nil || desc.Item.Kind != "optional" || desc.Item.Item.Primitive != IntType {
		t.Fatalf("unexpected descriptor: %#v", desc)
	}
	if _, err := NativeTypeDesc(TypeOf[any]()); err == nil {
		t.Fatal("TypeOf[any]() unexpectedly succeeded")
	}
	bigDesc, err := NativeTypeDesc(TypeOf[*big.Int]())
	if err != nil || bigDesc.Kind != "primitive" || bigDesc.Primitive != BigintType {
		t.Fatalf("TypeOf[*big.Int]() = %#v (%v)", bigDesc, err)
	}
	nullDesc, err := NativeTypeDesc(TypeOf[Null]())
	if err != nil || nullDesc.Kind != "primitive" || nullDesc.Primitive != NullType {
		t.Fatalf("TypeOf[Null]() = %#v (%v)", nullDesc, err)
	}
	if !TypeOf[*Null]().Equal(TypeOf[Null]()) {
		t.Fatal("TypeOf[*Null]() did not equal TypeOf[Null]()")
	}
	// Ensure placeholder generic wrapper types compile for generated class fields.
	var _ FunctionSpec[string]
	var _ Stream[string]
}

func TestBAMLTypeSemanticEquality(t *testing.T) {
	integer := PrimitiveBAMLType(IntType)
	str := PrimitiveBAMLType(StringType)
	null := PrimitiveBAMLType(NullType)
	optInt := OptionalBAMLType(integer)

	if integer.Equal(optInt) {
		t.Fatal("int compared equal to int?")
	}
	if !UnionBAMLType(integer, str).Equal(UnionBAMLType(str, integer)) {
		t.Fatal("union equality depended on member order")
	}
	if !optInt.Equal(UnionBAMLType(integer, null)) {
		t.Fatal("T? did not equal T | null")
	}
	if !OptionalBAMLType(optInt).Equal(optInt) {
		t.Fatal("nested optional (T?)? did not collapse to T?")
	}
	fnA := FunctionBAMLType(
		[]FunctionParamBAMLType{
			{Name: "a", Type: integer},
			{Name: "opt", Type: str, Optional: true},
		},
		integer,
		NeverBAMLType(),
	)
	fnB := FunctionBAMLType(
		[]FunctionParamBAMLType{
			{Name: "renamed", Type: integer},
			{Name: "opt", Type: str, Optional: true},
		},
		integer,
		NeverBAMLType(),
	)
	fnC := FunctionBAMLType(
		[]FunctionParamBAMLType{
			{Name: "a", Type: integer},
			{Name: "other", Type: str, Optional: true},
		},
		integer,
		NeverBAMLType(),
	)
	if !fnA.Equal(fnB) {
		t.Fatal("required parameter name affected function type equality")
	}
	if fnA.Equal(fnC) {
		t.Fatal("distinct optional parameter names compared equal")
	}
	if !TypeOf[Image]().Equal(ClassBAMLType("baml.media.Image")) {
		t.Fatal("Image media descriptor did not equal baml.media.Image class descriptor")
	}
}

func TestHostValueIdentity(t *testing.T) {
	a := NewHostValue("hello")
	b := a
	c := NewHostValue("hello")
	if !a.Equal(b) || a.Equal(c) {
		t.Fatalf("unexpected HostValue equality: a==b=%v a==c=%v", a.Equal(b), a.Equal(c))
	}
	if a.Value() != "hello" {
		t.Fatalf("a.Value() = %v", a.Value())
	}
}

func TestNativeCallOptions(t *testing.T) {
	args, timeout, _, typeArgs, err := NativeGenericCallOptions("user.f", []CallOption{
		NativeArgument("user.f", "x", int64(42)),
		WithTypeArg("T", PrimitiveBAMLType(StringType)),
		WithInvocationOptions(InvocationControls{Timeout: 5 * time.Second}),
	})
	if err != nil {
		t.Fatal(err)
	}
	if args["x"] != int64(42) || timeout != 5*time.Second {
		t.Fatalf("got args=%v timeout=%v", args, timeout)
	}
	if _, err := NativeTypeDesc(typeArgs["T"]); err != nil {
		t.Fatalf("typeArgs[T]: %v", err)
	}
	if _, _, _, _, err := NativeGenericCallOptions("user.f", []CallOption{
		WithInvocationOptions(InvocationControls{Trace: NativeTraceSelectionInput()}),
	}); err != ErrOptionNotNative {
		t.Fatalf("trace option err = %v, want ErrOptionNotNative", err)
	}
}

func TestMustFloatLiteralPreservesNegativeZero(t *testing.T) {
	got := MustFloatLiteral("-0.0")
	if got != 0 || !math.Signbit(got) {
		t.Fatalf("MustFloatLiteral(\"-0.0\") = %v (signbit=%v)", got, math.Signbit(got))
	}
}
