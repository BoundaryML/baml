package bamllib

// Instantiating generic functions (baml_lib_instantiate): a generic call's
// derived function, made once per library and type arguments (see
// InstanceOf), and the library's type JSON of a type a call states with
// WithTypeArg.

import (
	"encoding/json"
	"errors"
	"fmt"
	"math"
	"strconv"
	"strings"
	"sync"

	baml_go "github.com/boundaryml/baml-go"
)

// rcNotInstantiable is BAML_LIB_NOT_INSTANTIABLE.
const rcNotInstantiable = 9

// derived is one instantiation: the derived function's id and description.
type derived struct {
	id      uint64
	desc    *FuncDesc
	discard func(uint32, []byte)
}

// instances caches instantiations per library: derived ids are valid for
// the library that issued them (until baml_lib_shutdown, which this runtime
// never calls), so the cache lives and dies with the Library.
type instances struct {
	mu sync.Mutex
	m  map[string]*derived
}

// instantiate returns the derived function of generic function fn for the
// type arguments typeArgs (describe's JSON). A refusal is an error carrying
// the library's message.
func (p *Program) instantiate(fn uint32, typeArgs []byte) (*derived, error) {
	l := p.lib
	key := strconv.FormatUint(uint64(fn), 10) + "\x00" + string(typeArgs)
	l.insts.mu.Lock()
	defer l.insts.mu.Unlock()
	if d, ok := l.insts.m[key]; ok {
		return d, nil
	}
	out := make([]byte, 4096)
	var id uint64
	var n uintptr
	rc, ok := l.api.instantiate(uint64(fn), typeArgs, &id, out, &n)
	if !ok {
		return nil, errors.New("this BAML library cannot instantiate generic functions (repack it with a newer baml-cli)")
	}
	if rc == rcTooSmall {
		out = make([]byte, n)
		rc, _ = l.api.instantiate(uint64(fn), typeArgs, &id, out, &n)
	}
	if int(n) < len(out) {
		out = out[:n]
	}
	switch rc {
	case rcOK:
	case rcNotInstantiable:
		return nil, &NotInstantiableError{Message: string(out)}
	default:
		return nil, fmt.Errorf("baml_lib_instantiate failed with status %d: %s", rc, out)
	}
	desc := new(FuncDesc)
	if err := json.Unmarshal(out, desc); err != nil {
		return nil, fmt.Errorf("baml_lib_instantiate returned a description that does not parse: %w", err)
	}
	for _, param := range desc.Params {
		param.Type.prepare()
	}
	desc.Returns.prepare()
	desc.Throws.prepare()
	d := &derived{
		id:      id,
		desc:    desc,
		discard: p.makeDiscard(desc.Returns, desc.Throws, false),
	}
	if l.insts.m == nil {
		l.insts.m = map[string]*derived{}
	}
	l.insts.m[key] = d
	return d, nil
}

// NotInstantiableError is the library's refusal of a generic function's
// type arguments.
type NotInstantiableError struct{ Message string }

func (e *NotInstantiableError) Error() string {
	return "BAML library cannot instantiate the generic function: " + e.Message
}

// invalidArgument is a baml.errors.InvalidArgument error, as the default
// back end returns for a call it cannot make.
func (p *Program) invalidArgument(message string) error {
	if p.m.NewError == nil {
		return errors.New(message)
	}
	return p.m.NewError("error", "baml.errors.InvalidArgument", message, map[string]any{"message": message}, nil, nil)
}

// describeName is a type name as `describe` lists it: the program's own
// types without the `user.` package.
func describeName(name string) string {
	return strings.TrimPrefix(name, "user.")
}

