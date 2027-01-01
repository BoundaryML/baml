package baml_go

import (
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"math/big"
	"reflect"
	"strconv"
	"strings"
)

// Null represents a BAML `null` value in generated union arms and dynamic values.
type Null struct{}

// BAMLType reports the BAML type descriptor of `null`.
func (Null) BAMLType() BAMLType { return PrimitiveBAMLType(NullType) }

// Prompt is the placeholder Go surface for BAML's prompt type.
type Prompt struct{}

// BAMLType reports the BAML type descriptor of `prompt`.
func (Prompt) BAMLType() BAMLType { return PromptBAMLType() }

// FunctionSpec is the placeholder Go surface for BAML's `ai.FunctionSpec<T>` type.
type FunctionSpec[TOut any] struct{}

// Stream is the placeholder Go surface for BAML's `ai.stream.Stream<T>` type.
type Stream[T any] struct{}

// DynamicType is implemented by generated types (generic classes, opaque
// classes, closed unions, tuples) so TypeOf[T]() can report their exact BAML
// type descriptor.
type DynamicType interface {
	BAMLType() BAMLType
}

// DynamicClass is implemented by generated BAML classes so TypeOf[T]() can
// report their nominal class name.
type DynamicClass interface {
	BAMLClassName() string
}

// DynamicEnum is implemented by generated BAML enums so TypeOf[T]() can
// report their nominal enum name.
type DynamicEnum interface {
	BAMLEnumName() string
	BAMLEnumVariants() []string
}

// PrimitiveType identifies a built-in BAML scalar primitive.
type PrimitiveType int

const (
	StringType PrimitiveType = iota + 1
	IntType
	FloatType
	BoolType
	NullType
	BytesType
	BigintType
)

// FunctionParamDescriptor describes one parameter in a FunctionBAMLType.
type FunctionParamDescriptor struct {
	Name     string          `json:"name,omitempty"`
	Type     *TypeDescriptor `json:"type"`
	Optional bool            `json:"optional,omitempty"`
}

// TypeDescriptor is the protobuf-free structural description of a BAML type.
// bamllib translates it directly into the library's describe/instantiate JSON.
type TypeDescriptor struct {
	Kind        string                    `json:"kind"`
	Primitive   PrimitiveType             `json:"primitive,omitempty"`
	Name        string                    `json:"name,omitempty"`
	Variant     string                    `json:"variant,omitempty"`
	Args        []*TypeDescriptor         `json:"args,omitempty"`
	Item        *TypeDescriptor           `json:"item,omitempty"`
	Key         *TypeDescriptor           `json:"key,omitempty"`
	Value       *TypeDescriptor           `json:"value,omitempty"`
	Items       []*TypeDescriptor         `json:"items,omitempty"`
	LiteralKind string                    `json:"literal_kind,omitempty"`
	StringLit   string                    `json:"string_lit,omitempty"`
	IntLit      int64                     `json:"int_lit,omitempty"`
	FloatLit    string                    `json:"float_lit,omitempty"`
	BoolLit     bool                      `json:"bool_lit,omitempty"`
	BigintLit   string                    `json:"bigint_lit,omitempty"`
	MediaKind   string                    `json:"media_kind,omitempty"`
	Params      []FunctionParamDescriptor `json:"params,omitempty"`
	Ret         *TypeDescriptor           `json:"ret,omitempty"`
	Throws      *TypeDescriptor           `json:"throws,omitempty"`
}

// CacheKey returns a deterministic structural key for caching generic
// instantiations keyed by stated BAMLType values.
func (d *TypeDescriptor) CacheKey() string {
	if d == nil {
		return "<nil>"
	}
	raw, err := json.Marshal(d)
	if err != nil {
		return fmt.Sprint(d)
	}
	return string(raw)
}

// BAMLType is the Go representation of a first-class BAML `type` value, used
// for WithTypeArg, reflected types, and generic type reification.
type BAMLType struct {
	desc *TypeDescriptor
	err  error
}

// NativeTypeDesc returns the structural descriptor of t, or an error when Go
// could not state the type (such as TypeOf[any]()).
func NativeTypeDesc(t BAMLType) (*TypeDescriptor, error) {
	if t.err != nil {
		return nil, t.err
	}
	if t.desc == nil {
		return nil, errors.New("uninitialized BAML type")
	}
	return t.desc, nil
}

