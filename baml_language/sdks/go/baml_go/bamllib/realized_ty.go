package bamllib

// Zero-dependency Proto3 wire decoder and structural matcher for
// `baml.type.v1.RealizedTyPb` (`crates/baml_type_pb/proto/realized_ty.proto`).
//
// Keeps the embedded Go runtime 100% pure-stdlib with zero external protobuf
// dependency while preserving exact 1:1 wire compatibility with all 24
// `baml_type::RealizedTy<WireHead>` variants.

import (
	"errors"
	"fmt"
	"math/big"
	"sort"
	"strconv"
	"strings"
	"unicode/utf8"
)

// RealizedTyKind identifies one of the 24 variants of `RealizedTyPb`.
type RealizedTyKind uint8

const (
	RealizedTyInt RealizedTyKind = iota
	RealizedTyBigint
	RealizedTyFloat
	RealizedTyString
	RealizedTyBool
	RealizedTyNull
	RealizedTyUint8Array
	RealizedTyLiteral
	RealizedTyClass
	RealizedTyInterface
	RealizedTyEnum
	RealizedTyEnumVariant
	RealizedTyList
	RealizedTyMap
	RealizedTyUnion
	RealizedTyFunction
	RealizedTyFuture
	RealizedTyType
	RealizedTyResource
	RealizedTyPromptAst
	RealizedTyTypeAlias
	RealizedTyUnknown
	RealizedTyNever
	RealizedTyTuple
)

// Freshness mirrors `baml.type.v1.FreshnessPb`.
type Freshness uint8

const (
	FreshnessRegular Freshness = 0
	FreshnessFresh   Freshness = 1
)

// LiteralKind identifies one of the 5 variants of `LiteralValuePb`.
type LiteralKind uint8

const (
	LiteralInt LiteralKind = iota
	LiteralBigint
	LiteralFloat
	LiteralString
	LiteralBool
)

// LiteralValue mirrors `baml.type.v1.LiteralValuePb`.
type LiteralValue struct {
	Kind   LiteralKind
	Int    int64
	Bigint *big.Int
	Float  string
	String string
	Bool   bool
}

// WireHead mirrors `baml.type.v1.NominalHeadPb`.
type WireHead struct {
	TypeTag        uint64
	DescribeTypeID *uint32
	QualifiedName  string
}

// FunctionParamMode mirrors `baml.type.v1.FunctionParamModePb`.
type FunctionParamMode uint8

const (
	FunctionParamRequired FunctionParamMode = 0
	FunctionParamOptional FunctionParamMode = 1
)

// FunctionParamTy mirrors `baml.type.v1.FunctionParamTyPb`.
type FunctionParamTy struct {
	Name *string
	Ty   *RealizedTy
	Mode FunctionParamMode
}

// AssociatedTypeBinding mirrors `baml.type.v1.AssociatedTypeBindingPb`.
type AssociatedTypeBinding struct {
	Name string
	Ty   *RealizedTy
}

// RealizedTy is the lossless Go representation of `baml.type.v1.RealizedTyPb`.
type RealizedTy struct {
	Kind            RealizedTyKind
	Literal         LiteralValue
	Freshness       Freshness
	Head            WireHead
	TypeArgs        []*RealizedTy
	Generics        []*RealizedTy
	AssociatedTypes []AssociatedTypeBinding
	Variant         string
	Elem            *RealizedTy
	Key             *RealizedTy
	Value           *RealizedTy
	Members         []*RealizedTy
	Params          []FunctionParamTy
	Ret             *RealizedTy
	Throws          *RealizedTy
	Elements        []*RealizedTy
}

// ---------------------------------------------------------------- Constructors

var (
	rtInt        = &RealizedTy{Kind: RealizedTyInt}
	rtBigint     = &RealizedTy{Kind: RealizedTyBigint}
	rtFloat      = &RealizedTy{Kind: RealizedTyFloat}
	rtString     = &RealizedTy{Kind: RealizedTyString}
	rtBool       = &RealizedTy{Kind: RealizedTyBool}
	rtNull       = &RealizedTy{Kind: RealizedTyNull}
	rtUint8Array = &RealizedTy{Kind: RealizedTyUint8Array}
	rtType       = &RealizedTy{Kind: RealizedTyType}
	rtResource   = &RealizedTy{Kind: RealizedTyResource}
	rtPromptAst  = &RealizedTy{Kind: RealizedTyPromptAst}
	rtUnknown    = &RealizedTy{Kind: RealizedTyUnknown}
	rtNever      = &RealizedTy{Kind: RealizedTyNever}
	rtJson       = &RealizedTy{Kind: RealizedTyTypeAlias, Head: WireHead{QualifiedName: "baml.json.json"}}
)

func RTInt() *RealizedTy        { return rtInt }
func RTBigint() *RealizedTy     { return rtBigint }
func RTFloat() *RealizedTy      { return rtFloat }
func RTString() *RealizedTy     { return rtString }
func RTBool() *RealizedTy       { return rtBool }
func RTNull() *RealizedTy       { return rtNull }
func RTUint8Array() *RealizedTy { return rtUint8Array }
func RTType() *RealizedTy       { return rtType }
func RTResource() *RealizedTy   { return rtResource }
func RTPromptAst() *RealizedTy  { return rtPromptAst }
func RTUnknown() *RealizedTy    { return rtUnknown }
func RTNever() *RealizedTy      { return rtNever }
func RTJson() *RealizedTy       { return rtJson }

func RTLiteralInt(v int64) *RealizedTy {
	return &RealizedTy{Kind: RealizedTyLiteral, Literal: LiteralValue{Kind: LiteralInt, Int: v}}
}

func RTLiteralBigint(v *big.Int) *RealizedTy {
	cp := new(big.Int)
	if v != nil {
		cp.Set(v)
	}
	return &RealizedTy{Kind: RealizedTyLiteral, Literal: LiteralValue{Kind: LiteralBigint, Bigint: cp}}
}

func RTLiteralFloat(v string) *RealizedTy {
	return &RealizedTy{Kind: RealizedTyLiteral, Literal: LiteralValue{Kind: LiteralFloat, Float: v}}
}

func RTLiteralString(v string) *RealizedTy {
	return &RealizedTy{Kind: RealizedTyLiteral, Literal: LiteralValue{Kind: LiteralString, String: v}}
}

func RTLiteralBool(v bool) *RealizedTy {
	return &RealizedTy{Kind: RealizedTyLiteral, Literal: LiteralValue{Kind: LiteralBool, Bool: v}}
}

func RTClass(head WireHead, args ...*RealizedTy) *RealizedTy {
	return &RealizedTy{Kind: RealizedTyClass, Head: head, TypeArgs: args}
}

func RTClassByID(typeID uint32, qn string, args ...*RealizedTy) *RealizedTy {
	id := typeID
	return &RealizedTy{
		Kind:     RealizedTyClass,
		Head:     WireHead{DescribeTypeID: &id, QualifiedName: qn},
		TypeArgs: args,
	}
}

