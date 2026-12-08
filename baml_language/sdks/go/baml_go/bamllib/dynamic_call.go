package bamllib

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"math/big"
	"strconv"
	"strings"
	"sync"

	baml_go "github.com/boundaryml/baml-go"
	"github.com/boundaryml/baml-go/internal/cffi"
)

// Dynamic calls: generic functions, methods of generic classes, and
// functions whose values reach an instantiated generic class. The generated
// body is the default back end's (the same surface, type arguments stated
// with baml_go.TypeOf, arguments encoded as baml_go.Input, results decoded
// with the generated decoders and baml_go.DecodeAs); CallDynamic stands in
// for baml_go.CallWithPreparedOptions. A generic function is instantiated
// with its type arguments (baml_lib_instantiate, cached per library); the
// arguments and the result then go by the signature the library describes
// for it, translated from and into the default back end's value trees.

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
	d := &derived{id: id, desc: desc}
	if desc.Returns.holdsHandles(p, nil) {
		returns := desc.Returns
		d.discard = func(status uint32, data []byte) {
			if status == StatusReturned {
				r := Reader{B: data, prog: p}
				r.Node(returns, 0)
			}
		}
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

// CallDynamic calls function index fn with the default back end's
// arguments and options, and returns the result as the default back end's
// value. It replaces baml_go.CallWithPreparedOptions in a dynamic body.
func (p *Program) CallDynamic(ctx context.Context, fn int, arguments map[string]baml_go.Input, prepared baml_go.PreparedCallOptions) (baml_go.Value, error) {
	var none baml_go.Value
	typeArgs, timeout, cancel, err := baml_go.NativePrepared(prepared)
	if err != nil {
		return none, err
	}
	if ctx == nil {
		return none, errors.New("BAML call: nil context")
	}
	// As the default back end: a cancel token's own methods stay usable
	// with a context that has ended (cancelling is how a caller gives up).
	if name := p.m.Functions[fn].Name; name == "baml.spawn.CancelToken.cancel" || name == "baml.spawn.CancelToken.is_cancelled" {
		ctx = context.WithoutCancel(ctx)
	}
	if err := ctx.Err(); err != nil {
		return none, err
	}
	if !p.ready() {
		if err := p.ensure(); err != nil {
			return none, err
		}
	}
	slot := &p.funcs[fn]
	if slot.err != nil {
		return none, slot.err
	}
	d := &p.lib.desc
	fd := &d.Functions[slot.id]
	target, discard := uint64(slot.id), slot.discard
	if fd.TypeParams > 0 {
		inst, err := p.instantiateFor(fd, typeArgs)
		if err != nil {
			return none, err
		}
		target, fd, discard = inst.id, inst.desc, inst.discard
	}
	c := p.newCall(ctx, timeout)
	c.kind, c.target, c.mayWait = targetExport, target, fd.MayWait
	c.discard = discard
	c.throws = fd.Throws
	if err := c.cancelTokens(cancel); err != nil {
		c.release()
		return none, err
	}
	w := c.Writer()
	for _, param := range fd.Params {
		w.Arg(param.Name)
		input, ok := arguments[param.Name]
		if !ok {
			// A defaulted parameter the caller did not set.
			w.Present(false)
			continue
		}
		if param.Type != nil && param.Type.Kind == "function" {
			call, ok := baml_go.NativeHostCallable(input)
			if !ok {
				w.Failf("a function-typed parameter takes a Go function here")
				break
			}
			w.Present(true)
			w.HostFn(p, p.hostAdapter(call, param.Type))
			continue
		}
		tree, natives, err := baml_go.NativeInbound(input)
		if err != nil {
			w.Fail(err)
			break
		}
		w.Present(true)
		w.natives = natives
		p.writeInbound(w, param.Type, tree, 0)
		w.natives = nil
		if w.err != nil {
			break
		}
	}
	r, err := c.Run()
	if err != nil {
		return none, err
	}
	out := p.readOutbound(r, fd.Returns, 0)
	if err := c.End(); err != nil {
		return none, err
	}
	return baml_go.NativeValue(out), nil
}

// instantiateFor states fd's type arguments, by name, as the library's JSON
// and instantiates it.
func (p *Program) instantiateFor(fd *FuncDesc, typeArgs map[string]baml_go.BAMLType) (*derived, error) {
	args := make([]any, fd.TypeParams)
	for i := range args {
		name := ""
		if i < len(fd.TypeParamNames) {
			name = fd.TypeParamNames[i]
		}
		t, ok := typeArgs[name]
		if !ok {
			// A static method of a generic class takes the class's
			// parameters first even when it does not mention them; the
			// default back end states only the ones it does
			// (`GenericBox.new<V>` sends V alone). Nothing reads the
			// others: `unknown` stands for them.
			args[i] = map[string]any{"kind": "unknown"}
			continue
		}
		proto, err := baml_go.NativeTypeProto(t)
		if err != nil {
			return nil, err
		}
		j, err := p.typeArgJSON(proto)
		if err != nil {
			return nil, p.invalidArgument(fmt.Sprintf("type argument %s of %s: %v", name, fd.Name, err))
		}
		args[i] = j
	}
	raw, err := json.Marshal(args)
	if err != nil {
		return nil, err
	}
	inst, err := p.instantiate(fd.ID, raw)
	var refused *NotInstantiableError
	if errors.As(err, &refused) {
		return nil, p.invalidArgument(refused.Message)
	}
	return inst, err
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
			return map[string]any{"kind": "literal", "value": f}, nil
		case *cffi.BamlTyLiteral_BigintValue:
			return map[string]any{"kind": "literal", "value": lit.BigintValue, "bigint": true}, nil
		}
	case *cffi.BamlTy_Unknown:
		return map[string]any{"kind": "unknown"}, nil
	}
	return nil, fmt.Errorf("%T cannot be a type argument natively", t.Ty)
}

