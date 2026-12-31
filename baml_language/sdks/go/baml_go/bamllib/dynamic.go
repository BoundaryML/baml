package bamllib

import (
	"context"
	"fmt"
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
	switch status {
	case StatusThrew, StatusPanicked:
		kind := "error"
		if status == StatusPanicked {
			kind = "panic"
		}
		r := Reader{B: data, ctx: ctx, prog: p, generic: true}
		className, message, value, refTypeID := r.thrown(kind)
		valueEnd := r.P
		trace := r.readTrace()
		if err := r.Done(); err != nil {
			return fmt.Errorf("BAML %s: cannot decode the thrown value: %w", kind, err)
		}
		if p.m.NewError != nil {
			held := &forwardHeld{values: r.held, handles: r.handles}
			bamlErr := p.m.NewError(kind, className, message, value, append([]byte(nil), data[:valueEnd]...), held)
			if len(trace) > 0 {
				if setter, ok := bamlErr.(interface{ SetTrace([]string) }); ok {
					setter.SetTrace(trace)
				}
			}
			if status == StatusThrew && refTypeID != ^uint32(0) {
				if wrap, ok := p.thrownWrappers[refTypeID]; ok && value != nil {
					return wrap(bamlErr, value)
				}
			}
			return bamlErr
		}
		return fmt.Errorf("BAML %s: %s: %s", kind, className, message)
	case StatusExited:
		r := Reader{B: data}
		code := r.I64()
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
		if done := ctx.Done(); done != nil {
			if _, ok := ctx.Deadline(); ok {
				<-done
				return ctx.Err()
			}
		}
		return context.DeadlineExceeded
	case StatusRefused:
		message := string(data)
		if strings.HasPrefix(message, "argument") && p.m.NewError != nil {
			return p.m.NewError("error", "baml.errors.TypeMismatch", message, map[string]any{"message": message}, nil, nil)
		}
		return &RefusedError{Message: message}
	default:
		return fmt.Errorf("BAML library returned unknown status %d", status)
	}
}

// thrown reads one Format v7 flat thrown or panic slot.
func (r *Reader) thrown(kind string) (string, string, any, uint32) {
	if r.P >= len(r.B) {
		r.short()
		return "", "", nil, ^uint32(0)
	}
	tag := r.B[r.P]
	className := "baml." + kind
	refTypeID := ^uint32(0)
	switch tag {
	case SlotRefHandle:
		if _, hkind, tid, ok := r.PeekSlotRefHandle(); ok && hkind == HandleKindInstance {
			refTypeID = tid
			if r.prog != nil && int(tid) < len(r.prog.lib.desc.Types) {
				className = r.prog.qualify(r.prog.lib.desc.Types[tid].QualifiedName)
			}
		}
	case SlotPanicRecord:
		save := r.P
		r.P++
		className = r.prog.qualify(r.String())
		r.P = save
	}
	value := r.ReadSlotAny(0)
	message := ""
	switch v := value.(type) {
	case string:
		if tag == SlotString && kind == "panic" {
			message = v
		}
	case map[string]any:
		if m, ok := v["message"].(string); ok {
			message = m
		}
	}
	return className, message, value, refTypeID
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
	if p.lib != nil {
		if t, ok := p.lib.desc.typeByName(name); ok && t != nil {
			return "user." + name
		}
	}
	return name
}