// Array composes a BAML list type (`T[]`).
func (value BAMLType) Array() BAMLType { return ListBAMLType(value) }

// Optional composes a BAML optional type (`T?`).
func (value BAMLType) Optional() BAMLType { return OptionalBAMLType(value) }

// Equal reports whether value and other describe the same BAML type.
func (value BAMLType) Equal(other BAMLType) bool {
	if value.err != nil || other.err != nil {
		return false
	}
	return equalTypeDescriptor(value.desc, other.desc)
}

func mediaKindForDescriptor(d *TypeDescriptor) (string, bool) {
	if d == nil {
		return "", false
	}
	if d.Kind == "media" {
		return d.MediaKind, true
	}
	if d.Kind == "class" && len(d.Args) == 0 {
		switch d.Name {
		case "baml.media.Image":
			return "image", true
		case "baml.media.Audio":
			return "audio", true
		case "baml.media.Video":
			return "video", true
		case "baml.media.Pdf":
			return "pdf", true
		}
	}
	return "", false
}

func equalTypeDescriptor(left, right *TypeDescriptor) bool {
	if left == nil || right == nil {
		return left == right
	}
	if lm, lok := mediaKindForDescriptor(left); lok {
		rm, rok := mediaKindForDescriptor(right)
		return rok && lm == rm
	}
	if _, rok := mediaKindForDescriptor(right); rok {
		return false
	}
	leftOpts, leftUnion := semanticUnionOptions(left)
	rightOpts, rightUnion := semanticUnionOptions(right)
	if leftUnion || rightUnion {
		if len(leftOpts) == 1 && len(rightOpts) == 1 {
			return equalTypeDescriptor(leftOpts[0], rightOpts[0])
		}
		if len(leftOpts) != len(rightOpts) {
			return false
		}
		matched := make([]bool, len(rightOpts))
		for _, lo := range leftOpts {
			found := false
			for j, ro := range rightOpts {
				if !matched[j] && equalTypeDescriptor(lo, ro) {
					matched[j] = true
					found = true
					break
				}
			}
			if !found {
				return false
			}
		}
		return true
	}
	if left.Kind != right.Kind {
		return false
	}
	switch left.Kind {
	case "primitive":
		return left.Primitive == right.Primitive
	case "class":
		if left.Name != right.Name || len(left.Args) != len(right.Args) {
			return false
		}
		for i := range left.Args {
			if !equalTypeDescriptor(left.Args[i], right.Args[i]) {
				return false
			}
		}
		return true
	case "enum", "interface", "type_alias":
		return left.Name == right.Name
	case "enum_variant":
		return left.Name == right.Name && left.Variant == right.Variant
	case "list":
		return equalTypeDescriptor(left.Item, right.Item)
	case "map":
		return equalTypeDescriptor(left.Key, right.Key) && equalTypeDescriptor(left.Value, right.Value)
	case "tuple":
		if len(left.Items) != len(right.Items) {
			return false
		}
		for i := range left.Items {
			if !equalTypeDescriptor(left.Items[i], right.Items[i]) {
				return false
			}
		}
		return true
	case "literal":
		return left.LiteralKind == right.LiteralKind &&
			left.StringLit == right.StringLit &&
			left.IntLit == right.IntLit &&
			left.FloatLit == right.FloatLit &&
			left.BoolLit == right.BoolLit &&
			left.BigintLit == right.BigintLit
	case "media":
		return left.MediaKind == right.MediaKind
	case "function":
		if len(left.Params) != len(right.Params) {
			return false
		}
		for i := range left.Params {
			lp, rp := left.Params[i], right.Params[i]
			if lp.Optional != rp.Optional {
				return false
			}
			if lp.Optional && lp.Name != rp.Name {
				return false
			}
			if !equalTypeDescriptor(lp.Type, rp.Type) {
				return false
			}
		}
		return equalTypeDescriptor(left.Ret, right.Ret) && equalTypeDescriptor(left.Throws, right.Throws)
	case "meta_type", "never", "unknown", "prompt":
		return true
	default:
		return reflect.DeepEqual(left, right)
	}
}