// subst replaces the type parameters in n by args (a generic class's field
// type under its instance's type arguments) the way the library does
// (bex2_boundary program.rs, `substitute`, shared by its type model, codec
// and scanner): unions and optionals are laid out flat again, so `T?` with
// T = `int?` is one optional.
func subst(n *TypeNode, args []*TypeNode) *TypeNode {
	if n == nil || len(args) == 0 {
		return n
	}
	return substRaw(n, args)
}

func substRaw(n *TypeNode, args []*TypeNode) *TypeNode {
	if n == nil {
		return n
	}
	if n.TypeParam != nil {
		if i := *n.TypeParam; i >= 0 && i < len(args) {
			return args[i]
		}
		return n
	}
	out := *n
	out.mapValue = nil
	out.Of = substRaw(n.Of, args)
	out.Key = substRaw(n.Key, args)
	if n.Kind == "map" {
		if v := substRaw(n.MapValue(), args); v != nil {
			out.mapValue = v
		}
	}
	if n.Items != nil {
		out.Items = make([]*TypeNode, len(n.Items))
		for i, item := range n.Items {
			out.Items[i] = substRaw(item, args)
		}
	}
	if n.Members != nil {
		out.Members = make([]*TypeNode, len(n.Members))
		for i, m := range n.Members {
			out.Members[i] = substRaw(m, args)
		}
	}
	if n.Kind == "union" || n.Kind == "optional" {
		return flatten(&out)
	}
	if n.Args != nil {
		out.Args = make([]*TypeNode, len(n.Args))
		for i, a := range n.Args {
			out.Args[i] = substRaw(a, args)
		}
	}
	return &out
}

// flatten lays out union (or optional) n flat (crate README, "Unions and
// optionals"): a union contributes its members, an optional null and then
// its inner type; repeats go; null with members left makes the whole an
// optional of the rest; one member left is that member.
func flatten(n *TypeNode) *TypeNode {
	if n == nil || (n.Kind != "union" && n.Kind != "optional") {
		return n
	}
	var members []*TypeNode
	nullable := false
	seen := map[string]bool{}
	var add func(m *TypeNode)
	add = func(m *TypeNode) {
		switch {
		case m == nil:
		case m.Kind == "union":
			for _, x := range m.Members {
				add(x)
			}
		case m.Kind == "optional":
			nullable = true
			add(m.Of)
		case m.Kind == "null":
			nullable = true
		default:
			k := flatKey(m)
			if !seen[k] {
				seen[k] = true
				members = append(members, m)
			}
		}
	}
	if n.Kind == "optional" {
		nullable = true
		add(n.Of)
	} else {
		for _, m := range n.Members {
			add(m)
		}
	}
	var core *TypeNode
	switch len(members) {
	case 0:
		return &TypeNode{Kind: "null"}
	case 1:
		core = members[0]
	default:
		core = &TypeNode{Kind: "union", Members: members}
	}
	if nullable {
		return &TypeNode{Kind: "optional", Of: core}
	}
	return core
}

// flatKey identifies a member for the repeats flatten drops.
func flatKey(n *TypeNode) string {
	raw, _ := json.Marshal(struct {
		Kind    string
		ID      *uint32
		Value   json.RawMessage
		Bigint  bool
		Of      string
		Key     string
		MapVal  string
		Items   []string
		Members []string
		Args    []string
	}{
		Kind: n.Kind, ID: n.ID, Value: n.Value, Bigint: n.Bigint,
		Of: keyOrEmpty(n.Of), Key: keyOrEmpty(n.Key), MapVal: keyOrEmpty(n.MapValue()),
		Items: keys(n.Items), Members: keys(n.Members), Args: keys(n.Args),
	})
	return string(raw)
}

func keyOrEmpty(n *TypeNode) string {
	if n == nil {
		return ""
	}
	return flatKey(n)
}

func keys(ns []*TypeNode) []string {
	out := make([]string, len(ns))
	for i, n := range ns {
		out[i] = keyOrEmpty(n)
	}
	return out
}

func (p *Program) typeDesc(n *TypeNode) (*TypeDesc, error) {
	if n.ID == nil || int(*n.ID) >= len(p.lib.desc.Types) {
		return nil, fmt.Errorf("%s without a listed type", n.Kind)
	}
	return &p.lib.desc.Types[*n.ID], nil
}

func isNullInbound(v *cffi.InboundValue) bool { return v == nil || v.Value == nil }

// ------------------------------------------------------------- inbound

