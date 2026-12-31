package bamllib

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"math"
	"math/big"
	"os"
	"reflect"
	"sort"
	"strconv"
	"strings"

	baml_go "github.com/boundaryml/baml-go"
)

// RefusedError is a call the library did not run (bad arguments, too many
// calls in flight, ...) or whose result it could not copy.
type RefusedError struct{ Message string }

func (e *RefusedError) Error() string { return "BAML library refused the call: " + e.Message }

// statusError turns a finished call that did not return into a Go error.
func (p *Program) statusError(ctx context.Context, status uint32, data []byte) error {
	return p.statusErrorAt(ctx, status, data, nil)
}

// statusErrorAt is statusError for a call whose thrown value has the
// declared type throws (a function value's): a union in it can arrive as
// tag 16 (member index, then the member's typed form).
func (p *Program) statusErrorAt(ctx context.Context, status uint32, data []byte, throws *TypeNode) error {
	switch status {
	case StatusThrew, StatusPanicked:
		kind := "error"
		if status == StatusPanicked {
			kind = "panic"
		}
		// Generic: classes as map[string]any and enums as their variant
		// name, as the other back end gives them, whatever the package
		// generated for those types.
		r := Reader{B: data, prog: p, generic: true, declared: throws}
		className, message, value := r.thrown(kind)
		valueEnd := r.P
		trace := r.readTrace()
		if err := r.Done(); err != nil {
			return fmt.Errorf("BAML %s: cannot decode the thrown value: %w", kind, err)
		}
		if p.m.NewError != nil {
			// The bytes are kept (a copy: data may be a reused buffer), so a
			// callback that returns this error throws the same value on.
			held := &forwardHeld{values: r.held, handles: r.handles}
			if status == StatusThrew {
				held.throws = throws
			}
			err := p.m.NewError(kind, className, message, value, append([]byte(nil), data[:valueEnd]...), held)
			if len(trace) > 0 {
				if setter, ok := err.(interface{ SetTrace([]string) }); ok {
					setter.SetTrace(trace)
				}
			}
			return err
		}
		return fmt.Errorf("BAML %s: %s: %s", kind, className, message)
	case StatusExited:
		r := Reader{B: data}
		code := r.I64()
		// Like the bridge: the process exits with the code BAML passed to
		// baml.sys.exit (an out-of-range code becomes 1).
		if code < math.MinInt32 || code > math.MaxInt32 {
			code = 1
		}
		os.Exit(int(code))
		return nil
	case StatusCancelled:
		if err := ctx.Err(); err != nil {
			return err
		}
		return context.Canceled
	case StatusTimedOut:
		// The library's timer and Go's can see one deadline in either
		// order: once the call timed out, wait for the context to say so,
		// so the error is exactly ctx.Err(), as with the default back end.
		if done := ctx.Done(); done != nil {
			if _, ok := ctx.Deadline(); ok {
				<-done
				return ctx.Err()
			}
		}
		return context.DeadlineExceeded
	case StatusRefused:
		message := string(data)
		// Bad arguments: the other back end reports them as a BAML
		// InvalidArgument error, so this one does too. Other refusals (too
		// many calls in flight, a platform that cannot switch tasks, a result
		// that cannot be copied) stay a RefusedError.
		if strings.HasPrefix(message, "argument") && p.m.NewError != nil {
			return p.m.NewError("error", "baml.errors.TypeMismatch", message, map[string]any{"message": message}, nil, nil)
		}
		return &RefusedError{Message: message}
	default:
		return fmt.Errorf("BAML library returned unknown status %d", status)
	}
}

