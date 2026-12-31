package bamllib

import (
	"context"
	"encoding/binary"
	"runtime"
	"strings"
	"sync"
	"testing"
	"time"
	"weak"

	baml_go "github.com/boundaryml/baml-go"
)

type stubCapi struct {
	capi
	mu           sync.Mutex
	released     []uint64
	allocCalls   int
	fieldGetFn   func(handle uint64, expectedTypeID, fieldIdx uint32, b *opBuf) int32
	fieldSetFn   func(handle uint64, expectedTypeID, fieldIdx uint32, b *opBuf) int32
	listLenFn    func(handle uint64, b *opBuf) int32
	listGetFn    func(handle, index uint64, b *opBuf) int32
	mapEntriesFn func(handle uint64, b *opBuf) int32
	handleTypeFn func(handle uint64, b *opBuf) int32
	realizedTyFn func(rtid uint32, b *opBuf) int32
}

func (s *stubCapi) release(handle uint64) int32 {
	s.mu.Lock()
	s.released = append(s.released, handle)
	s.mu.Unlock()
	return rcOK
}

func (s *stubCapi) alloc(typeID uint32, b *opBuf) int32 {
	s.mu.Lock()
	s.allocCalls++
	s.mu.Unlock()
	b.outU64 = 1
	return rcOK
}

func (s *stubCapi) fieldGet(handle uint64, expectedTypeID, fieldIdx uint32, b *opBuf) int32 {
	if s.fieldGetFn != nil {
		return s.fieldGetFn(handle, expectedTypeID, fieldIdx, b)
	}
	return rcErrInvalidOperation
}

func (s *stubCapi) fieldSet(handle uint64, expectedTypeID, fieldIdx uint32, b *opBuf) int32 {
	if s.fieldSetFn != nil {
		return s.fieldSetFn(handle, expectedTypeID, fieldIdx, b)
	}
	return rcErrInvalidOperation
}

func (s *stubCapi) listLen(handle uint64, b *opBuf) int32 {
	if s.listLenFn != nil {
		return s.listLenFn(handle, b)
	}
	return rcErrInvalidOperation
}

func (s *stubCapi) listGet(handle, index uint64, b *opBuf) int32 {
	if s.listGetFn != nil {
		return s.listGetFn(handle, index, b)
	}
	return rcErrInvalidOperation
}

func (s *stubCapi) mapEntries(handle uint64, b *opBuf) int32 {
	if s.mapEntriesFn != nil {
		return s.mapEntriesFn(handle, b)
	}
	return rcErrInvalidOperation
}

func (s *stubCapi) handleType(handle uint64, b *opBuf) int32 {
	if s.handleTypeFn != nil {
		return s.handleTypeFn(handle, b)
	}
	return rcErrInvalidOperation
}

func (s *stubCapi) realizedType(rtid uint32, b *opBuf) int32 {
	if s.realizedTyFn != nil {
		return s.realizedTyFn(rtid, b)
	}
	return rcErrInvalidOperation
}

func (s *stubCapi) lastError(b *opBuf) uintptr { return 0 }

func copyIntoOpBuf(b *opBuf, data []byte) int32 {
	if len(data) > len(b.out) {
		b.out = make([]byte, len(data))
	}
	copy(b.out, data)
	b.outLen = uintptr(len(data))
	return rcOK
}

func encodeSlotRefHandle(hid uint64, kind uint8, rtid uint32) []byte {
	buf := make([]byte, 14)
	buf[0] = SlotRefHandle
	binary.LittleEndian.PutUint64(buf[1:9], hid)
	buf[9] = kind
	binary.LittleEndian.PutUint32(buf[10:14], rtid)
	return buf
}

func newStubLib(api *stubCapi, desc Description) *Library {
	return &Library{
		api:    api,
		desc:   desc,
		intern: make(map[uint64]weak.Pointer[Handle]),
	}
}