// writeInbound writes v, the default back end's value tree, in the typed
// form of n.
func (p *Program) writeInbound(w *Writer, n *TypeNode, v *cffi.InboundValue, depth int) {
	if depth >= MaxDepth {
		w.Failf("value is nested deeper than %d levels", MaxDepth)
		return
	}
	if n == nil {
		w.Failf("no type to write the value as")
		return
	}
	switch n.Kind {
	case "optional":
		if isNullInbound(v) {
			w.Present(false)
			return
		}
		w.Present(true)
		p.writeInbound(w, n.Of, v, depth+1)
	case "null":
		if !isNullInbound(v) {
			w.FailMismatch("expected null, got %s", inboundKind(v))
		}
	case "int":
		if x, ok := v.GetValue().(*cffi.InboundValue_IntValue); ok {
			w.I64(x.IntValue)
			return
		}
		w.FailMismatch("expected an int, got %s", inboundKind(v))
	case "float":
		switch x := v.GetValue().(type) {
		case *cffi.InboundValue_FloatValue:
			w.F64(x.FloatValue)
		case *cffi.InboundValue_IntValue:
			w.F64(float64(x.IntValue))
		default:
			w.FailMismatch("expected a float, got %s", inboundKind(v))
		}
	case "bool":
		if x, ok := v.GetValue().(*cffi.InboundValue_BoolValue); ok {
			w.Bool(x.BoolValue)
			return
		}
		w.FailMismatch("expected a bool, got %s", inboundKind(v))
	case "string":
		if x, ok := v.GetValue().(*cffi.InboundValue_StringValue); ok {
			w.String(x.StringValue)
			return
		}
		w.FailMismatch("expected a string, got %s", inboundKind(v))
	case "bytes":
		if x, ok := v.GetValue().(*cffi.InboundValue_Uint8ArrayValue); ok {
			w.Bytes(x.Uint8ArrayValue)
			return
		}
		w.FailMismatch("expected bytes, got %s", inboundKind(v))
	case "bigint":
		if b, ok := inboundBigint(v); ok {
			w.Bigint(b)
			return
		}
		w.FailMismatch("expected a bigint, got %s", inboundKind(v))
	case "literal":
		if !inboundFitsLiteral(n, v) {
			w.FailMismatch("expected the literal %s, got %s", string(n.Value), inboundKind(v))
			return
		}
		if n.Bigint {
			b, _ := inboundBigint(v)
			w.Bigint(b)
		}
	case "list":
		x, ok := v.GetValue().(*cffi.InboundValue_ListValue)
		if !ok {
			w.FailMismatch("expected a list, got %s", inboundKind(v))
			return
		}
		w.Len(len(x.ListValue.GetValues()))
		for _, item := range x.ListValue.GetValues() {
			p.writeInbound(w, n.Of, item, depth+1)
		}
	case "tuple":
		x, ok := v.GetValue().(*cffi.InboundValue_ListValue)
		if !ok || len(x.ListValue.GetValues()) != len(n.Items) {
			w.FailMismatch("expected a tuple of %d items, got %s", len(n.Items), inboundKind(v))
			return
		}
		for i, item := range x.ListValue.GetValues() {
			p.writeInbound(w, n.Items[i], item, depth+1)
		}
	case "map":
		x, ok := v.GetValue().(*cffi.InboundValue_MapValue)
		if !ok {
			w.FailMismatch("expected a map, got %s", inboundKind(v))
			return
		}
		entries := x.MapValue.GetEntries()
		w.Len(len(entries))
		vt := n.MapValue()
		for _, e := range entries {
			p.writeInbound(w, n.Key, inboundKey(e), depth+1)
			p.writeInbound(w, vt, e.GetValue(), depth+1)
		}
	case "class":
		td, err := p.typeDesc(n)
		if err != nil {
			w.Fail(err)
			return
		}
		if td.Kind == "opaque" {
			p.writeNativeHandle(w, td, v)
			return
		}
		if td.Kind != "class" {
			w.Failf("a value of %s cannot be sent in a generic call natively yet", td.QualifiedName)
			return
		}
		x, ok := v.GetValue().(*cffi.InboundValue_ClassValue)
		if !ok {
			w.FailMismatch("expected an instance of %s, got %s", td.QualifiedName, inboundKind(v))
			return
		}
		fields := map[string]*cffi.InboundValue{}
		for _, e := range x.ClassValue.GetFields() {
			if k, ok := e.GetKey().(*cffi.InboundMapEntry_StringKey); ok {
				fields[k.StringKey] = e.GetValue()
			}
		}
		for _, f := range td.Fields {
			p.writeInbound(w, subst(f.Type, n.Args), fields[f.Name], depth+1)
		}
	case "enum":
		td, err := p.typeDesc(n)
		if err != nil {
			w.Fail(err)
			return
		}
		variant := ""
		switch x := v.GetValue().(type) {
		case *cffi.InboundValue_EnumValue:
			variant = x.EnumValue.GetValue()
		case *cffi.InboundValue_StringValue:
			variant = x.StringValue
		default:
			w.FailMismatch("expected a value of %s, got %s", td.QualifiedName, inboundKind(v))
			return
		}
		for i, name := range td.Variants {
			if name == variant {
				w.U32(uint32(i))
				return
			}
		}
		w.FailMismatch("%q is not a variant of %s", variant, td.QualifiedName)
	case "union":
		i, stated := p.pickMember(n, v)
		if i < 0 {
			w.FailMismatch("%s is no member of the union", inboundKind(v))
			return
		}
		if !stated {
			// No stated type names a member (a `json` value): the
			// self-describing form, and the library picks the member, as
			// the static path does for json. (The library refuses some
			// member indexes it describes under `json?`.)
			p.writeInboundAny(w, v, depth)
			return
		}
		w.U8(TagMember)
		w.U32(uint32(i))
		p.writeInbound(w, n.Members[i], v, depth+1)
	case "unknown", "interface":
		p.writeInboundAny(w, v, depth)
	default:
		w.Failf("values of type %s cannot be sent in a generic call natively yet", n.Kind)
	}
}

// pickMember is the member of union n that takes v: the one the value's
// stated type names (stated), else the first whose shape fits.
func (p *Program) pickMember(n *TypeNode, v *cffi.InboundValue) (int, bool) {
	if t := v.GetValueType(); t != nil {
		for i, m := range n.Members {
			if p.typeIsNode(t, m) {
				return i, true
			}
		}
	}
	for i, m := range n.Members {
		if p.inboundFits(m, v, 0) {
			return i, false
		}
	}
	return -1, false
}

// typeIsNode reports whether the stated type t is the type n.
func (p *Program) typeIsNode(t *cffi.BamlTy, n *TypeNode) bool {
	j, err := p.typeArgJSON(t)
	if err != nil {
		return false
	}
	raw, err := json.Marshal(j)
	if err != nil {
		return false
	}
	var tn TypeNode
	if json.Unmarshal(raw, &tn) != nil {
		return false
	}
	return tn.key(p) == n.key(p) && argsKey(p, &tn) == argsKey(p, n)
}