// typeArgJSON is a Go-stated type as the library's type JSON.
func (p *Program) typeArgJSON(t *baml_go.TypeDescriptor) (any, error) {
	if t == nil || t.Kind == "" {
		return nil, errors.New("missing type")
	}
	named := func(name string, args []*baml_go.TypeDescriptor) (any, error) {
		td, ok := p.lib.desc.typeByName(describeName(name))
		if !ok {
			return nil, fmt.Errorf("type %s is not in the library", name)
		}
		j := map[string]any{"kind": td.Kind, "id": td.ID}
		if td.Kind == "opaque" {
			j["kind"] = "class"
		}
		if len(args) > 0 {
			list := make([]any, len(args))
			for i, a := range args {
				v, err := p.typeArgJSON(a)
				if err != nil {
					return nil, err
				}
				list[i] = v
			}
			j["args"] = list
		}
		return j, nil
	}
	list := func(items []*baml_go.TypeDescriptor) ([]any, error) {
		out := make([]any, len(items))
		for i, item := range items {
			v, err := p.typeArgJSON(item)
			if err != nil {
				return nil, err
			}
			out[i] = v
		}
		return out, nil
	}
	switch t.Kind {
	case "primitive":
		switch t.Primitive {
		case baml_go.StringType:
			return map[string]any{"kind": "string"}, nil
		case baml_go.IntType:
			return map[string]any{"kind": "int"}, nil
		case baml_go.FloatType:
			return map[string]any{"kind": "float"}, nil
		case baml_go.BoolType:
			return map[string]any{"kind": "bool"}, nil
		case baml_go.NullType:
			return map[string]any{"kind": "null"}, nil
		case baml_go.BytesType:
			return map[string]any{"kind": "bytes"}, nil
		case baml_go.BigintType:
			return map[string]any{"kind": "bigint"}, nil
		}
	case "class":
		if t.Name == "" {
			return nil, errors.New("a class without a name")
		}
		return named(t.Name, t.Args)
	case "enum":
		if t.Name == "" {
			return nil, errors.New("an enum without a name")
		}
		return named(t.Name, nil)
	case "interface":
		if t.Name == "" {
			return nil, errors.New("an interface without a name")
		}
		td, ok := p.lib.desc.typeByName(describeName(t.Name))
		if !ok {
			return nil, fmt.Errorf("type %s is not in the library", t.Name)
		}
		if td.Kind != "interface" {
			return nil, fmt.Errorf("type %s is %s, not an interface", t.Name, td.Kind)
		}
		return map[string]any{"kind": "interface", "id": td.ID}, nil
	case "enum_variant":
		if t.Name == "" {
			return nil, errors.New("an enum variant without an enum name")
		}
		if t.Variant == "" {
			return nil, errors.New("an enum variant without a variant name")
		}
		td, ok := p.lib.desc.typeByName(describeName(t.Name))
		if !ok {
			return nil, fmt.Errorf("type %s is not in the library", t.Name)
		}
		if td.Kind != "enum" {
			return nil, fmt.Errorf("type %s is %s, not an enum", t.Name, td.Kind)
		}
		for i, v := range td.Variants {
			if v == t.Variant {
				return map[string]any{"kind": "enum", "id": td.ID, "variant": i}, nil
			}
		}
		return nil, fmt.Errorf("enum %s has no variant %q", t.Name, t.Variant)
	case "type_alias":
		if t.Name == "" {
			return nil, errors.New("a type alias without a name")
		}
		return map[string]any{"kind": "alias", "qualified_name": describeName(t.Name)}, nil
	case "media":
		switch t.MediaKind {
		case "image":
			return named("baml.media.Image", nil)
		case "audio":
			return named("baml.media.Audio", nil)
		case "video":
			return named("baml.media.Video", nil)
		case "pdf":
			return named("baml.media.Pdf", nil)
		default:
			return nil, fmt.Errorf("unknown media kind %q", t.MediaKind)
		}
	case "function":
		params := make([]any, len(t.Params))
		for i, param := range t.Params {
			if param.Optional {
				return nil, fmt.Errorf("function type with optional parameter %q cannot be a type argument natively", param.Name)
			}
			v, err := p.typeArgJSON(param.Type)
			if err != nil {
				return nil, err
			}
			params[i] = v
		}
		ret, err := p.typeArgJSON(t.Ret)
		if err != nil {
			return nil, err
		}
		sig := map[string]any{"params": params, "returns": ret}
		if t.Throws != nil {
			throws, err := p.typeArgJSON(t.Throws)
			if err != nil {
				return nil, err
			}
			sig["throws"] = throws
		}
		return map[string]any{"kind": "function", "signature": sig}, nil
	case "list":
		of, err := p.typeArgJSON(t.Item)
		if err != nil {
			return nil, err
		}
		return map[string]any{"kind": "list", "of": of}, nil
	case "map":
		k, err := p.typeArgJSON(t.Key)
		if err != nil {
			return nil, err
		}
		v, err := p.typeArgJSON(t.Value)
		if err != nil {
			return nil, err
		}
		return map[string]any{"kind": "map", "key": k, "value": v}, nil
	case "optional":
		of, err := p.typeArgJSON(t.Item)
		if err != nil {
			return nil, err
		}
		return map[string]any{"kind": "optional", "of": of}, nil
	case "union":
		members, err := list(t.Items)
		if err != nil {
			return nil, err
		}
		return map[string]any{"kind": "union", "members": members}, nil
	case "tuple":
		items, err := list(t.Items)
		if err != nil {
			return nil, err
		}
		return map[string]any{"kind": "tuple", "items": items}, nil
	case "literal":
		switch t.LiteralKind {
		case "string":
			return map[string]any{"kind": "literal", "value": t.StringLit}, nil
		case "int":
			return map[string]any{"kind": "literal", "value": t.IntLit}, nil
		case "bool":
			return map[string]any{"kind": "literal", "value": t.BoolLit}, nil
		case "float":
			f, err := strconv.ParseFloat(t.FloatLit, 64)
			if err != nil {
				return nil, err
			}
			if math.IsNaN(f) || math.IsInf(f, 0) {
				return nil, fmt.Errorf("non-finite float literal %q", t.FloatLit)
			}
			formatted := strconv.FormatFloat(f, 'g', -1, 64)
			if !strings.ContainsAny(formatted, ".eE") {
				formatted += ".0"
			}
			return map[string]any{"kind": "literal", "value": json.RawMessage(formatted)}, nil
		case "bigint":
			return map[string]any{"kind": "literal", "value": t.BigintLit, "bigint": true}, nil
		}
	case "unknown":
		return map[string]any{"kind": "unknown"}, nil
	case "never":
		return map[string]any{"kind": "never"}, nil
	case "meta_type":
		return map[string]any{"kind": "type"}, nil
	}
	return nil, fmt.Errorf("%s cannot be a type argument natively", t.Kind)
}

