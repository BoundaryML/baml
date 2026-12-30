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
		if err := r.Done(); err != nil {
			return fmt.Errorf("BAML %s: cannot decode the thrown value: %w", kind, err)
		}
		if p.m.NewError != nil {
			held := &forwardHeld{values: r.held, handles: r.handles}
			bamlErr := p.m.NewError(kind, className, message, value, append([]byte(nil), data...), held)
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
// For SlotRefHandle:
//   - If a *FooRef decoder is registered for an Instance handle, returns *FooRef.
//   - For String/Bytes/BigInt handles, returns *StringRef / *BytesRef / *BigIntRef.
//   - Otherwise returns *Handle.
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
		switch hkind {
		case HandleKindString:
			return WrapStringRef(r.prog, h)
		case HandleKindBytes:
			return WrapBytesRef(r.prog, h)
		case HandleKindBigInt:
			return WrapBigIntRef(r.prog, h)
		}
		return h
	case SlotHostValue:
		return r.hostValueToken()
	case SlotType:
		return r.String()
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

// ReadSlotMaterialized reads one flat Format v7 slot and eagerly materializes
// any heap handle (String, Bytes, BigInt, List, Map, Tuple, Instance) into plain
// Go values (`string`, `[]byte`, `*big.Int`, `[]any`, `map[string]any`, etc.),
// releasing temporary raw handles and detecting cycles with r.Visiting().
func (r *Reader) ReadSlotMaterialized(depth int) any {
	if !r.Enter(depth) {
		return nil
	}
	if r.PeekSlotTag() != int(SlotRefHandle) {
		return r.ReadSlotAny(depth)
	}
	hid, hkind, typeID, ok := r.PeekSlotRefHandle()
	if !ok {
		r.short()
		return nil
	}
	r.P += 14
	if r.prog == nil || r.prog.lib == nil {
		r.Failf("cannot materialize handle %#x without a loaded library", hid)
		return nil
	}
	lib := r.prog.lib
	ctx := r.Context()
	visiting := r.Visiting()

	switch hkind {
	case HandleKindString:
		defer lib.releaseRaw(hid)
		s, err := lib.rawStringReadUTF8(ctx, hid)
		if err != nil {
			r.Fail(err)
			return nil
		}
		return s
	case HandleKindBytes:
		defer lib.releaseRaw(hid)
		b, err := lib.rawBytesReadAll(ctx, hid)
		if err != nil {
			r.Fail(err)
			return nil
		}
		return b
	case HandleKindBigInt:
		defer lib.releaseRaw(hid)
		neg, mag, err := lib.rawBigIntToWords(ctx, hid)
		if err != nil {
			r.Fail(err)
			return nil
		}
		return BigIntFromLE(neg, mag, r)
	case HandleKindList:
		defer lib.releaseRaw(hid)
		out, err := SnapshotListRaw(ctx, r.prog, hid, visiting, func(sr *Reader) any {
			return sr.ReadSlotMaterialized(depth + 1)
		})
		if err != nil {
			r.Fail(err)
			return nil
		}
		return out
	case HandleKindMap:
		defer lib.releaseRaw(hid)
		if _, seen := visiting[hid]; seen {
			r.Fail(cycleError())
			return nil
		}
		visiting[hid] = struct{}{}
		defer delete(visiting, hid)
		raw, err := lib.rawMapEntries(ctx, hid)
		if err != nil {
			r.Fail(err)
			return nil
		}
		sr := Reader{B: raw, ctx: ctx, prog: r.prog, visiting: visiting}
		defer sr.ReleaseRemainingRawHandles(lib)
		n := sr.Len()
		strs := make(map[string]any, n)
		var others map[any]any
		for i := 0; i < n && sr.err == nil; i++ {
			k := sr.ReadSlotMaterialized(depth + 1)
			v := sr.ReadSlotMaterialized(depth + 1)
			if sr.err != nil {
				break
			}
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
				sr.Failf("map key %T cannot be a Go map key", k)
			}
		}
		if err := sr.Done(); err != nil {
			r.Fail(err)
			return nil
		}
		if others != nil {
			return others
		}
		return strs
	case HandleKindTuple:
		defer lib.releaseRaw(hid)
		if _, seen := visiting[hid]; seen {
			r.Fail(cycleError())
			return nil
		}
		visiting[hid] = struct{}{}
		defer delete(visiting, hid)
		raw, err := lib.rawTupleElements(ctx, hid)
		if err != nil {
			r.Fail(err)
			return nil
		}
		sr := Reader{B: raw, ctx: ctx, prog: r.prog, visiting: visiting}
		defer sr.ReleaseRemainingRawHandles(lib)
		n := sr.Len()
		out := make([]any, n)
		for i := 0; i < n && sr.err == nil; i++ {
			out[i] = sr.ReadSlotMaterialized(depth + 1)
		}
		if err := sr.Done(); err != nil {
			r.Fail(err)
			return nil
		}
		return out
	case HandleKindInstance:
		if !r.generic {
			if dec, ok := r.prog.decoders[typeID]; ok {
				// Rewind 14 bytes so the registered class decoder reads SlotRefHandle.
				r.P -= 14
				return dec(r, depth)
			}
		}
		defer lib.releaseRaw(hid)
		if _, seen := visiting[hid]; seen {
			r.Fail(cycleError())
			return nil
		}
		visiting[hid] = struct{}{}
		defer delete(visiting, hid)
		raw, err := lib.rawInstanceFields(ctx, hid, ^uint32(0))
		if err != nil {
			r.Fail(err)
			return nil
		}
		sr := Reader{B: raw, ctx: ctx, prog: r.prog, visiting: visiting}
		defer sr.ReleaseRemainingRawHandles(lib)
		n := sr.Len()
		out := make(map[string]any, n)
		var fields []FieldDesc
		if int(typeID) < len(lib.desc.Types) {
			fields = lib.desc.Types[typeID].Fields
		}
		for i := 0; i < n && sr.err == nil; i++ {
			fname := strconv.Itoa(i)
			if i < len(fields) {
				fname = fields[i].Name
			}
			out[fname] = sr.ReadSlotMaterialized(depth + 1)
		}
		if err := sr.Done(); err != nil {
			r.Fail(err)
			return nil
		}
		return out
	default:
		// Opaque, Function, Future: return the live *Handle.
		return r.AdoptHandle(hid)
	}
}