func argsKey(p *Program, n *TypeNode) string {
	var b strings.Builder
	for _, a := range n.Args {
		b.WriteString(a.key(p))
		b.WriteString(argsKey(p, a))
		b.WriteByte(',')
	}
	return b.String()
}

// inboundFits reports whether v has the shape of n.
func (p *Program) inboundFits(n *TypeNode, v *cffi.InboundValue, depth int) bool {
	if n == nil || depth > 64 {
		return false
	}
	switch n.Kind {
	case "null":
		return isNullInbound(v)
	case "optional":
		return isNullInbound(v) || p.inboundFits(n.Of, v, depth+1)
	case "int":
		_, ok := v.GetValue().(*cffi.InboundValue_IntValue)
		return ok
	case "float":
		_, ok := v.GetValue().(*cffi.InboundValue_FloatValue)
		return ok
	case "bool":
		_, ok := v.GetValue().(*cffi.InboundValue_BoolValue)
		return ok
	case "string":
		_, ok := v.GetValue().(*cffi.InboundValue_StringValue)
		return ok
	case "bytes":
		_, ok := v.GetValue().(*cffi.InboundValue_Uint8ArrayValue)
		return ok
	case "bigint":
		_, ok := v.GetValue().(*cffi.InboundValue_BigintValue)
		return ok
	case "literal":
		return inboundFitsLiteral(n, v)
	case "list":
		x, ok := v.GetValue().(*cffi.InboundValue_ListValue)
		if !ok {
			return false
		}
		for _, item := range x.ListValue.GetValues() {
			if !p.inboundFits(n.Of, item, depth+1) {
				return false
			}
		}
		return true
	case "tuple":
		x, ok := v.GetValue().(*cffi.InboundValue_ListValue)
		return ok && len(x.ListValue.GetValues()) == len(n.Items)
	case "map":
		_, ok := v.GetValue().(*cffi.InboundValue_MapValue)
		return ok
	case "class":
		x, ok := v.GetValue().(*cffi.InboundValue_ClassValue)
		if !ok {
			return false
		}
		_ = x
		if t := v.GetValueType(); t != nil {
			if c, ok := t.Ty.(*cffi.BamlTy_ClassTy); ok {
				if name, ok := c.ClassTy.GetHead().(*cffi.BamlTyClass_Name); ok {
					td, err := p.typeDesc(n)
					return err == nil && describeName(name.Name) == td.QualifiedName
				}
			}
		}
		return true
	case "enum":
		x, ok := v.GetValue().(*cffi.InboundValue_EnumValue)
		if !ok {
			return false
		}
		td, err := p.typeDesc(n)
		return err == nil && describeName(x.EnumValue.GetName()) == td.QualifiedName
	case "union":
		for _, m := range n.Members {
			if p.inboundFits(m, v, depth+1) {
				return true
			}
		}
		return false
	case "unknown", "interface":
		return true
	}
	return false
}

func inboundFitsLiteral(n *TypeNode, v *cffi.InboundValue) bool {
	var want any
	dec := json.NewDecoder(bytesReader(n.Value))
	dec.UseNumber()
	if dec.Decode(&want) != nil {
		return false
	}
	switch x := v.GetValue().(type) {
	case *cffi.InboundValue_StringValue:
		s, ok := want.(string)
		return ok && !n.Bigint && s == x.StringValue
	case *cffi.InboundValue_BoolValue:
		b, ok := want.(bool)
		return ok && b == x.BoolValue
	case *cffi.InboundValue_IntValue:
		num, ok := want.(json.Number)
		return ok && !n.Bigint && string(num) == strconv.FormatInt(x.IntValue, 10)
	case *cffi.InboundValue_FloatValue:
		num, ok := want.(json.Number)
		if !ok {
			return false
		}
		f, err := num.Float64()
		return err == nil && f == x.FloatValue
	case *cffi.InboundValue_BigintValue:
		if !n.Bigint {
			return false
		}
		s, _ := want.(string)
		lit, ok1 := new(big.Int).SetString(s, 10)
		got, ok2 := inboundBigint(v)
		return ok1 && ok2 && lit.Cmp(got) == 0
	}
	return false
}

func inboundBigint(v *cffi.InboundValue) (*big.Int, bool) {
	switch x := v.GetValue().(type) {
	case *cffi.InboundValue_BigintValue:
		return new(big.Int).SetString(x.BigintValue, 16)
	case *cffi.InboundValue_IntValue:
		return big.NewInt(x.IntValue), true
	}
	return nil, false
}

func inboundKey(e *cffi.InboundMapEntry) *cffi.InboundValue {
	switch k := e.GetKey().(type) {
	case *cffi.InboundMapEntry_StringKey:
		return &cffi.InboundValue{Value: &cffi.InboundValue_StringValue{StringValue: k.StringKey}}
	case *cffi.InboundMapEntry_IntKey:
		return &cffi.InboundValue{Value: &cffi.InboundValue_IntValue{IntValue: k.IntKey}}
	case *cffi.InboundMapEntry_BoolKey:
		return &cffi.InboundValue{Value: &cffi.InboundValue_BoolValue{BoolValue: k.BoolKey}}
	case *cffi.InboundMapEntry_EnumKey:
		return &cffi.InboundValue{Value: &cffi.InboundValue_EnumValue{EnumValue: k.EnumKey}}
	}
	return nil
}

