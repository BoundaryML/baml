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

	"github.com/boundaryml/baml-go/internal/cffi"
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
func (p *Program) typeArgJSON(t *cffi.BamlTy) (any, error) {
	if t == nil || t.Ty == nil {
		return nil, errors.New("missing type")
	}
	named := func(name string, args []*cffi.BamlTy) (any, error) {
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
	list := func(items []*cffi.BamlTy) ([]any, error) {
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
	switch ty := t.Ty.(type) {
	case *cffi.BamlTy_Primitive:
		switch ty.Primitive.GetKind() {
		case cffi.BamlTyPrimitiveKind_BAML_TY_PRIMITIVE_STRING:
			return map[string]any{"kind": "string"}, nil
		case cffi.BamlTyPrimitiveKind_BAML_TY_PRIMITIVE_INT:
			return map[string]any{"kind": "int"}, nil
		case cffi.BamlTyPrimitiveKind_BAML_TY_PRIMITIVE_FLOAT:
			return map[string]any{"kind": "float"}, nil
		case cffi.BamlTyPrimitiveKind_BAML_TY_PRIMITIVE_BOOL:
			return map[string]any{"kind": "bool"}, nil
		case cffi.BamlTyPrimitiveKind_BAML_TY_PRIMITIVE_NULL:
			return map[string]any{"kind": "null"}, nil
		case cffi.BamlTyPrimitiveKind_BAML_TY_PRIMITIVE_BYTES:
			return map[string]any{"kind": "bytes"}, nil
		case cffi.BamlTyPrimitiveKind_BAML_TY_PRIMITIVE_BIGINT:
			return map[string]any{"kind": "bigint"}, nil
		}
	case *cffi.BamlTy_ClassTy:
		name, ok := ty.ClassTy.GetHead().(*cffi.BamlTyClass_Name)
		if !ok {
			return nil, errors.New("a class without a name")
		}
		return named(name.Name, ty.ClassTy.TypeArgs)
	case *cffi.BamlTy_Enum:
		name, ok := ty.Enum.GetHead().(*cffi.BamlTyEnum_Name)
		if !ok {
			return nil, errors.New("an enum without a name")
		}
		return named(name.Name, nil)
	case *cffi.BamlTy_List:
		of, err := p.typeArgJSON(ty.List.Item)
		if err != nil {
			return nil, err
		}
		return map[string]any{"kind": "list", "of": of}, nil
	case *cffi.BamlTy_Map:
		k, err := p.typeArgJSON(ty.Map.Key)
		if err != nil {
			return nil, err
		}
		v, err := p.typeArgJSON(ty.Map.Value)
		if err != nil {
			return nil, err
		}
		return map[string]any{"kind": "map", "key": k, "value": v}, nil
	case *cffi.BamlTy_Optional:
		of, err := p.typeArgJSON(ty.Optional.Inner)
		if err != nil {
			return nil, err
		}
		return map[string]any{"kind": "optional", "of": of}, nil
	case *cffi.BamlTy_Union:
		members, err := list(ty.Union.Options)
		if err != nil {
			return nil, err
		}
		return map[string]any{"kind": "union", "members": members}, nil
	case *cffi.BamlTy_Tuple:
		items, err := list(ty.Tuple.Items)
		if err != nil {
			return nil, err
		}
		return map[string]any{"kind": "tuple", "items": items}, nil
	case *cffi.BamlTy_Literal:
		switch lit := ty.Literal.GetLiteral().(type) {
		case *cffi.BamlTyLiteral_StringValue:
			return map[string]any{"kind": "literal", "value": lit.StringValue}, nil
		case *cffi.BamlTyLiteral_IntValue:
			return map[string]any{"kind": "literal", "value": lit.IntValue}, nil
		case *cffi.BamlTyLiteral_BoolValue:
			return map[string]any{"kind": "literal", "value": lit.BoolValue}, nil
		case *cffi.BamlTyLiteral_FloatValue:
			f, err := strconv.ParseFloat(lit.FloatValue, 64)
			if err != nil {
				return nil, err
			}
			if math.IsNaN(f) || math.IsInf(f, 0) {
				return nil, fmt.Errorf("non-finite float literal %q", lit.FloatValue)
			}
			formatted := strconv.FormatFloat(f, 'g', -1, 64)
			if !strings.ContainsAny(formatted, ".eE") {
				formatted += ".0"
			}
			return map[string]any{"kind": "literal", "value": json.RawMessage(formatted)}, nil
		case *cffi.BamlTyLiteral_BigintValue:
			return map[string]any{"kind": "literal", "value": lit.BigintValue, "bigint": true}, nil
		}
	case *cffi.BamlTy_Unknown:
		return map[string]any{"kind": "unknown"}, nil
	}
	return nil, fmt.Errorf("%T cannot be a type argument natively", t.Ty)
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
