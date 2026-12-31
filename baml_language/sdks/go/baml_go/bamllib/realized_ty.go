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
	var raw rawRealizedTy
	if err := raw.merge(buf, 0); err != nil {
		return nil, err
	}
	return raw.finish()
}

func decodeUnit(buf []byte) error {
	r := pbWire{b: buf}
	for !r.eof() {
		_, wt, err := r.readTag()
		if err != nil {
			return err
		}
		if err := r.skipField(wt); err != nil {
			return err
		}
	}
	return nil
}

type rawRealizedTy struct {
	tag         uint32 // 0 = unset, otherwise active oneof field number
	literal     *rawLiteralTy
	classTy     *rawClassTy
	ifaceTy     *rawInterfaceTy
	head        *rawNominalHead // used for enum_ty (12) and type_alias_ty (25)
	enumVariant *rawEnumVariantTy
	listElem    *rawRealizedTy
	mapTy       *rawMapTy
	unionTy     *rawUnionTy
	fnTy        *rawFunctionTy
	futureTy    *rawFutureTy
	tupleTy     *rawTupleTy
}

func (t *rawRealizedTy) reset(tag uint32) {
	*t = rawRealizedTy{tag: tag}
}

func (t *rawRealizedTy) merge(buf []byte, depth int) error {
	if depth > MaxDepth {
		return fmt.Errorf("RealizedTyPb nested deeper than %d levels", MaxDepth)
	}
	r := pbWire{b: buf}
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return err
		}
		switch fn {
		case 1, 2, 3, 4, 5, 6, 7, 20, 21, 22, 28, 29:
			if wt != 2 {
				return fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if err := decodeUnit(sub); err != nil {
				return err
			}
			if t.tag != fn {
				t.reset(fn)
			}
		case 9:
			if wt != 2 {
				return fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if t.tag != 9 {
				t.reset(9)
				t.literal = &rawLiteralTy{}
			}
			if err := t.literal.merge(sub); err != nil {
				return err
			}
		case 10:
			if wt != 2 {
				return fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if t.tag != 10 {
				t.reset(10)
				t.classTy = &rawClassTy{}
			}
			if err := t.classTy.merge(sub, depth+1); err != nil {
				return err
			}
		case 11:
			if wt != 2 {
				return fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if t.tag != 11 {
				t.reset(11)
				t.ifaceTy = &rawInterfaceTy{}
			}
			if err := t.ifaceTy.merge(sub, depth+1); err != nil {
				return err
			}
		case 12:
			if wt != 2 {
				return fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if t.tag != 12 {
				t.reset(12)
				t.head = &rawNominalHead{}
			}
			if err := t.head.merge(sub); err != nil {
				return err
			}
		case 13:
			if wt != 2 {
				return fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if t.tag != 13 {
				t.reset(13)
				t.enumVariant = &rawEnumVariantTy{}
			}
			if err := t.enumVariant.merge(sub); err != nil {
				return err
			}
		case 14:
			if wt != 2 {
				return fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if t.tag != 14 {
				t.reset(14)
				t.listElem = &rawRealizedTy{}
			}
			if err := t.listElem.merge(sub, depth+1); err != nil {
				return err
			}
		case 15:
			if wt != 2 {
				return fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if t.tag != 15 {
				t.reset(15)
				t.mapTy = &rawMapTy{}
			}
			if err := t.mapTy.merge(sub, depth+1); err != nil {
				return err
			}
		case 16:
			if wt != 2 {
				return fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if t.tag != 16 {
				t.reset(16)
				t.unionTy = &rawUnionTy{}
			}
			if err := t.unionTy.merge(sub, depth+1); err != nil {
				return err
			}
		case 17:
			if wt != 2 {
				return fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if t.tag != 17 {
				t.reset(17)
				t.fnTy = &rawFunctionTy{}
			}
			if err := t.fnTy.merge(sub, depth+1); err != nil {
				return err
			}
		case 18:
			if wt != 2 {
				return fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if t.tag != 18 {
				t.reset(18)
				t.futureTy = &rawFutureTy{}
			}
			if err := t.futureTy.merge(sub, depth+1); err != nil {
				return err
			}
		case 25:
			if wt != 2 {
				return fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if t.tag != 25 {
				t.reset(25)
				t.head = &rawNominalHead{}
			}
			if err := t.head.merge(sub); err != nil {
				return err
			}
		case 39:
			if wt != 2 {
				return fmt.Errorf("RealizedTyPb field %d expected wire type 2, got %d", fn, wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if t.tag != 39 {
				t.reset(39)
				t.tupleTy = &rawTupleTy{}
			}
			if err := t.tupleTy.merge(sub, depth+1); err != nil {
				return err
			}
		default:
			if err := r.skipField(wt); err != nil {
				return err
			}
		}
	}
	return nil
}

func (t *rawRealizedTy) finish() (*RealizedTy, error) {
	switch t.tag {
	case 1:
		return RTInt(), nil
	case 2:
		return RTBigint(), nil
	case 3:
		return RTFloat(), nil
	case 4:
		return RTString(), nil
	case 5:
		return RTBool(), nil
	case 6:
		return RTNull(), nil
	case 7:
		return RTUint8Array(), nil
	case 9:
		return t.literal.finish()
	case 10:
		return t.classTy.finish()
	case 11:
		return t.ifaceTy.finish()
	case 12:
		return RTEnum(t.head.finish()), nil
	case 13:
		return t.enumVariant.finish()
	case 14:
		elem, err := t.listElem.finish()
		if err != nil {
			return nil, err
		}
		return RTList(elem), nil
	case 15:
		return t.mapTy.finish()
	case 16:
		return t.unionTy.finish()
	case 17:
		return t.fnTy.finish()
	case 18:
		return t.futureTy.finish()
	case 20:
		return RTType(), nil
	case 21:
		return RTResource(), nil
	case 22:
		return RTPromptAst(), nil
	case 25:
		return RTTypeAlias(t.head.finish()), nil
	case 28:
		return RTUnknown(), nil
	case 29:
		return RTNever(), nil
	case 39:
		return t.tupleTy.finish()
	default:
		return nil, errors.New("missing required oneof `kind` in `RealizedTyPb`")
	}
}

type rawNominalHead struct {
	head WireHead
}

func (h *rawNominalHead) merge(buf []byte) error {
	r := pbWire{b: buf}
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return err
		}
		switch fn {
		case 1:
			if wt != 0 {
				return fmt.Errorf("NominalHeadPb.type_tag expected wire type 0, got %d", wt)
			}
			v, err := r.readVarint()
			if err != nil {
				return err
			}
			h.head.TypeTag = v
		case 2:
			if wt != 0 {
				return fmt.Errorf("NominalHeadPb.describe_type_id expected wire type 0, got %d", wt)
			}
			v, err := r.readVarint()
			if err != nil {
				return err
			}
			id := uint32(v)
			h.head.DescribeTypeID = &id
		case 3:
			if wt != 2 {
				return fmt.Errorf("NominalHeadPb.qualified_name expected wire type 2, got %d", wt)
			}
			s, err := r.readString()
			if err != nil {
				return err
			}
			h.head.QualifiedName = s
		default:
			if err := r.skipField(wt); err != nil {
				return err
			}
		}
	}
	return nil
}

func (h *rawNominalHead) finish() WireHead {
	return h.head.clone()
}

type rawBigInt struct {
	negative bool
	mag      []byte
}

func (b *rawBigInt) merge(buf []byte) error {
	r := pbWire{b: buf}
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return err
		}
		switch fn {
		case 1:
			if wt != 0 {
				return fmt.Errorf("BigIntPb.negative expected wire type 0, got %d", wt)
			}
			v, err := r.readVarint()
			if err != nil {
				return err
			}
			b.negative = v != 0
		case 2:
			if wt != 2 {
				return fmt.Errorf("BigIntPb.magnitude_le expected wire type 2, got %d", wt)
			}
			raw, err := r.readBytes()
			if err != nil {
				return err
			}
			b.mag = raw
		default:
			if err := r.skipField(wt); err != nil {
				return err
			}
		}
	}
	return nil
}

func (b *rawBigInt) finish() *big.Int {
	mag := b.mag
	for len(mag) > 0 && mag[len(mag)-1] == 0 {
		mag = mag[:len(mag)-1]
	}
	if len(mag) == 0 {
		return big.NewInt(0)
	}
	be := make([]byte, len(mag))
	for i := range mag {
		be[len(mag)-1-i] = mag[i]
	}
	x := new(big.Int).SetBytes(be)
	if b.negative {
		x.Neg(x)
	}
	return x
}

type rawLiteralValue struct {
	tag       uint32 // 0 = unset, 1..5 = active oneof field number
	intVal    int64
	bigintVal *rawBigInt
	floatVal  string
	stringVal string
	boolVal   bool
}

func (l *rawLiteralValue) reset(tag uint32) {
	*l = rawLiteralValue{tag: tag}
}

func (l *rawLiteralValue) merge(buf []byte) error {
	r := pbWire{b: buf}
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return err
		}
		switch fn {
		case 1:
			if wt != 0 {
				return fmt.Errorf("LiteralValuePb.int_val expected wire type 0, got %d", wt)
			}
			v, err := r.readVarint()
			if err != nil {
				return err
			}
			l.reset(1)
			l.intVal = int64(v)
		case 2:
			if wt != 2 {
				return fmt.Errorf("LiteralValuePb.bigint_val expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if l.tag != 2 {
				l.reset(2)
				l.bigintVal = &rawBigInt{}
			}
			if err := l.bigintVal.merge(sub); err != nil {
				return err
			}
		case 3:
			if wt != 2 {
				return fmt.Errorf("LiteralValuePb.float_val expected wire type 2, got %d", wt)
			}
			s, err := r.readString()
			if err != nil {
				return err
			}
			l.reset(3)
			l.floatVal = s
		case 4:
			if wt != 2 {
				return fmt.Errorf("LiteralValuePb.string_val expected wire type 2, got %d", wt)
			}
			s, err := r.readString()
			if err != nil {
				return err
			}
			l.reset(4)
			l.stringVal = s
		case 5:
			if wt != 0 {
				return fmt.Errorf("LiteralValuePb.bool_val expected wire type 0, got %d", wt)
			}
			v, err := r.readVarint()
			if err != nil {
				return err
			}
			l.reset(5)
			l.boolVal = v != 0
		default:
			if err := r.skipField(wt); err != nil {
				return err
			}
		}
	}
	return nil
}

func (l *rawLiteralValue) finish() (LiteralValue, error) {
	switch l.tag {
	case 1:
		return LiteralValue{Kind: LiteralInt, Int: l.intVal}, nil
	case 2:
		return LiteralValue{Kind: LiteralBigint, Bigint: l.bigintVal.finish()}, nil
	case 3:
		return LiteralValue{Kind: LiteralFloat, Float: l.floatVal}, nil
	case 4:
		return LiteralValue{Kind: LiteralString, String: l.stringVal}, nil
	case 5:
		return LiteralValue{Kind: LiteralBool, Bool: l.boolVal}, nil
	default:
		return LiteralValue{}, errors.New("missing required oneof `value` in `LiteralValuePb`")
	}
}

type rawLiteralTy struct {
	literal   *rawLiteralValue
	freshness uint64
}

func (l *rawLiteralTy) merge(buf []byte) error {
	r := pbWire{b: buf}
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return err
		}
		switch fn {
		case 1:
			if wt != 2 {
				return fmt.Errorf("LiteralTyPb.literal expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if l.literal == nil {
				l.literal = &rawLiteralValue{}
			}
			if err := l.literal.merge(sub); err != nil {
				return err
			}
		case 2:
			if wt != 0 {
				return fmt.Errorf("LiteralTyPb.freshness expected wire type 0, got %d", wt)
			}
			v, err := r.readVarint()
			if err != nil {
				return err
			}
			l.freshness = v
		default:
			if err := r.skipField(wt); err != nil {
				return err
			}
		}
	}
	return nil
}

func (l *rawLiteralTy) finish() (*RealizedTy, error) {
	if l.literal == nil {
		return nil, errors.New("missing required submessage `LiteralValuePb`")
	}
	lit, err := l.literal.finish()
	if err != nil {
		return nil, err
	}
	var fresh Freshness
	switch l.freshness {
	case 0:
		fresh = FreshnessRegular
	case 1:
		fresh = FreshnessFresh
	default:
		return nil, fmt.Errorf("invalid FreshnessPb value %d", l.freshness)
	}
	return &RealizedTy{Kind: RealizedTyLiteral, Literal: lit, Freshness: fresh}, nil
}

type rawClassTy struct {
	head     *rawNominalHead
	typeArgs []*rawRealizedTy
}

func (c *rawClassTy) merge(buf []byte, depth int) error {
	r := pbWire{b: buf}
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return err
		}
		switch fn {
		case 1:
			if wt != 2 {
				return fmt.Errorf("ClassTyPb.head expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if c.head == nil {
				c.head = &rawNominalHead{}
			}
			if err := c.head.merge(sub); err != nil {
				return err
			}
		case 2:
			if wt != 2 {
				return fmt.Errorf("ClassTyPb.type_args expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			arg := &rawRealizedTy{}
			if err := arg.merge(sub, depth); err != nil {
				return err
			}
			c.typeArgs = append(c.typeArgs, arg)
		default:
			if err := r.skipField(wt); err != nil {
				return err
			}
		}
	}
	return nil
}

func (c *rawClassTy) finish() (*RealizedTy, error) {
	if c.head == nil {
		return nil, errors.New("missing required submessage `NominalHeadPb` in `ClassTyPb`")
	}
	var args []*RealizedTy
	if len(c.typeArgs) > 0 {
		args = make([]*RealizedTy, len(c.typeArgs))
		for i, a := range c.typeArgs {
			ty, err := a.finish()
			if err != nil {
				return nil, err
			}
			args[i] = ty
		}
	}
	return &RealizedTy{Kind: RealizedTyClass, Head: c.head.finish(), TypeArgs: args}, nil
}

type rawAssociatedTypeBinding struct {
	name string
	ty   *rawRealizedTy
}

func (a *rawAssociatedTypeBinding) merge(buf []byte, depth int) error {
	r := pbWire{b: buf}
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return err
		}
		switch fn {
		case 1:
			if wt != 2 {
				return fmt.Errorf("AssociatedTypeBindingPb.name expected wire type 2, got %d", wt)
			}
			s, err := r.readString()
			if err != nil {
				return err
			}
			a.name = s
		case 2:
			if wt != 2 {
				return fmt.Errorf("AssociatedTypeBindingPb.ty expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if a.ty == nil {
				a.ty = &rawRealizedTy{}
			}
			if err := a.ty.merge(sub, depth); err != nil {
				return err
			}
		default:
			if err := r.skipField(wt); err != nil {
				return err
			}
		}
	}
	return nil
}

func (a *rawAssociatedTypeBinding) finish() (AssociatedTypeBinding, error) {
	if a.ty == nil {
		return AssociatedTypeBinding{}, errors.New("missing required `ty` in `AssociatedTypeBindingPb`")
	}
	ty, err := a.ty.finish()
	if err != nil {
		return AssociatedTypeBinding{}, err
	}
	return AssociatedTypeBinding{Name: a.name, Ty: ty}, nil
}

type rawInterfaceTy struct {
	head     *rawNominalHead
	generics []*rawRealizedTy
	assoc    []*rawAssociatedTypeBinding
}

func (i *rawInterfaceTy) merge(buf []byte, depth int) error {
	r := pbWire{b: buf}
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return err
		}
		switch fn {
		case 1:
			if wt != 2 {
				return fmt.Errorf("InterfaceTyPb.head expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if i.head == nil {
				i.head = &rawNominalHead{}
			}
			if err := i.head.merge(sub); err != nil {
				return err
			}
		case 2:
			if wt != 2 {
				return fmt.Errorf("InterfaceTyPb.generics expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			g := &rawRealizedTy{}
			if err := g.merge(sub, depth); err != nil {
				return err
			}
			i.generics = append(i.generics, g)
		case 3:
			if wt != 2 {
				return fmt.Errorf("InterfaceTyPb.associated_types expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			b := &rawAssociatedTypeBinding{}
			if err := b.merge(sub, depth); err != nil {
				return err
			}
			i.assoc = append(i.assoc, b)
		default:
			if err := r.skipField(wt); err != nil {
				return err
			}
		}
	}
	return nil
}

func (i *rawInterfaceTy) finish() (*RealizedTy, error) {
	if i.head == nil {
		return nil, errors.New("missing required submessage `NominalHeadPb` in `InterfaceTyPb`")
	}
	var generics []*RealizedTy
	if len(i.generics) > 0 {
		generics = make([]*RealizedTy, len(i.generics))
		for idx, g := range i.generics {
			ty, err := g.finish()
			if err != nil {
				return nil, err
			}
			generics[idx] = ty
		}
	}
	var assoc []AssociatedTypeBinding
	if len(i.assoc) > 0 {
		assoc = make([]AssociatedTypeBinding, len(i.assoc))
		for idx, b := range i.assoc {
			binding, err := b.finish()
			if err != nil {
				return nil, err
			}
			assoc[idx] = binding
		}
	}
	return &RealizedTy{
		Kind:            RealizedTyInterface,
		Head:            i.head.finish(),
		Generics:        generics,
		AssociatedTypes: assoc,
	}, nil
}

type rawEnumVariantTy struct {
	head    *rawNominalHead
	variant string
}

func (e *rawEnumVariantTy) merge(buf []byte) error {
	r := pbWire{b: buf}
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return err
		}
		switch fn {
		case 1:
			if wt != 2 {
				return fmt.Errorf("EnumVariantTyPb.head expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if e.head == nil {
				e.head = &rawNominalHead{}
			}
			if err := e.head.merge(sub); err != nil {
				return err
			}
		case 2:
			if wt != 2 {
				return fmt.Errorf("EnumVariantTyPb.variant expected wire type 2, got %d", wt)
			}
			s, err := r.readString()
			if err != nil {
				return err
			}
			e.variant = s
		default:
			if err := r.skipField(wt); err != nil {
				return err
			}
		}
	}
	return nil
}

func (e *rawEnumVariantTy) finish() (*RealizedTy, error) {
	if e.head == nil {
		return nil, errors.New("missing required submessage `NominalHeadPb` in `EnumVariantTyPb`")
	}
	return RTEnumVariant(e.head.finish(), e.variant), nil
}

type rawMapTy struct {
	key *rawRealizedTy
	val *rawRealizedTy
}

func (m *rawMapTy) merge(buf []byte, depth int) error {
	r := pbWire{b: buf}
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return err
		}
		switch fn {
		case 1:
			if wt != 2 {
				return fmt.Errorf("MapTyPb.key expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if m.key == nil {
				m.key = &rawRealizedTy{}
			}
			if err := m.key.merge(sub, depth); err != nil {
				return err
			}
		case 2:
			if wt != 2 {
				return fmt.Errorf("MapTyPb.value expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if m.val == nil {
				m.val = &rawRealizedTy{}
			}
			if err := m.val.merge(sub, depth); err != nil {
				return err
			}
		default:
			if err := r.skipField(wt); err != nil {
				return err
			}
		}
	}
	return nil
}

func (m *rawMapTy) finish() (*RealizedTy, error) {
	if m.key == nil || m.val == nil {
		return nil, errors.New("missing required `key` or `value` in `MapTyPb`")
	}
	key, err := m.key.finish()
	if err != nil {
		return nil, err
	}
	val, err := m.val.finish()
	if err != nil {
		return nil, err
	}
	return RTMap(key, val), nil
}

type rawUnionTy struct {
	members []*rawRealizedTy
}

func (u *rawUnionTy) merge(buf []byte, depth int) error {
	r := pbWire{b: buf}
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return err
		}
		switch fn {
		case 1:
			if wt != 2 {
				return fmt.Errorf("UnionTyPb.members expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			m := &rawRealizedTy{}
			if err := m.merge(sub, depth); err != nil {
				return err
			}
			u.members = append(u.members, m)
		default:
			if err := r.skipField(wt); err != nil {
				return err
			}
		}
	}
	return nil
}

func (u *rawUnionTy) finish() (*RealizedTy, error) {
	var members []*RealizedTy
	if len(u.members) > 0 {
		members = make([]*RealizedTy, len(u.members))
		for i, m := range u.members {
			ty, err := m.finish()
			if err != nil {
				return nil, err
			}
			members[i] = ty
		}
	}
	return &RealizedTy{Kind: RealizedTyUnion, Members: members}, nil
}

type rawFunctionParam struct {
	name *string
	ty   *rawRealizedTy
	mode uint64
}

func (p *rawFunctionParam) merge(buf []byte, depth int) error {
	r := pbWire{b: buf}
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return err
		}
		switch fn {
		case 1:
			if wt != 2 {
				return fmt.Errorf("FunctionParamTyPb.name expected wire type 2, got %d", wt)
			}
			s, err := r.readString()
			if err != nil {
				return err
			}
			p.name = &s
		case 2:
			if wt != 2 {
				return fmt.Errorf("FunctionParamTyPb.ty expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if p.ty == nil {
				p.ty = &rawRealizedTy{}
			}
			if err := p.ty.merge(sub, depth); err != nil {
				return err
			}
		case 3:
			if wt != 0 {
				return fmt.Errorf("FunctionParamTyPb.mode expected wire type 0, got %d", wt)
			}
			v, err := r.readVarint()
			if err != nil {
				return err
			}
			p.mode = v
		default:
			if err := r.skipField(wt); err != nil {
				return err
			}
		}
	}
	return nil
}

func (p *rawFunctionParam) finish() (FunctionParamTy, error) {
	if p.ty == nil {
		return FunctionParamTy{}, errors.New("missing required `ty` in `FunctionParamTyPb`")
	}
	ty, err := p.ty.finish()
	if err != nil {
		return FunctionParamTy{}, err
	}
	var mode FunctionParamMode
	switch p.mode {
	case 0:
		mode = FunctionParamRequired
	case 1:
		mode = FunctionParamOptional
	default:
		return FunctionParamTy{}, fmt.Errorf("invalid FunctionParamModePb value %d", p.mode)
	}
	return FunctionParamTy{Name: p.name, Ty: ty, Mode: mode}, nil
}

type rawFunctionTy struct {
	params []*rawFunctionParam
	ret    *rawRealizedTy
	throws *rawRealizedTy
}

func (f *rawFunctionTy) merge(buf []byte, depth int) error {
	r := pbWire{b: buf}
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return err
		}
		switch fn {
		case 1:
			if wt != 2 {
				return fmt.Errorf("FunctionTyPb.params expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			p := &rawFunctionParam{}
			if err := p.merge(sub, depth); err != nil {
				return err
			}
			f.params = append(f.params, p)
		case 2:
			if wt != 2 {
				return fmt.Errorf("FunctionTyPb.ret expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if f.ret == nil {
				f.ret = &rawRealizedTy{}
			}
			if err := f.ret.merge(sub, depth); err != nil {
				return err
			}
		case 3:
			if wt != 2 {
				return fmt.Errorf("FunctionTyPb.throws expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if f.throws == nil {
				f.throws = &rawRealizedTy{}
			}
			if err := f.throws.merge(sub, depth); err != nil {
				return err
			}
		default:
			if err := r.skipField(wt); err != nil {
				return err
			}
		}
	}
	return nil
}

func (f *rawFunctionTy) finish() (*RealizedTy, error) {
	if f.ret == nil || f.throws == nil {
		return nil, errors.New("missing required `ret` or `throws` in `FunctionTyPb`")
	}
	var params []FunctionParamTy
	if len(f.params) > 0 {
		params = make([]FunctionParamTy, len(f.params))
		for i, p := range f.params {
			fp, err := p.finish()
			if err != nil {
				return nil, err
			}
			params[i] = fp
		}
	}
	ret, err := f.ret.finish()
	if err != nil {
		return nil, err
	}
	throws, err := f.throws.finish()
	if err != nil {
		return nil, err
	}
	return RTFunction(params, ret, throws), nil
}

type rawFutureTy struct {
	val    *rawRealizedTy
	throws *rawRealizedTy
}

func (f *rawFutureTy) merge(buf []byte, depth int) error {
	r := pbWire{b: buf}
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return err
		}
		switch fn {
		case 1:
			if wt != 2 {
				return fmt.Errorf("FutureTyPb.value expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if f.val == nil {
				f.val = &rawRealizedTy{}
			}
			if err := f.val.merge(sub, depth); err != nil {
				return err
			}
		case 2:
			if wt != 2 {
				return fmt.Errorf("FutureTyPb.throws expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			if f.throws == nil {
				f.throws = &rawRealizedTy{}
			}
			if err := f.throws.merge(sub, depth); err != nil {
				return err
			}
		default:
			if err := r.skipField(wt); err != nil {
				return err
			}
		}
	}
	return nil
}

func (f *rawFutureTy) finish() (*RealizedTy, error) {
	if f.val == nil || f.throws == nil {
		return nil, errors.New("missing required `value` or `throws` in `FutureTyPb`")
	}
	val, err := f.val.finish()
	if err != nil {
		return nil, err
	}
	throws, err := f.throws.finish()
	if err != nil {
		return nil, err
	}
	return RTFuture(val, throws), nil
}

type rawTupleTy struct {
	elements []*rawRealizedTy
}

func (t *rawTupleTy) merge(buf []byte, depth int) error {
	r := pbWire{b: buf}
	for !r.eof() {
		fn, wt, err := r.readTag()
		if err != nil {
			return err
		}
		switch fn {
		case 1:
			if wt != 2 {
				return fmt.Errorf("TupleTyPb.elements expected wire type 2, got %d", wt)
			}
			sub, err := r.readBytes()
			if err != nil {
				return err
			}
			el := &rawRealizedTy{}
			if err := el.merge(sub, depth); err != nil {
				return err
			}
			t.elements = append(t.elements, el)
		default:
			if err := r.skipField(wt); err != nil {
				return err
			}
		}
	}
	return nil
}

func (t *rawTupleTy) finish() (*RealizedTy, error) {
	var elems []*RealizedTy
	if len(t.elements) > 0 {
		elems = make([]*RealizedTy, len(t.elements))
		for i, el := range t.elements {
			ty, err := el.finish()
			if err != nil {
				return nil, err
			}
			elems[i] = ty
		}
	}
	return RTTuple(elems...), nil
}