// ReflectedType writes a BAMLType value in the typed form (a length-prefixed
// JSON type description).
func (w *Writer) ReflectedType(t baml_go.BAMLType) {
	if w.err != nil {
		return
	}
	desc, err := baml_go.NativeTypeDesc(t)
	if err != nil {
		w.Fail(err)
		return
	}
	if w.prog == nil || !w.prog.ready() {
		w.Failf("a BAML type value can only be sent once the library is loaded")
		return
	}
	node, err := w.prog.typeArgJSON(desc)
	if err != nil {
		w.Fail(err)
		return
	}
	raw, err := json.Marshal(node)
	if err != nil {
		w.Fail(err)
		return
	}
	w.Bytes(raw)
}

// ReflectedType reads a BAMLType value in the typed form (a length-prefixed
// JSON type description).
func (r *Reader) ReflectedType() baml_go.BAMLType {
	raw := r.Bytes()
	if r.err != nil {
		return baml_go.BAMLType{}
	}
	var node TypeNode
	if err := json.Unmarshal(raw, &node); err != nil {
		r.Failf("invalid BAML type description: %v", err)
		return baml_go.BAMLType{}
	}
	t, err := nodeToBAMLType(r.prog, &node)
	if err != nil {
		r.Fail(err)
		return baml_go.BAMLType{}
	}
	return t
}

// SDReflectedType reads a self-describing BAMLType value (TagType + typed blob).
func (r *Reader) SDReflectedType() baml_go.BAMLType {
	if r.Tag(TagType) != TagType {
		return baml_go.BAMLType{}
	}
	return r.ReflectedType()
}