// ReadSlotAny reads one flat Format v7 slot into a dynamic Go value.
// Inline scalars/leaves return Go primitives (`string`, `[]byte`, `*big.Int`,
// `int64`, `float64`, `bool`, enum). Composite heap objects return their
// registered `*Class` handle (when registered) or raw `*Handle`.
func (r *Reader) ReadSlotAny(depth int) any {
	if !r.Enter(depth) {
		return nil
	}
	switch tag := r.U8(); tag {
	case SlotNull:
		return nil
	case SlotBool:
		return r.Bool()
	case SlotInt:
		return r.I64()
	case SlotFloat:
		return r.F64()
	case SlotString:
		return r.String()
	case SlotBytes:
		return r.Bytes()
	case SlotBigInt:
		return r.Bigint()
	case SlotEnum:
		id := r.U32()
		idx := r.U32()
		if r.prog == nil || r.prog.lib == nil || int(id) >= len(r.prog.lib.desc.Types) {
			r.Failf("enum type id %d out of range", id)
			return nil
		}
		t := &r.prog.lib.desc.Types[id]
		if int(idx) >= len(t.Variants) {
			r.Failf("enum variant %d out of range", idx)
			return nil
		}
		if decode, ok := r.prog.decoders[id]; ok && !r.generic {
			save := r.P
			r.P -= 9 // rewind to SlotEnum tag
			v := decode(r, depth)
			if r.err == nil && r.P != save {
				r.Failf("enum decoder misread")
			}
			return v
		}
		return t.Variants[idx]
	case SlotUnlistedEnum:
		_ = r.String()
		return r.String()
	case SlotRefHandle:
		hid := r.U64()
		hkind := r.U8()
		typeID := r.U32()
		if r.err != nil {
			return nil
		}
		if r.discard {
			if r.prog != nil && r.prog.lib != nil {
				r.prog.lib.releaseRaw(hid)
			}
			return nil
		}
		h := r.AdoptHandle(hid)
		if h == nil {
			return nil
		}
		if hkind == HandleKindInstance && r.prog != nil {
			if dec, ok := r.prog.refDecoders[typeID]; ok {
				return dec(h)
			}
		}
		return h
	case SlotHostValue:
		return r.hostValueToken()
	case SlotType:
		return r.ReflectedType()
	case SlotPanicRecord:
		_ = r.String() // class name
		n := r.Len()
		out := make(map[string]any, n)
		for i := 0; i < n && r.err == nil; i++ {
			name := r.String()
			out[name] = r.ReadSlotAny(depth + 1)
		}
		return out
	default:
		r.Failf("unknown wire slot tag %d", tag)
		return nil
	}
}

type visitKey struct {
	typ reflect.Type
	ptr uintptr
}