func inboundKind(v *cffi.InboundValue) string {
	if isNullInbound(v) {
		return "null"
	}
	switch v.Value.(type) {
	case *cffi.InboundValue_StringValue:
		return "a string"
	case *cffi.InboundValue_IntValue:
		return "an int"
	case *cffi.InboundValue_FloatValue:
		return "a float"
	case *cffi.InboundValue_BoolValue:
		return "a bool"
	case *cffi.InboundValue_ListValue:
		return "a list"
	case *cffi.InboundValue_MapValue:
		return "a map"
	case *cffi.InboundValue_ClassValue:
		return "a class instance"
	case *cffi.InboundValue_EnumValue:
		return "an enum value"
	case *cffi.InboundValue_Uint8ArrayValue:
		return "bytes"
	case *cffi.InboundValue_BigintValue:
		return "a bigint"
	}
	return fmt.Sprintf("%T", v.Value)
}

// writeInboundAny writes v self-describing (a position of type unknown).
func (p *Program) writeInboundAny(w *Writer, v *cffi.InboundValue, depth int) {
	if depth >= MaxDepth {
		w.Failf("value is nested deeper than %d levels", MaxDepth)
		return
	}
	if isNullInbound(v) {
		w.U8(TagNull)
		return
	}
	switch x := v.Value.(type) {
	case *cffi.InboundValue_BoolValue:
		w.U8(TagBool)
		w.Bool(x.BoolValue)
	case *cffi.InboundValue_IntValue:
		w.U8(TagInt)
		w.I64(x.IntValue)
	case *cffi.InboundValue_FloatValue:
		w.U8(TagFloat)
		w.F64(x.FloatValue)
	case *cffi.InboundValue_StringValue:
		w.U8(TagString)
		w.String(x.StringValue)
	case *cffi.InboundValue_Uint8ArrayValue:
		w.U8(TagBytes)
		w.Bytes(x.Uint8ArrayValue)
	case *cffi.InboundValue_BigintValue:
		b, _ := inboundBigint(v)
		w.U8(TagBigint)
		w.Bigint(b)
	case *cffi.InboundValue_ListValue:
		w.U8(TagList)
		w.Len(len(x.ListValue.GetValues()))
		for _, item := range x.ListValue.GetValues() {
			p.writeInboundAny(w, item, depth+1)
		}
	case *cffi.InboundValue_MapValue:
		w.U8(TagMap)
		w.Len(len(x.MapValue.GetEntries()))
		for _, e := range x.MapValue.GetEntries() {
			p.writeInboundAny(w, inboundKey(e), depth+1)
			p.writeInboundAny(w, e.GetValue(), depth+1)
		}
	case *cffi.InboundValue_ClassValue, *cffi.InboundValue_EnumValue:
		j, err := p.typeArgJSON(v.GetValueType())
		m, _ := j.(map[string]any)
		id, ok := m["id"].(uint32)
		if err != nil || !ok {
			w.Failf("a class instance or enum value without its type cannot be sent as unknown natively")
			return
		}
		if m["kind"] == "enum" {
			w.U8(TagEnum)
			w.U32(id)
			p.writeInbound(w, &TypeNode{Kind: "enum", ID: &id}, v, depth+1)
			return
		}
		w.U8(TagInstance)
		w.U32(id)
		p.writeInbound(w, p.selfDescribedClass(id), v, depth+1)
	default:
		w.Failf("%s cannot be sent as unknown natively", inboundKind(v))
	}
}

// ------------------------------------------------------------ outbound

// tyOf is the default back end's descriptor of n.
func (p *Program) tyOf(n *TypeNode) baml_go.BAMLType {
	if n == nil {
		return baml_go.UnknownBAMLType()
	}
	switch n.Kind {
	case "int":
		return baml_go.PrimitiveBAMLType(baml_go.IntType)
	case "float":
		return baml_go.PrimitiveBAMLType(baml_go.FloatType)
	case "bool":
		return baml_go.PrimitiveBAMLType(baml_go.BoolType)
	case "string":
		return baml_go.PrimitiveBAMLType(baml_go.StringType)
	case "null":
		return baml_go.PrimitiveBAMLType(baml_go.NullType)
	case "bytes":
		return baml_go.PrimitiveBAMLType(baml_go.BytesType)
	case "bigint":
		return baml_go.PrimitiveBAMLType(baml_go.BigintType)
	case "literal":
		var v any
		dec := json.NewDecoder(bytesReader(n.Value))
		dec.UseNumber()
		_ = dec.Decode(&v)
		switch x := v.(type) {
		case string:
			if n.Bigint {
				return baml_go.BigintLiteralBAMLType(x)
			}
			return baml_go.StringLiteralBAMLType(x)
		case bool:
			return baml_go.BoolLiteralBAMLType(x)
		case json.Number:
			if i, err := strconv.ParseInt(string(x), 10, 64); err == nil {
				return baml_go.IntLiteralBAMLType(i)
			}
			return baml_go.FloatLiteralBAMLType(string(x))
		}
	case "list":
		return baml_go.ListBAMLType(p.tyOf(n.Of))
	case "map":
		return baml_go.MapBAMLType(p.tyOf(n.Key), p.tyOf(n.MapValue()))
	case "optional":
		return baml_go.OptionalBAMLType(p.tyOf(n.Of))
	case "tuple":
		items := make([]baml_go.BAMLType, len(n.Items))
		for i, item := range n.Items {
			items[i] = p.tyOf(item)
		}
		return baml_go.TupleBAMLType(items...)
	case "union":
		members := make([]baml_go.BAMLType, len(n.Members))
		for i, m := range n.Members {
			members[i] = p.tyOf(m)
		}
		return baml_go.UnionBAMLType(members...)
	case "class", "enum":
		td, err := p.typeDesc(n)
		if err != nil {
			break
		}
		name := p.qualify(td.QualifiedName)
		if td.Kind == "enum" {
			return baml_go.EnumBAMLType(name)
		}
		args := make([]baml_go.BAMLType, len(n.Args))
		for i, a := range n.Args {
			args[i] = p.tyOf(a)
		}
		return baml_go.ClassBAMLType(name, args...)
	}
	return baml_go.UnknownBAMLType()
}