func nodeToBAMLType(p *Program, n *TypeNode) (baml_go.BAMLType, error) {
	if n == nil {
		return baml_go.UnknownBAMLType(), nil
	}
	switch n.Kind {
	case "string":
		return baml_go.PrimitiveBAMLType(baml_go.StringType), nil
	case "int":
		return baml_go.PrimitiveBAMLType(baml_go.IntType), nil
	case "float":
		return baml_go.PrimitiveBAMLType(baml_go.FloatType), nil
	case "bool":
		return baml_go.PrimitiveBAMLType(baml_go.BoolType), nil
	case "null":
		return baml_go.PrimitiveBAMLType(baml_go.NullType), nil
	case "bytes":
		return baml_go.PrimitiveBAMLType(baml_go.BytesType), nil
	case "bigint":
		return baml_go.PrimitiveBAMLType(baml_go.BigintType), nil
	case "type":
		return baml_go.MetaTypeBAMLType(), nil
	case "unknown":
		return baml_go.UnknownBAMLType(), nil
	case "never":
		return baml_go.NeverBAMLType(), nil
	case "list":
		of, err := nodeToBAMLType(p, n.Of)
		if err != nil {
			return baml_go.BAMLType{}, err
		}
		return baml_go.ListBAMLType(of), nil
	case "optional":
		of, err := nodeToBAMLType(p, n.Of)
		if err != nil {
			return baml_go.BAMLType{}, err
		}
		return baml_go.OptionalBAMLType(of), nil
	case "map":
		k, err := nodeToBAMLType(p, n.Key)
		if err != nil {
			return baml_go.BAMLType{}, err
		}
		v, err := nodeToBAMLType(p, n.MapValue())
		if err != nil {
			return baml_go.BAMLType{}, err
		}
		return baml_go.MapBAMLType(k, v), nil
	case "tuple":
		items := make([]baml_go.BAMLType, len(n.Items))
		for i, item := range n.Items {
			t, err := nodeToBAMLType(p, item)
			if err != nil {
				return baml_go.BAMLType{}, err
			}
			items[i] = t
		}
		return baml_go.TupleBAMLType(items...), nil
	case "union":
		members := make([]baml_go.BAMLType, len(n.Members))
		for i, member := range n.Members {
			t, err := nodeToBAMLType(p, member)
			if err != nil {
				return baml_go.BAMLType{}, err
			}
			members[i] = t
		}
		return baml_go.UnionBAMLType(members...), nil
	case "literal":
		if n.Bigint {
			var s string
			if err := json.Unmarshal(n.Value, &s); err != nil {
				return baml_go.BAMLType{}, err
			}
			return baml_go.BigintLiteralBAMLType(s), nil
		}
		if len(n.Value) > 0 && n.Value[0] == '"' {
			var s string
			if err := json.Unmarshal(n.Value, &s); err != nil {
				return baml_go.BAMLType{}, err
			}
			return baml_go.StringLiteralBAMLType(s), nil
		}
		text := strings.TrimSpace(string(n.Value))
		if text == "true" {
			return baml_go.BoolLiteralBAMLType(true), nil
		}
		if text == "false" {
			return baml_go.BoolLiteralBAMLType(false), nil
		}
		if strings.ContainsAny(text, ".eE") {
			return baml_go.FloatLiteralBAMLType(text), nil
		}
		if i, err := strconv.ParseInt(text, 10, 64); err == nil {
			return baml_go.IntLiteralBAMLType(i), nil
		}
		return baml_go.FloatLiteralBAMLType(text), nil
	case "class":
		name := n.QualifiedName
		if name == "" && n.ID != nil && p != nil && int(*n.ID) < len(p.lib.desc.Types) {
			name = p.qualify(p.lib.desc.Types[*n.ID].QualifiedName)
		}
		if name == "" {
			name = p.qualify(n.Name)
		}
		if len(n.Args) == 0 {
			switch name {
			case "baml.media.Image":
				return baml_go.ImageBAMLType(), nil
			case "baml.media.Audio":
				return baml_go.AudioBAMLType(), nil
			case "baml.media.Video":
				return baml_go.VideoBAMLType(), nil
			case "baml.media.Pdf":
				return baml_go.PdfBAMLType(), nil
			}
		}
		args := make([]baml_go.BAMLType, len(n.Args))
		for i, a := range n.Args {
			t, err := nodeToBAMLType(p, a)
			if err != nil {
				return baml_go.BAMLType{}, err
			}
			args[i] = t
		}
		return baml_go.ClassBAMLType(name, args...), nil
	case "interface":
		name := n.QualifiedName
		if name == "" && n.ID != nil && p != nil && int(*n.ID) < len(p.lib.desc.Types) {
			name = p.qualify(p.lib.desc.Types[*n.ID].QualifiedName)
		}
		if name == "" {
			name = p.qualify(n.Name)
		}
		return baml_go.InterfaceBAMLType(name), nil
	case "alias":
		name := n.QualifiedName
		if name == "" {
			name = n.Name
		}
		if name != "" {
			hasPkg := false
			for _, prefix := range []string{"baml.", "sys.", "ai.", "trace.", "reflect.", "user."} {
				if strings.HasPrefix(name, prefix) {
					hasPkg = true
					break
				}
			}
			if !hasPkg {
				name = "user." + name
			}
		}
		return baml_go.TypeAliasBAMLType(name), nil
	case "function":
		sig := n.Signature
		if sig == nil {
			sig = n
		}
		params := make([]baml_go.FunctionParamBAMLType, len(sig.Params))
		for i, param := range sig.Params {
			t, err := nodeToBAMLType(p, param)
			if err != nil {
				return baml_go.BAMLType{}, err
			}
			params[i] = baml_go.FunctionParamBAMLType{Type: t}
		}
		ret, err := nodeToBAMLType(p, sig.Returns)
		if err != nil {
			return baml_go.BAMLType{}, err
		}
		throws := baml_go.UnknownBAMLType()
		if sig.Throws != nil {
			throws, err = nodeToBAMLType(p, sig.Throws)
			if err != nil {
				return baml_go.BAMLType{}, err
			}
		}
		return baml_go.FunctionBAMLType(params, ret, throws), nil
	case "enum":
		name := n.QualifiedName
		if name == "" && n.ID != nil && p != nil && int(*n.ID) < len(p.lib.desc.Types) {
			name = p.qualify(p.lib.desc.Types[*n.ID].QualifiedName)
		}
		if name == "" {
			name = p.qualify(n.Name)
		}
		if n.Variant != nil && n.ID != nil && p != nil && int(*n.ID) < len(p.lib.desc.Types) {
			variants := p.lib.desc.Types[*n.ID].Variants
			if *n.Variant >= 0 && *n.Variant < len(variants) {
				return baml_go.EnumVariantBAMLType(name, variants[*n.Variant]), nil
			}
		}
		return baml_go.EnumBAMLType(name), nil
	default:
		return baml_go.BAMLType{}, fmt.Errorf("unsupported BAML type kind %q", n.Kind)
	}
}