// Finding 1 (#5108012924): JSON materialization of a handle must NOT invalidate
// an already-interned *Handle.
func TestJSONDecodeDoesNotReleaseSharedInternedHandle(t *testing.T) {
	const listHID uint64 = 101
	const mapHID uint64 = 202

	var elemSlot Writer
	elemSlot.WriteSlotInt(42)

	var mapEntries Writer
	mapEntries.U32(1)
	mapEntries.WriteSlotString("k")
	mapEntries.WriteSlotString("v")

	api := &stubCapi{
		listLenFn: func(handle uint64, b *opBuf) int32 {
			b.outU64 = 1
			return rcOK
		},
		listGetFn: func(handle, index uint64, b *opBuf) int32 {
			return copyIntoOpBuf(b, elemSlot.B)
		},
		mapEntriesFn: func(handle uint64, b *opBuf) int32 {
			return copyIntoOpBuf(b, mapEntries.B)
		},
	}
	lib := newStubLib(api, Description{Format: DescribeFormat})
	prog := &Program{loaded: true, lib: lib}

	// Pre-intern live shared handles representing caller-owned *ListRef / *MapRef.
	sharedList := lib.newHandle(listHID)
	defer sharedList.Release()
	sharedMap := lib.newHandle(mapHID)
	defer sharedMap.Release()

	// 1. ReadSlotJSON on a wire SlotRefHandle for listHID must decode [42],
	// release ONLY the temporary wire count once, and keep sharedList live.
	r := Reader{B: encodeSlotRefHandle(listHID, HandleKindList, ^uint32(0)), prog: prog}
	gotList := r.ReadSlotJSON(0)
	if err := r.Done(); err != nil {
		t.Fatalf("ReadSlotJSON(list) failed: %v", err)
	}
	items, ok := gotList.([]any)
	if !ok || len(items) != 1 || items[0] != int64(42) {
		t.Fatalf("ReadSlotJSON(list) = %#v, want []any{int64(42)}", gotList)
	}
	if sharedList.released.Load() || sharedList.ID() != listHID {
		t.Fatalf("shared list handle was invalidated by ReadSlotJSON: released=%v id=%d", sharedList.released.Load(), sharedList.ID())
	}
	api.mu.Lock()
	if len(api.released) != 1 || api.released[0] != listHID {
		t.Fatalf("expected exactly 1 raw wire release for %d, got %v", listHID, api.released)
	}
	api.released = nil
	api.mu.Unlock()

	// 2. ReadSlotJSON on a wire SlotRefHandle for mapHID must keep sharedMap live.
	r2 := Reader{B: encodeSlotRefHandle(mapHID, HandleKindMap, ^uint32(0)), prog: prog}
	gotMap := r2.ReadSlotJSON(0)
	if err := r2.Done(); err != nil {
		t.Fatalf("ReadSlotJSON(map) failed: %v", err)
	}
	m, ok := gotMap.(map[string]any)
	if !ok || m["k"] != "v" {
		t.Fatalf("ReadSlotJSON(map) = %#v, want map[string]any{\"k\":\"v\"}", gotMap)
	}
	if sharedMap.released.Load() || sharedMap.ID() != mapHID {
		t.Fatalf("shared map handle was invalidated by ReadSlotJSON: released=%v id=%d", sharedMap.released.Load(), sharedMap.ID())
	}
	api.mu.Lock()
	if len(api.released) != 1 || api.released[0] != mapHID {
		t.Fatalf("expected exactly 1 raw wire release for %d, got %v", mapHID, api.released)
	}
	api.released = nil
	api.mu.Unlock()

	// 3. ReadHandleAsJSON on an already-adopted *Handle must NOT release sharedMap.
	r3 := Reader{prog: prog}
	gotMap2 := r3.ReadHandleAsJSON(sharedMap, HandleKindMap, 0)
	if r3.Err() != nil {
		t.Fatalf("ReadHandleAsJSON failed: %v", r3.Err())
	}
	if m2, ok := gotMap2.(map[string]any); !ok || m2["k"] != "v" {
		t.Fatalf("ReadHandleAsJSON = %#v, want map[string]any{\"k\":\"v\"}", gotMap2)
	}
	if sharedMap.released.Load() || sharedMap.ID() != mapHID {
		t.Fatalf("shared map handle was invalidated by ReadHandleAsJSON")
	}
	api.mu.Lock()
	if len(api.released) != 0 {
		t.Fatalf("ReadHandleAsJSON unexpectedly released handles: %v", api.released)
	}
	api.mu.Unlock()
}