func (p *Program) proto(n *TypeNode) *cffi.BamlTy {
	t, err := baml_go.NativeTypeProto(p.tyOf(n))
	if err != nil {
		return nil
	}
	return t
}

var nullOutbound = &cffi.BamlOutboundValue{}

// readOutbound reads a value in the typed form of n as the default back
// end's value tree.
func (p *Program) readOutbound(r *Reader, n *TypeNode, depth int) *cffi.BamlOutboundValue {
	if !r.Enter(depth) || n == nil {
		return nullOutbound
	}
	switch n.Kind {
	case "null", "never":
		return nullOutbound
	case "optional":
		if !r.Present() {
			return nullOutbound
		}
		return p.readOutbound(r, n.Of, depth+1)
	case "int":
		return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_IntValue{IntValue: r.I64()}}
	case "float":
		return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_FloatValue{FloatValue: r.F64()}}
	case "bool":
		return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_BoolValue{BoolValue: r.Bool()}}
	case "string":
		return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_StringValue{StringValue: r.String()}}
	case "bytes":
		return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_Uint8ArrayValue{Uint8ArrayValue: r.Bytes()}}
	case "bigint":
		return bigOutbound(r.Bigint())
	case "literal":
		if n.Bigint {
			return bigOutbound(r.Bigint())
		}
		return literalOutbound(n)
	case "list":
		count := r.Len()
		items := make([]*cffi.BamlOutboundValue, 0, count)
		for i := 0; i < count && r.err == nil; i++ {
			items = append(items, p.readOutbound(r, n.Of, depth+1))
		}
		return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_ListValue{ListValue: &cffi.BamlValueList{
			ItemType: p.proto(n.Of), Items: items,
		}}}
	case "map":
		count := r.Len()
		vt := n.MapValue()
		entries := make([]*cffi.BamlOutboundMapEntry, 0, count)
		for i := 0; i < count && r.err == nil; i++ {
			k := p.readOutbound(r, n.Key, depth+1)
			v := p.readOutbound(r, vt, depth+1)
			entries = append(entries, &cffi.BamlOutboundMapEntry{Key: outboundKey(k), Value: v})
		}
		return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_MapValue{MapValue: &cffi.BamlValueMap{
			KeyType: p.proto(n.Key), ValueType: p.proto(vt), Entries: entries,
		}}}
	case "tuple":
		items := make([]*cffi.BamlOutboundValue, len(n.Items))
		for i, item := range n.Items {
			items[i] = p.readOutbound(r, item, depth+1)
		}
		return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_TupleValue{TupleValue: &cffi.BamlValueTuple{
			Items: items, TupleType: p.proto(n),
		}}}
	case "class":
		td, err := p.typeDesc(n)
		if err != nil {
			r.Fail(err)
			return nullOutbound
		}
		if td.Kind == "opaque" {
			h := r.Handle()
			if r.err != nil || h == nil {
				return nullOutbound
			}
			return baml_go.NativeHandleOutbound(h, p.qualify(td.QualifiedName))
		}
		if td.Kind != "class" {
			r.Failf("a value of %s cannot be received from a generic call natively yet", td.QualifiedName)
			return nullOutbound
		}
		fields := make([]*cffi.BamlOutboundMapEntry, len(td.Fields))
		for i, f := range td.Fields {
			fields[i] = &cffi.BamlOutboundMapEntry{Key: f.Name, Value: p.readOutbound(r, subst(f.Type, n.Args), depth+1)}
		}
		args := make([]*cffi.BamlTy, len(n.Args))
		for i, a := range n.Args {
			args[i] = p.proto(a)
		}
		return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_ClassValue{ClassValue: &cffi.BamlValueClass{
			Name: p.qualify(td.QualifiedName), Fields: fields, TypeArgs: args,
		}}}
	case "enum":
		td, err := p.typeDesc(n)
		if err != nil {
			r.Fail(err)
			return nullOutbound
		}
		i := r.Variant(len(td.Variants))
		if r.err != nil {
			return nullOutbound
		}
		return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_EnumValue{EnumValue: &cffi.BamlValueEnum{
			Name: p.qualify(td.QualifiedName), Value: td.Variants[i],
		}}}
	case "union":
		i := r.U32()
		if r.err != nil {
			return nullOutbound
		}
		if int(i) >= len(n.Members) {
			r.Failf("union member %d out of range", i)
			return nullOutbound
		}
		payload := p.readOutbound(r, n.Members[i], depth+1)
		index := i
		return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_UnionVariantValue{UnionVariantValue: &cffi.BamlValueUnionVariant{
			SelfType: p.proto(n), SelectedOptionIndex: &index, Value: payload,
		}}}
	// erased (a projection the library does not resolve, such as
	// `T.Item`): library to host, the self-describing form (README).
	case "unknown", "interface", "erased":
		return p.readOutboundAny(r, depth)
	default:
		r.Failf("values of type %s cannot be received from a generic call natively yet", n.Kind)
	}
	return nullOutbound
}

func bigOutbound(b *big.Int) *cffi.BamlOutboundValue {
	if b == nil {
		return nullOutbound
	}
	return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_BigintValue{BigintValue: b.Text(16)}}
}

func literalOutbound(n *TypeNode) *cffi.BamlOutboundValue {
	var v any
	dec := json.NewDecoder(bytesReader(n.Value))
	dec.UseNumber()
	_ = dec.Decode(&v)
	switch x := v.(type) {
	case string:
		return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_StringValue{StringValue: x}}
	case bool:
		return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_BoolValue{BoolValue: x}}
	case json.Number:
		if i, err := strconv.ParseInt(string(x), 10, 64); err == nil {
			return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_IntValue{IntValue: i}}
		}
		f, _ := x.Float64()
		return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_FloatValue{FloatValue: f}}
	}
	return nullOutbound
}