// thrown reads a thrown or panic value: its class name (qualified like the
// other back end: the program's own types carry the `user.` package; a value
// that is not a class instance is `baml.error` or `baml.panic`), its message
// field when it has one, and the value.
func (r *Reader) thrown(kind string) (string, string, any) {
	if r.P >= len(r.B) {
		r.short()
		return "", "", nil
	}
	tag := r.B[r.P]
	className := "baml." + kind
	switch tag {
	case TagInstance:
		if len(r.B)-r.P >= 5 {
			id := uint32(r.B[r.P+1]) | uint32(r.B[r.P+2])<<8 | uint32(r.B[r.P+3])<<16 | uint32(r.B[r.P+4])<<24
			if r.prog != nil && int(id) < len(r.prog.lib.desc.Types) {
				className = r.prog.qualify(r.prog.lib.desc.Types[id].QualifiedName)
			}
		}
	case TagForeignClass:
		save := r.P
		r.P++
		className = r.prog.qualify(r.String())
		r.P = save
	case TagMember:
		// Under a declared union throws type the member is named: an
		// instance of a class member is that class.
		if member := r.declaredMember(); member != nil && member.Kind == "class" && member.ID != nil &&
			r.prog != nil && int(*member.ID) < len(r.prog.lib.desc.Types) {
			className = r.prog.qualify(r.prog.lib.desc.Types[*member.ID].QualifiedName)
		}
	}
	value := r.AnyAt(r.declared, 0)
	message := ""
	switch v := value.(type) {
	case string:
		// A runtime panic (division by zero, index out of bounds) is a
		// string; keep its text, which the other back end gets from a class.
		// A thrown string has no message, as with the other back end.
		if tag == TagString && kind == "panic" {
			message = v
		}
	case map[string]any:
		if m, ok := v["message"].(string); ok {
			message = m
		}
	}
	return className, message, value
}

func (r *Reader) readTrace() []string {
	if r.err != nil || r.P+4 > len(r.B) {
		return nil
	}
	n := int(r.U32())
	if r.err != nil || n == 0 {
		return nil
	}
	out := make([]string, 0, n)
	for i := 0; i < n && r.err == nil; i++ {
		out = append(out, r.String())
	}
	return out
}

// declaredMember is the member a tag 16 at the reader's position names
// under the declared type (nil when it cannot be told).
func (r *Reader) declaredMember() *TypeNode {
	n := r.declared
	if n != nil && n.Kind == "optional" {
		n = n.Of
	}
	if n == nil || n.Kind != "union" || len(r.B)-r.P < 5 {
		return nil
	}
	i := uint32(r.B[r.P+1]) | uint32(r.B[r.P+2])<<8 | uint32(r.B[r.P+3])<<16 | uint32(r.B[r.P+4])<<24
	if int(i) >= len(n.Members) {
		return nil
	}
	return n.Members[i]
}

// qualify adds the `user.` package to a name of the program's own types,
// which `describe` lists without it.
func (p *Program) qualify(name string) string {
	if p == nil || name == "" {
		return name
	}
	for _, prefix := range []string{"baml.", "sys.", "ai.", "trace.", "reflect.", "user."} {
		if len(name) > len(prefix) && name[:len(prefix)] == prefix {
			return name
		}
	}
	if t, ok := p.lib.desc.typeByName(name); ok && t != nil {
		return "user." + name
	}
	return name
}

// Any reads a value in the self-describing form. Instances of classes the
// package generated come back as their Go structs; other classes as
// map[string]any (keyed by field name), enums as their variant name, lists
// as []any, maps as map[string]any (or map[any]any for other keys).
func (r *Reader) Any(depth int) any {
	if !r.Enter(depth) {
		return nil
	}
	switch tag := r.U8(); tag {
	case TagNull:
		return nil
	case TagBool:
		return r.Bool()
	case TagInt:
		return r.I64()
	case TagFloat:
		return r.F64()
	case TagString:
		return r.String()
	case TagBytes:
		return r.Bytes()
	case TagBigint:
		return r.Bigint()
	case TagList:
		n := r.Len()
		out := make([]any, n)
		for i := range out {
			out[i] = r.Any(depth + 1)
		}
		return out
	case TagTuple:
		return r.readTupleBody(nil, depth)
	case TagTypedTuple:
		carried := r.Bytes()
		var node *TypeNode
		if len(carried) > 0 {
			var parsed TypeNode
			if err := json.Unmarshal(carried, &parsed); err == nil {
				node = &parsed
			}
		}
		return r.readTupleBody(node, depth)
	case TagMap:
		n := r.Len()
		strs := make(map[string]any, n)
		var others map[any]any
		for i := 0; i < n; i++ {
			k := r.Any(depth + 1)
			v := r.Any(depth + 1)
			if s, ok := k.(string); ok && others == nil {
				strs[s] = v
				continue
			}
			if others == nil {
				others = make(map[any]any, n)
				for ks, vs := range strs {
					others[ks] = vs
				}
			}
			if isHashable(k) {
				others[k] = v
			} else {
				r.Failf("map key %T cannot be a Go map key", k)
			}
		}
		if others != nil {
			return others
		}
		return strs
	case TagInstance:
		id := r.U32()
		return r.instance(id, nil, depth)
	case TagEnum:
		id := r.U32()
		idx := r.U32()
		if r.prog == nil || int(id) >= len(r.prog.lib.desc.Types) {
			r.Failf("enum type id %d out of range", id)
			return nil
		}
		t := &r.prog.lib.desc.Types[id]
		if int(idx) >= len(t.Variants) {
			r.Failf("enum variant %d out of range", idx)
			return nil
		}
		if decode, ok := r.prog.decoders[id]; ok && !r.generic {
			// Re-read through the generated decoder, which expects the index.
			save := r.P
			r.P -= 4
			v := decode(r, depth)
			if r.err == nil && r.P != save {
				r.Failf("enum decoder misread")
			}
			return v
		}
		return t.Variants[idx]
	case TagForeignClass:
		_ = r.String() // class name; the value carries only the fields
		n := r.Len()
		out := make(map[string]any, n)
		for i := 0; i < n; i++ {
			name := r.String()
			out[name] = r.Any(depth + 1)
		}
		return out
	case TagForeignEnum:
		_ = r.String()
		return r.String()
	case TagHandle:
		// A function value, future or object BAML returned inside `unknown`:
		// Go owns the handle (released when collected).
		h := r.Handle()
		r.U8() // kind: 0 function, 1 future, 2 object
		return h
	case TagHostValue:
		return r.hostValueToken()
	case TagType:
		return r.ReflectedType()
	default:
		r.Failf("unknown self-describing tag %d", tag)
		return nil
	}
}

