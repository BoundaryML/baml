package baml_go

import (
	"strings"
	"testing"

	"github.com/boundaryml/baml-go/internal/cffi"
)

func outboundClass(name string, fields ...*cffi.BamlOutboundMapEntry) *cffi.BamlOutboundValue {
	return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_ClassValue{ClassValue: &cffi.BamlValueClass{
		Name: name, Fields: fields,
	}}}
}

func outboundString(value string) *cffi.BamlOutboundValue {
	return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_StringValue{StringValue: value}}
}

func TestBamlErrorFormatsIdentityMessageAndTrace(t *testing.T) {
	trace := []string{
		`File "outer.baml", line 3, in user.errors.Outer`,
		`File "middle.baml", line 7, in user.errors.Middle`,
		`File "types.baml", line 12, in user.errors.Throw`,
	}
	err := &BamlError{Kind: "error", ClassName: "user.errors.MyError", Message: "broken input", Trace: trace}
	want := "BAML error: user.errors.MyError: broken input\n    " + strings.Join(trace, "\n    ")
	if err.Error() != want {
		t.Fatalf("formatted error = %q, want %q", err, want)
	}
	for _, frame := range trace {
		if count := strings.Count(err.Error(), frame); count != 1 {
			t.Fatalf("trace frame %q appears %d times in %q", frame, count, err)
		}
	}
}

func TestUnexpectedNeverReturnIsDescriptive(t *testing.T) {
	err := UnexpectedNeverReturn("user.errors.AlwaysPanics")
	if !strings.Contains(err.Error(), "never-returning") || !strings.Contains(err.Error(), "user.errors.AlwaysPanics") {
		t.Fatalf("never-return error = %v", err)
	}
}

func TestScalarValueAccessors(t *testing.T) {
	value := Value{value: &cffi.BamlOutboundValue{
		Value: &cffi.BamlOutboundValue_StringValue{StringValue: "hello"},
	}}
	got, err := value.String()
	if err != nil {
		t.Fatal(err)
	}
	if got != "hello" {
		t.Fatalf("got %q, want hello", got)
	}
}

func TestScalarValueAccessorsRejectNilLiteralPayloads(t *testing.T) {
	value := Value{value: &cffi.BamlOutboundValue{
		Value: &cffi.BamlOutboundValue_LiteralValue{},
	}}
	for name, decode := range map[string]func() error{
		"string": func() error { _, err := value.String(); return err },
		"int":    func() error { _, err := value.Int64(); return err },
		"bigint": func() error { _, err := value.BigInt(); return err },
		"float":  func() error { _, err := value.Float64(); return err },
		"bool":   func() error { _, err := value.Bool(); return err },
	} {
		t.Run(name, func(t *testing.T) {
			if err := decode(); err == nil {
				t.Fatal("nil literal payload unexpectedly decoded")
			}
		})
	}
}

func TestAbsentOutboundOneofIsNull(t *testing.T) {
	value := Value{value: &cffi.BamlOutboundValue{}}
	if isNull, err := value.isNull(); err != nil || !isNull {
		t.Fatalf("isNull returned (%v, %v), want (true, nil)", isNull, err)
	}
	if _, err := value.Null(); err != nil {
		t.Fatalf("absent outbound oneof did not decode as null: %v", err)
	}
}

func TestClassInputUsesExactClassAndFieldWireNames(t *testing.T) {
	encoded, _, err := encodeInputs(map[string]Input{
		"person_arg": Class("user.people.Person", map[string]Input{
			"age_years": Int64(37),
			"full_name": String("Ada"),
		}),
	})
	if err != nil {
		t.Fatal(err)
	}

	class := encoded["person_arg"].GetClassValue()
	if class == nil ||
		encoded["person_arg"].GetValueType().GetClassTy().GetName() != "user.people.Person" {
		t.Fatalf("unexpected class: %#v", class)
	}
	if len(class.Fields) != 2 {
		t.Fatalf("got %d fields, want 2", len(class.Fields))
	}
	if class.Fields[0].GetStringKey() != "age_years" || class.Fields[1].GetStringKey() != "full_name" {
		t.Fatalf("fields are not sorted by exact wire name: %#v", class.Fields)
	}
}

func TestClassValueValidatesNameAndDecodesFields(t *testing.T) {
	value := Value{value: &cffi.BamlOutboundValue{
		Value: &cffi.BamlOutboundValue_ClassValue{ClassValue: &cffi.BamlValueClass{
			Name: "user.Person",
			Fields: []*cffi.BamlOutboundMapEntry{
				{Key: "name", Value: &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_StringValue{StringValue: "Ada"}}},
				{Key: "age", Value: &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_IntValue{IntValue: 37}}},
			},
		}},
	}}

	class, err := value.Class("user.Person")
	if err != nil {
		t.Fatal(err)
	}
	name, err := class.String("name")
	if err != nil {
		t.Fatal(err)
	}
	age, err := class.Int64("age")
	if err != nil {
		t.Fatal(err)
	}
	if name != "Ada" || age != 37 {
		t.Fatalf("got (%q, %d), want (%q, %d)", name, age, "Ada", 37)
	}
	if _, err := value.Class("user.Other"); err == nil {
		t.Fatal("wrong class name unexpectedly succeeded")
	}
	if _, err := class.Bool("missing"); err == nil {
		t.Fatal("missing field unexpectedly succeeded")
	}
}

func TestClassValueDecodesNestedClass(t *testing.T) {
	value := Value{value: &cffi.BamlOutboundValue{
		Value: &cffi.BamlOutboundValue_ClassValue{ClassValue: &cffi.BamlValueClass{
			Name: "user.Outer",
			Fields: []*cffi.BamlOutboundMapEntry{{
				Key: "inner",
				Value: &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_ClassValue{
					ClassValue: &cffi.BamlValueClass{
						Name: "user.Inner",
						Fields: []*cffi.BamlOutboundMapEntry{{
							Key: "value",
							Value: &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_IntValue{
								IntValue: 42,
							}},
						}},
					},
				}},
			}},
		}},
	}}

	outer, err := value.Class("user.Outer")
	if err != nil {
		t.Fatal(err)
	}
	inner, err := outer.Class("inner", "user.Inner")
	if err != nil {
		t.Fatal(err)
	}
	got, err := inner.Int64("value")
	if err != nil {
		t.Fatal(err)
	}
	if got != 42 {
		t.Fatalf("got %d, want 42", got)
	}
	if _, err := outer.Class("inner", "user.Other"); err == nil {
		t.Fatal("wrong nested class name unexpectedly succeeded")
	}
}