func RTInterface(head WireHead, generics []*RealizedTy, assoc []AssociatedTypeBinding) *RealizedTy {
	return (&RealizedTy{
		Kind:            RealizedTyInterface,
		Head:            head,
		Generics:        generics,
		AssociatedTypes: assoc,
	}).Canonicalize()
}

func RTEnum(head WireHead) *RealizedTy {
	return &RealizedTy{Kind: RealizedTyEnum, Head: head}
}

func RTEnumByID(typeID uint32, qn string) *RealizedTy {
	id := typeID
	return &RealizedTy{
		Kind: RealizedTyEnum,
		Head: WireHead{DescribeTypeID: &id, QualifiedName: qn},
	}
}

func RTEnumVariant(head WireHead, variant string) *RealizedTy {
	return &RealizedTy{Kind: RealizedTyEnumVariant, Head: head, Variant: variant}
}

func RTList(elem *RealizedTy) *RealizedTy {
	return &RealizedTy{Kind: RealizedTyList, Elem: elem}
}

func RTMap(key, value *RealizedTy) *RealizedTy {
	return &RealizedTy{Kind: RealizedTyMap, Key: key, Value: value}
}

func RTTuple(elems ...*RealizedTy) *RealizedTy {
	return &RealizedTy{Kind: RealizedTyTuple, Elements: elems}
}

func RTUnion(members ...*RealizedTy) *RealizedTy {
	return (&RealizedTy{Kind: RealizedTyUnion, Members: members}).Canonicalize()
}

func RTOptional(inner *RealizedTy) *RealizedTy {
	return RTUnion(inner, RTNull())
}

func RTFunction(params []FunctionParamTy, ret, throws *RealizedTy) *RealizedTy {
	return &RealizedTy{Kind: RealizedTyFunction, Params: params, Ret: ret, Throws: throws}
}

func RTFuture(val, throws *RealizedTy) *RealizedTy {
	return &RealizedTy{Kind: RealizedTyFuture, Value: val, Throws: throws}
}

func RTTypeAlias(head WireHead) *RealizedTy {
	return &RealizedTy{Kind: RealizedTyTypeAlias, Head: head}
}

func RTTypeAliasByName(qn string) *RealizedTy {
	return &RealizedTy{Kind: RealizedTyTypeAlias, Head: WireHead{QualifiedName: qn}}
}

// ---------------------------------------------------------------- WireHead identity

// Equal compares two WireHeads by DescribeTypeID when both present, or TypeTag
// when both non-zero, or QualifiedName when both non-empty.
func (h WireHead) Equal(other WireHead) bool {
	if h.DescribeTypeID != nil && other.DescribeTypeID != nil {
		return *h.DescribeTypeID == *other.DescribeTypeID
	}
	if h.TypeTag != 0 && other.TypeTag != 0 {
		return h.TypeTag == other.TypeTag
	}
	if h.QualifiedName != "" && other.QualifiedName != "" {
		return h.QualifiedName == other.QualifiedName
	}
	return h.DescribeTypeID == nil && other.DescribeTypeID == nil &&
		h.TypeTag == other.TypeTag && h.QualifiedName == other.QualifiedName
}

func (h WireHead) canonicalKey() string {
	if h.DescribeTypeID != nil {
		return "id:" + strconv.FormatUint(uint64(*h.DescribeTypeID), 10)
	}
	if h.QualifiedName != "" {
		return "qn:" + h.QualifiedName
	}
	return "tag:" + strconv.FormatUint(h.TypeTag, 10)
}

func (h WireHead) clone() WireHead {
	out := h
	if h.DescribeTypeID != nil {
		id := *h.DescribeTypeID
		out.DescribeTypeID = &id
	}
	return out
}

func (h WireHead) display() string {
	if h.QualifiedName != "" {
		return h.QualifiedName
	}
	if h.DescribeTypeID != nil {
		return fmt.Sprintf("#%d", *h.DescribeTypeID)
	}
	return fmt.Sprintf("tag(0x%x)", h.TypeTag)
}

// ---------------------------------------------------------------- Canonicalization & Equality

// Canonicalize normalizes Freshness to Regular, flattens/dedups/sorts Union
// members, and sorts Interface associated types by name.
func (t *RealizedTy) Canonicalize() *RealizedTy {
	if t == nil {
		return nil
	}
	switch t.Kind {
	case RealizedTyInt, RealizedTyBigint, RealizedTyFloat, RealizedTyString,
		RealizedTyBool, RealizedTyNull, RealizedTyUint8Array, RealizedTyType,
		RealizedTyResource, RealizedTyPromptAst, RealizedTyUnknown, RealizedTyNever:
		return t
	case RealizedTyLiteral:
		cp := *t
		cp.Freshness = FreshnessRegular
		if cp.Literal.Kind == LiteralBigint && cp.Literal.Bigint != nil {
			cp.Literal.Bigint = new(big.Int).Set(cp.Literal.Bigint)
		}
		return &cp
	case RealizedTyEnum, RealizedTyEnumVariant, RealizedTyTypeAlias:
		cp := *t
		cp.Head = t.Head.clone()
		return &cp
	case RealizedTyClass:
		args := make([]*RealizedTy, len(t.TypeArgs))
		for i, a := range t.TypeArgs {
			args[i] = a.Canonicalize()
		}
		return &RealizedTy{
			Kind:     RealizedTyClass,
			Head:     t.Head.clone(),
			TypeArgs: args,
		}
	case RealizedTyInterface:
		gens := make([]*RealizedTy, len(t.Generics))
		for i, g := range t.Generics {
			gens[i] = g.Canonicalize()
		}
		assoc := make([]AssociatedTypeBinding, len(t.AssociatedTypes))
		for i, b := range t.AssociatedTypes {
			assoc[i] = AssociatedTypeBinding{Name: b.Name, Ty: b.Ty.Canonicalize()}
		}
		sort.Slice(assoc, func(i, j int) bool { return assoc[i].Name < assoc[j].Name })
		return &RealizedTy{
			Kind:            RealizedTyInterface,
			Head:            t.Head.clone(),
			Generics:        gens,
			AssociatedTypes: assoc,
		}
	case RealizedTyList:
		return &RealizedTy{Kind: RealizedTyList, Elem: t.Elem.Canonicalize()}
	case RealizedTyMap:
		return &RealizedTy{Kind: RealizedTyMap, Key: t.Key.Canonicalize(), Value: t.Value.Canonicalize()}
	case RealizedTyTuple:
		elems := make([]*RealizedTy, len(t.Elements))
		for i, e := range t.Elements {
			elems[i] = e.Canonicalize()
		}
		return &RealizedTy{Kind: RealizedTyTuple, Elements: elems}
	case RealizedTyUnion:
		var flat []*RealizedTy
		var collect func(m *RealizedTy)
		collect = func(m *RealizedTy) {
			if m == nil {
				return
			}
			if m.Kind == RealizedTyUnion {
				for _, sub := range m.Members {
					collect(sub)
				}
				return
			}
			cm := m.Canonicalize()
			for _, existing := range flat {
				if existing.Equal(cm) {
					return
				}
			}
			flat = append(flat, cm)
		}
		for _, m := range t.Members {
			collect(m)
		}
		if len(flat) == 0 {
			return RTNever()
		}
		if len(flat) == 1 {
			return flat[0]
		}
		type keyed struct {
			key string
			ty  *RealizedTy
		}
		items := make([]keyed, len(flat))
		for i, m := range flat {
			items[i] = keyed{key: m.canonicalKey(), ty: m}
		}
		sort.Slice(items, func(i, j int) bool { return items[i].key < items[j].key })
		sorted := make([]*RealizedTy, len(items))
		for i, it := range items {
			sorted[i] = it.ty
		}
		return &RealizedTy{Kind: RealizedTyUnion, Members: sorted}
	case RealizedTyFunction:
		params := make([]FunctionParamTy, len(t.Params))
		for i, p := range t.Params {
			var name *string
			if p.Name != nil {
				s := *p.Name
				name = &s
			}
			params[i] = FunctionParamTy{Name: name, Ty: p.Ty.Canonicalize(), Mode: p.Mode}
		}
		return &RealizedTy{
			Kind:   RealizedTyFunction,
			Params: params,
			Ret:    t.Ret.Canonicalize(),
			Throws: t.Throws.Canonicalize(),
		}
	case RealizedTyFuture:
		return &RealizedTy{
			Kind:   RealizedTyFuture,
			Value:  t.Value.Canonicalize(),
			Throws: t.Throws.Canonicalize(),
		}
	default:
		return t
	}
}

