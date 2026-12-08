package bamllib

import (
	"encoding/json"
	"fmt"
	"math"
	"slices"
	"sort"
	"strconv"
	"strings"
)

// Description is the JSON baml_lib_describe returns.
type Description struct {
	Format    int        `json:"format"`
	Functions []FuncDesc `json:"functions"`
	Types     []TypeDesc `json:"types"`
	// Capabilities: "call_options" (cancel tokens with a call),
	// "instantiate" (generic functions).
	Capabilities []string `json:"capabilities"`
}

func (d *Description) has(capability string) bool {
	for _, c := range d.Capabilities {
		if c == capability {
			return true
		}
	}
	return false
}

type FuncDesc struct {
	ID            uint32      `json:"id"`
	Name          string      `json:"name"`
	QualifiedName string      `json:"qualified_name"`
	Params        []ParamDesc `json:"params"`
	Returns       *TypeNode   `json:"returns"`
	Throws        *TypeNode   `json:"throws"`
	MayWait       bool        `json:"may_wait"`
	MethodOf      *uint32     `json:"method_of"`
	TypeParams    int         `json:"type_params"`
	// TypeParamNames name a generic function's type parameters, in order
	// (a method of a generic class: the class's first).
	TypeParamNames []string `json:"type_param_names"`
	// InstanceOf is the generic function a derived function instantiates.
	InstanceOf *uint32 `json:"instance_of"`
	// A method of an `implements` block: its class (as method_of), its
	// name, the interface with its arguments, and whether the body is the
	// interface's default. A host resolves such a method by these, never by
	// its name.
	Class     *uint32   `json:"class"`
	Method    string    `json:"method"`
	Interface *TypeNode `json:"interface"`
	Default   bool      `json:"default"`
}

type ParamDesc struct {
	Name       string    `json:"name"`
	Type       *TypeNode `json:"type"`
	HasDefault bool      `json:"has_default"`
}

type TypeDesc struct {
	ID            uint32      `json:"id"`
	Name          string      `json:"name"`
	QualifiedName string      `json:"qualified_name"`
	Kind          string      `json:"kind"`
	Fields        []FieldDesc `json:"fields"`
	Variants      []string    `json:"variants"`
	// TypeParams is how many type parameters a generic class has; its
	// fields name them as {"kind": "erased", "type_param": i}.
	TypeParams int `json:"type_params"`
}

type FieldDesc struct {
	Name string    `json:"name"`
	Type *TypeNode `json:"type"`
}

// TypeNode is one type of the description, as a tree.
type TypeNode struct {
	Kind    string          `json:"kind"`
	Of      *TypeNode       `json:"of"`
	Key     *TypeNode       `json:"key"`
	Value   json.RawMessage `json:"value"` // map value type, or a literal's value
	Items   []*TypeNode     `json:"items"`
	Members []*TypeNode     `json:"members"`
	ID      *uint32         `json:"id"`
	Name    string          `json:"name"`
	// Bigint marks a bigint literal (format 4): Value is its decimal text.
	Bigint bool `json:"bigint"`
	// A function type written in full (a whole parameter or result, format
	// 4): its parameter types, result and throws.
	Params  []*TypeNode `json:"params"`
	Returns *TypeNode   `json:"returns"`
	Throws  *TypeNode   `json:"throws"`
	Exact   bool        `json:"exact"`
	// Args are an instantiated generic class's type arguments.
	Args []*TypeNode `json:"args"`
	// TypeParam marks a type parameter (kind "erased") by its position.
	TypeParam *int `json:"type_param"`
	// QualifiedName names a class, enum or interface where a node carries
	// it itself (the shared union order test cases); describe gives ID.
	QualifiedName string `json:"qualified_name"`
	// Variant is an enum variant's index (an enum type narrowed to it).
	Variant *int `json:"variant"`
	// Signature is a function type inside another type: its parameters,
	// result and thrown type.
	Signature *TypeNode `json:"signature"`

	mapValue *TypeNode // parsed Value of a map
}

// MapValue is the value type of a map node.
func (n *TypeNode) MapValue() *TypeNode {
	if n.mapValue == nil && n.Kind == "map" && len(n.Value) > 0 {
		v := new(TypeNode)
		if err := json.Unmarshal(n.Value, v); err == nil {
			n.mapValue = v
		}
	}
	return n.mapValue
}