// outboundKey is a map key as the default back end's (string) key.
func outboundKey(v *cffi.BamlOutboundValue) string {
	switch x := v.GetValue().(type) {
	case *cffi.BamlOutboundValue_StringValue:
		return x.StringValue
	case *cffi.BamlOutboundValue_EnumValue:
		return x.EnumValue.GetValue()
	case *cffi.BamlOutboundValue_IntValue:
		return strconv.FormatInt(x.IntValue, 10)
	case *cffi.BamlOutboundValue_BoolValue:
		return strconv.FormatBool(x.BoolValue)
	case *cffi.BamlOutboundValue_UnionVariantValue:
		return outboundKey(x.UnionVariantValue.GetValue())
	}
	return ""
}

// readOutboundAny reads a self-describing value (a position of type
// unknown) as the default back end's value tree.
func (p *Program) readOutboundAny(r *Reader, depth int) *cffi.BamlOutboundValue {
	if !r.Enter(depth) {
		return nullOutbound
	}
	switch tag := r.U8(); tag {
	case TagNull:
		return nullOutbound
	case TagBool:
		return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_BoolValue{BoolValue: r.Bool()}}
	case TagInt:
		return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_IntValue{IntValue: r.I64()}}
	case TagFloat:
		return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_FloatValue{FloatValue: r.F64()}}
	case TagString:
		return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_StringValue{StringValue: r.String()}}
	case TagBytes:
		return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_Uint8ArrayValue{Uint8ArrayValue: r.Bytes()}}
	case TagBigint:
		return bigOutbound(r.Bigint())
	case TagList, TagTuple:
		count := r.Len()
		items := make([]*cffi.BamlOutboundValue, 0, count)
		for i := 0; i < count && r.err == nil; i++ {
			items = append(items, p.readOutboundAny(r, depth+1))
		}
		return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_ListValue{ListValue: &cffi.BamlValueList{
			ItemType: p.proto(nil), Items: items,
		}}}
	case TagMap:
		count := r.Len()
		entries := make([]*cffi.BamlOutboundMapEntry, 0, count)
		for i := 0; i < count && r.err == nil; i++ {
			k := p.readOutboundAny(r, depth+1)
			v := p.readOutboundAny(r, depth+1)
			entries = append(entries, &cffi.BamlOutboundMapEntry{Key: outboundKey(k), Value: v})
		}
		return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_MapValue{MapValue: &cffi.BamlValueMap{
			KeyType: p.proto(&TypeNode{Kind: "string"}), ValueType: p.proto(nil), Entries: entries,
		}}}
	case TagInstance, TagEnum:
		id := r.U32()
		if r.err != nil {
			return nullOutbound
		}
		if tag == TagEnum {
			return p.readOutbound(r, &TypeNode{Kind: "enum", ID: &id}, depth+1)
		}
		return p.readOutbound(r, p.selfDescribedClass(id), depth+1)
	case TagHandle:
		h := r.Handle()
		kind := r.U8()
		if r.err != nil || h == nil {
			return nullOutbound
		}
		if kind != 2 {
			h.Release()
			r.Failf("a function value or future inside a value cannot be received from a dynamic call natively yet")
			return nullOutbound
		}
		return baml_go.NativeHandleOutbound(h, "")
	default:
		r.Failf("self-describing tag %d cannot be received from a generic call natively yet", tag)
	}
	return nullOutbound
}

// ------------------------------------------------------------ callbacks

// hostAdapter is the host function for a Go function passed to a generic
// function's function-typed parameter fn: the default back end's adapter,
// fed the arguments BAML sends (self-describing, read by fn's parameter
// types) and answered by fn's result type.
func (p *Program) hostAdapter(call func(context.Context, []baml_go.Value) (baml_go.Input, error), fn *TypeNode) HostFn {
	return func(ctx context.Context, r *Reader, w *Writer) uint32 {
		if !r.Count(len(fn.Params)) {
			return w.ArgumentError(p, r.Err())
		}
		args := make([]baml_go.Value, len(fn.Params))
		for i, param := range fn.Params {
			args[i] = baml_go.NativeValue(p.readOutboundAt(r, param, 0))
		}
		if err := r.Err(); err != nil {
			return w.ArgumentError(p, err)
		}
		result, err := call(ctx, args)
		if err != nil {
			return w.Failure(p, err)
		}
		tree, natives, err := baml_go.NativeInbound(result)
		if err != nil {
			return w.ContractViolation(p, "the callable's result does not inhabit its declared type: "+err.Error())
		}
		w.natives = natives
		if fn.Returns == nil || fn.Returns.Kind == "null" {
			w.U8(TagNull)
		} else {
			p.writeInboundAt(w, fn.Returns, tree, 0)
		}
		if err := w.Err(); err != nil {
			return w.ContractViolation(p, "the callable's result does not inhabit its declared type: "+err.Error())
		}
		return ReplyReturned
	}
}

