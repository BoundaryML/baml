package bamllib

// Zero-dependency Borsh wire decoder and structural matcher for
// `baml_type::RealizedTy<WireHead>` (`crates/baml_type/src/realized_wire.rs`).
//
// Keeps the embedded Go runtime 100% pure-stdlib with zero external serialization
// dependency while preserving exact 1:1 wire compatibility with all 24
// `baml_type::RealizedTy<WireHead>` variants.

import (
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"math/big"
	"sort"
	"strconv"
	"strings"
	"unicode/utf8"
)

// RealizedTyKind identifies one of the 24 variants of `RealizedTy`.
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

// RealizedTy is the lossless Go representation of `baml_type::RealizedTy<WireHead>`.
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

func RTInt() *RealizedTy        { return &RealizedTy{Kind: RealizedTyInt} }
func RTBigint() *RealizedTy     { return &RealizedTy{Kind: RealizedTyBigint} }
func RTFloat() *RealizedTy      { return &RealizedTy{Kind: RealizedTyFloat} }
func RTString() *RealizedTy     { return &RealizedTy{Kind: RealizedTyString} }
func RTBool() *RealizedTy       { return &RealizedTy{Kind: RealizedTyBool} }
func RTNull() *RealizedTy       { return &RealizedTy{Kind: RealizedTyNull} }
func RTUint8Array() *RealizedTy { return &RealizedTy{Kind: RealizedTyUint8Array} }
func RTType() *RealizedTy       { return &RealizedTy{Kind: RealizedTyType} }
func RTResource() *RealizedTy   { return &RealizedTy{Kind: RealizedTyResource} }
func RTPromptAst() *RealizedTy  { return &RealizedTy{Kind: RealizedTyPromptAst} }
func RTUnknown() *RealizedTy    { return &RealizedTy{Kind: RealizedTyUnknown} }
func RTNever() *RealizedTy      { return &RealizedTy{Kind: RealizedTyNever} }
func RTJson() *RealizedTy {
	return &RealizedTy{Kind: RealizedTyTypeAlias, Head: WireHead{QualifiedName: "baml.json.json"}}
}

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

func (h WireHead) strictEqual(other WireHead) bool {
	if h.TypeTag != other.TypeTag || h.QualifiedName != other.QualifiedName {
		return false
	}
	if h.DescribeTypeID == nil && other.DescribeTypeID == nil {
		return true
	}
	if h.DescribeTypeID == nil || other.DescribeTypeID == nil {
		return false
	}
	return *h.DescribeTypeID == *other.DescribeTypeID
}