func (t *RealizedTy) canonicalKey() string {
	if t == nil {
		return "<nil>"
	}
	switch t.Kind {
	case RealizedTyInt:
		return "0:int"
	case RealizedTyBigint:
		return "1:bigint"
	case RealizedTyFloat:
		return "2:float"
	case RealizedTyString:
		return "3:string"
	case RealizedTyBool:
		return "4:bool"
	case RealizedTyNull:
		return "5:null"
	case RealizedTyUint8Array:
		return "6:bytes"
	case RealizedTyType:
		return "7:type"
	case RealizedTyResource:
		return "8:resource"
	case RealizedTyPromptAst:
		return "9:prompt_ast"
	case RealizedTyUnknown:
		return "10:unknown"
	case RealizedTyNever:
		return "11:never"
	case RealizedTyLiteral:
		switch t.Literal.Kind {
		case LiteralInt:
			return "12:lit:i:" + strconv.FormatInt(t.Literal.Int, 10)
		case LiteralBigint:
			if t.Literal.Bigint == nil {
				return "12:lit:n:0"
			}
			return "12:lit:n:" + t.Literal.Bigint.String()
		case LiteralFloat:
			return "12:lit:f:" + t.Literal.Float
		case LiteralString:
			return "12:lit:s:" + strconv.Quote(t.Literal.String)
		case LiteralBool:
			return "12:lit:b:" + strconv.FormatBool(t.Literal.Bool)
		}
	case RealizedTyClass:
		var b strings.Builder
		b.WriteString("13:class:")
		b.WriteString(t.Head.canonicalKey())
		if len(t.TypeArgs) > 0 {
			b.WriteByte('<')
			for i, a := range t.TypeArgs {
				if i > 0 {
					b.WriteByte(',')
				}
				b.WriteString(a.canonicalKey())
			}
			b.WriteByte('>')
		}
		return b.String()
	case RealizedTyInterface:
		var b strings.Builder
		b.WriteString("14:iface:")
		b.WriteString(t.Head.canonicalKey())
		b.WriteByte('<')
		for i, g := range t.Generics {
			if i > 0 {
				b.WriteByte(',')
			}
			b.WriteString(g.canonicalKey())
		}
		b.WriteByte(';')
		for i, a := range t.AssociatedTypes {
			if i > 0 {
				b.WriteByte(',')
			}
			b.WriteString(a.Name)
			b.WriteByte('=')
			b.WriteString(a.Ty.canonicalKey())
		}
		b.WriteByte('>')
		return b.String()
	case RealizedTyEnum:
		return "15:enum:" + t.Head.canonicalKey()
	case RealizedTyEnumVariant:
		return "16:enumv:" + t.Head.canonicalKey() + ":" + t.Variant
	case RealizedTyList:
		return "17:list(" + t.Elem.canonicalKey() + ")"
	case RealizedTyMap:
		return "18:map(" + t.Key.canonicalKey() + "," + t.Value.canonicalKey() + ")"
	case RealizedTyUnion:
		parts := make([]string, len(t.Members))
		for i, m := range t.Members {
			parts[i] = m.canonicalKey()
		}
		sort.Strings(parts)
		return "19:union(" + strings.Join(parts, "|") + ")"
	case RealizedTyFunction:
		var b strings.Builder
		b.WriteString("20:fn(")
		for i, p := range t.Params {
			if i > 0 {
				b.WriteByte(',')
			}
			if p.Mode == FunctionParamOptional {
				if p.Name != nil {
					b.WriteString(*p.Name)
				}
				b.WriteString("?:")
			}
			b.WriteString(p.Ty.canonicalKey())
		}
		b.WriteString(")->")
		b.WriteString(t.Ret.canonicalKey())
		b.WriteString("!")
		b.WriteString(t.Throws.canonicalKey())
		return b.String()
	case RealizedTyFuture:
		return "21:future(" + t.Value.canonicalKey() + "," + t.Throws.canonicalKey() + ")"
	case RealizedTyTypeAlias:
		return "22:alias:" + t.Head.canonicalKey()
	case RealizedTyTuple:
		parts := make([]string, len(t.Elements))
		for i, e := range t.Elements {
			parts[i] = e.canonicalKey()
		}
		return "23:tuple(" + strings.Join(parts, ",") + ")"
	}
	return "?"
}

