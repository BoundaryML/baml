package bamllib

// The canonical order of a union's members (crate README, "Union member
// numbers"): the library numbers a flat union's members in this order,
// whatever order and place the union is written in. Generated code knows the
// numbers of its plain unions when it is generated (the generator computes
// them with baml_sdkgen_types); a union with a type-parameter arm learns its
// members only at run time, so the runtime orders them here, by the same
// rule, against the same test cases (bex2_boundary/tests/fixtures/
// union_order.json).

import (
	"encoding/json"
	"math"
	"math/big"
	"sort"
	"strconv"
	"strings"
)

// kindOrder is the order of the kinds.
var kindOrder = map[string]int{
	"null": 0, "bool": 1, "int": 2, "float": 3, "string": 4, "bytes": 5, "bigint": 6,
	"literal": 7, "enum": 8, "class": 9, "interface": 10, "host_value": 11, "list": 12,
	"map": 13, "tuple": 14, "optional": 15, "union": 16, "function": 17, "future": 18,
	"unknown": 19, "never": 20, "type": 21, "erased": 22,
}

// canonicalOrder is the indexes of members in the canonical order.
func canonicalOrder(p *Program, members []*TypeNode) []int {
	order := make([]int, len(members))
	for i := range order {
		order[i] = i
	}
	sort.SliceStable(order, func(a, b int) bool { return compareTypes(p, members[order[a]], members[order[b]]) < 0 })
	return order
}

func cmpInt(a, b int) int {
	switch {
	case a < b:
		return -1
	case a > b:
		return 1
	}
	return 0
}

// compareTypes compares two member types as describe writes them.
func compareTypes(p *Program, a, b *TypeNode) int {
	if a == nil || b == nil {
		return cmpInt(boolInt(a != nil), boolInt(b != nil))
	}
	if c := cmpInt(kindRank(a.Kind), kindRank(b.Kind)); c != 0 {
		return c
	}
	switch a.Kind {
	case "literal":
		return compareLiterals(a, b)
	case "enum":
		if c := strings.Compare(qualifiedName(p, a), qualifiedName(p, b)); c != 0 {
			return c
		}
		// The whole enum before any of its variants, variants by index.
		switch {
		case a.Variant == nil && b.Variant == nil:
			return 0
		case a.Variant == nil:
			return -1
		case b.Variant == nil:
			return 1
		}
		return cmpInt(*a.Variant, *b.Variant)
	case "class":
		if c := strings.Compare(qualifiedName(p, a), qualifiedName(p, b)); c != 0 {
			return c
		}
		return compareLists(p, a.Args, b.Args)
	case "interface":
		return strings.Compare(qualifiedName(p, a), qualifiedName(p, b))
	case "list", "optional":
		return compareTypes(p, a.Of, b.Of)
	case "map":
		if c := compareTypes(p, a.Key, b.Key); c != 0 {
			return c
		}
		return compareTypes(p, a.MapValue(), b.MapValue())
	case "tuple":
		return compareLists(p, a.Items, b.Items)
	case "union":
		// Each union in its own canonical order.
		return compareLists(p, sortedMembers(p, a.Members), sortedMembers(p, b.Members))
	case "function":
		sa, sb := signatureOf(a), signatureOf(b)
		if c := compareLists(p, sa.Params, sb.Params); c != 0 {
			return c
		}
		if c := compareTypes(p, sa.Returns, sb.Returns); c != 0 {
			return c
		}
		return compareTypes(p, sa.Throws, sb.Throws)
	case "future":
		if c := compareTypes(p, a.Of, b.Of); c != 0 {
			return c
		}
		return compareTypes(p, a.Throws, b.Throws)
	case "erased":
		switch {
		case a.TypeParam == nil && b.TypeParam == nil:
			return 0
		case a.TypeParam == nil:
			return -1
		case b.TypeParam == nil:
			return 1
		}
		return cmpInt(*a.TypeParam, *b.TypeParam)
	}
	return 0
}

func boolInt(b bool) int {
	if b {
		return 1
	}
	return 0
}

func kindRank(kind string) int {
	if r, ok := kindOrder[kind]; ok {
		return r
	}
	return len(kindOrder)
}

// compareLists compares by length, then item by item.
func compareLists(p *Program, a, b []*TypeNode) int {
	if c := cmpInt(len(a), len(b)); c != 0 {
		return c
	}
	for i := range a {
		if c := compareTypes(p, a[i], b[i]); c != 0 {
			return c
		}
	}
	return 0
}

func sortedMembers(p *Program, members []*TypeNode) []*TypeNode {
	order := canonicalOrder(p, members)
	out := make([]*TypeNode, len(order))
	for i, index := range order {
		out[i] = members[index]
	}
	return out
}

func signatureOf(n *TypeNode) *TypeNode {
	if n.Signature != nil {
		return n.Signature
	}
	return n
}

// qualifiedName is a class's, enum's or interface's qualified name: its
// own, or its entry's in describe's types.
func qualifiedName(p *Program, n *TypeNode) string {
	if n.QualifiedName != "" {
		return n.QualifiedName
	}
	if n.ID != nil && p != nil && p.lib != nil && int(*n.ID) < len(p.lib.desc.Types) {
		return p.lib.desc.Types[*n.ID].QualifiedName
	}
	return n.Name
}

// literalSort is the sort of a literal: bool, int, float, string, bigint.
func literalSort(n *TypeNode) int {
	if n.Bigint {
		return 4
	}
	text := strings.TrimSpace(string(n.Value))
	switch {
	case text == "true" || text == "false":
		return 0
	case strings.HasPrefix(text, "\""):
		return 3
	case strings.ContainsAny(text, ".eE"):
		return 2
	}
	return 1
}

func compareLiterals(a, b *TypeNode) int {
	sa, sb := literalSort(a), literalSort(b)
	if c := cmpInt(sa, sb); c != 0 {
		return c
	}
	ta, tb := strings.TrimSpace(string(a.Value)), strings.TrimSpace(string(b.Value))
	switch sa {
	case 0: // false before true
		return cmpInt(boolInt(ta == "true"), boolInt(tb == "true"))
	case 1, 4: // by numeric value
		var x, y big.Int
		x.SetString(strings.Trim(ta, "\""), 10)
		y.SetString(strings.Trim(tb, "\""), 10)
		return x.Cmp(&y)
	case 2:
		x, err := strconv.ParseFloat(ta, 64)
		if err != nil {
			x = math.NaN()
		}
		y, err := strconv.ParseFloat(tb, 64)
		if err != nil {
			y = math.NaN()
		}
		return totalCmpFloat64(x, y)
	case 3: // by UTF-8 bytes
		var x, y string
		_ = json.Unmarshal(a.Value, &x)
		_ = json.Unmarshal(b.Value, &y)
		return strings.Compare(x, y)
	}
	return 0
}

// totalCmpFloat64 matches Rust's f64::total_cmp (IEEE 754 totalOrder):
// -NaN < -Inf < ... < -0.0 < +0.0 < ... < +Inf < +NaN.
func totalCmpFloat64(x, y float64) int {
	bx := int64(math.Float64bits(x))
	by := int64(math.Float64bits(y))
	bx ^= int64(uint64(bx>>63) >> 1)
	by ^= int64(uint64(by>>63) >> 1)
	switch {
	case bx < by:
		return -1
	case bx > by:
		return 1
	}
	return 0
}