func isHashable(v any) bool {
	if v == nil {
		return true
	}
	return reflect.TypeOf(v).Comparable()
}

type visitKey struct {
	typ reflect.Type
	ptr uintptr
}

var (
	unknownListTypeJSON = []byte(`{"kind":"list","of":{"kind":"unknown"}}`)
	unknownMapTypeJSON  = []byte(`{"kind":"map","key":{"kind":"string"},"value":{"kind":"unknown"}}`)
)

// Any writes v as a single Format v7 flat slot, allocating Go slices/maps/structs
// bottom-up via Alloc / AllocTyped.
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
		w.WriteSlotBigInt(x)
	case big.Int:
		w.WriteSlotBigInt(&x)
	case *Handle:
		w.WriteSlotHandle(x)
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
		w.AllocTypedSlot(unknownListTypeJSON, len(x), func(ew *Writer) {
			for _, e := range x {
				if ew.err != nil {
					return
				}
				ew.anyWrite(p, e, active, depth+1)
			}
		})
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
		keys := make([]string, 0, len(x))
		for k := range x {
			keys = append(keys, k)
		}
		sort.Strings(keys)
		w.AllocTypedSlot(unknownMapTypeJSON, len(keys), func(ew *Writer) {
			for _, k := range keys {
				if ew.err != nil {
					return
				}
				ew.WriteSlotString(k)
				ew.anyWrite(p, x[k], active, depth+1)
			}
		})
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
// rejecting cycles.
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
		case *big.Int, big.Int:
			return nil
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
	case reflect.Slice, reflect.Array:
		if v.Kind() == reflect.Slice && v.Len() > 0 {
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
		w.AllocTypedSlot(unknownListTypeJSON, v.Len(), func(ew *Writer) {
			for i := 0; i < v.Len() && ew.err == nil; i++ {
				ew.writeJSON(p, v.Index(i), active, fmt.Sprintf("%s[%d]", path, i), depth+1)
			}
		})
	case reflect.Map:
		if v.Type().Key().Kind() != reflect.String {
			w.Failf("encode baml.json.json at %s: map keys must be strings, got %s", path, v.Type().Key())
			return
		}
		if v.Len() > 0 {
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
		}
		keys := v.MapKeys()
		sort.Slice(keys, func(i, j int) bool { return keys[i].String() < keys[j].String() })
		w.AllocTypedSlot(unknownMapTypeJSON, len(keys), func(ew *Writer) {
			for _, k := range keys {
				if ew.err != nil {
					return
				}
				ew.WriteSlotString(k.String())
				ew.writeJSON(p, v.MapIndex(k), active, fmt.Sprintf("%s[%s]", path, strconv.Quote(k.String())), depth+1)
			}
		})
	default:
		w.Failf("encode baml.json.json at %s: unsupported Go type %s", path, v.Type())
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
	case reflect.Slice, reflect.Array:
		if v.Kind() == reflect.Slice && v.Type().Elem().Kind() == reflect.Uint8 {
			w.WriteSlotBytes(v.Bytes())
			return
		}
		if v.Kind() == reflect.Slice && v.Len() > 0 {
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
		w.AllocTypedSlot(unknownListTypeJSON, v.Len(), func(ew *Writer) {
			for i := 0; i < v.Len() && ew.err == nil; i++ {
				ew.anyWrite(p, v.Index(i).Interface(), active, depth+1)
			}
		})
	case reflect.Map:
		if v.Len() > 0 {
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
		keys := v.MapKeys()
		w.AllocTypedSlot(unknownMapTypeJSON, len(keys), func(ew *Writer) {
			for _, k := range keys {
				if ew.err != nil {
					return
				}
				ew.anyWrite(p, k.Interface(), active, depth+1)
				ew.anyWrite(p, v.MapIndex(k).Interface(), active, depth+1)
			}
		})
	default:
		w.Failf("values of Go type %s cannot cross dynamically yet", v.Type())
	}
}

// RegisterEncoder tells Writer.Any how to encode a generated Go value (a
// struct, enum, or union) as a Format v7 flat slot.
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