func isHashable(v any) bool {
	if v == nil {
		return true
	}
	return reflect.TypeOf(v).Comparable()
}

func (r *Reader) readTupleBody(node *TypeNode, depth int) any {
	mark := r.Mark()
	if node != nil && node.Kind == "tuple" && r.prog != nil {
		key := node.canonicalKey(r.prog)
		if dec, ok := r.prog.tupleDecoderByKey(key); ok {
			v := dec(r, depth)
			if r.err == nil {
				return v
			}
			r.Reset(mark)
		}
	}
	n := r.Len()
	if r.err != nil {
		return nil
	}
	if (node == nil || node.Kind != "tuple") && r.prog != nil {
		if decoders := r.prog.exactTupleDecoders(n); len(decoders) > 0 {
			for _, dec := range decoders {
				r.Reset(mark)
				v := dec(r, depth)
				if r.err == nil {
					return v
				}
			}
			r.Reset(mark)
			n = r.Len()
		}
	}
	out := make([]any, n)
	for i := range out {
		var item *TypeNode
		if node != nil && node.Kind == "tuple" && i < len(node.Items) {
			item = node.Items[i]
		}
		out[i] = r.AnyAt(item, depth+1)
	}
	return collapseHomogeneousTuple(node, out)
}

func collapseHomogeneousTuple(node *TypeNode, items []any) any {
	if len(items) == 0 {
		return items
	}
	if node != nil && node.Kind == "tuple" && len(node.Items) == len(items) {
		first := node.Items[0]
		if first == nil {
			return items
		}
		for _, s := range node.Items[1:] {
			if s == nil || s.Kind != first.Kind {
				return items
			}
		}
		switch first.Kind {
		case "bool", "int", "float", "string":
		default:
			return items
		}
	}
	switch items[0].(type) {
	case bool:
		out := make([]bool, len(items))
		for i, v := range items {
			b, ok := v.(bool)
			if !ok {
				return items
			}
			out[i] = b
		}
		return out
	case int64:
		out := make([]int64, len(items))
		for i, v := range items {
			n, ok := v.(int64)
			if !ok {
				return items
			}
			out[i] = n
		}
		return out
	case float64:
		out := make([]float64, len(items))
		for i, v := range items {
			f, ok := v.(float64)
			if !ok {
				return items
			}
			out[i] = f
		}
		return out
	case string:
		out := make([]string, len(items))
		for i, v := range items {
			s, ok := v.(string)
			if !ok {
				return items
			}
			out[i] = s
		}
		return out
	default:
		return items
	}
}