func semanticUnionOptions(d *TypeDescriptor) ([]*TypeDescriptor, bool) {
	if d == nil {
		return nil, false
	}
	if d.Kind != "optional" && d.Kind != "union" {
		return []*TypeDescriptor{d}, false
	}
	var flat []*TypeDescriptor
	var appendUnique func(*TypeDescriptor)
	appendUnique = func(node *TypeDescriptor) {
		if node == nil {
			return
		}
		switch node.Kind {
		case "optional":
			appendUnique(node.Item)
			appendUnique(&TypeDescriptor{Kind: "primitive", Primitive: NullType})
			return
		case "union":
			for _, item := range node.Items {
				appendUnique(item)
			}
			return
		}
		for _, existing := range flat {
			if equalTypeDescriptor(existing, node) {
				return
			}
		}
		flat = append(flat, node)
	}
	appendUnique(d)
	return flat, true
}

// GobEncode rejects persistence of BAMLType values.
func (BAMLType) GobEncode() ([]byte, error) {
	return nil, fmt.Errorf("BAMLType values are runtime handles and cannot be serialized")
}

// MarshalJSON rejects persistence of BAMLType values.
func (BAMLType) MarshalJSON() ([]byte, error) {
	return nil, fmt.Errorf("BAMLType values are runtime handles and cannot be serialized")
}

func firstTypeErr(parts ...BAMLType) error {
	for _, p := range parts {
		if p.err != nil {
			return p.err
		}
	}
	return nil
}

func PrimitiveBAMLType(kind PrimitiveType) BAMLType {
	return BAMLType{desc: &TypeDescriptor{Kind: "primitive", Primitive: kind}}
}

func ClassBAMLType(name string, typeArgs ...BAMLType) BAMLType {
	if err := firstTypeErr(typeArgs...); err != nil {
		return BAMLType{err: err}
	}
	var args []*TypeDescriptor
	if len(typeArgs) > 0 {
		args = make([]*TypeDescriptor, len(typeArgs))
		for i, a := range typeArgs {
			args[i] = a.desc
		}
	}
	return BAMLType{desc: &TypeDescriptor{Kind: "class", Name: name, Args: args}}
}

func EnumBAMLType(name string) BAMLType {
	return BAMLType{desc: &TypeDescriptor{Kind: "enum", Name: name}}
}

func InterfaceBAMLType(name string) BAMLType {
	return BAMLType{desc: &TypeDescriptor{Kind: "interface", Name: name}}
}

func EnumVariantBAMLType(name, variant string) BAMLType {
	return BAMLType{desc: &TypeDescriptor{Kind: "enum_variant", Name: name, Variant: variant}}
}

func TypeAliasBAMLType(name string) BAMLType {
	return BAMLType{desc: &TypeDescriptor{Kind: "type_alias", Name: name}}
}

func ListBAMLType(item BAMLType) BAMLType {
	if item.err != nil {
		return BAMLType{err: item.err}
	}
	return BAMLType{desc: &TypeDescriptor{Kind: "list", Item: item.desc}}
}

func MapBAMLType(key, value BAMLType) BAMLType {
	if err := firstTypeErr(key, value); err != nil {
		return BAMLType{err: err}
	}
	return BAMLType{desc: &TypeDescriptor{Kind: "map", Key: key.desc, Value: value.desc}}
}

func OptionalBAMLType(inner BAMLType) BAMLType {
	if inner.err != nil {
		return BAMLType{err: inner.err}
	}
	return BAMLType{desc: &TypeDescriptor{Kind: "optional", Item: inner.desc}}
}

func UnionBAMLType(options ...BAMLType) BAMLType {
	if err := firstTypeErr(options...); err != nil {
		return BAMLType{err: err}
	}
	items := make([]*TypeDescriptor, len(options))
	for i, opt := range options {
		items[i] = opt.desc
	}
	return BAMLType{desc: &TypeDescriptor{Kind: "union", Items: items}}
}