// Finding 2 (#5108012935): AllocClass, ReadClassField, and WriteClassField must
// reject a class whose manifest field layout mismatches the loaded library.
func TestClassOpsRejectManifestLayoutMismatch(t *testing.T) {
	var fieldGetCalls, fieldSetCalls int
	api := &stubCapi{
		fieldGetFn: func(handle uint64, expectedTypeID, fieldIdx uint32, b *opBuf) int32 {
			fieldGetCalls++
			return rcOK
		},
		fieldSetFn: func(handle uint64, expectedTypeID, fieldIdx uint32, b *opBuf) int32 {
			fieldSetCalls++
			return rcOK
		},
	}
	libDesc := Description{
		Format: DescribeFormat,
		Types: []TypeDesc{
			{
				ID:            0,
				Kind:          "class",
				QualifiedName: "Person",
				Fields: []FieldDesc{
					{Name: "age", Type: &TypeNode{Kind: "int"}},
					{Name: "name", Type: &TypeNode{Kind: "string"}},
				},
			},
		},
	}
	lib := newStubLib(api, libDesc)
	spec := TypeSpec{
		Name:       "Person",
		Fields:     []string{"name", "age"}, // swapped relative to library!
		FieldTypes: []string{"string", "int"},
	}
	prog := &Program{
		m:      Manifest{Types: []TypeSpec{spec}},
		loaded: true,
		lib:    lib,
	}
	prog.typeIDs = []uint32{0}
	prog.typeErrs = []error{prog.checkType(spec, &libDesc.Types[0])}
	if prog.typeErrs[0] == nil {
		t.Fatal("expected checkType to detect swapped class fields")
	}

	ctx := context.Background()
	if _, err := AllocClass(ctx, prog, 0, 2, func(w *Writer) {
		w.WriteSlotString("Alice")
		w.WriteSlotInt(30)
	}); err == nil || !strings.Contains(err.Error(), "has fields") {
		t.Fatalf("AllocClass error = %v, want layout mismatch error", err)
	}
	if api.allocCalls != 0 {
		t.Fatalf("AllocClass called api.alloc despite layout mismatch")
	}

	h := lib.newHandle(55)
	defer h.Release()

	if _, err := ReadClassField(ctx, prog, h, 0, 0, func(r *Reader) string {
		return r.ReadSlotString()
	}); err == nil || !strings.Contains(err.Error(), "has fields") {
		t.Fatalf("ReadClassField error = %v, want layout mismatch error", err)
	}
	if fieldGetCalls != 0 {
		t.Fatalf("ReadClassField called api.fieldGet despite layout mismatch")
	}

	if err := WriteClassField(ctx, prog, h, 0, 0, func(w *Writer) {
		w.WriteSlotString("Bob")
	}); err == nil || !strings.Contains(err.Error(), "has fields") {
		t.Fatalf("WriteClassField error = %v, want layout mismatch error", err)
	}
	if fieldSetCalls != 0 {
		t.Fatalf("WriteClassField called api.fieldSet despite layout mismatch")
	}
}

// Finding 3 (#5108020268): GC finalization of a Handle must evict its cleared
// weak.Pointer entry from Library.intern without deleting a newer live handle.
func TestHandleFinalizerEvictsClearedInternEntry(t *testing.T) {
	api := &stubCapi{}
	lib := newStubLib(api, Description{Format: DescribeFormat})

	// Allocate and immediately drop a handle so GC finalizes it.
	func() {
		h := lib.newHandle(77)
		if h.ID() != 77 {
			t.Fatalf("unexpected handle id %d", h.ID())
		}
	}()

	deadline := time.Now().Add(3 * time.Second)
	evicted := false
	for time.Now().Before(deadline) {
		runtime.GC()
		lib.internMu.Lock()
		_, stillPresent := lib.intern[77]
		lib.internMu.Unlock()
		if !stillPresent {
			evicted = true
			break
		}
		time.Sleep(10 * time.Millisecond)
	}
	if !evicted {
		t.Fatal("cleared weak entry for finalized handle 77 was not evicted from Library.intern")
	}

	// Verify that freeing an older superseded Handle does NOT evict a newer
	// live Handle registered under the same id.
	newer := lib.newHandle(88)
	defer newer.Release()
	older := &Handle{id: 88, lib: lib}
	lib.handles.Add(1)
	older.free()

	lib.internMu.Lock()
	wp, ok := lib.intern[88]
	lib.internMu.Unlock()
	if !ok || wp.Value() != newer {
		t.Fatalf("freeing older handle evicted newer live handle from Library.intern")
	}
}