// instance reads the typed fields of an instance of library type id.
// When args is non-empty (an instantiated generic class in a typed position),
// each field's type has its type parameters substituted and normalized before
// reading; self-describing tag 10 instances pass nil and keep the erased path.
func (r *Reader) instance(id uint32, args []*TypeNode, depth int) any {
	if r.prog == nil || int(id) >= len(r.prog.lib.desc.Types) {
		r.Failf("class type id %d out of range", id)
		return nil
	}
	if len(args) == 0 && !r.generic {
		if decode, ok := r.prog.decoders[id]; ok {
			return decode(r, depth+1)
		}
	}
	t := &r.prog.lib.desc.Types[id]
	if t.Kind == "opaque" {
		// An instance of an opaque class is its handle.
		return r.Handle()
	}
	out := make(map[string]any, len(t.Fields))
	for _, f := range t.Fields {
		ft := f.Type
		if len(args) > 0 {
			ft = substituteTypeNode(r.prog, ft, args)
		}
		out[f.Name] = r.Node(ft, depth+1)
	}
	return out
}

// AnyAt reads a self-describing value whose declared type is n (nil:
// unknown): at a union position it can be tag 16, a member index into the
// flat member list n gives, then the member's typed form; containers pass
// their element types down. Anything else reads as Any.
func (r *Reader) AnyAt(n *TypeNode, depth int) any {
	if n == nil {
		return r.Any(depth)
	}
	if !r.Enter(depth) {
		return nil
	}
	core := n
	for core != nil && core.Kind == "optional" {
		if r.PeekTag() == TagNull {
			r.U8()
			return nil
		}
		core = core.Of
	}
	if core == nil {
		return r.Any(depth)
	}
	switch tag := r.PeekTag(); {
	case tag == TagMember && core.Kind == "union":
		r.U8()
		i := r.U32()
		if r.err != nil {
			return nil
		}
		if int(i) >= len(core.Members) {
			r.Failf("union member %d out of range", i)
			return nil
		}
		return r.Node(core.Members[i], depth+1)
	case tag == TagList && core.Kind == "list":
		r.U8()
		out := make([]any, r.Len())
		for i := range out {
			out[i] = r.AnyAt(core.Of, depth+1)
		}
		return out
	case tag == TagTuple && core.Kind == "tuple":
		r.U8()
		return r.readTupleBody(core, depth)
	case tag == TagTypedTuple:
		r.U8()
		carried := r.Bytes()
		node := core
		if len(carried) > 0 {
			var parsed TypeNode
			if err := json.Unmarshal(carried, &parsed); err == nil {
				node = &parsed
			}
		}
		return r.readTupleBody(node, depth)
	case tag == TagMap && core.Kind == "map":
		r.U8()
		count := r.Len()
		strs := make(map[string]any, count)
		var others map[any]any
		for i := 0; i < count; i++ {
			k := r.AnyAt(core.Key, depth+1)
			v := r.AnyAt(core.MapValue(), depth+1)
			if s, ok := k.(string); ok && others == nil {
				strs[s] = v
				continue
			}
			if others == nil {
				others = make(map[any]any, count)
				for ks, vs := range strs {
					others[ks] = vs
				}
			}
			if isHashable(k) {
				others[k] = v
			}
		}
		if others != nil {
			return others
		}
		return strs
	}
	return r.Any(depth)
}

// Dynamic reads the value at a description-driven site (a `json` value):
// the typed form of the type the library describes there.
func (r *Reader) Dynamic(siteIndex int, depth int) any {
	return r.Node(r.prog.sites[siteIndex].node, depth)
}

// AnySite reads a self-describing value (a host call's argument, a function
// value's result) at a description-driven site (a `json` value): the type the
// library describes there tells its union positions, where the value can be
// in the member form (tag 16).
func (r *Reader) AnySite(siteIndex int, depth int) any {
	return r.AnyAt(r.prog.sites[siteIndex].node, depth)
}