func (h WireHead) canonicalKey() string {
	idStr := "-"
	if h.DescribeTypeID != nil {
		idStr = strconv.FormatUint(uint64(*h.DescribeTypeID), 10)
	}
	return "tag:" + strconv.FormatUint(h.TypeTag, 10) + ":id:" + idStr + ":qn:" + h.QualifiedName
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
		return &RealizedTy{Kind: t.Kind}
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
		var raw []*RealizedTy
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
			if cm.Kind == RealizedTyUnion {
				raw = append(raw, cm.Members...)
				return
			}
			raw = append(raw, cm)
		}
		for _, m := range t.Members {
			collect(m)
		}
		if len(raw) == 0 {
			return RTNever()
		}
		type keyed struct {
			key string
			ty  *RealizedTy
		}
		// Sort by canonicalKey BEFORE deduplication so the representative
		// chosen for each strict-equivalence class (e.g. functions with
		// swapped optional param order) is 100% deterministic regardless of
		// input order.
		items := make([]keyed, len(raw))
		for i, m := range raw {
			items[i] = keyed{key: m.canonicalKey(), ty: m}
		}
		sort.Slice(items, func(i, j int) bool { return items[i].key < items[j].key })
		var sorted []*RealizedTy
		for _, it := range items {
			dup := false
			for _, ex := range sorted {
				if equalCanonical(ex, it.ty, true) {
					dup = true
					break
				}
			}
			if !dup {
				sorted = append(sorted, it.ty)
			}
		}
		if len(sorted) == 0 {
			return RTNever()
		}
		if len(sorted) == 1 {
			return sorted[0]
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

// bipartiteMatch reports whether two equal-length slices `a` and `b` admit a
// bijection (perfect matching) under predicate `edge(a[i], b[j])`, using
// Kuhn's augmenting-path algorithm in O(n^3) worst-case time.
func bipartiteMatch[T any](a, b []T, edge func(x, y T) bool) bool {
	n := len(a)
	if n != len(b) {
		return false
	}
	if n == 0 {
		return true
	}
	direct := true
	memo := make([][]int8, n) // 0 unknown, 1 match, 2 no match
	for i := range memo {
		memo[i] = make([]int8, n)
	}
	match := func(i, j int) bool {
		if memo[i][j] == 0 {
			memo[i][j] = 2
			if edge(a[i], b[j]) {
				memo[i][j] = 1
			}
		}
		return memo[i][j] == 1
	}
	for i := 0; i < n; i++ {
		if !match(i, i) {
			direct = false
			break
		}
	}
	if direct {
		return true
	}

	adj := make([][]int, n)
	for i := 0; i < n; i++ {
		for j := 0; j < n; j++ {
			if match(i, j) {
				adj[i] = append(adj[i], j)
			}
		}
		if len(adj[i]) == 0 {
			return false
		}
	}

	matchB := make([]int, n)
	for j := range matchB {
		matchB[j] = -1
	}

	var dfs func(u int, visited []bool) bool
	dfs = func(u int, visited []bool) bool {
		for _, v := range adj[u] {
			if visited[v] {
				continue
			}
			visited[v] = true
			if matchB[v] == -1 || dfs(matchB[v], visited) {
				matchB[v] = u
				return true
			}
		}
		return false
	}

	for u := 0; u < n; u++ {
		visited := make([]bool, n)
		if !dfs(u, visited) {
			return false
		}
	}
	return true
}

// Equal performs exact structural equality (ignoring Literal Freshness, using
// WireHead identity, and comparing Union members / Interface assoc types
// order-independently).
func (t *RealizedTy) Equal(other *RealizedTy) bool {
	if t == other {
		return true
	}
	if t == nil || other == nil {
		return false
	}
	return equalCanonical(t.Canonicalize(), other.Canonicalize(), false)
}

func headScore(h WireHead) int {
	score := 0
	if h.TypeTag != 0 {
		score += 2
	}
	if h.DescribeTypeID != nil {
		score++
	}
	return score
}

func (t *RealizedTy) headSpecificity() int {
	if t == nil {
		return 0
	}
	switch t.Kind {
	case RealizedTyClass:
		s := headScore(t.Head)
		for _, a := range t.TypeArgs {
			s += a.headSpecificity()
		}
		return s
	case RealizedTyInterface:
		s := headScore(t.Head)
		for _, g := range t.Generics {
			s += g.headSpecificity()
		}
		for _, a := range t.AssociatedTypes {
			s += a.Ty.headSpecificity()
		}
		return s
	case RealizedTyEnum, RealizedTyEnumVariant, RealizedTyTypeAlias:
		return headScore(t.Head)
	case RealizedTyList:
		return t.Elem.headSpecificity()
	case RealizedTyMap:
		return t.Key.headSpecificity() + t.Value.headSpecificity()
	case RealizedTyUnion:
		s := 0
		for _, m := range t.Members {
			s += m.headSpecificity()
		}
		return s
	case RealizedTyTuple:
		s := 0
		for _, e := range t.Elements {
			s += e.headSpecificity()
		}
		return s
	case RealizedTyFunction:
		s := t.Ret.headSpecificity() + t.Throws.headSpecificity()
		for _, p := range t.Params {
			s += p.Ty.headSpecificity()
		}
		return s
	case RealizedTyFuture:
		return t.Value.headSpecificity() + t.Throws.headSpecificity()
	default:
		return 0
	}
}

// cmpKey uniquely identifies one memoized pair comparison inside a single
// top-level Equal or MatchesExpected call.
type cmpKey struct {
	a    *RealizedTy
	b    *RealizedTy
	mode uint8 // 0 = strict equal, 1 = loose equal, 2 = erased-throws match
}

// cmpCtx holds per-call caches of pair comparison results and collapsed union
// member slices so each pair and union node is evaluated at most once per
// top-level Equal/MatchesExpected call. Never retained across calls.
type cmpCtx struct {
	collapsed map[*RealizedTy][]*RealizedTy
	eqMemo    map[cmpKey]bool
}

// collapse drops a less-specific member during loose comparison when it
// unambiguously matches a unique more-specific member in the same union
// (e.g. Union(Class(id=1, "Foo"), Class("Foo")) -> [Class(id=1, "Foo")]), while
// retaining ambiguous tagless heads that collide with multiple concrete heads.
func (c *cmpCtx) collapse(u *RealizedTy) []*RealizedTy {
	if u == nil || len(u.Members) <= 1 {
		return u.Members
	}
	if c.collapsed != nil {
		if cached, ok := c.collapsed[u]; ok {
			return cached
		}
	}
	members := u.Members
	specs := make([]int, len(members))
	for i, m := range members {
		specs[i] = m.headSpecificity()
	}
	var out []*RealizedTy
	for i, m := range members {
		matches := 0
		for j, other := range members {
			if j != i && specs[j] > specs[i] && c.equalCanonical(other, m, false) {
				matches++
			}
		}
		if matches != 1 {
			out = append(out, m)
		}
	}
	if len(out) == len(members) {
		out = members
	}
	if c.collapsed == nil {
		c.collapsed = make(map[*RealizedTy][]*RealizedTy)
	}
	c.collapsed[u] = out
	return out
}

// equalCanonical compares two already-canonicalized RealizedTy trees without
// re-running Canonicalize on descendants. When strictHeads is true, nominal
// heads compare strictly (reflexive, symmetric, transitive) for union dedup.
func equalCanonical(t, other *RealizedTy, strictHeads bool) bool {
	var ctx cmpCtx
	return ctx.equalCanonical(t, other, strictHeads)
}

func (c *cmpCtx) equalCanonical(t, other *RealizedTy, strictHeads bool) bool {
	if t == other {
		return true
	}
	if t == nil || other == nil {
		return false
	}
	var mode uint8 = 1
	if strictHeads {
		mode = 0
	}
	key := cmpKey{a: t, b: other, mode: mode}
	if c.eqMemo != nil {
		if cached, ok := c.eqMemo[key]; ok {
			return cached
		}
	}
	res := c.equalCanonicalUncached(t, other, strictHeads)
	if c.eqMemo == nil {
		c.eqMemo = make(map[cmpKey]bool)
	}
	c.eqMemo[key] = res
	return res
}

func (c *cmpCtx) equalCanonicalUncached(t, other *RealizedTy, strictHeads bool) bool {
	if t.Kind != other.Kind {
		if !strictHeads {
			if t.Kind == RealizedTyUnion {
				if cm := c.collapse(t); len(cm) == 1 {
					return c.equalCanonical(cm[0], other, false)
				}
			}
			if other.Kind == RealizedTyUnion {
				if cm := c.collapse(other); len(cm) == 1 {
					return c.equalCanonical(t, cm[0], false)
				}
			}
		}
		return false
	}
	headEq := func(a, b WireHead) bool {
		if strictHeads {
			return a.strictEqual(b)
		}
		return a.Equal(b)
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
		if !headEq(t.Head, other.Head) || len(t.TypeArgs) != len(other.TypeArgs) {
			return false
		}
		for i := range t.TypeArgs {
			if !c.equalCanonical(t.TypeArgs[i], other.TypeArgs[i], strictHeads) {
				return false
			}
		}
		return true
	case RealizedTyInterface:
		if !headEq(t.Head, other.Head) || len(t.Generics) != len(other.Generics) || len(t.AssociatedTypes) != len(other.AssociatedTypes) {
			return false
		}
		for i := range t.Generics {
			if !c.equalCanonical(t.Generics[i], other.Generics[i], strictHeads) {
				return false
			}
		}
		return bipartiteMatch(t.AssociatedTypes, other.AssociatedTypes, func(a, b AssociatedTypeBinding) bool {
			return a.Name == b.Name && c.equalCanonical(a.Ty, b.Ty, strictHeads)
		})
	case RealizedTyEnum, RealizedTyTypeAlias:
		return headEq(t.Head, other.Head)
	case RealizedTyEnumVariant:
		return headEq(t.Head, other.Head) && t.Variant == other.Variant
	case RealizedTyList:
		return c.equalCanonical(t.Elem, other.Elem, strictHeads)
	case RealizedTyMap:
		return c.equalCanonical(t.Key, other.Key, strictHeads) && c.equalCanonical(t.Value, other.Value, strictHeads)
	case RealizedTyTuple:
		if len(t.Elements) != len(other.Elements) {
			return false
		}
		for i := range t.Elements {
			if !c.equalCanonical(t.Elements[i], other.Elements[i], strictHeads) {
				return false
			}
		}
		return true
	case RealizedTyUnion:
		cmp := func(a, b *RealizedTy) bool {
			return c.equalCanonical(a, b, strictHeads)
		}
		if bipartiteMatch(t.Members, other.Members, cmp) {
			return true
		}
		if strictHeads {
			return false
		}
		am := c.collapse(t)
		bm := c.collapse(other)
		if len(am) == len(t.Members) && len(bm) == len(other.Members) {
			return false
		}
		if len(am) == 1 && len(bm) == 1 {
			return c.equalCanonical(am[0], bm[0], false)
		}
		return bipartiteMatch(am, bm, cmp)
	case RealizedTyFunction:
		if !c.matchFunctionParams(t.Params, other.Params, false, strictHeads) {
			return false
		}
		return c.equalCanonical(t.Ret, other.Ret, strictHeads) && c.equalCanonical(t.Throws, other.Throws, strictHeads)
	case RealizedTyFuture:
		return c.equalCanonical(t.Value, other.Value, strictHeads) && c.equalCanonical(t.Throws, other.Throws, strictHeads)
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

// matchFunctionParams compares required parameters positionally (ignoring their
// names) and optional parameters by name independently of declaration order.
// When directional is true, expected optional params with Name == nil act as
// host-erased name wildcards and parameter types use equalWithErasedThrowsCanonical.
func (c *cmpCtx) matchFunctionParams(pa, pb []FunctionParamTy, directional, strictHeads bool) bool {
	if len(pa) != len(pb) {
		return false
	}
	var reqA, reqB, optA, optB []FunctionParamTy
	for _, p := range pa {
		if p.Mode == FunctionParamOptional {
			optA = append(optA, p)
		} else {
			reqA = append(reqA, p)
		}
	}
	for _, p := range pb {
		if p.Mode == FunctionParamOptional {
			optB = append(optB, p)
		} else {
			reqB = append(reqB, p)
		}
	}
	if len(reqA) != len(reqB) {
		return false
	}
	for i := range reqA {
		if directional {
			if !c.equalWithErasedThrowsCanonical(reqA[i].Ty, reqB[i].Ty) {
				return false
			}
		} else if !c.equalCanonical(reqA[i].Ty, reqB[i].Ty, strictHeads) {
			return false
		}
	}
	return bipartiteMatch(optA, optB, func(a, b FunctionParamTy) bool {
		if directional {
			return (b.Name == nil || optStrEqual(a.Name, b.Name)) && c.equalWithErasedThrowsCanonical(a.Ty, b.Ty)
		}
		return optStrEqual(a.Name, b.Name) && c.equalCanonical(a.Ty, b.Ty, strictHeads)
	})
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
// `Future` and `Function` nodes in `expected` with `Throws == nil` or
// `Throws.Kind == RealizedTyUnknown` (and optional function params with
// `Name == nil`) to act as wildcards recursively inside composite types.
// Nested `Unknown` elsewhere remains invariant (matches only `Unknown`).
func (t *RealizedTy) equalWithErasedThrows(expected *RealizedTy) bool {
	if t == expected {
		return true
	}
	if t == nil || expected == nil {
		return false
	}
	var ctx cmpCtx
	return ctx.equalWithErasedThrowsCanonical(t.Canonicalize(), expected.Canonicalize())
}

// equalWithErasedThrowsCanonical compares already-canonicalized trees without
// re-running Canonicalize on descendants.
func (c *cmpCtx) equalWithErasedThrowsCanonical(t, expected *RealizedTy) bool {
	if t == expected {
		return true
	}
	if t == nil || expected == nil {
		return false
	}
	key := cmpKey{a: t, b: expected, mode: 2}
	if c.eqMemo != nil {
		if cached, ok := c.eqMemo[key]; ok {
			return cached
		}
	}
	res := c.equalWithErasedThrowsCanonicalUncached(t, expected)
	if c.eqMemo == nil {
		c.eqMemo = make(map[cmpKey]bool)
	}
	c.eqMemo[key] = res
	return res
}

func (c *cmpCtx) equalWithErasedThrowsCanonicalUncached(t, expected *RealizedTy) bool {
	if t.Kind != expected.Kind {
		if t.Kind == RealizedTyUnion {
			if cm := c.collapse(t); len(cm) == 1 {
				return c.equalWithErasedThrowsCanonical(cm[0], expected)
			}
		}
		if expected.Kind == RealizedTyUnion {
			if cm := c.collapse(expected); len(cm) == 1 {
				return c.equalWithErasedThrowsCanonical(t, cm[0])
			}
		}
		return false
	}
	switch expected.Kind {
	case RealizedTyList:
		return c.equalWithErasedThrowsCanonical(t.Elem, expected.Elem)
	case RealizedTyMap:
		return c.equalWithErasedThrowsCanonical(t.Key, expected.Key) &&
			c.equalWithErasedThrowsCanonical(t.Value, expected.Value)
	case RealizedTyTuple:
		if len(t.Elements) != len(expected.Elements) {
			return false
		}
		for i := range expected.Elements {
			if !c.equalWithErasedThrowsCanonical(t.Elements[i], expected.Elements[i]) {
				return false
			}
		}
		return true
	case RealizedTyClass:
		if !t.Head.Equal(expected.Head) || len(t.TypeArgs) != len(expected.TypeArgs) {
			return false
		}
		for i := range expected.TypeArgs {
			if !c.equalWithErasedThrowsCanonical(t.TypeArgs[i], expected.TypeArgs[i]) {
				return false
			}
		}
		return true
	case RealizedTyInterface:
		if !t.Head.Equal(expected.Head) || len(t.Generics) != len(expected.Generics) || len(t.AssociatedTypes) != len(expected.AssociatedTypes) {
			return false
		}
		for i := range expected.Generics {
			if !c.equalWithErasedThrowsCanonical(t.Generics[i], expected.Generics[i]) {
				return false
			}
		}
		return bipartiteMatch(t.AssociatedTypes, expected.AssociatedTypes, func(ta, ea AssociatedTypeBinding) bool {
			return ta.Name == ea.Name && c.equalWithErasedThrowsCanonical(ta.Ty, ea.Ty)
		})
	case RealizedTyUnion:
		if bipartiteMatch(t.Members, expected.Members, c.equalWithErasedThrowsCanonical) {
			return true
		}
		am := c.collapse(t)
		bm := c.collapse(expected)
		if len(am) == len(t.Members) && len(bm) == len(expected.Members) {
			return false
		}
		if len(am) == 1 && len(bm) == 1 {
			return c.equalWithErasedThrowsCanonical(am[0], bm[0])
		}
		return bipartiteMatch(am, bm, c.equalWithErasedThrowsCanonical)
	case RealizedTyFuture:
		if !c.equalWithErasedThrowsCanonical(t.Value, expected.Value) {
			return false
		}
		return expected.Throws == nil || expected.Throws.Kind == RealizedTyUnknown || c.equalWithErasedThrowsCanonical(t.Throws, expected.Throws)
	case RealizedTyFunction:
		if !c.matchFunctionParams(t.Params, expected.Params, true, false) {
			return false
		}
		if !c.equalWithErasedThrowsCanonical(t.Ret, expected.Ret) {
			return false
		}
		return expected.Throws == nil || expected.Throws.Kind == RealizedTyUnknown || c.equalWithErasedThrowsCanonical(t.Throws, expected.Throws)
	default:
		return c.equalCanonical(t, expected, false)
	}
}

func isStringKeyTy(t *RealizedTy) bool {
	if t == nil {
		return false
	}
	switch t.Kind {
	case RealizedTyString:
		return true
	case RealizedTyLiteral:
		return t.Literal.Kind == LiteralString
	case RealizedTyUnion:
		if len(t.Members) == 0 {
			return false
		}
		for _, m := range t.Members {
			if !isStringKeyTy(m) {
				return false
			}
		}
		return true
	default:
		return false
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
		return isStringKeyTy(t.Key) && t.Value.InhabitsJson()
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

// DescribeJSON converts `t` into the describe JSON object accepted by
// `bex2_boundary`'s `ty_from_describe` (used for `baml_lib_alloc_typed` and
// generic type arguments).
func (t *RealizedTy) DescribeJSON(p *Program) (any, error) {
	if t == nil {
		return nil, errors.New("nil RealizedTy cannot be converted to a type descriptor")
	}
	switch t.Kind {
	case RealizedTyNull:
		return map[string]any{"kind": "null"}, nil
	case RealizedTyBool:
		return map[string]any{"kind": "bool"}, nil
	case RealizedTyInt:
		return map[string]any{"kind": "int"}, nil
	case RealizedTyFloat:
		return map[string]any{"kind": "float"}, nil
	case RealizedTyString:
		return map[string]any{"kind": "string"}, nil
	case RealizedTyUint8Array:
		return map[string]any{"kind": "bytes"}, nil
	case RealizedTyBigint:
		return map[string]any{"kind": "bigint"}, nil
	case RealizedTyUnknown:
		return map[string]any{"kind": "unknown"}, nil
	case RealizedTyNever:
		return map[string]any{"kind": "never"}, nil
	case RealizedTyType:
		return map[string]any{"kind": "type"}, nil
	case RealizedTyLiteral:
		switch t.Literal.Kind {
		case LiteralBool:
			return map[string]any{"kind": "literal", "value": t.Literal.Bool}, nil
		case LiteralInt:
			return map[string]any{"kind": "literal", "value": t.Literal.Int}, nil
		case LiteralFloat:
			s := t.Literal.Float
			if s != "" && !strings.ContainsAny(s, ".eE") {
				s += ".0"
			}
			return map[string]any{"kind": "literal", "value": json.Number(s)}, nil
		case LiteralString:
			return map[string]any{"kind": "literal", "value": t.Literal.String}, nil
		case LiteralBigint:
			if t.Literal.Bigint == nil {
				return nil, errors.New("bigint literal RealizedTy has nil value")
			}
			return map[string]any{"kind": "literal", "value": t.Literal.Bigint.String(), "bigint": true}, nil
		default:
			return nil, fmt.Errorf("unsupported literal kind %d in RealizedTy", t.Literal.Kind)
		}
	case RealizedTyList:
		of, err := t.Elem.DescribeJSON(p)
		if err != nil {
			return nil, err
		}
		return map[string]any{"kind": "list", "of": of}, nil
	case RealizedTyMap:
		k, err := t.Key.DescribeJSON(p)
		if err != nil {
			return nil, err
		}
		v, err := t.Value.DescribeJSON(p)
		if err != nil {
			return nil, err
		}
		return map[string]any{"kind": "map", "key": k, "value": v}, nil
	case RealizedTyTuple:
		items := make([]any, len(t.Elements))
		for i, el := range t.Elements {
			d, err := el.DescribeJSON(p)
			if err != nil {
				return nil, err
			}
			items[i] = d
		}
		return map[string]any{"kind": "tuple", "items": items}, nil
	case RealizedTyUnion:
		members := make([]any, len(t.Members))
		for i, m := range t.Members {
			d, err := m.DescribeJSON(p)
			if err != nil {
				return nil, err
			}
			members[i] = d
		}
		return map[string]any{"kind": "union", "members": members}, nil
	case RealizedTyTypeAlias:
		if t.Head.QualifiedName == "" {
			return nil, errors.New("type alias RealizedTy has empty qualified name")
		}
		return map[string]any{"kind": "alias", "qualified_name": t.Head.QualifiedName}, nil
	case RealizedTyClass, RealizedTyInterface, RealizedTyEnum, RealizedTyEnumVariant:
		k := "class"
		switch t.Kind {
		case RealizedTyInterface:
			k = "interface"
		case RealizedTyEnum, RealizedTyEnumVariant:
			k = "enum"
		}
		m := map[string]any{"kind": k}
		if t.Head.DescribeTypeID != nil {
			m["id"] = *t.Head.DescribeTypeID
		} else if t.Head.QualifiedName != "" {
			m["qualified_name"] = t.Head.QualifiedName
		} else {
			return nil, fmt.Errorf("%s RealizedTy has neither DescribeTypeID nor QualifiedName", k)
		}
		if t.Kind == RealizedTyClass && len(t.TypeArgs) > 0 {
			args := make([]any, len(t.TypeArgs))
			for i, a := range t.TypeArgs {
				d, err := a.DescribeJSON(p)
				if err != nil {
					return nil, err
				}
				args[i] = d
			}
			m["args"] = args
		}
		if t.Kind == RealizedTyInterface && len(t.Generics) > 0 {
			args := make([]any, len(t.Generics))
			for i, g := range t.Generics {
				d, err := g.DescribeJSON(p)
				if err != nil {
					return nil, err
				}
				args[i] = d
			}
			m["args"] = args
		}
		if t.Kind == RealizedTyEnumVariant {
			if p == nil || p.lib == nil {
				return nil, fmt.Errorf("enum variant %s.%s requires a loaded program to resolve variant index", t.Head.display(), t.Variant)
			}
			var td *TypeDesc
			if t.Head.DescribeTypeID != nil && int(*t.Head.DescribeTypeID) < len(p.lib.desc.Types) {
				td = &p.lib.desc.Types[*t.Head.DescribeTypeID]
			} else if t.Head.QualifiedName != "" {
				td, _ = p.lib.desc.typeByName(t.Head.QualifiedName)
			}
			if td == nil {
				return nil, fmt.Errorf("enum %s is not listed by this native library", t.Head.display())
			}
			idx := -1
			for i, v := range td.Variants {
				if v == t.Variant {
					idx = i
					break
				}
			}
			if idx < 0 {
				return nil, fmt.Errorf("variant %q is not in enum %s", t.Variant, td.QualifiedName)
			}
			m["id"] = td.ID
			m["variant"] = idx
		}
		return m, nil
	case RealizedTyFunction:
		params := make([]any, len(t.Params))
		for i, param := range t.Params {
			if param.Mode == FunctionParamOptional {
				return nil, errors.New("function RealizedTy with optional parameter cannot be represented in describe JSON")
			}
			d, err := param.Ty.DescribeJSON(p)
			if err != nil {
				return nil, err
			}
			params[i] = d
		}
		ret, err := t.Ret.DescribeJSON(p)
		if err != nil {
			return nil, err
		}
		sig := map[string]any{"params": params, "returns": ret}
		if t.Throws != nil {
			th, err := t.Throws.DescribeJSON(p)
			if err != nil {
				return nil, err
			}
			sig["throws"] = th
		}
		return map[string]any{"kind": "function", "signature": sig}, nil
	case RealizedTyFuture:
		of, err := t.Value.DescribeJSON(p)
		if err != nil {
			return nil, err
		}
		m := map[string]any{"kind": "future", "of": of}
		if t.Throws != nil {
			th, err := t.Throws.DescribeJSON(p)
			if err != nil {
				return nil, err
			}
			m["throws"] = th
		}
		return m, nil
	default:
		return nil, fmt.Errorf("cannot build a describe type for %s", t)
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

// ---------------------------------------------------------------- Borsh binary wire decoder

const maxRealizedTyWireDepth = 100

type borshWire struct {
	b []byte
	p int
}

func (r *borshWire) remaining() int { return len(r.b) - r.p }

func (r *borshWire) readU8() (byte, error) {
	if r.p >= len(r.b) {
		return 0, errors.New("borsh RealizedTy truncated")
	}
	v := r.b[r.p]
	r.p++
	return v, nil
}

func (r *borshWire) readBool() (bool, error) {
	b, err := r.readU8()
	if err != nil {
		return false, err
	}
	switch b {
	case 0:
		return false, nil
	case 1:
		return true, nil
	default:
		return false, fmt.Errorf("invalid borsh bool byte %d", b)
	}
}

func (r *borshWire) readU32() (uint32, error) {
	if r.remaining() < 4 {
		return 0, errors.New("borsh u32 truncated")
	}
	v := binary.LittleEndian.Uint32(r.b[r.p : r.p+4])
	r.p += 4
	return v, nil
}

func (r *borshWire) readU64() (uint64, error) {
	if r.remaining() < 8 {
		return 0, errors.New("borsh u64 truncated")
	}
	v := binary.LittleEndian.Uint64(r.b[r.p : r.p+8])
	r.p += 8
	return v, nil
}

func (r *borshWire) readLen() (int, error) {
	n, err := r.readU32()
	if err != nil {
		return 0, err
	}
	if uint64(n) > uint64(r.remaining()) {
		return 0, errors.New("borsh length-prefixed field truncated")
	}
	return int(n), nil
}

func (r *borshWire) readBytes() ([]byte, error) {
	n, err := r.readLen()
	if err != nil {
		return nil, err
	}
	out := r.b[r.p : r.p+n]
	r.p += n
	return out, nil
}

func (r *borshWire) readString() (string, error) {
	b, err := r.readBytes()
	if err != nil {
		return "", err
	}
	if !utf8.Valid(b) {
		return "", errors.New("borsh string is not valid UTF-8")
	}
	return string(b), nil
}

func (r *borshWire) readOptionU32() (*uint32, error) {
	tag, err := r.readU8()
	if err != nil {
		return nil, err
	}
	switch tag {
	case 0:
		return nil, nil
	case 1:
		v, err := r.readU32()
		if err != nil {
			return nil, err
		}
		return &v, nil
	default:
		return nil, fmt.Errorf("invalid borsh Option tag %d", tag)
	}
}

func (r *borshWire) readOptionString() (*string, error) {
	tag, err := r.readU8()
	if err != nil {
		return nil, err
	}
	switch tag {
	case 0:
		return nil, nil
	case 1:
		s, err := r.readString()
		if err != nil {
			return nil, err
		}
		return &s, nil
	default:
		return nil, fmt.Errorf("invalid borsh Option tag %d", tag)
	}
}

func (r *borshWire) readHead() (WireHead, error) {
	typeTag, err := r.readU64()
	if err != nil {
		return WireHead{}, err
	}
	descID, err := r.readOptionU32()
	if err != nil {
		return WireHead{}, err
	}
	qn, err := r.readString()
	if err != nil {
		return WireHead{}, err
	}
	return WireHead{
		TypeTag:        typeTag,
		DescribeTypeID: descID,
		QualifiedName:  qn,
	}, nil
}

func decodeSignedBytesLE(b []byte) *big.Int {
	if len(b) == 0 {
		return big.NewInt(0)
	}
	if b[len(b)-1]&0x80 == 0 {
		be := make([]byte, len(b))
		for i := range b {
			be[len(b)-1-i] = b[i]
		}
		return new(big.Int).SetBytes(be)
	}
	// Negative two's-complement little-endian: invert bytes and add 1.
	mag := make([]byte, len(b))
	carry := uint16(1)
	for i := range b {
		sum := uint16(^b[i]) + carry
		mag[len(b)-1-i] = byte(sum)
		carry = sum >> 8
	}
	return new(big.Int).Neg(new(big.Int).SetBytes(mag))
}

func (r *borshWire) readLiteral() (LiteralValue, error) {
	tag, err := r.readU8()
	if err != nil {
		return LiteralValue{}, err
	}
	switch tag {
	case 0:
		v, err := r.readU64()
		if err != nil {
			return LiteralValue{}, err
		}
		return LiteralValue{Kind: LiteralInt, Int: int64(v)}, nil
	case 1:
		raw, err := r.readBytes()
		if err != nil {
			return LiteralValue{}, err
		}
		return LiteralValue{Kind: LiteralBigint, Bigint: decodeSignedBytesLE(raw)}, nil
	case 2:
		s, err := r.readString()
		if err != nil {
			return LiteralValue{}, err
		}
		return LiteralValue{Kind: LiteralFloat, Float: s}, nil
	case 3:
		s, err := r.readString()
		if err != nil {
			return LiteralValue{}, err
		}
		return LiteralValue{Kind: LiteralString, String: s}, nil
	case 4:
		v, err := r.readBool()
		if err != nil {
			return LiteralValue{}, err
		}
		return LiteralValue{Kind: LiteralBool, Bool: v}, nil
	default:
		return LiteralValue{}, fmt.Errorf("invalid borsh Literal discriminant %d", tag)
	}
}

func (r *borshWire) readRealizedTySlice(depth int) ([]*RealizedTy, error) {
	n, err := r.readLen()
	if err != nil {
		return nil, err
	}
	if n == 0 {
		return nil, nil
	}
	out := make([]*RealizedTy, n)
	for i := 0; i < n; i++ {
		ty, err := r.readRealizedTy(depth)
		if err != nil {
			return nil, err
		}
		out[i] = ty
	}
	return out, nil
}

func (r *borshWire) readRealizedTy(depth int) (*RealizedTy, error) {
	if depth > maxRealizedTyWireDepth {
		return nil, fmt.Errorf("RealizedTy nested deeper than %d levels", maxRealizedTyWireDepth)
	}
	tag, err := r.readU8()
	if err != nil {
		return nil, err
	}
	switch tag {
	case 0:
		return RTInt(), nil
	case 1:
		return RTBigint(), nil
	case 2:
		return RTFloat(), nil
	case 3:
		return RTString(), nil
	case 4:
		return RTBool(), nil
	case 5:
		return RTNull(), nil
	case 6:
		return RTUint8Array(), nil
	case 8:
		lit, err := r.readLiteral()
		if err != nil {
			return nil, err
		}
		fTag, err := r.readU8()
		if err != nil {
			return nil, err
		}
		var freshness Freshness
		switch fTag {
		case 0:
			freshness = FreshnessFresh
		case 1:
			freshness = FreshnessRegular
		default:
			return nil, fmt.Errorf("invalid borsh Freshness discriminant %d", fTag)
		}
		return &RealizedTy{Kind: RealizedTyLiteral, Literal: lit, Freshness: freshness}, nil
	case 9:
		head, err := r.readHead()
		if err != nil {
			return nil, err
		}
		args, err := r.readRealizedTySlice(depth + 1)
		if err != nil {
			return nil, err
		}
		return RTClass(head, args...), nil
	case 10:
		head, err := r.readHead()
		if err != nil {
			return nil, err
		}
		generics, err := r.readRealizedTySlice(depth + 1)
		if err != nil {
			return nil, err
		}
		nAssoc, err := r.readLen()
		if err != nil {
			return nil, err
		}
		var assoc []AssociatedTypeBinding
		if nAssoc > 0 {
			assoc = make([]AssociatedTypeBinding, nAssoc)
			for i := 0; i < nAssoc; i++ {
				name, err := r.readString()
				if err != nil {
					return nil, err
				}
				ty, err := r.readRealizedTy(depth + 1)
				if err != nil {
					return nil, err
				}
				assoc[i] = AssociatedTypeBinding{Name: name, Ty: ty}
			}
		}
		return RTInterface(head, generics, assoc), nil
	case 11:
		head, err := r.readHead()
		if err != nil {
			return nil, err
		}
		return RTEnum(head), nil
	case 12:
		head, err := r.readHead()
		if err != nil {
			return nil, err
		}
		variant, err := r.readString()
		if err != nil {
			return nil, err
		}
		return RTEnumVariant(head, variant), nil
	case 13:
		elem, err := r.readRealizedTy(depth + 1)
		if err != nil {
			return nil, err
		}
		return RTList(elem), nil
	case 14:
		key, err := r.readRealizedTy(depth + 1)
		if err != nil {
			return nil, err
		}
		val, err := r.readRealizedTy(depth + 1)
		if err != nil {
			return nil, err
		}
		return RTMap(key, val), nil
	case 15:
		members, err := r.readRealizedTySlice(depth + 1)
		if err != nil {
			return nil, err
		}
		return &RealizedTy{Kind: RealizedTyUnion, Members: members}, nil
	case 16:
		nParams, err := r.readLen()
		if err != nil {
			return nil, err
		}
		var params []FunctionParamTy
		if nParams > 0 {
			params = make([]FunctionParamTy, nParams)
			for i := 0; i < nParams; i++ {
				name, err := r.readOptionString()
				if err != nil {
					return nil, err
				}
				ty, err := r.readRealizedTy(depth + 1)
				if err != nil {
					return nil, err
				}
				mTag, err := r.readU8()
				if err != nil {
					return nil, err
				}
				var mode FunctionParamMode
				switch mTag {
				case 0:
					mode = FunctionParamRequired
				case 1:
					mode = FunctionParamOptional
				default:
					return nil, fmt.Errorf("invalid borsh FunctionParamMode discriminant %d", mTag)
				}
				params[i] = FunctionParamTy{Name: name, Ty: ty, Mode: mode}
			}
		}
		ret, err := r.readRealizedTy(depth + 1)
		if err != nil {
			return nil, err
		}
		throws, err := r.readRealizedTy(depth + 1)
		if err != nil {
			return nil, err
		}
		return RTFunction(params, ret, throws), nil
	case 17:
		val, err := r.readRealizedTy(depth + 1)
		if err != nil {
			return nil, err
		}
		throws, err := r.readRealizedTy(depth + 1)
		if err != nil {
			return nil, err
		}
		return RTFuture(val, throws), nil
	case 19:
		return RTType(), nil
	case 20:
		return RTResource(), nil
	case 21:
		return RTPromptAst(), nil
	case 24:
		head, err := r.readHead()
		if err != nil {
			return nil, err
		}
		return RTTypeAlias(head), nil
	case 27:
		return RTUnknown(), nil
	case 28:
		return RTNever(), nil
	case 38:
		elems, err := r.readRealizedTySlice(depth + 1)
		if err != nil {
			return nil, err
		}
		return RTTuple(elems...), nil
	default:
		return nil, fmt.Errorf("unknown borsh RealizedTy discriminant %d", tag)
	}
}

// DecodeRealizedTy decodes a `baml_type::RealizedTy<WireHead>` from Borsh binary wire bytes.
func DecodeRealizedTy(buf []byte) (*RealizedTy, error) {
	r := borshWire{b: buf}
	ty, err := r.readRealizedTy(1)
	if err != nil {
		return nil, err
	}
	if r.remaining() != 0 {
		return nil, fmt.Errorf("trailing %d bytes after RealizedTy", r.remaining())
	}
	return ty, nil
}