// Equal performs exact structural equality (ignoring Literal Freshness, using
// WireHead identity, and comparing Union members / Interface assoc types
// canonically).
func (t *RealizedTy) Equal(other *RealizedTy) bool {
	if t == other {
		return true
	}
	if t == nil || other == nil || t.Kind != other.Kind {
		return false
	}
	switch t.Kind {
	case RealizedTyInt, RealizedTyBigint, RealizedTyFloat, RealizedTyString,
		RealizedTyBool, RealizedTyNull, RealizedTyUint8Array, RealizedTyType,
		RealizedTyResource, RealizedTyPromptAst, RealizedTyUnknown, RealizedTyNever:
		return true
	case RealizedTyLiteral:
		if t.Literal.Kind != other.Literal.Kind {
			return false
		}
		switch t.Literal.Kind {
		case LiteralInt:
			return t.Literal.Int == other.Literal.Int
		case LiteralBigint:
			a, b := t.Literal.Bigint, other.Literal.Bigint
			if a == nil {
				a = big.NewInt(0)
			}
			if b == nil {
				b = big.NewInt(0)
			}
			return a.Cmp(b) == 0
		case LiteralFloat:
			return t.Literal.Float == other.Literal.Float
		case LiteralString:
			return t.Literal.String == other.Literal.String
		case LiteralBool:
			return t.Literal.Bool == other.Literal.Bool
		default:
			return false
		}
	case RealizedTyClass:
		if !t.Head.Equal(other.Head) || len(t.TypeArgs) != len(other.TypeArgs) {
			return false
		}
		for i := range t.TypeArgs {
			if !t.TypeArgs[i].Equal(other.TypeArgs[i]) {
				return false
			}
		}
		return true
	case RealizedTyInterface:
		if !t.Head.Equal(other.Head) || len(t.Generics) != len(other.Generics) || len(t.AssociatedTypes) != len(other.AssociatedTypes) {
			return false
		}
		for i := range t.Generics {
			if !t.Generics[i].Equal(other.Generics[i]) {
				return false
			}
		}
		aAssoc := t.AssociatedTypes
		bAssoc := other.AssociatedTypes
		for _, a := range aAssoc {
			found := false
			for _, b := range bAssoc {
				if a.Name == b.Name {
					if !a.Ty.Equal(b.Ty) {
						return false
					}
					found = true
					break
				}
			}
			if !found {
				return false
			}
		}
		return true
	case RealizedTyEnum, RealizedTyTypeAlias:
		return t.Head.Equal(other.Head)
	case RealizedTyEnumVariant:
		return t.Head.Equal(other.Head) && t.Variant == other.Variant
	case RealizedTyList:
		return t.Elem.Equal(other.Elem)
	case RealizedTyMap:
		return t.Key.Equal(other.Key) && t.Value.Equal(other.Value)
	case RealizedTyTuple:
		if len(t.Elements) != len(other.Elements) {
			return false
		}
		for i := range t.Elements {
			if !t.Elements[i].Equal(other.Elements[i]) {
				return false
			}
		}
		return true
	case RealizedTyUnion:
		a := t.Canonicalize()
		b := other.Canonicalize()
		if a.Kind != RealizedTyUnion || b.Kind != RealizedTyUnion {
			return a.Equal(b)
		}
		if len(a.Members) != len(b.Members) {
			return false
		}
		for i := range a.Members {
			if !a.Members[i].Equal(b.Members[i]) {
				return false
			}
		}
		return true
	case RealizedTyFunction:
		if len(t.Params) != len(other.Params) {
			return false
		}
		for i := range t.Params {
			ap, bp := t.Params[i], other.Params[i]
			if ap.Mode != bp.Mode || !ap.Ty.Equal(bp.Ty) {
				return false
			}
			if ap.Mode == FunctionParamOptional && !optStrEqual(ap.Name, bp.Name) {
				return false
			}
		}
		return t.Ret.Equal(other.Ret) && t.Throws.Equal(other.Throws)
	case RealizedTyFuture:
		return t.Value.Equal(other.Value) && t.Throws.Equal(other.Throws)
	default:
		return false
	}
}

func optStrEqual(a, b *string) bool {
	if a == nil && b == nil {
		return true
	}
	if a == nil || b == nil {
		return false
	}
	return *a == *b
}

// MatchesExpected reports whether a handle with concrete runtime type `t`
// matches `expected`.
//
// Containers (`List`, `Map`, `Tuple`), generic classes (`Class`), `Future`,
// and `Function` enforce exact structural invariance (BEP-109 H8). `Unknown`
// matches any handle at top level; `baml.json.json` accepts JSON-inhabiting
// container types; `Union` matches if any arm matches; `Future` / `Function`
// with nil `Throws` treat `Throws` as a wildcard recursively inside composite
// types (for Go types like `*FutureRef[T]` that erase the throws parameter).
func (t *RealizedTy) MatchesExpected(expected *RealizedTy) bool {
	if t == nil || expected == nil {
		return false
	}
	if expected.Kind == RealizedTyUnknown {
		return true
	}
	if expected.Kind == RealizedTyTypeAlias && expected.Head.QualifiedName == "baml.json.json" {
		return t.InhabitsJson()
	}
	if expected.Kind == RealizedTyUnion {
		if t.equalWithErasedThrows(expected) {
			return true
		}
		for _, m := range expected.Members {
			if t.MatchesExpected(m) {
				return true
			}
		}
		return false
	}
	return t.equalWithErasedThrows(expected)
}

// equalWithErasedThrows enforces exact structural invariance while allowing
// `Future` and `Function` nodes in `expected` with `Throws == nil` (and
// optional function params with `Name == nil`) to act as wildcards recursively
// inside composite types. Nested `Unknown` remains invariant (matches only
// `Unknown`).
func (t *RealizedTy) equalWithErasedThrows(expected *RealizedTy) bool {
	if t == expected {
		return true
	}
	if t == nil || expected == nil || t.Kind != expected.Kind {
		return false
	}
	switch expected.Kind {
	case RealizedTyList:
		return t.Elem.equalWithErasedThrows(expected.Elem)
	case RealizedTyMap:
		return t.Key.equalWithErasedThrows(expected.Key) &&
			t.Value.equalWithErasedThrows(expected.Value)
	case RealizedTyTuple:
		if len(t.Elements) != len(expected.Elements) {
			return false
		}
		for i := range expected.Elements {
			if !t.Elements[i].equalWithErasedThrows(expected.Elements[i]) {
				return false
			}
		}
		return true
	case RealizedTyClass:
		if !t.Head.Equal(expected.Head) || len(t.TypeArgs) != len(expected.TypeArgs) {
			return false
		}
		for i := range expected.TypeArgs {
			if !t.TypeArgs[i].equalWithErasedThrows(expected.TypeArgs[i]) {
				return false
			}
		}
		return true
	case RealizedTyInterface:
		if !t.Head.Equal(expected.Head) || len(t.Generics) != len(expected.Generics) || len(t.AssociatedTypes) != len(expected.AssociatedTypes) {
			return false
		}
		for i := range expected.Generics {
			if !t.Generics[i].equalWithErasedThrows(expected.Generics[i]) {
				return false
			}
		}
		for _, ea := range expected.AssociatedTypes {
			found := false
			for _, ta := range t.AssociatedTypes {
				if ta.Name == ea.Name {
					if !ta.Ty.equalWithErasedThrows(ea.Ty) {
						return false
					}
					found = true
					break
				}
			}
			if !found {
				return false
			}
		}
		return true
	case RealizedTyUnion:
		a := t.Canonicalize()
		b := expected.Canonicalize()
		if a.Kind != RealizedTyUnion || b.Kind != RealizedTyUnion {
			return a.equalWithErasedThrows(b)
		}
		if len(a.Members) != len(b.Members) {
			return false
		}
		direct := true
		for i := range a.Members {
			if !a.Members[i].equalWithErasedThrows(b.Members[i]) {
				direct = false
				break
			}
		}
		if direct {
			return true
		}
		// Erased throws (`nil`) can shift canonical sort order between two
		// Future/Function arms; fall back to a distinct member matching.
		used := make([]bool, len(b.Members))
		var match func(idx int) bool
		match = func(idx int) bool {
			if idx == len(a.Members) {
				return true
			}
			for j := range b.Members {
				if !used[j] && a.Members[idx].equalWithErasedThrows(b.Members[j]) {
					used[j] = true
					if match(idx + 1) {
						return true
					}
					used[j] = false
				}
			}
			return false
		}
		return match(0)
	case RealizedTyFuture:
		if !t.Value.equalWithErasedThrows(expected.Value) {
			return false
		}
		return expected.Throws == nil || t.Throws.equalWithErasedThrows(expected.Throws)
	case RealizedTyFunction:
		if len(t.Params) != len(expected.Params) {
			return false
		}
		for i := range expected.Params {
			ap, ep := t.Params[i], expected.Params[i]
			if ap.Mode != ep.Mode || !ap.Ty.equalWithErasedThrows(ep.Ty) {
				return false
			}
			if ep.Mode == FunctionParamOptional && ep.Name != nil && !optStrEqual(ap.Name, ep.Name) {
				return false
			}
		}
		if !t.Ret.equalWithErasedThrows(expected.Ret) {
			return false
		}
		return expected.Throws == nil || t.Throws.equalWithErasedThrows(expected.Throws)
	default:
		return t.Equal(expected)
	}
}