// Node reads a value in the typed form of type n.
func (r *Reader) Node(n *TypeNode, depth int) any {
	if !r.Enter(depth) || n == nil {
		return nil
	}
	switch n.Kind {
	case "int":
		return r.I64()
	case "float":
		return r.F64()
	case "bool":
		return r.Bool()
	case "string":
		return r.String()
	case "bytes":
		return r.Bytes()
	case "bigint":
		return r.Bigint()
	case "type":
		return r.ReflectedType()
	case "null":
		return nil
	case "literal":
		if n.Bigint {
			// Typed bytes of a bigint (format 4).
			return r.Bigint()
		}
		var v any
		dec := json.NewDecoder(bytesReader(n.Value))
		dec.UseNumber()
		_ = dec.Decode(&v)
		if num, ok := v.(json.Number); ok {
			if i, err := strconv.ParseInt(string(num), 10, 64); err == nil {
				return i
			}
			f, _ := strconv.ParseFloat(string(num), 64)
			return f
		}
		return v
	case "class":
		if n.ID == nil {
			r.Failf("class without id")
			return nil
		}
		return r.instance(*n.ID, n.Args, depth-1)
	case "enum":
		if n.ID == nil || r.prog == nil || int(*n.ID) >= len(r.prog.lib.desc.Types) {
			r.Failf("enum without id")
			return nil
		}
		t := &r.prog.lib.desc.Types[*n.ID]
		if decode, ok := r.prog.decoders[*n.ID]; ok && !r.generic {
			return decode(r, depth)
		}
		return t.Variants[r.Variant(len(t.Variants))]
	case "optional":
		if !r.Present() {
			return nil
		}
		return r.Node(n.Of, depth+1)
	case "list":
		count := r.Len()
		out := make([]any, count)
		for i := range out {
			out[i] = r.Node(n.Of, depth+1)
		}
		return out
	case "map":
		count := r.Len()
		strs := make(map[string]any, count)
		var others map[any]any
		vt := n.MapValue()
		for i := 0; i < count; i++ {
			k := r.Node(n.Key, depth+1)
			v := r.Node(vt, depth+1)
			if s, ok := k.(string); ok && others == nil {
				strs[s] = v
				continue
			}
			if others == nil {
				others = make(map[any]any, count)
				for ks, vs := range strs {
					others[ks] = vs
				}
			}
			if isHashable(k) {
				others[k] = v
			}
		}
		if others != nil {
			return others
		}
		return strs
	case "tuple":
		out := make([]any, len(n.Items))
		for i, item := range n.Items {
			out[i] = r.Node(item, depth+1)
		}
		return out
	case "union":
		i := r.U32()
		if int(i) >= len(n.Members) {
			r.Failf("union member %d out of range", i)
			return nil
		}
		return r.Node(n.Members[i], depth+1)
	// erased: library to host, the self-describing form (README).
	case "unknown", "interface", "erased":
		return r.Any(depth)
	case "host_value":
		return r.HostValue()
	case "function", "future":
		return r.Handle()
	default:
		r.Failf("values of type %s cannot cross yet", n.Kind)
		return nil
	}
}

type visitKey struct {
	typ reflect.Type
	ptr uintptr
}

// Any writes v in the self-describing form. It knows Go's own values (nil,
// bool, integers, floats, string, []byte, *big.Int, slices, maps, pointers)
// and the generated types the program registered with RegisterEncoder.
func (w *Writer) Any(p *Program, v any, depth int) {
	w.anyWrite(p, v, nil, depth)
}