// key is the identity of a type used to match union members between the
// generated package and the library: the library lists the members of one
// union in an order of its own, which can differ between two places the same
// union appears, so the generated code names its members by key and learns
// the library's order when the library loads. The generator computes the same
// keys (sdkgen_go native.rs, `member_key`).
func (n *TypeNode) key(p *Program) string {
	if n == nil {
		return "unknown"
	}
	switch n.Kind {
	case "int", "float", "bool", "string", "null", "bigint", "unknown":
		return n.Kind
	case "bytes":
		return "bytes"
	case "interface":
		return "unknown"
	case "enum":
		return n.classKey(p)
	case "list":
		return "list(" + n.Of.key(p) + ")"
	case "optional":
		return "opt(" + n.Of.key(p) + ")"
	case "map":
		return "map(" + n.Key.key(p) + "," + n.MapValue().key(p) + ")"
	case "tuple":
		parts := make([]string, len(n.Items))
		for i, item := range n.Items {
			parts[i] = item.key(p)
		}
		return "tuple(" + strings.Join(parts, ",") + ")"
	case "union":
		// Sorted: the library orders the members of a union in an order of
		// its own, also inside another type.
		parts := make([]string, len(n.Members))
		for i, m := range n.Members {
			parts[i] = m.key(p)
		}
		sort.Strings(parts)
		return "union(" + strings.Join(parts, ",") + ")"
	case "function":
		// A function type inside another type carries its parts under
		// `signature`; a whole parameter or result, at the top.
		sig := n.signature()
		if sig.Returns == nil {
			return "function"
		}
		parts := make([]string, len(sig.Params))
		for i, param := range sig.Params {
			parts[i] = param.canonicalKey(p)
		}
		return "fn(" + strings.Join(parts, ",") + ")->" + sig.Returns.canonicalKey(p)
	case "host_value":
		return "host_value"
	case "class":
		if n.ID != nil && p != nil && int(*n.ID) < len(p.lib.desc.Types) && p.lib.desc.Types[*n.ID].Kind == "host_value" {
			return "host_value"
		}
		return n.classKey(p)
	case "literal":
		if n.Bigint {
			var s string
			_ = json.Unmarshal(n.Value, &s)
			return "lit:n:" + s
		}
		return literalKey(n.Value)
	default:
		return n.Kind
	}
}

func (n *TypeNode) classKey(p *Program) string {
	if n.ID != nil && p != nil && int(*n.ID) < len(p.lib.desc.Types) {
		return n.Kind + ":" + p.lib.desc.Types[*n.ID].QualifiedName
	}
	return n.Kind + ":" + n.Name
}

// literalKey renders a literal's JSON value: `lit:s:<string>`, `lit:i:<int>`,
// `lit:b:<bool>`, `lit:f:<IEEE bits in hex>` (a bigint literal is
// `lit:n:<decimal>`, see key).
func literalKey(raw json.RawMessage) string {
	text := strings.TrimSpace(string(raw))
	switch {
	case text == "true" || text == "false":
		return "lit:b:" + text
	case strings.HasPrefix(text, "\""):
		var s string
		if err := json.Unmarshal(raw, &s); err == nil {
			return "lit:s:" + s
		}
	case strings.ContainsAny(text, ".eE"):
		if f, err := strconv.ParseFloat(text, 64); err == nil {
			return "lit:f:" + strconv.FormatUint(math.Float64bits(f), 16)
		}
	default:
		if i, err := strconv.ParseInt(text, 10, 64); err == nil {
			return "lit:i:" + strconv.FormatInt(i, 10)
		}
	}
	return "lit:?" + text
}

// canonicalKey is the key of a whole parameter, result or field type,
// compared at load with the key the generator computed for the same
// position (sdkgen_go native.rs, `type_key`). The library describes unions
// flat (format 3: a nullable union is optional(union(...)), a union of one
// member is that member); the members are sorted here.
func (n *TypeNode) canonicalKey(p *Program) string {
	if n == nil {
		return "unknown"
	}
	switch n.Kind {
	case "optional":
		inner := n.Of.canonicalKey(p)
		if strings.HasPrefix(inner, "opt(") {
			return inner
		}
		return "opt(" + inner + ")"
	case "list":
		return "list(" + n.Of.canonicalKey(p) + ")"
	case "map":
		return "map(" + n.Key.canonicalKey(p) + "," + n.MapValue().canonicalKey(p) + ")"
	case "tuple":
		parts := make([]string, len(n.Items))
		for i, item := range n.Items {
			parts[i] = item.canonicalKey(p)
		}
		return "tuple(" + strings.Join(parts, ",") + ")"
	case "union":
		// Flat already (format 3): members are never unions, optionals or
		// null. Sorted, because the library's order is its own.
		keys := make([]string, len(n.Members))
		for i, m := range n.Members {
			keys[i] = m.canonicalKey(p)
		}
		sort.Strings(keys)
		keys = slices.Compact(keys)
		if len(keys) == 1 {
			// As the generator's type_key: one key left is that key.
			return keys[0]
		}
		return "union(" + strings.Join(keys, ",") + ")"
	default:
		return n.key(p)
	}
}