// Finding 5 (#5108020288): UnionOf with ArmOf[baml_go.Image/Audio/Video/Pdf]
// and ArmOf[string] must select and decode a media SlotRefHandle.
func TestUnionOfDecodesMediaHandleArms(t *testing.T) {
	mediaTypes := []struct {
		id  uint32
		qn  string
		url string
	}{
		{10, "baml.media.Image", "https://example.com/a.png"},
		{11, "baml.media.Audio", "https://example.com/a.mp3"},
		{12, "baml.media.Video", "https://example.com/a.mp4"},
		{13, "baml.media.Pdf", "https://example.com/a.pdf"},
	}

	var descTypes []TypeDesc
	for _, mt := range mediaTypes {
		descTypes = append(descTypes, TypeDesc{
			ID:            mt.id,
			Kind:          "class",
			QualifiedName: mt.qn,
		})
	}

	var nullSlot Writer
	nullSlot.WriteSlotNull()

	for i, mt := range mediaTypes {
		t.Run(mt.qn, func(t *testing.T) {
			var urlSlot Writer
			urlSlot.WriteSlotString(mt.url)

			tid := mt.id
			var cls pbEnc
			cls.fieldBytes(1, pbHead(uint64(tid+100), &tid, mt.qn))
			rtBytes := pbMsg(10, cls.b)

			api := &stubCapi{
				realizedTyFn: func(rtid uint32, b *opBuf) int32 {
					return copyIntoOpBuf(b, rtBytes)
				},
				fieldGetFn: func(handle uint64, expectedTypeID, fieldIdx uint32, b *opBuf) int32 {
					if expectedTypeID != mt.id {
						return rcErrTypeMismatch
					}
					if fieldIdx == 0 {
						return copyIntoOpBuf(b, urlSlot.B)
					}
					return copyIntoOpBuf(b, nullSlot.B)
				},
			}
			lib := newStubLib(api, Description{Format: DescribeFormat, Types: descTypes})
			prog := &Program{loaded: true, lib: lib}

			var arm UnionArm
			switch mt.qn {
			case "baml.media.Image":
				arm = ArmOf[baml_go.Image]()
			case "baml.media.Audio":
				arm = ArmOf[baml_go.Audio]()
			case "baml.media.Video":
				arm = ArmOf[baml_go.Video]()
			case "baml.media.Pdf":
				arm = ArmOf[baml_go.Pdf]()
			}
			u, err := UnionOf(prog, false, ArmOf[string](), arm)
			if err != nil {
				t.Fatalf("UnionOf failed: %v", err)
			}

			r := Reader{B: encodeSlotRefHandle(uint64(500+i), HandleKindInstance, uint32(i+1)), prog: prog}
			got := u.Decode(&r, 0)
			if err := r.Done(); err != nil {
				t.Fatalf("UnionOf.Decode(%s) failed: %v", mt.qn, err)
			}
			switch v := got.(type) {
			case baml_go.Image:
				uStr, _, _, _, _, err := v.NativeFields()
				if err != nil || uStr == nil || *uStr != mt.url {
					t.Fatalf("Image url = %v, %v; want %q", uStr, err, mt.url)
				}
			case baml_go.Audio:
				uStr, _, _, _, _, err := v.NativeFields()
				if err != nil || uStr == nil || *uStr != mt.url {
					t.Fatalf("Audio url = %v, %v; want %q", uStr, err, mt.url)
				}
			case baml_go.Video:
				uStr, _, _, _, _, err := v.NativeFields()
				if err != nil || uStr == nil || *uStr != mt.url {
					t.Fatalf("Video url = %v, %v; want %q", uStr, err, mt.url)
				}
			case baml_go.Pdf:
				uStr, _, _, _, _, err := v.NativeFields()
				if err != nil || uStr == nil || *uStr != mt.url {
					t.Fatalf("Pdf url = %v, %v; want %q", uStr, err, mt.url)
				}
			default:
				t.Fatalf("UnionOf.Decode(%s) returned unexpected type %T (%#v)", mt.qn, got, got)
			}
		})
	}
}

// Finding 6 (#5108020296): UnionOf must select exact integer arm before
// applying float64 widening on SlotInt.
func TestUnionOfPrefersExactIntOverFloatWidening(t *testing.T) {
	u, err := UnionOf(nil, false, Arm(FloatCodec), Arm(IntCodec))
	if err != nil {
		t.Fatalf("UnionOf(float, int) failed: %v", err)
	}

	const bigExact int64 = 9007199254740993 // 2^53 + 1 (not exactly representable as float64)
	var w Writer
	u.Encode(&w, bigExact, 0)
	if w.Err() != nil {
		t.Fatalf("Encode(%d) failed: %v", bigExact, w.Err())
	}

	r := Reader{B: w.B}
	got := u.Decode(&r, 0)
	if err := r.Done(); err != nil {
		t.Fatalf("Decode(%d) failed: %v", bigExact, err)
	}
	gotInt, ok := got.(int64)
	if !ok || gotInt != bigExact {
		t.Fatalf("UnionOf(float, int).Decode(%d) = %T(%v), want int64(%d)", bigExact, got, got, bigExact)
	}

	// Widening from SlotInt to float64 still works when no exact int arm exists.
	uFloatOnly, err := UnionOf(nil, false, Arm(FloatCodec), Arm(StringCodec))
	if err != nil {
		t.Fatalf("UnionOf(float, string) failed: %v", err)
	}
	var wi Writer
	wi.WriteSlotInt(42)
	r2 := Reader{B: wi.B}
	got2 := uFloatOnly.Decode(&r2, 0)
	if err := r2.Done(); err != nil {
		t.Fatalf("Decode(float-only widening) failed: %v", err)
	}
	if f, ok := got2.(float64); !ok || f != 42.0 {
		t.Fatalf("UnionOf(float, string).Decode(SlotInt(42)) = %T(%v), want float64(42)", got2, got2)
	}
}