func (w *Writer) anyWrite(p *Program, v any, active map[visitKey]bool, depth int) {
	if w.err != nil {
		return
	}
	if depth >= MaxDepth {
		w.Failf("value is nested deeper than %d levels", MaxDepth)
		return
	}
	switch x := v.(type) {
	case nil:
		w.U8(TagNull)
	case bool:
		w.U8(TagBool)
		w.Bool(x)
	case int:
		w.U8(TagInt)
		w.I64(int64(x))
	case int8:
		w.U8(TagInt)
		w.I64(int64(x))
	case int16:
		w.U8(TagInt)
		w.I64(int64(x))
	case int32:
		w.U8(TagInt)
		w.I64(int64(x))
	case int64:
		w.U8(TagInt)
		w.I64(x)
	case uint8:
		w.U8(TagInt)
		w.I64(int64(x))
	case uint16:
		w.U8(TagInt)
		w.I64(int64(x))
	case uint32:
		w.U8(TagInt)
		w.I64(int64(x))
	case uint:
		w.anyUint(uint64(x))
	case uint64:
		w.anyUint(x)
	case float32:
		w.U8(TagFloat)
		w.F64(float64(x))
	case float64:
		w.U8(TagFloat)
		w.F64(x)
	case string:
		w.U8(TagString)
		w.String(x)
	case []byte:
		w.U8(TagBytes)
		w.Bytes(x)
	case *big.Int:
		w.U8(TagBigint)
		w.Bigint(x)
	case big.Int:
		w.U8(TagBigint)
		w.Bigint(&x)
	case baml_go.BAMLType:
		w.U8(TagType)
		w.ReflectedType(x)
	case []any:
		if len(x) > 0 {
			key := visitKey{typ: reflect.TypeOf(x), ptr: reflect.ValueOf(x).Pointer()}
			if active[key] {
				w.Failf("cyclic Go slice cannot cross the BAML ABI")
				return
			}
			if active == nil {
				active = map[visitKey]bool{}
			}
			active[key] = true
			defer delete(active, key)
		}
		w.U8(TagList)
		w.Len(len(x))
		for _, e := range x {
			if w.err != nil {
				return
			}
			w.anyWrite(p, e, active, depth+1)
		}
	case map[string]any:
		if len(x) > 0 {
			key := visitKey{typ: reflect.TypeOf(x), ptr: reflect.ValueOf(x).Pointer()}
			if active[key] {
				w.Failf("cyclic Go map cannot cross the BAML ABI")
				return
			}
			if active == nil {
				active = map[visitKey]bool{}
			}
			active[key] = true
			defer delete(active, key)
		}
		w.U8(TagMap)
		keys := make([]string, 0, len(x))
		for k := range x {
			keys = append(keys, k)
		}
		sort.Strings(keys) // a stable order: Go maps iterate randomly
		w.Len(len(keys))
		for _, k := range keys {
			if w.err != nil {
				return
			}
			w.U8(TagString)
			w.String(k)
			w.anyWrite(p, x[k], active, depth+1)
		}
	default:
		if p != nil {
			if enc, ok := p.encoderFor(v); ok {
				enc(w, v, depth)
				return
			}
		}
		w.anyReflect(p, reflect.ValueOf(v), active, depth)
	}
}

// JSON writes v, a value at a `json` site, in the self-describing form,
// preserving nil collections as JSON null, rejecting non-finite floats with
// today's Go back end's message (`baml_go.JSON`), and rejecting cycles.
func (w *Writer) JSON(p *Program, v any, depth int) {
	w.writeJSON(p, reflect.ValueOf(v), nil, "$", depth)
}

// JSONOrRegistered writes v with its registered generated encoder when p has
// one (for `json | T` dynamic unions such as `json | baml.media.Image`), and
// otherwise validates and writes v as JSON.
func (w *Writer) JSONOrRegistered(p *Program, v any, depth int) {
	if p != nil && v != nil {
		if enc, ok := p.encoderFor(v); ok {
			enc(w, v, depth)
			return
		}
	}
	w.JSON(p, v, depth)
}

