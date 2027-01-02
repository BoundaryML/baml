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
		r.trackWireHandles(1)
		defer r.releaseUnclaimedWireHandles()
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
		if hid, hkind, rtid, ok := r.PeekSlotRefHandle(); ok && hkind == HandleKindInstance {
			if actual, rok := r.ResolveHandleType(hid, rtid); rok && actual.Kind == RealizedTyClass {
				if actual.Head.DescribeTypeID != nil {
					refTypeID = *actual.Head.DescribeTypeID
				}
				if actual.Head.QualifiedName != "" {
					className = r.prog.qualify(actual.Head.QualifiedName)
				}
			} else if r.prog != nil && int(rtid) < len(r.prog.lib.desc.Types) {
				refTypeID = rtid
				className = r.prog.qualify(r.prog.lib.desc.Types[rtid].QualifiedName)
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
	default:
		var h *Handle
		if hc, ok := value.(handleCarrier); ok {
			h = hc.Handle()
		} else if raw, ok := value.(*Handle); ok {
			h = raw
		}
		if h != nil && r.prog != nil && r.prog.lib != nil {
			ctx := context.Background()
			if refTypeID != ^uint32(0) && int(refTypeID) < len(r.prog.lib.desc.Types) {
				for idx, f := range r.prog.lib.desc.Types[refTypeID].Fields {
					if f.Name == "message" {
						if rawField, err := r.prog.lib.FieldGet(ctx, h, refTypeID, uint32(idx)); err == nil {
							fr := Reader{B: rawField, prog: r.prog}
							if fr.PeekSlotTag() == int(SlotString) {
								if s := fr.ReadSlotString(); fr.err == nil {
									message = s
								}
							}
						}
						break
					}
				}
			}
			if message == "" {
				if rep, err := r.prog.lib.Repr(ctx, h); err == nil {
					message = rep
				}
			}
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
	if depth >= MaxDepth {
		r.releaseCurrentSlotHandles()
		r.Enter(depth)
		return nil
	}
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
		rtid := r.U32()
		if r.err != nil {
			return nil
		}
		if r.discard {
			if r.prog != nil && r.prog.lib != nil && r.claimWireHandle(r.P-14, hid) {
				r.prog.lib.releaseRaw(hid)
			}
			return nil
		}
		actual, _ := r.ResolveHandleType(hid, rtid)
		h := r.AdoptHandle(hid)
		if h == nil {
			return nil
		}
		return r.WrapDynamicHandle(h, hkind, rtid, actual)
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

// WrapDynamicHandle wraps an adopted handle for `unknown` (`any`) positions,
// preserving its canonical *RealizedTy on dynamic `*ListRef[any]`,
// `*MapRef[any, any]`, `*TupleRef`, `*FutureRef[any]`, registered `*Class`, or
// `*ObjectHandle` wrappers.
func (r *Reader) WrapDynamicHandle(h *Handle, hkind uint8, rtid uint32, actual *RealizedTy) any {
	if h == nil {
		return nil
	}
	if actual != nil {
		h.SetRealizedType(actual)
	}
	if hkind == 0xFF && actual != nil {
		switch actual.Kind {
		case RealizedTyClass:
			hkind = HandleKindInstance
		case RealizedTyList:
			hkind = HandleKindList
		case RealizedTyMap:
			hkind = HandleKindMap
		case RealizedTyTuple:
			hkind = HandleKindTuple
		case RealizedTyFuture:
			hkind = HandleKindFuture
		case RealizedTyFunction:
			hkind = HandleKindFunction
		}
	}
	switch hkind {
	case HandleKindInstance:
		if r.prog != nil {
			var descID uint32 = ^uint32(0)
			var qn string
			isGeneric := false
			if actual != nil && actual.Kind == RealizedTyClass {
				if actual.Head.DescribeTypeID != nil {
					descID = *actual.Head.DescribeTypeID
				}
				qn = actual.Head.QualifiedName
				isGeneric = len(actual.TypeArgs) > 0
			} else if r.prog.lib != nil && int(rtid) < len(r.prog.lib.desc.Types) {
				descID = rtid
				qn = r.prog.lib.desc.Types[rtid].QualifiedName
			}
			if r.prog.lib != nil && descID != ^uint32(0) {
				switch qn {
				case "baml.media.Image", "baml.media.Audio", "baml.media.Video", "baml.media.Pdf":
					url, raw, b64, mime, name := readMediaHandleByID(r, h, descID)
					switch qn {
					case "baml.media.Image":
						return baml_go.NewImageFromNativeFields(url, raw, b64, mime, name)
					case "baml.media.Audio":
						return baml_go.NewAudioFromNativeFields(url, raw, b64, mime, name)
					case "baml.media.Video":
						return baml_go.NewVideoFromNativeFields(url, raw, b64, mime, name)
					case "baml.media.Pdf":
						return baml_go.NewPdfFromNativeFields(url, raw, b64, mime, name)
					}
				}
			}
			if !isGeneric && descID != ^uint32(0) {
				if dec, ok := r.prog.refDecoders[descID]; ok {
					return dec(h)
				}
			}
		}
		if r.prog != nil {
			return WrapObjectHandle(r.prog, h)
		}
		return h
	case HandleKindList:
		if r.prog != nil {
			prog := r.prog
			return WrapListRef(prog, h, ListOps[any]{
				DecodeElem: func(er *Reader) any { return er.ReadSlotAny(0) },
				EncodeElem: func(ew *Writer, v any) { ew.Any(prog, v, 0) },
			})
		}
		return h
	case HandleKindMap:
		if r.prog != nil {
			prog := r.prog
			return WrapMapRef(prog, h, MapOps[any, any]{
				EncodeKey: func(kw *Writer, k any) { kw.Any(prog, k, 0) },
				DecodeKey: func(kr *Reader) any { return kr.ReadSlotAny(0) },
				DecodeVal: func(vr *Reader) any { return vr.ReadSlotAny(0) },
				EncodeVal: func(vw *Writer, v any) { vw.Any(prog, v, 0) },
			})
		}
		return h
	case HandleKindTuple:
		if r.prog != nil {
			return WrapTupleRef(r.prog, h, nil)
		}
		return h
	case HandleKindFuture:
		if r.prog != nil {
			return WrapFutureRef(r.prog, h, func(fr *Reader) any { return fr.ReadSlotAny(0) })
		}
		return h
	default:
		if r.prog != nil {
			return WrapObjectHandle(r.prog, h)
		}
		return h
	}
}

// ReadHandleAsJSON recursively decodes an already-adopted List or Map handle
// into plain Go JSON (`[]any` or `map[string]any`). It does NOT release h so
// caller-owned shared interned handles remain live.
func (r *Reader) ReadHandleAsJSON(h *Handle, hkind uint8, depth int) any {
	if h == nil {
		return nil
	}
	if r.prog == nil || r.prog.lib == nil {
		r.Failf("JSON handle decode requires a loaded program")
		return nil
	}
	if !r.Enter(depth) {
		return nil
	}
	ctx := r.ctx
	if ctx == nil {
		ctx = context.Background()
	}
	if hkind == HandleKindList {
		n, err := r.prog.lib.ListLen(ctx, h)
		if err != nil {
			r.Fail(err)
			return nil
		}
		out := make([]any, n)
		for i := 0; i < n && r.err == nil; i++ {
			raw, err := r.prog.lib.ListGet(ctx, h, i)
			if err != nil {
				r.Fail(err)
				return nil
			}
			er := Reader{B: raw, ctx: ctx, prog: r.prog}
			er.trackWireHandles(1)
			out[i] = er.ReadSlotJSON(depth + 1)
			er.releaseUnclaimedWireHandles()
			if er.err != nil {
				r.Fail(er.err)
				return nil
			}
		}
		return out
	}
	raw, err := r.prog.lib.MapEntries(ctx, h)
	if err != nil {
		r.Fail(err)
		return nil
	}
	er := Reader{B: raw, ctx: ctx, prog: r.prog}
	n := er.Len()
	er.trackWireHandles(2 * n)
	defer er.releaseUnclaimedWireHandles()
	out := make(map[string]any, n)
	for i := 0; i < n && er.err == nil; i++ {
		k := er.ReadSlotString()
		v := er.ReadSlotJSON(depth + 1)
		out[k] = v
	}
	if er.err != nil {
		r.Fail(er.err)
		return nil
	}
	return out
}

// ReadRawHandleAsJSON recursively decodes an un-adopted wire List or Map handle
// id into plain Go JSON (`[]any` or `map[string]any`) and releases only that
// temporary wire handle count without touching Library.intern or any existing
// Go *Handle.
func (r *Reader) ReadRawHandleAsJSON(hid uint64, hkind uint8, depth int) any {
	if hid == 0 {
		return nil
	}
	if r.prog == nil || r.prog.lib == nil {
		r.Failf("JSON handle decode requires a loaded program")
		return nil
	}
	r.claimWireHandle(r.P-14, hid)
	lib := r.prog.lib
	defer lib.releaseRaw(hid)
	if !r.Enter(depth) {
		return nil
	}
	ctx := r.ctx
	if ctx == nil {
		ctx = context.Background()
	}
	if hkind == HandleKindList {
		n, err := lib.listLenRaw(ctx, hid)
		if err != nil {
			r.Fail(err)
			return nil
		}
		out := make([]any, n)
		for i := 0; i < n && r.err == nil; i++ {
			raw, err := lib.listGetRaw(ctx, hid, i)
			if err != nil {
				r.Fail(err)
				return nil
			}
			er := Reader{B: raw, ctx: ctx, prog: r.prog}
			er.trackWireHandles(1)
			out[i] = er.ReadSlotJSON(depth + 1)
			er.releaseUnclaimedWireHandles()
			if er.err != nil {
				r.Fail(er.err)
				return nil
			}
		}
		return out
	}
	raw, err := lib.mapEntriesRaw(ctx, hid)
	if err != nil {
		r.Fail(err)
		return nil
	}
	er := Reader{B: raw, ctx: ctx, prog: r.prog}
	n := er.Len()
	er.trackWireHandles(2 * n)
	defer er.releaseUnclaimedWireHandles()
	out := make(map[string]any, n)
	for i := 0; i < n && er.err == nil; i++ {
		k := er.ReadSlotString()
		v := er.ReadSlotJSON(depth + 1)
		out[k] = v
	}
	if er.err != nil {
		r.Fail(er.err)
		return nil
	}
	return out
}

// ReadSlotJSON reads one flat Format v7 slot as a plain Go JSON value,
// recursively decoding JSON list/map handles into `[]any` and `map[string]any`.
func (r *Reader) ReadSlotJSON(depth int) any {
	if depth >= MaxDepth {
		r.releaseCurrentSlotHandles()
		r.Enter(depth)
		return nil
	}
	if !r.Enter(depth) {
		return nil
	}
	if r.PeekSlotTag() == int(SlotRefHandle) {
		hid, hkind, _, ok := r.PeekSlotRefHandle()
		if ok && (hkind == HandleKindList || hkind == HandleKindMap) && r.prog != nil && r.prog.lib != nil {
			r.P += 14 // consume SlotRefHandle (1+8+1+4)
			return r.ReadRawHandleAsJSON(hid, hkind, depth)
		}
	}
	return r.ReadSlotAny(depth)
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

// DynamicUnionWithJSON writes v for a dynamic union containing baml.json.json
// alongside other members (such as media, enums, or class handles).
func (w *Writer) DynamicUnionWithJSON(p *Program, v any, depth int) {
	if w.err != nil {
		return
	}
	switch x := v.(type) {
	case baml_go.Image:
		imageCodec.Encode(w, x, depth)
		return
	case *baml_go.Image:
		if x == nil {
			w.WriteSlotNull()
		} else {
			imageCodec.Encode(w, *x, depth)
		}
		return
	case baml_go.Audio:
		audioCodec.Encode(w, x, depth)
		return
	case *baml_go.Audio:
		if x == nil {
			w.WriteSlotNull()
		} else {
			audioCodec.Encode(w, *x, depth)
		}
		return
	case baml_go.Video:
		videoCodec.Encode(w, x, depth)
		return
	case *baml_go.Video:
		if x == nil {
			w.WriteSlotNull()
		} else {
			videoCodec.Encode(w, *x, depth)
		}
		return
	case baml_go.Pdf:
		pdfCodec.Encode(w, x, depth)
		return
	case *baml_go.Pdf:
		if x == nil {
			w.WriteSlotNull()
		} else {
			pdfCodec.Encode(w, *x, depth)
		}
		return
	}
	if p != nil {
		if enc, ok := p.encoderFor(v); ok {
			enc(w, v, depth)
			return
		}
	}
	w.JSON(p, v, depth)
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
	case reflect.Slice:
		if v.Type().Elem().Kind() == reflect.Uint8 {
			w.Failf("encode baml.json.json at %s: byte slices are not JSON", path)
			return
		}
		if p == nil || p.lib == nil {
			w.Failf("encode baml.json.json at %s: slice requires a loaded library", path)
			return
		}
		ctx := w.ctx
		if ctx == nil {
			ctx = context.Background()
		}
		n := v.Len()
		h, err := AllocTypedContainer(ctx, p, []byte(`{"kind":"list","of":{"kind":"alias","qualified_name":"baml.json.json"}}`), n, func(iw *Writer) {
			for i := 0; i < n && iw.err == nil; i++ {
				iw.writeJSON(p, v.Index(i), active, fmt.Sprintf("%s[%d]", path, i), depth+1)
			}
		})
		if err != nil {
			w.Fail(err)
			return
		}
		w.WriteSlotHandle(h)
		h.Release()
	case reflect.Map:
		if v.Type().Key().Kind() != reflect.String {
			w.Failf("encode baml.json.json at %s: map keys must be strings, got %s", path, v.Type().Key())
			return
		}
		if p == nil || p.lib == nil {
			w.Failf("encode baml.json.json at %s: map requires a loaded library", path)
			return
		}
		ctx := w.ctx
		if ctx == nil {
			ctx = context.Background()
		}
		keys := v.MapKeys()
		sort.Slice(keys, func(i, j int) bool { return keys[i].String() < keys[j].String() })
		h, err := AllocTypedContainer(ctx, p, []byte(`{"kind":"map","key":{"kind":"string"},"value":{"kind":"alias","qualified_name":"baml.json.json"}}`), len(keys), func(iw *Writer) {
			for _, k := range keys {
				if iw.err != nil {
					break
				}
				ks := k.String()
				iw.WriteSlotString(ks)
				iw.writeJSON(p, v.MapIndex(k), active, fmt.Sprintf("%s.%s", path, ks), depth+1)
			}
		})
		if err != nil {
			w.Fail(err)
			return
		}
		w.WriteSlotHandle(h)
		h.Release()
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
		if p == nil || p.lib == nil {
			w.Failf("plain Go slice %s cannot cross the BAML ABI; construct a *ListRef explicitly", v.Type())
			return
		}
		ctx := w.ctx
		if ctx == nil {
			ctx = context.Background()
		}
		n := v.Len()
		h, err := AllocTypedContainer(ctx, p, []byte(`{"kind":"list","of":{"kind":"unknown"}}`), n, func(iw *Writer) {
			for i := 0; i < n && iw.err == nil; i++ {
				iw.anyWrite(p, v.Index(i).Interface(), active, depth+1)
			}
		})
		if err != nil {
			w.Fail(err)
			return
		}
		w.WriteSlotHandle(h)
		h.Release()
	case reflect.Map:
		if p == nil || p.lib == nil || v.Type().Key().Kind() != reflect.String {
			w.Failf("plain Go map %s cannot cross the BAML ABI; construct a *MapRef explicitly", v.Type())
			return
		}
		ctx := w.ctx
		if ctx == nil {
			ctx = context.Background()
		}
		keys := v.MapKeys()
		sort.Slice(keys, func(i, j int) bool { return keys[i].String() < keys[j].String() })
		h, err := AllocTypedContainer(ctx, p, []byte(`{"kind":"map","key":{"kind":"string"},"value":{"kind":"unknown"}}`), len(keys), func(iw *Writer) {
			for _, k := range keys {
				if iw.err != nil {
					break
				}
				iw.WriteSlotString(k.String())
				iw.anyWrite(p, v.MapIndex(k).Interface(), active, depth+1)
			}
		})
		if err != nil {
			w.Fail(err)
			return
		}
		w.WriteSlotHandle(h)
		h.Release()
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