// InhabitsJson reports whether values of type `t` inhabit `baml.json.json`.
func (t *RealizedTy) InhabitsJson() bool {
	if t == nil {
		return false
	}
	switch t.Kind {
	case RealizedTyNull, RealizedTyBool, RealizedTyInt, RealizedTyFloat,
		RealizedTyString, RealizedTyBigint, RealizedTyLiteral:
		return true
	case RealizedTyTypeAlias:
		return t.Head.QualifiedName == "baml.json.json"
	case RealizedTyList:
		return t.Elem.InhabitsJson()
	case RealizedTyMap:
		keyOK := t.Key != nil && (t.Key.Kind == RealizedTyString ||
			(t.Key.Kind == RealizedTyLiteral && t.Key.Literal.Kind == LiteralString))
		return keyOK && t.Value.InhabitsJson()
	case RealizedTyUnion:
		for _, m := range t.Members {
			if !m.InhabitsJson() {
				return false
			}
		}
		return len(t.Members) > 0
	default:
		return false
	}
}

// String renders a human-readable BAML-like spelling of `t` for diagnostics.
func (t *RealizedTy) String() string {
	if t == nil {
		return "<nil>"
	}
	switch t.Kind {
	case RealizedTyInt:
		return "int"
	case RealizedTyBigint:
		return "bigint"
	case RealizedTyFloat:
		return "float"
	case RealizedTyString:
		return "string"
	case RealizedTyBool:
		return "bool"
	case RealizedTyNull:
		return "null"
	case RealizedTyUint8Array:
		return "uint8array"
	case RealizedTyType:
		return "baml.reflect.Type"
	case RealizedTyResource:
		return "resource"
	case RealizedTyPromptAst:
		return "prompt_ast"
	case RealizedTyUnknown:
		return "unknown"
	case RealizedTyNever:
		return "never"
	case RealizedTyLiteral:
		switch t.Literal.Kind {
		case LiteralInt:
			return strconv.FormatInt(t.Literal.Int, 10)
		case LiteralBigint:
			if t.Literal.Bigint == nil {
				return "0n"
			}
			return t.Literal.Bigint.String() + "n"
		case LiteralFloat:
			return t.Literal.Float
		case LiteralString:
			return strconv.Quote(t.Literal.String)
		case LiteralBool:
			return strconv.FormatBool(t.Literal.Bool)
		}
	case RealizedTyClass:
		if len(t.TypeArgs) == 0 {
			return t.Head.display()
		}
		parts := make([]string, len(t.TypeArgs))
		for i, a := range t.TypeArgs {
			parts[i] = a.String()
		}
		return t.Head.display() + "<" + strings.Join(parts, ", ") + ">"
	case RealizedTyInterface:
		return t.Head.display()
	case RealizedTyEnum, RealizedTyTypeAlias:
		return t.Head.display()
	case RealizedTyEnumVariant:
		return t.Head.display() + "." + t.Variant
	case RealizedTyList:
		return t.Elem.String() + "[]"
	case RealizedTyMap:
		return "map<" + t.Key.String() + ", " + t.Value.String() + ">"
	case RealizedTyTuple:
		parts := make([]string, len(t.Elements))
		for i, e := range t.Elements {
			parts[i] = e.String()
		}
		return "(" + strings.Join(parts, ", ") + ")"
	case RealizedTyUnion:
		parts := make([]string, len(t.Members))
		for i, m := range t.Members {
			parts[i] = m.String()
		}
		return "(" + strings.Join(parts, " | ") + ")"
	case RealizedTyFunction:
		parts := make([]string, len(t.Params))
		for i, p := range t.Params {
			s := p.Ty.String()
			if p.Name != nil {
				if p.Mode == FunctionParamOptional {
					s = *p.Name + "?: " + s
				} else {
					s = *p.Name + ": " + s
				}
			}
			parts[i] = s
		}
		return "(" + strings.Join(parts, ", ") + ") -> " + t.Ret.String() + " throws " + t.Throws.String()
	case RealizedTyFuture:
		return "Future<" + t.Value.String() + ", " + t.Throws.String() + ">"
	}
	return "unknown"
}

// ---------------------------------------------------------------- Proto3 binary wire decoder

type pbWire struct {
	b []byte
	p int
}

func (r *pbWire) eof() bool { return r.p >= len(r.b) }

func (r *pbWire) readVarint() (uint64, error) {
	var v uint64
	for shift := uint(0); shift < 64; shift += 7 {
		if r.p >= len(r.b) {
			return 0, errors.New("protobuf varint truncated")
		}
		b := r.b[r.p]
		r.p++
		if shift == 63 && b > 1 {
			return 0, errors.New("protobuf varint overflow")
		}
		v |= uint64(b&0x7F) << shift
		if b&0x80 == 0 {
			return v, nil
		}
	}
	return 0, errors.New("protobuf varint too long")
}

func (r *pbWire) readTag() (fieldNum uint32, wireType uint8, err error) {
	v, err := r.readVarint()
	if err != nil {
		return 0, 0, err
	}
	fn := v >> 3
	if fn == 0 || fn > (1<<29-1) {
		return 0, 0, fmt.Errorf("invalid protobuf field number %d", fn)
	}
	return uint32(fn), uint8(v & 0x7), nil
}

func (r *pbWire) readBytes() ([]byte, error) {
	n, err := r.readVarint()
	if err != nil {
		return nil, err
	}
	if n > uint64(len(r.b)-r.p) {
		return nil, errors.New("protobuf length-delimited field truncated")
	}
	out := r.b[r.p : r.p+int(n)]
	r.p += int(n)
	return out, nil
}

func (r *pbWire) readString() (string, error) {
	b, err := r.readBytes()
	if err != nil {
		return "", err
	}
	if !utf8.Valid(b) {
		return "", errors.New("protobuf string is not valid UTF-8")
	}
	return string(b), nil
}