func (w *Writer) writeJSON(p *Program, v reflect.Value, active map[visitKey]bool, path string, depth int) {
	if w.err != nil {
		return
	}
	if depth >= MaxDepth {
		w.Failf("encode baml.json.json at %s: value is nested deeper than %d levels", path, MaxDepth)
		return
	}
	if !v.IsValid() {
		w.U8(TagNull)
		return
	}
	if v.Kind() == reflect.Interface {
		if v.IsNil() {
			w.U8(TagNull)
			return
		}
		w.writeJSON(p, v.Elem(), active, path, depth+1)
		return
	}
	if (v.Kind() == reflect.Pointer || v.Kind() == reflect.Map || v.Kind() == reflect.Slice) && v.IsNil() {
		w.U8(TagNull)
		return
	}
	if v.CanInterface() {
		switch x := v.Interface().(type) {
		case *big.Int:
			w.U8(TagBigint)
			w.Bigint(x)
			return
		case big.Int:
			w.U8(TagBigint)
			w.Bigint(&x)
			return
		case baml_go.InputMarshaler:
			w.Failf("encode baml.json.json at %s: generated BAML values are not JSON", path)
			return
		case baml_go.DynamicClass:
			w.Failf("encode baml.json.json at %s: BAML classes are not JSON", path)
			return
		case baml_go.DynamicEnum:
			w.Failf("encode baml.json.json at %s: BAML enums are not JSON", path)
			return
		case baml_go.DynamicType:
			w.Failf("encode baml.json.json at %s: generated BAML values are not JSON", path)
			return
		}
	}
	switch v.Kind() {
	case reflect.Pointer:
		key := visitKey{typ: v.Type(), ptr: v.Pointer()}
		if active[key] {
			w.Failf("encode baml.json.json at %s: cyclic Go pointer cannot cross the BAML ABI", path)
			return
		}
		if active == nil {
			active = map[visitKey]bool{}
		}
		active[key] = true
		defer delete(active, key)
		w.writeJSON(p, v.Elem(), active, path, depth+1)
	case reflect.Bool:
		w.U8(TagBool)
		w.Bool(v.Bool())
	case reflect.String:
		w.U8(TagString)
		w.String(v.String())
	case reflect.Int, reflect.Int8, reflect.Int16, reflect.Int32, reflect.Int64:
		w.U8(TagInt)
		w.I64(v.Int())
	case reflect.Uint, reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64, reflect.Uintptr:
		w.anyUint(v.Uint())
	case reflect.Float32, reflect.Float64:
		f := v.Float()
		if math.IsNaN(f) || math.IsInf(f, 0) {
			w.Failf("encode baml.json.json at %s: non-finite float %v is not JSON", path, f)
			return
		}
		w.U8(TagFloat)
		w.F64(f)
	case reflect.Slice:
		if v.Type().Elem().Kind() == reflect.Uint8 {
			w.Failf("encode baml.json.json at %s: byte slices are not JSON", path)
			return
		}
		if v.Len() > 0 {
			key := visitKey{typ: v.Type(), ptr: v.Pointer()}
			if active[key] {
				w.Failf("encode baml.json.json at %s: cyclic Go slice cannot cross the BAML ABI", path)
				return
			}
			if active == nil {
				active = map[visitKey]bool{}
			}
			active[key] = true
			defer delete(active, key)
		}
		w.U8(TagList)
		w.Len(v.Len())
		for i := 0; i < v.Len() && w.err == nil; i++ {
			w.writeJSON(p, v.Index(i), active, fmt.Sprintf("%s[%d]", path, i), depth+1)
		}
	case reflect.Array:
		w.U8(TagList)
		w.Len(v.Len())
		for i := 0; i < v.Len() && w.err == nil; i++ {
			w.writeJSON(p, v.Index(i), active, fmt.Sprintf("%s[%d]", path, i), depth+1)
		}
	case reflect.Map:
		key := visitKey{typ: v.Type(), ptr: v.Pointer()}
		if active[key] {
			w.Failf("encode baml.json.json at %s: cyclic Go map cannot cross the BAML ABI", path)
			return
		}
		if active == nil {
			active = map[visitKey]bool{}
		}
		active[key] = true
		defer delete(active, key)
		type entry struct{ k, v reflect.Value }
		entries := make([]entry, 0, v.Len())
		for it := v.MapRange(); it.Next(); {
			entries = append(entries, entry{it.Key(), it.Value()})
		}
		sort.SliceStable(entries, func(i, j int) bool {
			return fmt.Sprint(entries[i].k.Interface()) < fmt.Sprint(entries[j].k.Interface())
		})
		w.U8(TagMap)
		w.Len(len(entries))
		for _, e := range entries {
			if w.err != nil {
				return
			}
			at := fmt.Sprintf("%s[%v]", path, e.k.Interface())
			if e.k.Kind() == reflect.String {
				at = fmt.Sprintf("%s[%q]", path, e.k.String())
				w.U8(TagString)
				w.String(e.k.String())
			} else {
				w.writeJSON(p, e.k, active, path, depth+1)
				if w.err != nil {
					return
				}
			}
			w.writeJSON(p, e.v, active, at, depth+1)
		}
	default:
		if p != nil && v.CanInterface() {
			if enc, ok := p.encoderFor(v.Interface()); ok {
				enc(w, v.Interface(), depth)
				return
			}
		}
		w.Failf("unsupported Go value of type %s for a BAML value of unknown type", v.Type())
	}
}

func (w *Writer) anyUint(x uint64) {
	if x > math.MaxInt64 {
		w.U8(TagBigint)
		w.Bigint(new(big.Int).SetUint64(x))
		return
	}
	w.U8(TagInt)
	w.I64(int64(x))
}