func TupleBAMLType(items ...BAMLType) BAMLType {
	if err := firstTypeErr(items...); err != nil {
		return BAMLType{err: err}
	}
	descs := make([]*TypeDescriptor, len(items))
	for i, item := range items {
		descs[i] = item.desc
	}
	return BAMLType{desc: &TypeDescriptor{Kind: "tuple", Items: descs}}
}

func StringLiteralBAMLType(value string) BAMLType {
	return BAMLType{desc: &TypeDescriptor{Kind: "literal", LiteralKind: "string", StringLit: value}}
}

func IntLiteralBAMLType(value int64) BAMLType {
	return BAMLType{desc: &TypeDescriptor{Kind: "literal", LiteralKind: "int", IntLit: value}}
}

func BigintLiteralBAMLType(value string) BAMLType {
	return BAMLType{desc: &TypeDescriptor{Kind: "literal", LiteralKind: "bigint", BigintLit: value}}
}

func FloatLiteralBAMLType(value string) BAMLType {
	return BAMLType{desc: &TypeDescriptor{Kind: "literal", LiteralKind: "float", FloatLit: value}}
}

func BoolLiteralBAMLType(value bool) BAMLType {
	return BAMLType{desc: &TypeDescriptor{Kind: "literal", LiteralKind: "bool", BoolLit: value}}
}

func MetaTypeBAMLType() BAMLType {
	return BAMLType{desc: &TypeDescriptor{Kind: "meta_type"}}
}

// FunctionParamBAMLType describes one parameter of a FunctionBAMLType.
type FunctionParamBAMLType struct {
	Name     string
	Type     BAMLType
	Optional bool
}

func FunctionBAMLType(params []FunctionParamBAMLType, ret, throws BAMLType) BAMLType {
	if err := firstTypeErr(ret, throws); err != nil {
		return BAMLType{err: err}
	}
	encoded := make([]FunctionParamDescriptor, len(params))
	for i, param := range params {
		if param.Type.err != nil {
			return BAMLType{err: param.Type.err}
		}
		name := ""
		if param.Optional {
			name = param.Name
		}
		encoded[i] = FunctionParamDescriptor{
			Name:     name,
			Type:     param.Type.desc,
			Optional: param.Optional,
		}
	}
	return BAMLType{desc: &TypeDescriptor{
		Kind:   "function",
		Params: encoded,
		Ret:    ret.desc,
		Throws: throws.desc,
	}}
}

func NeverBAMLType() BAMLType {
	return BAMLType{desc: &TypeDescriptor{Kind: "never"}}
}

func UnknownBAMLType() BAMLType {
	return BAMLType{desc: &TypeDescriptor{Kind: "unknown"}}
}

func ImageBAMLType() BAMLType {
	return BAMLType{desc: &TypeDescriptor{Kind: "media", MediaKind: "image"}}
}

func AudioBAMLType() BAMLType {
	return BAMLType{desc: &TypeDescriptor{Kind: "media", MediaKind: "audio"}}
}

func VideoBAMLType() BAMLType {
	return BAMLType{desc: &TypeDescriptor{Kind: "media", MediaKind: "video"}}
}

func PdfBAMLType() BAMLType {
	return BAMLType{desc: &TypeDescriptor{Kind: "media", MediaKind: "pdf"}}
}

func PromptBAMLType() BAMLType {
	return BAMLType{desc: &TypeDescriptor{Kind: "prompt"}}
}

// TypeOf returns the canonical BAML descriptor for T. Unsupported host-only
// Go shapes (such as `any`) return an invalid descriptor.
func TypeOf[T any]() BAMLType {
	typeOf, ok := reflectBAMLType(reflect.TypeFor[T]())
	if !ok {
		return BAMLType{err: fmt.Errorf("unsupported Go type token %s", reflect.TypeFor[T]())}
	}
	return typeOf
}