func (r *pbWire) skipField(wireType uint8) error {
	switch wireType {
	case 0:
		_, err := r.readVarint()
		return err
	case 1:
		if len(r.b)-r.p < 8 {
			return errors.New("protobuf fixed64 truncated")
		}
		r.p += 8
		return nil
	case 2:
		_, err := r.readBytes()
		return err
	case 5:
		if len(r.b)-r.p < 4 {
			return errors.New("protobuf fixed32 truncated")
		}
		r.p += 4
		return nil
	default:
		return fmt.Errorf("unsupported protobuf wire type %d", wireType)
	}
}

// DecodeRealizedTyPb decodes a `baml.type.v1.RealizedTyPb` binary wire message.
func DecodeRealizedTyPb(buf []byte) (*RealizedTy, error) {
	return decodeRealizedTy(buf, 0)
}

func decodeRealizedTy(buf []byte, depth int) (*RealizedTy, error) {
	if depth > MaxDepth {
		return nil, fmt.Errorf("RealizedTyPb nested deeper than %d levels", MaxDepth)
	}
	r := pbWire{b: buf}
	var out *RealizedTy
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return nil, err
		}
		switch fn {
		case 1:
			if wt != 2 {
				return nil, fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			if _, err := r.readBytes(); err != nil {
				return nil, err
			}
			out = RTInt()
		case 2:
			if wt != 2 {
				return nil, fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			if _, err := r.readBytes(); err != nil {
				return nil, err
			}
			out = RTBigint()
		case 3:
			if wt != 2 {
				return nil, fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			if _, err := r.readBytes(); err != nil {
				return nil, err
			}
			out = RTFloat()
		case 4:
			if wt != 2 {
				return nil, fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			if _, err := r.readBytes(); err != nil {
				return nil, err
			}
			out = RTString()
		case 5:
			if wt != 2 {
				return nil, fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			if _, err := r.readBytes(); err != nil {
				return nil, err
			}
			out = RTBool()
		case 6:
			if wt != 2 {
				return nil, fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			if _, err := r.readBytes(); err != nil {
				return nil, err
			}
			out = RTNull()
		case 7:
			if wt != 2 {
				return nil, fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			if _, err := r.readBytes(); err != nil {
				return nil, err
			}
			out = RTUint8Array()
		case 9:
			if wt != 2 {
				return nil, fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			lit, err := decodeLiteralTy(sub)
			if err != nil {
				return nil, err
			}
			out = lit
		case 10:
			if wt != 2 {
				return nil, fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			cls, err := decodeClassTy(sub, depth+1)
			if err != nil {
				return nil, err
			}
			out = cls
		case 11:
			if wt != 2 {
				return nil, fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			iface, err := decodeInterfaceTy(sub, depth+1)
			if err != nil {
				return nil, err
			}
			out = iface
		case 12:
			if wt != 2 {
				return nil, fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			head, err := decodeNominalHead(sub)
			if err != nil {
				return nil, err
			}
			out = RTEnum(head)
		case 13:
			if wt != 2 {
				return nil, fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			ev, err := decodeEnumVariantTy(sub)
			if err != nil {
				return nil, err
			}
			out = ev
		case 14:
			if wt != 2 {
				return nil, fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			elem, err := decodeRealizedTy(sub, depth+1)
			if err != nil {
				return nil, err
			}
			out = RTList(elem)
		case 15:
			if wt != 2 {
				return nil, fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			mp, err := decodeMapTy(sub, depth+1)
			if err != nil {
				return nil, err
			}
			out = mp
		case 16:
			if wt != 2 {
				return nil, fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			u, err := decodeUnionTy(sub, depth+1)
			if err != nil {
				return nil, err
			}
			out = u
		case 17:
			if wt != 2 {
				return nil, fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			fnTy, err := decodeFunctionTy(sub, depth+1)
			if err != nil {
				return nil, err
			}
			out = fnTy
		case 18:
			if wt != 2 {
				return nil, fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			fut, err := decodeFutureTy(sub, depth+1)
			if err != nil {
				return nil, err
			}
			out = fut
		case 20:
			if wt != 2 {
				return nil, fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			if _, err := r.readBytes(); err != nil {
				return nil, err
			}
			out = RTType()
		case 21:
			if wt != 2 {
				return nil, fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			if _, err := r.readBytes(); err != nil {
				return nil, err
			}
			out = RTResource()
		case 22:
			if wt != 2 {
				return nil, fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			if _, err := r.readBytes(); err != nil {
				return nil, err
			}
			out = RTPromptAst()
		case 25:
			if wt != 2 {
				return nil, fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			head, err := decodeNominalHead(sub)
			if err != nil {
				return nil, err
			}
			out = RTTypeAlias(head)
		case 28:
			if wt != 2 {
				return nil, fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			if _, err := r.readBytes(); err != nil {
				return nil, err
			}
			out = RTUnknown()
		case 29:
			if wt != 2 {
				return nil, fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			if _, err := r.readBytes(); err != nil {
				return nil, err
			}
			out = RTNever()
		case 39:
			if wt != 2 {
				return nil, fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			tup, err := decodeTupleTy(sub, depth+1)
			if err != nil {
				return nil, err
			}
			out = tup
		default:
			if err := r.skipField(wt); err != nil {
				return nil, err
			}
		}
	}
	if out == nil {
		return nil, errors.New("missing required oneof `kind` in `RealizedTyPb`")
	}
	return out, nil
}

func decodeNominalHead(buf []byte) (WireHead, error) {
	r := pbWire{b: buf}
	var head WireHead
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return WireHead{}, err
		}
		switch fn {
		case 1:
			if wt != 0 {
				return WireHead{}, fmt.Errorf("NominalHeadPb.type_tag expected wire type 0, got %d", wt)
			}
			v, err := r.readVarint()
			if err != nil {
				return WireHead{}, err
			}
			head.TypeTag = v
		case 2:
			if wt != 0 {
				return WireHead{}, fmt.Errorf("NominalHeadPb.describe_type_id expected wire type 0, got %d", wt)
			}
			v, err := r.readVarint()
			if err != nil {
				return WireHead{}, err
			}
			id := uint32(v)
			head.DescribeTypeID = &id
		case 3:
			if wt != 2 {
				return WireHead{}, fmt.Errorf("NominalHeadPb.qualified_name expected wire type 2, got %d", wt)
			}
			s, err := r.readString()
			if err != nil {
				return WireHead{}, err
			}
			head.QualifiedName = s
		default:
			if err := r.skipField(wt); err != nil {
				return WireHead{}, err
			}
		}
	}
	return head, nil
}

func decodeBigIntPb(buf []byte) (*big.Int, error) {
	r := pbWire{b: buf}
	var negative bool
	var mag []byte
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return nil, err
		}
		switch fn {
		case 1:
			if wt != 0 {
				return nil, fmt.Errorf("BigIntPb.negative expected wire type 0, got %d", wt)
			}
			v, err := r.readVarint()
			if err != nil {
				return nil, err
			}
			negative = v != 0
		case 2:
			if wt != 2 {
				return nil, fmt.Errorf("BigIntPb.magnitude_le expected wire type 2, got %d", wt)
			}
			b, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			mag = b
		default:
			if err := r.skipField(wt); err != nil {
				return nil, err
			}
		}
	}
	for len(mag) > 0 && mag[len(mag)-1] == 0 {
		mag = mag[:len(mag)-1]
	}
	if len(mag) == 0 {
		return big.NewInt(0), nil
	}
	be := make([]byte, len(mag))
	for i := range mag {
		be[len(mag)-1-i] = mag[i]
	}
	x := new(big.Int).SetBytes(be)
	if negative {
		x.Neg(x)
	}
	return x, nil
}

func decodeLiteralValue(buf []byte) (LiteralValue, error) {
	r := pbWire{b: buf}
	var out LiteralValue
	seen := false
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return LiteralValue{}, err
		}
		switch fn {
		case 1:
			if wt != 0 {
				return LiteralValue{}, fmt.Errorf("LiteralValuePb.int_val expected wire type 0, got %d", wt)
			}
			v, err := r.readVarint()
			if err != nil {
				return LiteralValue{}, err
			}
			out = LiteralValue{Kind: LiteralInt, Int: int64(v)}
			seen = true
		case 2:
			if wt != 2 {
				return LiteralValue{}, fmt.Errorf("LiteralValuePb.bigint_val expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return LiteralValue{}, err
			}
			bi, err := decodeBigIntPb(sub)
			if err != nil {
				return LiteralValue{}, err
			}
			out = LiteralValue{Kind: LiteralBigint, Bigint: bi}
			seen = true
		case 3:
			if wt != 2 {
				return LiteralValue{}, fmt.Errorf("LiteralValuePb.float_val expected wire type 2, got %d", wt)
			}
			s, err := r.readString()
			if err != nil {
				return LiteralValue{}, err
			}
			out = LiteralValue{Kind: LiteralFloat, Float: s}
			seen = true
		case 4:
			if wt != 2 {
				return LiteralValue{}, fmt.Errorf("LiteralValuePb.string_val expected wire type 2, got %d", wt)
			}
			s, err := r.readString()
			if err != nil {
				return LiteralValue{}, err
			}
			out = LiteralValue{Kind: LiteralString, String: s}
			seen = true
		case 5:
			if wt != 0 {
				return LiteralValue{}, fmt.Errorf("LiteralValuePb.bool_val expected wire type 0, got %d", wt)
			}
			v, err := r.readVarint()
			if err != nil {
				return LiteralValue{}, err
			}
			out = LiteralValue{Kind: LiteralBool, Bool: v != 0}
			seen = true
		default:
			if err := r.skipField(wt); err != nil {
				return LiteralValue{}, err
			}
		}
	}
	if !seen {
		return LiteralValue{}, errors.New("missing required oneof `value` in `LiteralValuePb`")
	}
	return out, nil
}

func decodeLiteralTy(buf []byte) (*RealizedTy, error) {
	r := pbWire{b: buf}
	var lit LiteralValue
	hasLit := false
	fresh := FreshnessRegular
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return nil, err
		}
		switch fn {
		case 1:
			if wt != 2 {
				return nil, fmt.Errorf("LiteralTyPb.literal expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			lit, err = decodeLiteralValue(sub)
			if err != nil {
				return nil, err
			}
			hasLit = true
		case 2:
			if wt != 0 {
				return nil, fmt.Errorf("LiteralTyPb.freshness expected wire type 0, got %d", wt)
			}
			v, err := r.readVarint()
			if err != nil {
				return nil, err
			}
			switch v {
			case 0:
				fresh = FreshnessRegular
			case 1:
				fresh = FreshnessFresh
			default:
				return nil, fmt.Errorf("invalid FreshnessPb value %d", v)
			}
		default:
			if err := r.skipField(wt); err != nil {
				return nil, err
			}
		}
	}
	if !hasLit {
		return nil, errors.New("missing required submessage `LiteralValuePb`")
	}
	return &RealizedTy{Kind: RealizedTyLiteral, Literal: lit, Freshness: fresh}, nil
}

func decodeClassTy(buf []byte, depth int) (*RealizedTy, error) {
	r := pbWire{b: buf}
	var head WireHead
	hasHead := false
	var args []*RealizedTy
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return nil, err
		}
		switch fn {
		case 1:
			if wt != 2 {
				return nil, fmt.Errorf("ClassTyPb.head expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			head, err = decodeNominalHead(sub)
			if err != nil {
				return nil, err
			}
			hasHead = true
		case 2:
			if wt != 2 {
				return nil, fmt.Errorf("ClassTyPb.type_args expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			arg, err := decodeRealizedTy(sub, depth)
			if err != nil {
				return nil, err
			}
			args = append(args, arg)
		default:
			if err := r.skipField(wt); err != nil {
				return nil, err
			}
		}
	}
	if !hasHead {
		return nil, errors.New("missing required submessage `NominalHeadPb` in `ClassTyPb`")
	}
	return &RealizedTy{Kind: RealizedTyClass, Head: head, TypeArgs: args}, nil
}

func decodeAssociatedTypeBinding(buf []byte, depth int) (AssociatedTypeBinding, error) {
	r := pbWire{b: buf}
	var out AssociatedTypeBinding
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return AssociatedTypeBinding{}, err
		}
		switch fn {
		case 1:
			if wt != 2 {
				return AssociatedTypeBinding{}, fmt.Errorf("AssociatedTypeBindingPb.name expected wire type 2, got %d", wt)
			}
			s, err := r.readString()
			if err != nil {
				return AssociatedTypeBinding{}, err
			}
			out.Name = s
		case 2:
			if wt != 2 {
				return AssociatedTypeBinding{}, fmt.Errorf("AssociatedTypeBindingPb.ty expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return AssociatedTypeBinding{}, err
			}
			ty, err := decodeRealizedTy(sub, depth)
			if err != nil {
				return AssociatedTypeBinding{}, err
			}
			out.Ty = ty
		default:
			if err := r.skipField(wt); err != nil {
				return AssociatedTypeBinding{}, err
			}
		}
	}
	if out.Ty == nil {
		return AssociatedTypeBinding{}, errors.New("missing required `ty` in `AssociatedTypeBindingPb`")
	}
	return out, nil
}

func decodeInterfaceTy(buf []byte, depth int) (*RealizedTy, error) {
	r := pbWire{b: buf}
	var head WireHead
	hasHead := false
	var generics []*RealizedTy
	var assoc []AssociatedTypeBinding
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return nil, err
		}
		switch fn {
		case 1:
			if wt != 2 {
				return nil, fmt.Errorf("InterfaceTyPb.head expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			head, err = decodeNominalHead(sub)
			if err != nil {
				return nil, err
			}
			hasHead = true
		case 2:
			if wt != 2 {
				return nil, fmt.Errorf("InterfaceTyPb.generics expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			g, err := decodeRealizedTy(sub, depth)
			if err != nil {
				return nil, err
			}
			generics = append(generics, g)
		case 3:
			if wt != 2 {
				return nil, fmt.Errorf("InterfaceTyPb.associated_types expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			b, err := decodeAssociatedTypeBinding(sub, depth)
			if err != nil {
				return nil, err
			}
			assoc = append(assoc, b)
		default:
			if err := r.skipField(wt); err != nil {
				return nil, err
			}
		}
	}
	if !hasHead {
		return nil, errors.New("missing required submessage `NominalHeadPb` in `InterfaceTyPb`")
	}
	return &RealizedTy{
		Kind:            RealizedTyInterface,
		Head:            head,
		Generics:        generics,
		AssociatedTypes: assoc,
	}, nil
}

func decodeEnumVariantTy(buf []byte) (*RealizedTy, error) {
	r := pbWire{b: buf}
	var head WireHead
	hasHead := false
	var variant string
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return nil, err
		}
		switch fn {
		case 1:
			if wt != 2 {
				return nil, fmt.Errorf("EnumVariantTyPb.head expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			head, err = decodeNominalHead(sub)
			if err != nil {
				return nil, err
			}
			hasHead = true
		case 2:
			if wt != 2 {
				return nil, fmt.Errorf("EnumVariantTyPb.variant expected wire type 2, got %d", wt)
			}
			s, err := r.readString()
			if err != nil {
				return nil, err
			}
			variant = s
		default:
			if err := r.skipField(wt); err != nil {
				return nil, err
			}
		}
	}
	if !hasHead {
		return nil, errors.New("missing required submessage `NominalHeadPb` in `EnumVariantTyPb`")
	}
	return RTEnumVariant(head, variant), nil
}

func decodeMapTy(buf []byte, depth int) (*RealizedTy, error) {
	r := pbWire{b: buf}
	var key, val *RealizedTy
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return nil, err
		}
		switch fn {
		case 1:
			if wt != 2 {
				return nil, fmt.Errorf("MapTyPb.key expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			key, err = decodeRealizedTy(sub, depth)
			if err != nil {
				return nil, err
			}
		case 2:
			if wt != 2 {
				return nil, fmt.Errorf("MapTyPb.value expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			val, err = decodeRealizedTy(sub, depth)
			if err != nil {
				return nil, err
			}
		default:
			if err := r.skipField(wt); err != nil {
				return nil, err
			}
		}
	}
	if key == nil || val == nil {
		return nil, errors.New("missing required `key` or `value` in `MapTyPb`")
	}
	return RTMap(key, val), nil
}

func decodeUnionTy(buf []byte, depth int) (*RealizedTy, error) {
	r := pbWire{b: buf}
	var members []*RealizedTy
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return nil, err
		}
		switch fn {
		case 1:
			if wt != 2 {
				return nil, fmt.Errorf("UnionTyPb.members expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			m, err := decodeRealizedTy(sub, depth)
			if err != nil {
				return nil, err
			}
			members = append(members, m)
		default:
			if err := r.skipField(wt); err != nil {
				return nil, err
			}
		}
	}
	return &RealizedTy{Kind: RealizedTyUnion, Members: members}, nil
}

func decodeFunctionParamTy(buf []byte, depth int) (FunctionParamTy, error) {
	r := pbWire{b: buf}
	var out FunctionParamTy
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return FunctionParamTy{}, err
		}
		switch fn {
		case 1:
			if wt != 2 {
				return FunctionParamTy{}, fmt.Errorf("FunctionParamTyPb.name expected wire type 2, got %d", wt)
			}
			s, err := r.readString()
			if err != nil {
				return FunctionParamTy{}, err
			}
			out.Name = &s
		case 2:
			if wt != 2 {
				return FunctionParamTy{}, fmt.Errorf("FunctionParamTyPb.ty expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return FunctionParamTy{}, err
			}
			ty, err := decodeRealizedTy(sub, depth)
			if err != nil {
				return FunctionParamTy{}, err
			}
			out.Ty = ty
		case 3:
			if wt != 0 {
				return FunctionParamTy{}, fmt.Errorf("FunctionParamTyPb.mode expected wire type 0, got %d", wt)
			}
			v, err := r.readVarint()
			if err != nil {
				return FunctionParamTy{}, err
			}
			switch v {
			case 0:
				out.Mode = FunctionParamRequired
			case 1:
				out.Mode = FunctionParamOptional
			default:
				return FunctionParamTy{}, fmt.Errorf("invalid FunctionParamModePb value %d", v)
			}
		default:
			if err := r.skipField(wt); err != nil {
				return FunctionParamTy{}, err
			}
		}
	}
	if out.Ty == nil {
		return FunctionParamTy{}, errors.New("missing required `ty` in `FunctionParamTyPb`")
	}
	return out, nil
}

func decodeFunctionTy(buf []byte, depth int) (*RealizedTy, error) {
	r := pbWire{b: buf}
	var params []FunctionParamTy
	var ret, throws *RealizedTy
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return nil, err
		}
		switch fn {
		case 1:
			if wt != 2 {
				return nil, fmt.Errorf("FunctionTyPb.params expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			p, err := decodeFunctionParamTy(sub, depth)
			if err != nil {
				return nil, err
			}
			params = append(params, p)
		case 2:
			if wt != 2 {
				return nil, fmt.Errorf("FunctionTyPb.ret expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			ret, err = decodeRealizedTy(sub, depth)
			if err != nil {
				return nil, err
			}
		case 3:
			if wt != 2 {
				return nil, fmt.Errorf("FunctionTyPb.throws expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			throws, err = decodeRealizedTy(sub, depth)
			if err != nil {
				return nil, err
			}
		default:
			if err := r.skipField(wt); err != nil {
				return nil, err
			}
		}
	}
	if ret == nil || throws == nil {
		return nil, errors.New("missing required `ret` or `throws` in `FunctionTyPb`")
	}
	return RTFunction(params, ret, throws), nil
}

func decodeFutureTy(buf []byte, depth int) (*RealizedTy, error) {
	r := pbWire{b: buf}
	var val, throws *RealizedTy
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return nil, err
		}
		switch fn {
		case 1:
			if wt != 2 {
				return nil, fmt.Errorf("FutureTyPb.value expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			val, err = decodeRealizedTy(sub, depth)
			if err != nil {
				return nil, err
			}
		case 2:
			if wt != 2 {
				return nil, fmt.Errorf("FutureTyPb.throws expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			throws, err = decodeRealizedTy(sub, depth)
			if err != nil {
				return nil, err
			}
		default:
			if err := r.skipField(wt); err != nil {
				return nil, err
			}
		}
	}
	if val == nil || throws == nil {
		return nil, errors.New("missing required `value` or `throws` in `FutureTyPb`")
	}
	return RTFuture(val, throws), nil
}

func decodeTupleTy(buf []byte, depth int) (*RealizedTy, error) {
	r := pbWire{b: buf}
	var elems []*RealizedTy
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return nil, err
		}
		switch fn {
		case 1:
			if wt != 2 {
				return nil, fmt.Errorf("TupleTyPb.elements expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return nil, err
			}
			el, err := decodeRealizedTy(sub, depth)
			if err != nil {
				return nil, err
			}
			elems = append(elems, el)
		default:
			if err := r.skipField(wt); err != nil {
				return nil, err
			}
		}
	}
	return RTTuple(elems...), nil
}