// flatKeyNode is a structural representation of a TypeNode marshaled once per
// flatKey call so nested containers do not exponentially re-escape child JSON.
type flatKeyNode struct {
	Kind    string          `json:"k"`
	ID      *uint32         `json:"id,omitempty"`
	Value   json.RawMessage `json:"v,omitempty"`
	Bigint  bool            `json:"b,omitempty"`
	Of      *flatKeyNode    `json:"of,omitempty"`
	Key     *flatKeyNode    `json:"key,omitempty"`
	MapVal  *flatKeyNode    `json:"mv,omitempty"`
	Items   []*flatKeyNode  `json:"it,omitempty"`
	Members []*flatKeyNode  `json:"ms,omitempty"`
	Args    []*flatKeyNode  `json:"as,omitempty"`
}

func buildFlatKeyNode(n *TypeNode) *flatKeyNode {
	if n == nil {
		return nil
	}
	node := &flatKeyNode{
		Kind:   n.Kind,
		ID:     n.ID,
		Bigint: n.Bigint,
		Of:     buildFlatKeyNode(n.Of),
		Key:    buildFlatKeyNode(n.Key),
		MapVal: buildFlatKeyNode(n.MapValue()),
	}
	// Only include raw Value for literals; maps identify via Key + MapVal so
	// substituted vs rebuilt map nodes produce identical keys.
	if n.Kind == "literal" {
		node.Value = n.Value
	}
	if len(n.Items) > 0 {
		node.Items = make([]*flatKeyNode, len(n.Items))
		for i, item := range n.Items {
			node.Items[i] = buildFlatKeyNode(item)
		}
	}
	if len(n.Members) > 0 {
		node.Members = make([]*flatKeyNode, len(n.Members))
		for i, m := range n.Members {
			node.Members[i] = buildFlatKeyNode(m)
		}
	}
	if len(n.Args) > 0 {
		node.Args = make([]*flatKeyNode, len(n.Args))
		for i, a := range n.Args {
			node.Args[i] = buildFlatKeyNode(a)
		}
	}
	return node
}

// flatKey identifies a member for the repeats flatten drops.
func flatKey(n *TypeNode) string {
	raw, _ := json.Marshal(buildFlatKeyNode(n))
	return string(raw)
}