// readOutboundAt reads a self-describing value whose declared type is n: at
// a union position it is in the member form (tag 16), containers pass
// their element types down, an instance reads its fields by n's type
// arguments.
func (p *Program) readOutboundAt(r *Reader, n *TypeNode, depth int) *cffi.BamlOutboundValue {
	if !r.Enter(depth) {
		return nullOutbound
	}
	core := n
	if core != nil && core.Kind == "optional" {
		if r.PeekTag() == TagNull {
			r.U8()
			return nullOutbound
		}
		core = core.Of
	}
	if core == nil {
		return p.readOutboundAny(r, depth)
	}
	switch tag := r.PeekTag(); {
	case tag == TagMember && core.Kind == "union":
		r.U8()
		return p.readOutbound(r, core, depth+1)
	case tag == TagList && core.Kind == "list":
		r.U8()
		count := r.Len()
		items := make([]*cffi.BamlOutboundValue, 0, count)
		for i := 0; i < count && r.err == nil; i++ {
			items = append(items, p.readOutboundAt(r, core.Of, depth+1))
		}
		return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_ListValue{ListValue: &cffi.BamlValueList{
			ItemType: p.proto(core.Of), Items: items,
		}}}
	case tag == TagMap && core.Kind == "map":
		r.U8()
		count := r.Len()
		vt := core.MapValue()
		entries := make([]*cffi.BamlOutboundMapEntry, 0, count)
		for i := 0; i < count && r.err == nil; i++ {
			k := p.readOutboundAt(r, core.Key, depth+1)
			v := p.readOutboundAt(r, vt, depth+1)
			entries = append(entries, &cffi.BamlOutboundMapEntry{Key: outboundKey(k), Value: v})
		}
		return &cffi.BamlOutboundValue{Value: &cffi.BamlOutboundValue_MapValue{MapValue: &cffi.BamlValueMap{
			KeyType: p.proto(core.Key), ValueType: p.proto(vt), Entries: entries,
		}}}
	case tag == TagInstance && core.Kind == "class":
		r.U8()
		id := r.U32()
		if r.err != nil {
			return nullOutbound
		}
		v := p.readOutbound(r, p.selfDescribedClass(id), depth+1)
		// The declared type, when it is this class, gives the instance's
		// type arguments, which the tag does not carry.
		if c, ok := v.GetValue().(*cffi.BamlOutboundValue_ClassValue); ok && core.ID != nil && *core.ID == id && len(core.Args) > 0 {
			args := make([]*cffi.BamlTy, len(core.Args))
			for i, a := range core.Args {
				args[i] = p.proto(a)
			}
			c.ClassValue.TypeArgs = args
		}
		return v
	}
	return p.readOutboundAny(r, depth)
}

// writeInboundAt writes v self-describing under the declared type n: a
// union member in the member form (tag 16), containers by their element
// types.
func (p *Program) writeInboundAt(w *Writer, n *TypeNode, v *cffi.InboundValue, depth int) {
	if depth >= MaxDepth {
		w.Failf("value is nested deeper than %d levels", MaxDepth)
		return
	}
	core := n
	if core != nil && core.Kind == "optional" {
		if isNullInbound(v) {
			w.U8(TagNull)
			return
		}
		core = core.Of
	}
	if core == nil {
		p.writeInboundAny(w, v, depth)
		return
	}
	switch core.Kind {
	case "union":
		i, _ := p.pickMember(core, v)
		if i < 0 {
			w.FailMismatch("%s is no member of the union", inboundKind(v))
			return
		}
		w.U8(TagMember)
		w.U32(uint32(i))
		p.writeInbound(w, core.Members[i], v, depth+1)
	case "list":
		x, ok := v.GetValue().(*cffi.InboundValue_ListValue)
		if !ok {
			w.FailMismatch("expected a list, got %s", inboundKind(v))
			return
		}
		w.U8(TagList)
		w.Len(len(x.ListValue.GetValues()))
		for _, item := range x.ListValue.GetValues() {
			p.writeInboundAt(w, core.Of, item, depth+1)
		}
	case "map":
		x, ok := v.GetValue().(*cffi.InboundValue_MapValue)
		if !ok {
			w.FailMismatch("expected a map, got %s", inboundKind(v))
			return
		}
		w.U8(TagMap)
		w.Len(len(x.MapValue.GetEntries()))
		vt := core.MapValue()
		for _, e := range x.MapValue.GetEntries() {
			p.writeInboundAt(w, core.Key, inboundKey(e), depth+1)
			p.writeInboundAt(w, vt, e.GetValue(), depth+1)
		}
	case "class":
		td, err := p.typeDesc(core)
		if err != nil {
			w.Fail(err)
			return
		}
		w.U8(TagInstance)
		w.U32(td.ID)
		p.writeInbound(w, p.selfDescribedClass(td.ID), v, depth+1)
	case "enum":
		td, err := p.typeDesc(core)
		if err != nil {
			w.Fail(err)
			return
		}
		w.U8(TagEnum)
		w.U32(td.ID)
		p.writeInbound(w, core, v, depth+1)
	default:
		p.writeInboundAny(w, v, depth)
	}
}

// selfDescribedClass is the type a class instance's fields are written by
// in the self-describing form (tag 10): a tag carries no type arguments, so
// a field typed by a class parameter is itself self-describing there.
func (p *Program) selfDescribedClass(id uint32) *TypeNode {
	n := &TypeNode{Kind: "class", ID: &id}
	if int(id) < len(p.lib.desc.Types) {
		for i := 0; i < p.lib.desc.Types[id].TypeParams; i++ {
			n.Args = append(n.Args, &TypeNode{Kind: "unknown"})
		}
	}
	return n
}

// writeNativeHandle writes an instance of opaque class td: the native
// library handle the value tree's handle node stands for (see
// baml_go.NativeInbound).
func (p *Program) writeNativeHandle(w *Writer, td *TypeDesc, v *cffi.InboundValue) {
	x, ok := v.GetValue().(*cffi.InboundValue_Handle)
	if !ok {
		w.FailMismatch("expected an instance of %s, got %s", td.QualifiedName, inboundKind(v))
		return
	}
	key := x.Handle.GetKey()
	if key == 0 || key > uint64(len(w.natives)) {
		w.Failf("only a value the BAML library returned (and that is not released) can be sent back")
		return
	}
	h, ok := w.natives[key-1].(*Handle)
	if !ok {
		w.Failf("only a value the BAML library returned (and that is not released) can be sent back")
		return
	}
	w.Handle(h)
}