// Any writes v as a single Format v7 flat slot. Scalars/leaves cross inline and
// live handles (`*Handle` or any handleCarrier such as `*Person`, `*ListRef[T]`,
// `*MapRef[K, V]`) cross as SlotHandle. Plain Go slices/maps are rejected
// (no implicit container allocation).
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
		w.WriteSlotNull()
	case bool:
		w.WriteSlotBool(x)
	case int:
		w.WriteSlotInt(int64(x))
	case int8:
		w.WriteSlotInt(int64(x))
	case int16:
		w.WriteSlotInt(int64(x))
	case int32:
		w.WriteSlotInt(int64(x))
	case int64:
		w.WriteSlotInt(x)
	case uint8:
		w.WriteSlotInt(int64(x))
	case uint16:
		w.WriteSlotInt(int64(x))
	case uint32:
		w.WriteSlotInt(int64(x))
	case uint:
		w.anyUint(uint64(x))
	case uint64:
		w.anyUint(x)
	case float32:
		w.WriteSlotFloat(float64(x))
	case float64:
		w.WriteSlotFloat(x)
	case string:
		w.WriteSlotString(x)
	case []byte:
		w.WriteSlotBytes(x)
	case *big.Int:
		if x == nil {
			w.WriteSlotNull()
		} else {
			w.WriteSlotBigInt(x)
		}
	case big.Int:
		w.WriteSlotBigInt(&x)
	case *Handle:
		if x == nil {
			w.WriteSlotNull()
		} else {
			w.WriteSlotHandle(x)
		}
	case handleCarrier:
		if IsNilInput(x) {
			w.WriteSlotNull()
		} else {
			w.WriteSlotHandle(x.Handle())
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

// JSON writes v as a Format v7 flat slot, preserving nil collections as SlotNull,
// rejecting non-finite floats with `baml_go.JSON`'s exact error messages, and
// rejecting cycles and implicit plain-slice/map allocations.
func (w *Writer) JSON(p *Program, v any, depth int) {
	if err := validateJSON(reflect.ValueOf(v), nil, "$", depth); err != nil {
		w.Fail(err)
		return
	}
	w.writeJSON(p, reflect.ValueOf(v), nil, "$", depth)
}

func validateJSON(v reflect.Value, active map[visitKey]bool, path string, depth int) error {
	if depth >= MaxDepth {
		return fmt.Errorf("encode baml.json.json at %s: value is nested deeper than %d levels", path, MaxDepth)
	}
	if !v.IsValid() {
		return nil
	}
	if v.Kind() == reflect.Interface {
		if v.IsNil() {
			return nil
		}
		return validateJSON(v.Elem(), active, path, depth+1)
	}
	if (v.Kind() == reflect.Pointer || v.Kind() == reflect.Map || v.Kind() == reflect.Slice) && v.IsNil() {
		return nil
	}
	if v.CanInterface() {
		switch v.Interface().(type) {
		case *big.Int, big.Int, *Handle, handleCarrier:
			return nil
		case baml_go.Image, *baml_go.Image, baml_go.Audio, *baml_go.Audio, baml_go.Video, *baml_go.Video, baml_go.Pdf, *baml_go.Pdf:
			return fmt.Errorf("encode baml.json.json at %s: generated BAML values are not JSON", path)
		}
	}
	switch v.Kind() {
	case reflect.Pointer:
		key := visitKey{typ: v.Type(), ptr: v.Pointer()}
		if active[key] {
			return fmt.Errorf("encode baml.json.json at %s: cyclic Go pointer cannot cross the BAML ABI", path)
		}
		if active == nil {
			active = map[visitKey]bool{}
		}
		active[key] = true
		defer delete(active, key)
		return validateJSON(v.Elem(), active, path, depth+1)
	case reflect.Float32, reflect.Float64:
		f := v.Float()
		if math.IsNaN(f) || math.IsInf(f, 0) {
			return fmt.Errorf("encode baml.json.json at %s: non-finite float %v is not JSON", path, f)
		}
		return nil
	case reflect.Slice, reflect.Array:
		if v.Kind() == reflect.Slice && v.Len() > 0 {
			key := visitKey{typ: v.Type(), ptr: v.Pointer()}
			if active[key] {
				return fmt.Errorf("encode baml.json.json at %s: cyclic Go slice cannot cross the BAML ABI", path)
			}
			if active == nil {
				active = map[visitKey]bool{}
			}
			active[key] = true
			defer delete(active, key)
		}
		for i := 0; i < v.Len(); i++ {
			if err := validateJSON(v.Index(i), active, fmt.Sprintf("%s[%d]", path, i), depth+1); err != nil {
				return err
			}
		}
		return nil
	case reflect.Map:
		if v.Type().Key().Kind() != reflect.String {
			return fmt.Errorf("encode baml.json.json at %s: map keys must be strings, got %s", path, v.Type().Key())
		}
		if v.Len() > 0 {
			key := visitKey{typ: v.Type(), ptr: v.Pointer()}
			if active[key] {
				return fmt.Errorf("encode baml.json.json at %s: cyclic Go map cannot cross the BAML ABI", path)
			}
			if active == nil {
				active = map[visitKey]bool{}
			}
			active[key] = true
			defer delete(active, key)
		}
		keys := v.MapKeys()
		sort.Slice(keys, func(i, j int) bool { return keys[i].String() < keys[j].String() })
		for _, k := range keys {
			if err := validateJSON(v.MapIndex(k), active, fmt.Sprintf("%s[%s]", path, strconv.Quote(k.String())), depth+1); err != nil {
				return err
			}
		}
		return nil
	default:
		return nil
	}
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
		w.WriteSlotNull()
		return
	}
	if v.Kind() == reflect.Interface {
		if v.IsNil() {
			w.WriteSlotNull()
			return
		}
		w.writeJSON(p, v.Elem(), active, path, depth+1)
		return
	}
	if (v.Kind() == reflect.Pointer || v.Kind() == reflect.Map || v.Kind() == reflect.Slice) && v.IsNil() {
		w.WriteSlotNull()
		return
	}
	if v.CanInterface() {
		switch x := v.Interface().(type) {
		case *big.Int:
			w.WriteSlotBigInt(x)
			return
		case big.Int:
			w.WriteSlotBigInt(&x)
			return
		case *Handle:
			w.WriteSlotHandle(x)
			return
		case handleCarrier:
			w.WriteSlotHandle(x.Handle())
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
		w.WriteSlotBool(v.Bool())
	case reflect.Int, reflect.Int8, reflect.Int16, reflect.Int32, reflect.Int64:
		w.WriteSlotInt(v.Int())
	case reflect.Uint, reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64, reflect.Uintptr:
		w.anyUint(v.Uint())
	case reflect.Float32, reflect.Float64:
		f := v.Float()
		if math.IsNaN(f) || math.IsInf(f, 0) {
			w.Failf("encode baml.json.json at %s: non-finite float %v is not JSON", path, f)
			return
		}
		w.WriteSlotFloat(f)
	case reflect.String:
		w.WriteSlotString(v.String())
	default:
		w.Failf("encode baml.json.json at %s: unsupported Go type %s (construct a *ListRef or *MapRef handle explicitly)", path, v.Type())
	}
}

func (w *Writer) anyUint(x uint64) {
	if x > math.MaxInt64 {
		w.Failf("the Go uint %d does not fit in a BAML int", x)
		return
	}
	w.WriteSlotInt(int64(x))
}

func (w *Writer) anyReflect(p *Program, v reflect.Value, active map[visitKey]bool, depth int) {
	if !v.IsValid() {
		w.WriteSlotNull()
		return
	}
	switch v.Kind() {
	case reflect.Pointer:
		if v.IsNil() {
			w.WriteSlotNull()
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
	case reflect.Bool:
		w.WriteSlotBool(v.Bool())
	case reflect.Int, reflect.Int8, reflect.Int16, reflect.Int32, reflect.Int64:
		w.WriteSlotInt(v.Int())
	case reflect.Uint, reflect.Uint8, reflect.Uint16, reflect.Uint32, reflect.Uint64, reflect.Uintptr:
		w.anyUint(v.Uint())
	case reflect.Float32, reflect.Float64:
		w.WriteSlotFloat(v.Float())
	case reflect.String:
		w.WriteSlotString(v.String())
	case reflect.Slice:
		if v.Type().Elem().Kind() == reflect.Uint8 {
			w.WriteSlotBytes(v.Bytes())
			return
		}
		w.Failf("plain Go slice %s cannot cross the BAML ABI; construct a *ListRef explicitly", v.Type())
	case reflect.Map:
		w.Failf("plain Go map %s cannot cross the BAML ABI; construct a *MapRef explicitly", v.Type())
	default:
		w.Failf("values of Go type %s cannot cross dynamically yet", v.Type())
	}
}

// RegisterEncoder tells Writer.Any how to encode a generated Go value (an
// enum or union) as a Format v7 flat slot.
func (p *Program) RegisterEncoder(sample any, encode func(*Writer, any, int)) {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.anyEncoders == nil {
		p.anyEncoders = map[reflect.Type]func(*Writer, any, int){}
	}
	p.anyEncoders[reflect.TypeOf(sample)] = encode
}

func (p *Program) encoderFor(v any) (func(*Writer, any, int), bool) {
	p.mu.Lock()
	enc, ok := p.anyEncoders[reflect.TypeOf(v)]
	p.mu.Unlock()
	return enc, ok
}