// holdsHandles reports whether a value of this type can hold a handle (a
// function value, a future, an opaque instance, or anything inside
// `unknown`). seen holds the classes already looked into (nil to start).
func (n *TypeNode) holdsHandles(p *Program, seen map[uint32]bool) bool {
	if n == nil {
		return false
	}
	switch n.Kind {
	case "function", "future", "unknown", "interface", "erased":
		return true
	case "class":
		if n.ID == nil || int(*n.ID) >= len(p.lib.desc.Types) {
			return false
		}
		t := &p.lib.desc.Types[*n.ID]
		if t.Kind == "opaque" {
			return true
		}
		if seen == nil {
			seen = map[uint32]bool{}
		}
		if seen[*n.ID] {
			return false
		}
		seen[*n.ID] = true
		for _, f := range t.Fields {
			if f.Type.holdsHandles(p, seen) {
				return true
			}
		}
		return false
	}
	if n.Of.holdsHandles(p, seen) || n.Key.holdsHandles(p, seen) || n.MapValue().holdsHandles(p, seen) {
		return true
	}
	for _, item := range n.Items {
		if item.holdsHandles(p, seen) {
			return true
		}
	}
	for _, m := range n.Members {
		if m.holdsHandles(p, seen) {
			return true
		}
	}
	return false
}

// prepare parses what TypeNode keeps lazily (map value types), once, before
// the description is shared between goroutines.
func (n *TypeNode) prepare() {
	if n == nil {
		return
	}
	n.Of.prepare()
	n.Key.prepare()
	n.Returns.prepare()
	n.Throws.prepare()
	n.Signature.prepare()
	for _, param := range n.Params {
		param.prepare()
	}
	n.MapValue().prepare()
	for _, item := range n.Items {
		item.prepare()
	}
	for _, m := range n.Members {
		m.prepare()
	}
}

func (d *Description) prepare() {
	for i := range d.Functions {
		f := &d.Functions[i]
		for _, param := range f.Params {
			param.Type.prepare()
		}
		f.Returns.prepare()
		f.Throws.prepare()
	}
	for i := range d.Types {
		for _, field := range d.Types[i].Fields {
			field.Type.prepare()
		}
	}
}

// signature is a function type's parts: at the top for a whole parameter
// or result, under `signature` for one inside another type.
func (n *TypeNode) signature() *TypeNode {
	if n.Returns == nil && n.Signature != nil {
		return n.Signature
	}
	return n
}

func (n *TypeNode) String() string {
	b, _ := json.Marshal(n)
	return string(b)
}

func (d *Description) funcByName(name string) (*FuncDesc, bool) {
	for i := range d.Functions {
		f := &d.Functions[i]
		if f.QualifiedName == name || (f.QualifiedName == "" && f.Name == name) {
			return f, true
		}
	}
	return nil, false
}

// implMethod finds method `method` of the `implements` block of the class
// whose qualified name is owner for the interface whose key (implementsKey)
// is iface.
func (d *Description) implMethod(p *Program, owner, method, iface string) (*FuncDesc, bool) {
	t, ok := d.typeByName(owner)
	if !ok {
		return nil, false
	}
	for i := range d.Functions {
		f := &d.Functions[i]
		if f.Class != nil && *f.Class == t.ID && f.Method == method && f.Interface != nil && f.Interface.implementsKey(p) == iface {
			return f, true
		}
	}
	return nil, false
}

// implementsKey names an interface with its arguments, as the generated
// manifest writes it: `Animal`, `Into<string>` (qualified name, then the
// arguments' canonical keys).
func (n *TypeNode) implementsKey(p *Program) string {
	name := n.Name
	if n.ID != nil && p != nil && int(*n.ID) < len(p.lib.desc.Types) {
		name = p.lib.desc.Types[*n.ID].QualifiedName
	}
	if len(n.Args) == 0 {
		return name
	}
	args := make([]string, len(n.Args))
	for i, a := range n.Args {
		args[i] = a.canonicalKey(p)
	}
	return name + "<" + strings.Join(args, ",") + ">"
}

// methodByName finds method `method` of the class whose qualified name is
// owner.
func (d *Description) methodByName(owner, method string) (*FuncDesc, bool) {
	t, ok := d.typeByName(owner)
	if !ok {
		return nil, false
	}
	for i := range d.Functions {
		f := &d.Functions[i]
		// An `implements` block's method (`<Dog as Animal>.speak`) is not
		// the class's own.
		if f.MethodOf != nil && *f.MethodOf == t.ID && f.Interface == nil && strings.HasSuffix(f.Name, "."+method) {
			return f, true
		}
	}
	return nil, false
}

func (d *Description) typeByName(name string) (*TypeDesc, bool) {
	for i := range d.Types {
		t := &d.Types[i]
		if t.QualifiedName == name {
			return t, true
		}
	}
	return nil, false
}

func mismatch(format string, args ...any) error {
	return fmt.Errorf("the BAML library does not match the generated package (regenerate it or repack the library): "+format, args...)
}