func (w *Writer) anyReflect(p *Program, v reflect.Value, active map[visitKey]bool, depth int) {
	if w.err != nil {
		return
	}
	switch v.Kind() {
	case reflect.Pointer:
		if v.IsNil() {
			w.U8(TagNull)
			return
		}
		key := visitKey{typ: v.Type(), ptr: v.Pointer()}
		if active[key] {
			w.Failf("cyclic Go pointer cannot cross the BAML ABI")
			return
		}
		if active == nil {
			active = map[visitKey]bool{}
		}
		active[key] = true
		defer delete(active, key)
		w.anyWrite(p, v.Elem().Interface(), active, depth+1)
	case reflect.Interface:
		if v.IsNil() {
			w.U8(TagNull)
			return
		}
		w.anyWrite(p, v.Elem().Interface(), active, depth+1)
	case reflect.Slice:
		if v.Len() > 0 {
			key := visitKey{typ: v.Type(), ptr: v.Pointer()}
			if active[key] {
				w.Failf("cyclic Go slice cannot cross the BAML ABI")
				return
			}
			if active == nil {
				active = map[visitKey]bool{}
			}
			active[key] = true
			defer delete(active, key)
		}
		w.U8(TagList)
		w.Len(v.Len())
		for i := 0; i < v.Len() && w.err == nil; i++ {
			w.anyWrite(p, v.Index(i).Interface(), active, depth+1)
		}
	case reflect.Array:
		w.U8(TagList)
		w.Len(v.Len())
		for i := 0; i < v.Len() && w.err == nil; i++ {
			w.anyWrite(p, v.Index(i).Interface(), active, depth+1)
		}
	case reflect.Map:
		if !v.IsNil() && v.Len() > 0 {
			key := visitKey{typ: v.Type(), ptr: v.Pointer()}
			if active[key] {
				w.Failf("cyclic Go map cannot cross the BAML ABI")
				return
			}
			if active == nil {
				active = map[visitKey]bool{}
			}
			active[key] = true
			defer delete(active, key)
		}
		w.U8(TagMap)
		// Entries, not keys looked up again: a NaN key cannot be found.
		type entry struct{ k, v reflect.Value }
		entries := make([]entry, 0, v.Len())
		for it := v.MapRange(); it.Next(); {
			entries = append(entries, entry{it.Key(), it.Value()})
		}
		sort.SliceStable(entries, func(i, j int) bool {
			return fmt.Sprint(entries[i].k.Interface()) < fmt.Sprint(entries[j].k.Interface())
		})
		w.Len(len(entries))
		for _, e := range entries {
			if w.err != nil {
				return
			}
			w.anyWrite(p, e.k.Interface(), active, depth+1)
			if w.err != nil {
				return
			}
			w.anyWrite(p, e.v.Interface(), active, depth+1)
		}
	case reflect.String:
		w.U8(TagString)
		w.String(v.String())
	case reflect.Bool:
		w.U8(TagBool)
		w.Bool(v.Bool())
	case reflect.Int, reflect.Int8, reflect.Int16, reflect.Int32, reflect.Int64:
		w.U8(TagInt)
		w.I64(v.Int())
	case reflect.Uint, reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64:
		w.anyUint(v.Uint())
	case reflect.Float32, reflect.Float64:
		w.U8(TagFloat)
		w.F64(v.Float())
	default:
		w.Failf("unsupported Go value of type %s for a BAML value of unknown type", v.Type())
	}
}

// RegisterEncoder tells the program how to write a generated Go type in the
// self-describing form (for a value of that type inside `unknown` or a
// union). Called from generated init code.
func (p *Program) RegisterEncoder(sample any, encode func(*Writer, any, int)) {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.anyEncoders == nil {
		p.anyEncoders = map[reflect.Type]func(*Writer, any, int){}
	}
	p.anyEncoders[reflect.TypeOf(sample)] = encode
}

func (p *Program) encoderFor(v any) (func(*Writer, any, int), bool) {
	enc, ok := p.anyEncoders[reflect.TypeOf(v)]
	return enc, ok
}

type byteReader struct {
	b []byte
	i int
}

func (b *byteReader) Read(p []byte) (int, error) {
	if b.i >= len(b.b) {
		// io.EOF, not an error of its own: json.Decoder needs it to end a
		// top-level value, and fails on any other error.
		return 0, io.EOF
	}
	n := copy(p, b.b[b.i:])
	b.i += n
	return n, nil
}

func bytesReader(b []byte) *byteReader { return &byteReader{b: b} }