func reflectBAMLType(typ reflect.Type) (BAMLType, bool) {
	if typ == nil {
		return BAMLType{}, false
	}
	if typ == reflect.TypeOf(BAMLType{}) {
		return MetaTypeBAMLType(), true
	}
	if typ == reflect.TypeOf((*big.Int)(nil)) {
		return PrimitiveBAMLType(BigintType), true
	}
	dynType := reflect.TypeOf((*DynamicType)(nil)).Elem()
	if typ.Implements(dynType) && (typ.Kind() != reflect.Pointer || !typ.Elem().Implements(dynType)) {
		return reflect.Zero(typ).Interface().(DynamicType).BAMLType(), true
	}
	dynEnum := reflect.TypeOf((*DynamicEnum)(nil)).Elem()
	if typ.Implements(dynEnum) && (typ.Kind() != reflect.Pointer || !typ.Elem().Implements(dynEnum)) {
		enum := reflect.Zero(typ).Interface().(DynamicEnum)
		return EnumBAMLType(enum.BAMLEnumName()), true
	}
	dynClass := reflect.TypeOf((*DynamicClass)(nil)).Elem()
	if typ.Implements(dynClass) && (typ.Kind() != reflect.Pointer || !typ.Elem().Implements(dynClass)) {
		class := reflect.Zero(typ).Interface().(DynamicClass)
		return ClassBAMLType(class.BAMLClassName()), true
	}
	if typ.Kind() == reflect.Pointer {
		inner, ok := reflectBAMLType(typ.Elem())
		if !ok {
			return BAMLType{}, false
		}
		return OptionalBAMLType(inner), true
	}
	if typ.Kind() == reflect.Interface {
		return BAMLType{}, false
	}
	switch typ.Kind() {
	case reflect.String:
		return PrimitiveBAMLType(StringType), true
	case reflect.Bool:
		return PrimitiveBAMLType(BoolType), true
	case reflect.Int, reflect.Int8, reflect.Int16, reflect.Int32, reflect.Int64,
		reflect.Uint, reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64, reflect.Uintptr:
		return PrimitiveBAMLType(IntType), true
	case reflect.Float32, reflect.Float64:
		return PrimitiveBAMLType(FloatType), true
	case reflect.Slice:
		if typ.Elem().Kind() == reflect.Uint8 {
			return PrimitiveBAMLType(BytesType), true
		}
		fallthrough
	case reflect.Array:
		inner, ok := reflectBAMLType(typ.Elem())
		if !ok {
			return BAMLType{}, false
		}
		return ListBAMLType(inner), true
	case reflect.Map:
		if typ.Key().Kind() != reflect.String {
			return BAMLType{}, false
		}
		value, ok := reflectBAMLType(typ.Elem())
		if !ok {
			return BAMLType{}, false
		}
		return MapBAMLType(PrimitiveBAMLType(StringType), value), true
	default:
		return BAMLType{}, false
	}
}

// MustBigIntLiteral parses a compiler-emitted decimal bigint literal.
func MustBigIntLiteral(value string) *big.Int {
	integer, ok := new(big.Int).SetString(value, 10)
	if !ok {
		panic("invalid generated BAML bigint literal: " + value)
	}
	return integer
}

// MustFloatLiteral parses compiler-owned BAML float source text at runtime,
// preserving IEEE-754 signed zero and rejecting NaN/Inf.
func MustFloatLiteral(value string) float64 {
	parsed, err := strconv.ParseFloat(value, 64)
	if err != nil {
		var numberError *strconv.NumError
		underflow := errors.As(err, &numberError) && numberError.Err == strconv.ErrRange && !math.IsInf(parsed, 0)
		if !underflow {
			panic("invalid generated BAML float literal: " + value)
		}
	}
	if math.IsNaN(parsed) || math.IsInf(parsed, 0) {
		panic("invalid generated BAML float literal: " + value)
	}
	return parsed
}

// UnexpectedNeverReturn reports a BAML function declared `-> never` that returned.
func UnexpectedNeverReturn(function string) error {
	return fmt.Errorf("BAML never-returning function %q returned successfully", function)
}

// FormatFloatLiteral formats a float literal string for describe/instantiate JSON.
func FormatFloatLiteral(raw string) (string, error) {
	f, err := strconv.ParseFloat(raw, 64)
	if err != nil {
		return "", err
	}
	if math.IsNaN(f) || math.IsInf(f, 0) {
		return "", fmt.Errorf("non-finite float literal %q", raw)
	}
	formatted := strconv.FormatFloat(f, 'g', -1, 64)
	if !strings.ContainsAny(formatted, ".eE") {
		formatted += ".0"
	}
	return formatted, nil
}
