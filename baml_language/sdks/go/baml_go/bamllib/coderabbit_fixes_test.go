package bamllib

import (
	"context"
	"encoding/binary"
	"encoding/json"
	"math/big"
	"reflect"
	"runtime"
	"slices"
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
	allocTypedFn func(b *opBuf) int32
	fieldGetFn   func(handle uint64, expectedTypeID, fieldIdx uint32, b *opBuf) int32
	fieldSetFn   func(handle uint64, expectedTypeID, fieldIdx uint32, b *opBuf) int32
	listLenFn    func(handle uint64, b *opBuf) int32
	listGetFn    func(handle, index uint64, b *opBuf) int32
	listSliceFn  func(handle, start, end uint64, b *opBuf) int32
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

func (s *stubCapi) allocTyped(b *opBuf) int32 {
	if s.allocTypedFn != nil {
		return s.allocTypedFn(b)
	}
	return rcErrInvalidOperation
}

func (s *stubCapi) listSlice(handle, start, end uint64, b *opBuf) int32 {
	if s.listSliceFn != nil {
		return s.listSliceFn(handle, start, end, b)
	}
	return rcErrInvalidOperation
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

// Finding 3 (round 2): JSON decoding must release EVERY transferred wire handle
// count when decoding stops early (child error or depth guard), for both raw
// and adopted JSON readers, without double-releasing.
func TestJSONDecodeReleasesAllHandlesOnEarlyChildFailure(t *testing.T) {
	const childA uint64 = 101
	const childB uint64 = 102
	const parentMap uint64 = 202

	var elemSlot Writer
	elemSlot.WriteSlotInt(7)

	buildMapEntries := func(hA, hB uint64) []byte {
		var w Writer
		w.U32(2)
		w.WriteSlotString("a")
		w.B = append(w.B, encodeSlotRefHandle(hA, HandleKindList, ^uint32(0))...)
		w.WriteSlotString("b")
		w.B = append(w.B, encodeSlotRefHandle(hB, HandleKindList, ^uint32(0))...)
		return w.B
	}

	t.Run("raw_success", func(t *testing.T) {
		entries := buildMapEntries(childA, childB)
		api := &stubCapi{
			mapEntriesFn: func(handle uint64, b *opBuf) int32 { return copyIntoOpBuf(b, entries) },
			listLenFn: func(handle uint64, b *opBuf) int32 {
				b.outU64 = 1
				return rcOK
			},
			listGetFn: func(handle, index uint64, b *opBuf) int32 { return copyIntoOpBuf(b, elemSlot.B) },
		}
		lib := newStubLib(api, Description{Format: DescribeFormat})
		prog := &Program{loaded: true, lib: lib}

		r := Reader{B: encodeSlotRefHandle(parentMap, HandleKindMap, ^uint32(0)), prog: prog}
		got := r.ReadSlotJSON(0)
		if err := r.Done(); err != nil {
			t.Fatalf("ReadSlotJSON failed: %v", err)
		}
		want := map[string]any{"a": []any{int64(7)}, "b": []any{int64(7)}}
		if !reflect.DeepEqual(got, want) {
			t.Fatalf("got %#v, want %#v", got, want)
		}
		wantReleases := []uint64{childA, childB, parentMap}
		if !slices.Equal(api.released, wantReleases) {
			t.Fatalf("released = %v, want %v", api.released, wantReleases)
		}
	})

	t.Run("raw_first_child_fails", func(t *testing.T) {
		entries := buildMapEntries(childA, childB)
		api := &stubCapi{
			mapEntriesFn: func(handle uint64, b *opBuf) int32 { return copyIntoOpBuf(b, entries) },
			listLenFn: func(handle uint64, b *opBuf) int32 {
				if handle == childA {
					return rcErrInternal
				}
				b.outU64 = 1
				return rcOK
			},
			listGetFn: func(handle, index uint64, b *opBuf) int32 { return copyIntoOpBuf(b, elemSlot.B) },
		}
		lib := newStubLib(api, Description{Format: DescribeFormat})
		prog := &Program{loaded: true, lib: lib}

		r := Reader{B: encodeSlotRefHandle(parentMap, HandleKindMap, ^uint32(0)), prog: prog}
		_ = r.ReadSlotJSON(0)
		if r.Err() == nil {
			t.Fatal("expected error when first child listLen fails")
		}
		wantReleases := []uint64{childA, childB, parentMap}
		if !slices.Equal(api.released, wantReleases) {
			t.Fatalf("released = %v, want %v", api.released, wantReleases)
		}
	})

	t.Run("adopted_first_child_fails", func(t *testing.T) {
		entries := buildMapEntries(childA, childB)
		api := &stubCapi{
			mapEntriesFn: func(handle uint64, b *opBuf) int32 { return copyIntoOpBuf(b, entries) },
			listLenFn: func(handle uint64, b *opBuf) int32 {
				if handle == childA {
					return rcErrInternal
				}
				b.outU64 = 1
				return rcOK
			},
			listGetFn: func(handle, index uint64, b *opBuf) int32 { return copyIntoOpBuf(b, elemSlot.B) },
		}
		lib := newStubLib(api, Description{Format: DescribeFormat})
		prog := &Program{loaded: true, lib: lib}
		sharedMap := lib.newHandle(parentMap)
		defer sharedMap.Release()

		r := Reader{prog: prog}
		_ = r.ReadHandleAsJSON(sharedMap, HandleKindMap, 0)
		if r.Err() == nil {
			t.Fatal("expected error when first child listLen fails")
		}
		if sharedMap.released.Load() {
			t.Fatal("shared adopted parent map was unexpectedly released")
		}
		wantReleases := []uint64{childA, childB}
		if !slices.Equal(api.released, wantReleases) {
			t.Fatalf("released = %v, want %v", api.released, wantReleases)
		}
	})

	t.Run("raw_duplicate_handle_id_early_failure", func(t *testing.T) {
		entries := buildMapEntries(childA, childA)
		api := &stubCapi{
			mapEntriesFn: func(handle uint64, b *opBuf) int32 { return copyIntoOpBuf(b, entries) },
			listLenFn:    func(handle uint64, b *opBuf) int32 { return rcErrInternal },
		}
		lib := newStubLib(api, Description{Format: DescribeFormat})
		prog := &Program{loaded: true, lib: lib}

		r := Reader{B: encodeSlotRefHandle(parentMap, HandleKindMap, ^uint32(0)), prog: prog}
		_ = r.ReadSlotJSON(0)
		if r.Err() == nil {
			t.Fatal("expected error when first child fails")
		}
		wantReleases := []uint64{childA, childA, parentMap}
		if !slices.Equal(api.released, wantReleases) {
			t.Fatalf("released = %v, want %v", api.released, wantReleases)
		}
	})
}

func TestJSONDecodeReleasesHandlesOnDepthGuard(t *testing.T) {
	const childA uint64 = 101
	const childB uint64 = 102
	const parent uint64 = 202

	var mapEntries Writer
	mapEntries.U32(2)
	mapEntries.WriteSlotString("a")
	mapEntries.B = append(mapEntries.B, encodeSlotRefHandle(childA, HandleKindList, ^uint32(0))...)
	mapEntries.WriteSlotString("b")
	mapEntries.B = append(mapEntries.B, encodeSlotRefHandle(childB, HandleKindList, ^uint32(0))...)

	t.Run("standalone_ReadSlotJSON_depth_guard", func(t *testing.T) {
		api := &stubCapi{}
		lib := newStubLib(api, Description{Format: DescribeFormat})
		prog := &Program{loaded: true, lib: lib}

		r := Reader{B: encodeSlotRefHandle(childA, HandleKindList, ^uint32(0)), prog: prog}
		_ = r.ReadSlotJSON(MaxDepth)
		if r.Err() == nil || !strings.Contains(r.Err().Error(), "nested deeper") {
			t.Fatalf("ReadSlotJSON(MaxDepth) err = %v, want depth guard error", r.Err())
		}
		if !slices.Equal(api.released, []uint64{childA}) {
			t.Fatalf("released = %v, want [%d]", api.released, childA)
		}
	})

	t.Run("raw_map_entries_depth_guard", func(t *testing.T) {
		api := &stubCapi{
			mapEntriesFn: func(handle uint64, b *opBuf) int32 { return copyIntoOpBuf(b, mapEntries.B) },
		}
		lib := newStubLib(api, Description{Format: DescribeFormat})
		prog := &Program{loaded: true, lib: lib}

		r := Reader{B: encodeSlotRefHandle(parent, HandleKindMap, ^uint32(0)), prog: prog}
		_ = r.ReadSlotJSON(MaxDepth - 1)
		if r.Err() == nil || !strings.Contains(r.Err().Error(), "nested deeper") {
			t.Fatalf("ReadSlotJSON(MaxDepth-1) err = %v, want depth guard error", r.Err())
		}
		want := []uint64{childA, childB, parent}
		if !slices.Equal(api.released, want) {
			t.Fatalf("released = %v, want %v", api.released, want)
		}
	})

	t.Run("adopted_map_entries_depth_guard", func(t *testing.T) {
		api := &stubCapi{
			mapEntriesFn: func(handle uint64, b *opBuf) int32 { return copyIntoOpBuf(b, mapEntries.B) },
		}
		lib := newStubLib(api, Description{Format: DescribeFormat})
		prog := &Program{loaded: true, lib: lib}
		sharedMap := lib.newHandle(parent)
		defer sharedMap.Release()

		r := Reader{prog: prog}
		_ = r.ReadHandleAsJSON(sharedMap, HandleKindMap, MaxDepth-1)
		if r.Err() == nil || !strings.Contains(r.Err().Error(), "nested deeper") {
			t.Fatalf("ReadHandleAsJSON(MaxDepth-1) err = %v, want depth guard error", r.Err())
		}
		if sharedMap.released.Load() {
			t.Fatal("shared adopted parent map was unexpectedly released")
		}
		want := []uint64{childA, childB}
		if !slices.Equal(api.released, want) {
			t.Fatalf("released = %v, want %v", api.released, want)
		}
	})

	t.Run("raw_and_adopted_list_depth_guard", func(t *testing.T) {
		childSlot := encodeSlotRefHandle(childA, HandleKindList, ^uint32(0))
		api := &stubCapi{
			listLenFn: func(handle uint64, b *opBuf) int32 {
				b.outU64 = 1
				return rcOK
			},
			listGetFn: func(handle, index uint64, b *opBuf) int32 {
				return copyIntoOpBuf(b, childSlot)
			},
		}
		lib := newStubLib(api, Description{Format: DescribeFormat})
		prog := &Program{loaded: true, lib: lib}

		r := Reader{B: encodeSlotRefHandle(parent, HandleKindList, ^uint32(0)), prog: prog}
		_ = r.ReadSlotJSON(MaxDepth - 1)
		if r.Err() == nil || !strings.Contains(r.Err().Error(), "nested deeper") {
			t.Fatalf("raw list ReadSlotJSON(MaxDepth-1) err = %v, want depth guard error", r.Err())
		}
		if !slices.Equal(api.released, []uint64{childA, parent}) {
			t.Fatalf("raw list released = %v, want [%d %d]", api.released, childA, parent)
		}
		api.released = nil

		sharedList := lib.newHandle(parent)
		defer sharedList.Release()
		r2 := Reader{prog: prog}
		_ = r2.ReadHandleAsJSON(sharedList, HandleKindList, MaxDepth-1)
		if r2.Err() == nil || !strings.Contains(r2.Err().Error(), "nested deeper") {
			t.Fatalf("adopted list ReadHandleAsJSON(MaxDepth-1) err = %v, want depth guard error", r2.Err())
		}
		if sharedList.released.Load() {
			t.Fatal("shared adopted parent list was unexpectedly released")
		}
		if !slices.Equal(api.released, []uint64{childA}) {
			t.Fatalf("adopted list released = %v, want [%d]", api.released, childA)
		}
	})

	t.Run("list_slice_and_map_entries_early_decode_failure", func(t *testing.T) {
		var sliceBuf Writer
		sliceBuf.U32(2)
		sliceBuf.WriteSlotInt(99) // wrong slot tag where *ListRef[int64] expects SlotRefHandle
		sliceBuf.B = append(sliceBuf.B, encodeSlotRefHandle(childB, HandleKindList, ^uint32(0))...)

		var badMapBuf Writer
		badMapBuf.U32(2)
		badMapBuf.WriteSlotInt(1) // wrong key tag where string key is expected
		badMapBuf.B = append(badMapBuf.B, encodeSlotRefHandle(childA, HandleKindList, ^uint32(0))...)
		badMapBuf.WriteSlotString("b")
		badMapBuf.B = append(badMapBuf.B, encodeSlotRefHandle(childB, HandleKindList, ^uint32(0))...)

		api := &stubCapi{
			listSliceFn:  func(handle, start, end uint64, b *opBuf) int32 { return copyIntoOpBuf(b, sliceBuf.B) },
			mapEntriesFn: func(handle uint64, b *opBuf) int32 { return copyIntoOpBuf(b, badMapBuf.B) },
		}
		lib := newStubLib(api, Description{Format: DescribeFormat})
		prog := &Program{loaded: true, lib: lib}

		lc, err := CodecFor[*ListRef[int64]]()
		if err != nil {
			t.Fatal(err)
		}
		lh := lib.newHandle(301)
		defer lh.Release()
		lr := WrapListRef(prog, lh, ListOps[*ListRef[int64]]{
			DecodeElem: func(r *Reader) *ListRef[int64] { return lc.Decode(r, 0) },
			EncodeElem: func(w *Writer, v *ListRef[int64]) { lc.Encode(w, v, 0) },
		})
		if _, err := lr.Slice(context.Background(), 0, 2); err == nil {
			t.Fatal("expected ListRef.Slice error on mismatched element slot")
		}
		if !slices.Equal(api.released, []uint64{childB}) {
			t.Fatalf("ListRef.Slice released = %v, want [%d]", api.released, childB)
		}
		api.released = nil

		mh := lib.newHandle(302)
		defer mh.Release()
		mr := WrapMapRef(prog, mh, MapOps[string, *ListRef[int64]]{
			EncodeKey: EncodeMapStringKey,
			DecodeKey: DecodeMapStringKey,
			DecodeVal: func(r *Reader) *ListRef[int64] { return lc.Decode(r, 0) },
			EncodeVal: func(w *Writer, v *ListRef[int64]) { lc.Encode(w, v, 0) },
		})
		if _, err := mr.Entries(context.Background()); err == nil {
			t.Fatal("expected MapRef.Entries error on mismatched key slot")
		}
		if !slices.Equal(api.released, []uint64{childA, childB}) {
			t.Fatalf("MapRef.Entries released = %v, want [%d %d]", api.released, childA, childB)
		}
	})
}

// Finding 4: AllocListRef and AllocMapRef must not widen non-optional element
// or value codecs to Optional based on nil contents; AllocOptionalListRef /
// AllocOptionalMapRef / AllocOptionalMapRefFrom provide explicit optional types.
func TestAllocListAndMapRefConsistentWithCodecs(t *testing.T) {
	var allocatedTypeJSONs []string
	var nextHID uint64 = 1000
	api := &stubCapi{
		allocTypedFn: func(b *opBuf) int32 {
			allocatedTypeJSONs = append(allocatedTypeJSONs, string(b.inA))
			nextHID++
			b.outU64 = nextHID
			return rcOK
		},
	}
	lib := newStubLib(api, Description{Format: DescribeFormat})
	prog := &Program{loaded: true, lib: lib}
	ctx := context.Background()

	// Non-optional element/value codecs must reject nil instead of silently
	// widening the allocated runtime type away from BAMLCodec().
	if _, err := AllocListRef[*ListRef[int64]](ctx, prog, nil); err == nil || !strings.Contains(err.Error(), "AllocOptionalListRef") {
		t.Fatalf("AllocListRef[*ListRef[int64]](nil) err = %v, want non-optional nil rejection", err)
	}
	if _, err := AllocMapRef[string, *ListRef[int64]](ctx, prog, MapEntry[string, *ListRef[int64]]{Key: "k", Value: nil}); err == nil || !strings.Contains(err.Error(), "AllocOptionalMapRef") {
		t.Fatalf("AllocMapRef[string, *ListRef[int64]](nil) err = %v, want non-optional nil rejection", err)
	}
	if _, err := AllocListRef[*big.Int](ctx, prog, nil); err == nil || !strings.Contains(err.Error(), "AllocOptionalListRef") {
		t.Fatalf("AllocListRef[*big.Int](nil) err = %v, want non-optional nil rejection", err)
	}
	if _, err := AllocMapRefFrom[string, *fakeHandleClass](ctx, prog, map[string]*fakeHandleClass{"k": nil}); err == nil || !strings.Contains(err.Error(), "AllocOptionalMapRef") {
		t.Fatalf("AllocMapRefFrom[string, *fakeHandleClass](nil) err = %v, want non-optional nil rejection", err)
	}
	if len(allocatedTypeJSONs) != 0 {
		t.Fatalf("unexpected allocTyped calls on rejected nil inputs: %v", allocatedTypeJSONs)
	}

	// Already-optional pointer codecs (*int64) and `any` still accept nil and
	// allocate types matching their declared codecs.
	optIntList, err := AllocListRef[*int64](ctx, prog, nil)
	if err != nil {
		t.Fatalf("AllocListRef[*int64](nil) failed: %v", err)
	}
	defer optIntList.Release()
	if got, want := allocatedTypeJSONs[len(allocatedTypeJSONs)-1], `{"kind":"list","of":{"kind":"optional","of":{"kind":"int"}}}`; got != want {
		t.Fatalf("AllocListRef[*int64] typeJSON = %s, want %s", got, want)
	}

	optIntMap, err := AllocMapRef[string, *int64](ctx, prog, MapEntry[string, *int64]{Key: "k", Value: nil})
	if err != nil {
		t.Fatalf("AllocMapRef[string, *int64](nil) failed: %v", err)
	}
	defer optIntMap.Release()
	if got, want := allocatedTypeJSONs[len(allocatedTypeJSONs)-1], `{"key":{"kind":"string"},"kind":"map","value":{"kind":"optional","of":{"kind":"int"}}}`; got != want {
		t.Fatalf("AllocMapRef[string, *int64] typeJSON = %s, want %s", got, want)
	}

	anyList, err := AllocListRef[any](ctx, prog, nil)
	if err != nil {
		t.Fatalf("AllocListRef[any](nil) failed: %v", err)
	}
	defer anyList.Release()

	// Explicit AllocOptionalListRef / AllocOptionalMapRef / AllocOptionalMapRefFrom
	// always allocate optional element/value types, even when empty or containing nil.
	emptyOptNested, err := AllocOptionalListRef[*ListRef[int64]](ctx, prog)
	if err != nil {
		t.Fatalf("AllocOptionalListRef[*ListRef[int64]]() failed: %v", err)
	}
	defer emptyOptNested.Release()
	if got, want := allocatedTypeJSONs[len(allocatedTypeJSONs)-1], `{"kind":"list","of":{"kind":"optional","of":{"kind":"list","of":{"kind":"int"}}}}`; got != want {
		t.Fatalf("AllocOptionalListRef empty typeJSON = %s, want %s", got, want)
	}

	nilOptNested, err := AllocOptionalListRef[*ListRef[int64]](ctx, prog, nil)
	if err != nil {
		t.Fatalf("AllocOptionalListRef[*ListRef[int64]](nil) failed: %v", err)
	}
	defer nilOptNested.Release()
	if got, want := allocatedTypeJSONs[len(allocatedTypeJSONs)-1], `{"kind":"list","of":{"kind":"optional","of":{"kind":"list","of":{"kind":"int"}}}}`; got != want {
		t.Fatalf("AllocOptionalListRef nil typeJSON = %s, want %s", got, want)
	}

	// Already-optional *int64 is not double-wrapped by AllocOptionalListRef.
	optIntList2, err := AllocOptionalListRef[*int64](ctx, prog, nil)
	if err != nil {
		t.Fatalf("AllocOptionalListRef[*int64](nil) failed: %v", err)
	}
	defer optIntList2.Release()
	if got, want := allocatedTypeJSONs[len(allocatedTypeJSONs)-1], `{"kind":"list","of":{"kind":"optional","of":{"kind":"int"}}}`; got != want {
		t.Fatalf("AllocOptionalListRef[*int64] typeJSON = %s, want %s", got, want)
	}

	emptyOptMap, err := AllocOptionalMapRef[string, *ListRef[int64]](ctx, prog)
	if err != nil {
		t.Fatalf("AllocOptionalMapRef empty failed: %v", err)
	}
	defer emptyOptMap.Release()
	if got, want := allocatedTypeJSONs[len(allocatedTypeJSONs)-1], `{"key":{"kind":"string"},"kind":"map","value":{"kind":"optional","of":{"kind":"list","of":{"kind":"int"}}}}`; got != want {
		t.Fatalf("AllocOptionalMapRef empty typeJSON = %s, want %s", got, want)
	}

	nilOptMap, err := AllocOptionalMapRefFrom[string, *ListRef[int64]](ctx, prog, map[string]*ListRef[int64]{"k": nil})
	if err != nil {
		t.Fatalf("AllocOptionalMapRefFrom nil failed: %v", err)
	}
	defer nilOptMap.Release()
	if got, want := allocatedTypeJSONs[len(allocatedTypeJSONs)-1], `{"key":{"kind":"string"},"kind":"map","value":{"kind":"optional","of":{"kind":"list","of":{"kind":"int"}}}}`; got != want {
		t.Fatalf("AllocOptionalMapRefFrom nil typeJSON = %s, want %s", got, want)
	}
}

// Finding 5: *TupleRef must not emit invalid {"kind":"tuple"} without "items";
// static TypeArgOf[*TupleRef] rejects cleanly while live *TupleRef derives
// {"kind":"tuple","items":[...]} from its RealizedType / allocation descriptor.
func TestTupleRefTypeDescriptorAndTypeArgOf(t *testing.T) {
	var allocatedTypeJSONs []string
	var nextHID uint64 = 2000
	api := &stubCapi{
		allocTypedFn: func(b *opBuf) int32 {
			allocatedTypeJSONs = append(allocatedTypeJSONs, string(b.inA))
			nextHID++
			b.outU64 = nextHID
			return rcOK
		},
	}
	lib := newStubLib(api, Description{
		Format: DescribeFormat,
		Types: []TypeDesc{
			{ID: 0, Kind: "class", QualifiedName: "Box"},
		},
	})
	prog := &Program{
		loaded:  true,
		lib:     lib,
		typeIDs: []uint32{0},
	}

	// Static TypeArgOf[*TupleRef] has no shape and must fail cleanly rather
	// than returning invalid {"kind":"tuple"}.
	if desc, err := TypeArgOf[*TupleRef](prog); err == nil {
		t.Fatalf("TypeArgOf[*TupleRef] unexpectedly succeeded with %#v", desc)
	}
	if desc, err := TypeArgOfValue[*TupleRef](prog, nil); err == nil {
		t.Fatalf("TypeArgOfValue[*TupleRef](nil) unexpectedly succeeded with %#v", desc)
	}

	// A live *TupleRef with a cached RealizedTy derives {"kind":"tuple","items":[...]}.
	h := lib.newHandle(401)
	defer h.Release()
	h.SetRealizedType(RTTuple(RTInt(), RTString(), RTBool()))
	triple := WrapTupleRef(prog, h, nil)

	desc, err := triple.TypeDescriptor()
	if err != nil {
		t.Fatalf("triple.TypeDescriptor() failed: %v", err)
	}
	raw, err := json.Marshal(desc)
	if err != nil {
		t.Fatal(err)
	}
	wantTriple := `{"items":[{"kind":"int"},{"kind":"string"},{"kind":"bool"}],"kind":"tuple"}`
	if string(raw) != wantTriple {
		t.Fatalf("triple.TypeDescriptor() = %s, want %s", raw, wantTriple)
	}

	// TypeArgOfValue[*TupleRef](prog, triple) supplies the full tuple shape,
	// allowing ClassType (e.g. NewBox[*TupleRef](ctx, triple)) to succeed.
	boxDesc, err := ClassType(prog, 0, func(p *Program) (any, error) {
		return TypeArgOfValue(p, triple)
	})
	if err != nil {
		t.Fatalf("ClassType(Box, triple) failed: %v", err)
	}
	boxRaw, err := json.Marshal(boxDesc)
	if err != nil {
		t.Fatal(err)
	}
	wantBox := `{"args":[` + wantTriple + `],"id":0,"kind":"class"}`
	if string(boxRaw) != wantBox {
		t.Fatalf("ClassType(Box, triple) = %s, want %s", boxRaw, wantBox)
	}

	// Nesting a live *TupleRef inside AllocTupleRef also emits its full items shape.
	outer, err := AllocTupleRef(context.Background(), prog, triple, "tail")
	if err != nil {
		t.Fatalf("AllocTupleRef(triple, \"tail\") failed: %v", err)
	}
	defer outer.Release()
	wantOuter := `{"items":[` + wantTriple + `,{"kind":"string"}],"kind":"tuple"}`
	if got := allocatedTypeJSONs[len(allocatedTypeJSONs)-1]; got != wantOuter {
		t.Fatalf("AllocTupleRef nested typeJSON = %s, want %s", got, wantOuter)
	}

	// Shaped *Tuple2Ref[int64, string] still works statically via TypeArgOf.
	pairDesc, err := TypeArgOf[*Tuple2Ref[int64, string]](prog)
	if err != nil {
		t.Fatalf("TypeArgOf[*Tuple2Ref[int64, string]] failed: %v", err)
	}
	pairRaw, err := json.Marshal(pairDesc)
	if err != nil {
		t.Fatal(err)
	}
	if want := `{"items":[{"kind":"int"},{"kind":"string"}],"kind":"tuple"}`; string(pairRaw) != want {
		t.Fatalf("TypeArgOf[*Tuple2Ref[int64, string]] = %s, want %s", pairRaw, want)
	}
}

// Finding 6: (*FutureRef[T]).BAMLCodec().Type must include "of" and propagate
// errors from elem.Type(p).
func TestFutureRefCodecTypeIncludesOfAndPropagatesErrors(t *testing.T) {
	desc, err := TypeArgOf[*FutureRef[int64]](nil)
	if err != nil {
		t.Fatalf("TypeArgOf[*FutureRef[int64]] failed: %v", err)
	}
	raw, err := json.Marshal(desc)
	if err != nil {
		t.Fatal(err)
	}
	if want := `{"kind":"future","of":{"kind":"int"}}`; string(raw) != want {
		t.Fatalf("TypeArgOf[*FutureRef[int64]] = %s, want %s", raw, want)
	}

	nestedDesc, err := TypeArgOf[*FutureRef[*ListRef[string]]](nil)
	if err != nil {
		t.Fatalf("TypeArgOf[*FutureRef[*ListRef[string]]] failed: %v", err)
	}
	nestedRaw, err := json.Marshal(nestedDesc)
	if err != nil {
		t.Fatal(err)
	}
	if want := `{"kind":"future","of":{"kind":"list","of":{"kind":"string"}}}`; string(nestedRaw) != want {
		t.Fatalf("TypeArgOf[*FutureRef[*ListRef[string]]] = %s, want %s", nestedRaw, want)
	}

	// Element type errors must be propagated (never silently producing {"kind":"future","of":null}).
	if bad, err := TypeArgOf[*FutureRef[any]](nil); err == nil {
		t.Fatalf("TypeArgOf[*FutureRef[any]] unexpectedly succeeded with %#v", bad)
	}
	if bad, err := TypeArgOf[*FutureRef[*TupleRef]](nil); err == nil {
		t.Fatalf("TypeArgOf[*FutureRef[*TupleRef]] unexpectedly succeeded with %#v", bad)
	}
}

// Round-2 Finding A: claimWireHandle must be O(1) amortized / O(log N) via
// byte-offset indexing while keeping duplicate handle IDs at distinct offsets
// independently owned.
func TestClaimWireHandleLargeBatchAndDuplicateIDs(t *testing.T) {
	t.Run("large_sequential_and_out_of_order", func(t *testing.T) {
		const n = 60000
		api := &stubCapi{}
		lib := newStubLib(api, Description{Format: DescribeFormat})
		prog := &Program{loaded: true, lib: lib}

		buf := make([]byte, 0, n*14)
		for i := 0; i < n; i++ {
			// Include repeated handle IDs across distinct offsets.
			hid := uint64((i % 1000) + 1)
			buf = append(buf, encodeSlotRefHandle(hid, HandleKindList, ^uint32(0))...)
		}

		// 1. Sequential claiming of 60,000 handles must be fast and claim every slot once.
		r := Reader{B: buf, prog: prog}
		r.trackWireHandles(n)
		if len(r.wireHandles) != n {
			t.Fatalf("tracked %d wire handles, want %d", len(r.wireHandles), n)
		}
		start := time.Now()
		for i := 0; i < n; i++ {
			hid := uint64((i % 1000) + 1)
			if !r.claimWireHandle(i*14, hid) {
				t.Fatalf("first claim at slot %d (hid=%d) returned false", i, hid)
			}
		}
		if elapsed := time.Since(start); elapsed > 2*time.Second {
			t.Fatalf("claiming %d wire handles sequentially took %v (expected well under 2s)", n, elapsed)
		}
		// Re-claiming already-claimed slots must return false.
		for _, idx := range []int{0, 1, n / 2, n - 1} {
			hid := uint64((idx % 1000) + 1)
			if r.claimWireHandle(idx*14, hid) {
				t.Fatalf("re-claiming slot %d unexpectedly succeeded", idx)
			}
		}
		r.releaseUnclaimedWireHandles()
		if len(api.released) != 0 {
			t.Fatalf("expected 0 unclaimed releases after claiming all slots, got %d", len(api.released))
		}

		// 2. Out-of-order claiming (reverse order) uses binary search and stays fast.
		r2 := Reader{B: buf, prog: prog}
		r2.trackWireHandles(n)
		start = time.Now()
		for i := n - 1; i >= 0; i-- {
			hid := uint64((i % 1000) + 1)
			if !r2.claimWireHandle(i*14, hid) {
				t.Fatalf("reverse claim at slot %d returned false", i)
			}
		}
		if elapsed := time.Since(start); elapsed > 2*time.Second {
			t.Fatalf("claiming %d wire handles in reverse took %v (expected well under 2s)", n, elapsed)
		}
		r2.releaseUnclaimedWireHandles()
		if len(api.released) != 0 {
			t.Fatalf("expected 0 unclaimed releases after reverse claiming all slots, got %d", len(api.released))
		}
	})

	t.Run("duplicate_handle_ids_keep_independent_ownership", func(t *testing.T) {
		const dupHID uint64 = 777
		api := &stubCapi{}
		lib := newStubLib(api, Description{Format: DescribeFormat})
		prog := &Program{loaded: true, lib: lib}

		var buf []byte
		buf = append(buf, encodeSlotRefHandle(dupHID, HandleKindList, ^uint32(0))...)
		buf = append(buf, encodeSlotRefHandle(dupHID, HandleKindList, ^uint32(0))...)
		buf = append(buf, encodeSlotRefHandle(dupHID, HandleKindList, ^uint32(0))...)

		r := Reader{B: buf, prog: prog}
		r.trackWireHandles(3)
		if len(r.wireHandles) != 3 {
			t.Fatalf("tracked %d wire handles, want 3", len(r.wireHandles))
		}

		// Claim offset 0 and offset 28, leaving offset 14 unclaimed.
		if !r.claimWireHandle(0, dupHID) {
			t.Fatal("claim(0) returned false")
		}
		if r.claimWireHandle(0, dupHID) {
			t.Fatal("second claim(0) unexpectedly returned true")
		}
		if !r.claimWireHandle(28, dupHID) {
			t.Fatal("claim(28) returned false")
		}
		if r.claimWireHandle(28, dupHID) {
			t.Fatal("second claim(28) unexpectedly returned true")
		}

		r.releaseUnclaimedWireHandles()
		if !slices.Equal(api.released, []uint64{dupHID}) {
			t.Fatalf("released = %v, want single unclaimed release [%d]", api.released, dupHID)
		}
		// Calling releaseUnclaimedWireHandles again must not double-release.
		r.releaseUnclaimedWireHandles()
		if len(api.released) != 1 {
			t.Fatalf("double release on second releaseUnclaimedWireHandles: %v", api.released)
		}
	})
}

// Round-2 Finding B: (*RealizedTy).DescribeJSON must preserve the float kind
// for integral float literal spellings by appending ".0".
func TestRealizedTyLiteralFloatDescribeJSON(t *testing.T) {
	cases := []struct {
		in   string
		want string
	}{
		{"1", `{"kind":"literal","value":1.0}`},
		{"-2", `{"kind":"literal","value":-2.0}`},
		{"0", `{"kind":"literal","value":0.0}`},
		{"1.5", `{"kind":"literal","value":1.5}`},
		{"1e3", `{"kind":"literal","value":1e3}`},
		{"1E-3", `{"kind":"literal","value":1E-3}`},
	}
	for _, tc := range cases {
		desc, err := RTLiteralFloat(tc.in).DescribeJSON(nil)
		if err != nil {
			t.Fatalf("RTLiteralFloat(%q).DescribeJSON() failed: %v", tc.in, err)
		}
		raw, err := json.Marshal(desc)
		if err != nil {
			t.Fatalf("json.Marshal(%q) failed: %v", tc.in, err)
		}
		if string(raw) != tc.want {
			t.Fatalf("RTLiteralFloat(%q).DescribeJSON() = %s, want %s", tc.in, raw, tc.want)
		}
	}
}

// Go 1.26 ICE regression check: recursive defined pointer types over
// OptionalListRef / OptionalMapRef must compile cleanly because ObjectHandle is
// held as a named field (never embedded).
type recOptList *OptionalListRef[recOptList]
type recOptMap *OptionalMapRef[string, recOptMap]

var (
	_ recOptList
	_ recOptMap
)

// Round-2 Finding C: AllocOptionalListRef / AllocOptionalMapRef return
// *OptionalListRef[T] / *OptionalMapRef[K, V] whose codecs preserve the
// optional element/value type while keeping ListRef / MapRef invariant.
func TestOptionalListAndMapRefCodecsPreserveOptionalElementType(t *testing.T) {
	var allocatedTypeJSONs []string
	var nextHID uint64 = 3000

	// Protobuf encodings for:
	//   intListPb     = int[]
	//   intListListPb = int[][]
	//   optIntListPb  = (int[] | null)[]
	//   mapIntListPb  = map<string, int[]>
	//   optMapIntPb   = map<string, int[] | null>
	intListPb := pbMsg(14, pbUnit(1))
	intListListPb := pbMsg(14, intListPb)

	var optIntListUnion pbEnc
	optIntListUnion.fieldBytes(1, intListPb)
	optIntListUnion.fieldBytes(1, pbUnit(6))
	optIntListElemPb := pbMsg(16, optIntListUnion.b)
	optIntListPb := pbMsg(14, optIntListElemPb)

	var mapNonOpt pbEnc
	mapNonOpt.fieldBytes(1, pbUnit(4))
	mapNonOpt.fieldBytes(2, intListPb)
	mapIntListPb := pbMsg(15, mapNonOpt.b)

	var mapOpt pbEnc
	mapOpt.fieldBytes(1, pbUnit(4))
	mapOpt.fieldBytes(2, optIntListElemPb)
	optMapIntPb := pbMsg(15, mapOpt.b)

	handleTypes := map[uint64][]byte{}
	api := &stubCapi{
		allocTypedFn: func(b *opBuf) int32 {
			allocatedTypeJSONs = append(allocatedTypeJSONs, string(b.inA))
			nextHID++
			b.outU64 = nextHID
			return rcOK
		},
		handleTypeFn: func(handle uint64, b *opBuf) int32 {
			if raw, ok := handleTypes[handle]; ok {
				return copyIntoOpBuf(b, raw)
			}
			return rcErrInvalidOperation
		},
	}
	lib := newStubLib(api, Description{Format: DescribeFormat})
	prog := &Program{loaded: true, lib: lib}
	ctx := context.Background()

	// 1. Empty AllocOptionalListRef[*ListRef[int64]] returns *OptionalListRef[*ListRef[int64]].
	var emptyOptList *OptionalListRef[*ListRef[int64]]
	emptyOptList, err := AllocOptionalListRef[*ListRef[int64]](ctx, prog)
	if err != nil {
		t.Fatalf("AllocOptionalListRef failed: %v", err)
	}
	defer emptyOptList.Release()

	wantOptListJSON := `{"kind":"list","of":{"kind":"optional","of":{"kind":"list","of":{"kind":"int"}}}}`
	if got := allocatedTypeJSONs[len(allocatedTypeJSONs)-1]; got != wantOptListJSON {
		t.Fatalf("AllocOptionalListRef typeJSON = %s, want %s", got, wantOptListJSON)
	}
	for _, tc := range []struct {
		name string
		fn   func() (any, error)
	}{
		{"TypeArgOf", func() (any, error) { return TypeArgOf[*OptionalListRef[*ListRef[int64]]](prog) }},
		{"TypeArgOfValue", func() (any, error) { return TypeArgOfValue(prog, emptyOptList) }},
	} {
		desc, err := tc.fn()
		if err != nil {
			t.Fatalf("%s(*OptionalListRef) failed: %v", tc.name, err)
		}
		raw, err := json.Marshal(desc)
		if err != nil {
			t.Fatal(err)
		}
		if string(raw) != wantOptListJSON {
			t.Fatalf("%s(*OptionalListRef) = %s, want %s", tc.name, raw, wantOptListJSON)
		}
	}
	if got, want := baml_go.TypeOf[*OptionalListRef[*ListRef[int64]]](), baml_go.ListBAMLType(baml_go.OptionalBAMLType(baml_go.ListBAMLType(baml_go.TypeOf[int64]()))); !got.Equal(want) {
		t.Fatalf("TypeOf[*OptionalListRef[*ListRef[int64]]] = %v, want %v", got, want)
	}

	// 2. Empty AllocOptionalMapRef[string, *ListRef[int64]] returns *OptionalMapRef[string, *ListRef[int64]].
	var emptyOptMap *OptionalMapRef[string, *ListRef[int64]]
	emptyOptMap, err = AllocOptionalMapRef[string, *ListRef[int64]](ctx, prog)
	if err != nil {
		t.Fatalf("AllocOptionalMapRef failed: %v", err)
	}
	defer emptyOptMap.Release()

	wantOptMapJSON := `{"key":{"kind":"string"},"kind":"map","value":{"kind":"optional","of":{"kind":"list","of":{"kind":"int"}}}}`
	if got := allocatedTypeJSONs[len(allocatedTypeJSONs)-1]; got != wantOptMapJSON {
		t.Fatalf("AllocOptionalMapRef typeJSON = %s, want %s", got, wantOptMapJSON)
	}
	for _, tc := range []struct {
		name string
		fn   func() (any, error)
	}{
		{"TypeArgOf", func() (any, error) { return TypeArgOf[*OptionalMapRef[string, *ListRef[int64]]](prog) }},
		{"TypeArgOfValue", func() (any, error) { return TypeArgOfValue(prog, emptyOptMap) }},
	} {
		desc, err := tc.fn()
		if err != nil {
			t.Fatalf("%s(*OptionalMapRef) failed: %v", tc.name, err)
		}
		raw, err := json.Marshal(desc)
		if err != nil {
			t.Fatal(err)
		}
		if string(raw) != wantOptMapJSON {
			t.Fatalf("%s(*OptionalMapRef) = %s, want %s", tc.name, raw, wantOptMapJSON)
		}
	}
	if got, want := baml_go.TypeOf[*OptionalMapRef[string, *ListRef[int64]]](), baml_go.MapBAMLType(baml_go.TypeOf[string](), baml_go.OptionalBAMLType(baml_go.ListBAMLType(baml_go.TypeOf[int64]()))); !got.Equal(want) {
		t.Fatalf("TypeOf[*OptionalMapRef[string, *ListRef[int64]]] = %v, want %v", got, want)
	}

	// 3. Nesting inside AllocListRef[*OptionalListRef[*ListRef[int64]]] preserves optional inner element type.
	outerList, err := AllocListRef[*OptionalListRef[*ListRef[int64]]](ctx, prog, emptyOptList)
	if err != nil {
		t.Fatalf("AllocListRef[*OptionalListRef[*ListRef[int64]]] failed: %v", err)
	}
	defer outerList.Release()
	wantOuterListJSON := `{"kind":"list","of":` + wantOptListJSON + `}`
	if got := allocatedTypeJSONs[len(allocatedTypeJSONs)-1]; got != wantOuterListJSON {
		t.Fatalf("nested AllocListRef[*OptionalListRef] typeJSON = %s, want %s", got, wantOuterListJSON)
	}

	// 4. BAMLCodec().MatchesHandle and Decode round-trip cleanly for OptionalListRef / OptionalMapRef,
	// while ordinary ListRef / MapRef STILL reject optional handles (invariant matching preserved).
	optListCodec, err := CodecFor[*OptionalListRef[*ListRef[int64]]]()
	if err != nil {
		t.Fatal(err)
	}
	plainListCodec, err := CodecFor[*ListRef[*ListRef[int64]]]()
	if err != nil {
		t.Fatal(err)
	}
	optMapCodec, err := CodecFor[*OptionalMapRef[string, *ListRef[int64]]]()
	if err != nil {
		t.Fatal(err)
	}
	plainMapCodec, err := CodecFor[*MapRef[string, *ListRef[int64]]]()
	if err != nil {
		t.Fatal(err)
	}

	optListRT := RTList(RTOptional(RTList(RTInt())))
	plainListRT := RTList(RTList(RTInt()))
	optMapRT := RTMap(RTString(), RTOptional(RTList(RTInt())))
	plainMapRT := RTMap(RTString(), RTList(RTInt()))

	if !optListCodec.MatchesHandle(prog, optListRT) {
		t.Fatal("OptionalListRef codec must match (int[] | null)[]")
	}
	if optListCodec.MatchesHandle(prog, plainListRT) {
		t.Fatal("OptionalListRef codec must NOT match non-optional int[][] (invariant)")
	}
	if plainListCodec.MatchesHandle(prog, optListRT) {
		t.Fatal("ordinary ListRef codec must STILL reject (int[] | null)[] (invariant)")
	}
	if !plainListCodec.MatchesHandle(prog, plainListRT) {
		t.Fatal("ordinary ListRef codec must match int[][]")
	}

	if !optMapCodec.MatchesHandle(prog, optMapRT) {
		t.Fatal("OptionalMapRef codec must match map<string, int[] | null>")
	}
	if optMapCodec.MatchesHandle(prog, plainMapRT) {
		t.Fatal("OptionalMapRef codec must NOT match non-optional map<string, int[]> (invariant)")
	}
	if plainMapCodec.MatchesHandle(prog, optMapRT) {
		t.Fatal("ordinary MapRef codec must STILL reject map<string, int[] | null> (invariant)")
	}
	if !plainMapCodec.MatchesHandle(prog, plainMapRT) {
		t.Fatal("ordinary MapRef codec must match map<string, int[]>")
	}

	// Decode round-trip via BAMLCodec().Decode on wire SlotRefHandle.
	const optListHID uint64 = 4001
	const optMapHID uint64 = 4002
	const plainListHID uint64 = 4003
	const plainMapHID uint64 = 4004
	handleTypes[optListHID] = optIntListPb
	handleTypes[optMapHID] = optMapIntPb
	handleTypes[plainListHID] = intListListPb
	handleTypes[plainMapHID] = mapIntListPb

	rOptList := Reader{B: encodeSlotRefHandle(optListHID, HandleKindList, ^uint32(0)), prog: prog}
	decodedOptList := optListCodec.Decode(&rOptList, 0)
	if err := rOptList.Done(); err != nil || decodedOptList == nil || decodedOptList.Handle().ID() != optListHID {
		t.Fatalf("OptionalListRef.Decode((int[] | null)[]) = %v, %v", decodedOptList, err)
	}
	defer decodedOptList.Release()

	rOptMap := Reader{B: encodeSlotRefHandle(optMapHID, HandleKindMap, ^uint32(0)), prog: prog}
	decodedOptMap := optMapCodec.Decode(&rOptMap, 0)
	if err := rOptMap.Done(); err != nil || decodedOptMap == nil || decodedOptMap.Handle().ID() != optMapHID {
		t.Fatalf("OptionalMapRef.Decode(map<string, int[] | null>) = %v, %v", decodedOptMap, err)
	}
	defer decodedOptMap.Release()

	// Ordinary ListRef.Decode MUST still reject (int[] | null)[] wire handle!
	rRejectList := Reader{B: encodeSlotRefHandle(optListHID, HandleKindList, ^uint32(0)), prog: prog}
	_ = plainListCodec.Decode(&rRejectList, 0)
	if rRejectList.Err() == nil || !strings.Contains(rRejectList.Err().Error(), "handle type mismatch") {
		t.Fatalf("ordinary ListRef.Decode((int[] | null)[]) err = %v, want handle type mismatch", rRejectList.Err())
	}

	// Ordinary MapRef.Decode MUST still reject map<string, int[] | null> wire handle!
	rRejectMap := Reader{B: encodeSlotRefHandle(optMapHID, HandleKindMap, ^uint32(0)), prog: prog}
	_ = plainMapCodec.Decode(&rRejectMap, 0)
	if rRejectMap.Err() == nil || !strings.Contains(rRejectMap.Err().Error(), "handle type mismatch") {
		t.Fatalf("ordinary MapRef.Decode(map<string, int[] | null>) err = %v, want handle type mismatch", rRejectMap.Err())
	}

	// OptionalListRef.Decode MUST reject non-optional int[][] wire handle!
	rRejectPlainList := Reader{B: encodeSlotRefHandle(plainListHID, HandleKindList, ^uint32(0)), prog: prog}
	_ = optListCodec.Decode(&rRejectPlainList, 0)
	if rRejectPlainList.Err() == nil || !strings.Contains(rRejectPlainList.Err().Error(), "handle type mismatch") {
		t.Fatalf("OptionalListRef.Decode(int[][]) err = %v, want handle type mismatch", rRejectPlainList.Err())
	}

	// OptionalMapRef.Decode MUST reject non-optional map<string, int[]> wire handle!
	rRejectPlainMap := Reader{B: encodeSlotRefHandle(plainMapHID, HandleKindMap, ^uint32(0)), prog: prog}
	_ = optMapCodec.Decode(&rRejectPlainMap, 0)
	if rRejectPlainMap.Err() == nil || !strings.Contains(rRejectPlainMap.Err().Error(), "handle type mismatch") {
		t.Fatalf("OptionalMapRef.Decode(map<string, int[]>) err = %v, want handle type mismatch", rRejectPlainMap.Err())
	}
}

// Round-3 Finding: JSON container codecs (*ListRef[any], *OptionalListRef[any],
// *MapRef[string, any], *OptionalMapRef[string, any]) must stay 100% consistent
// with their allocators (`baml.json.json[]` and `map<string, baml.json.json>`)
// without changing global CodecFor[any]() or weakening non-any invariance.
func TestJSONContainerCodecsMatchAllocators(t *testing.T) {
	var allocatedTypeJSONs []string
	var nextHID uint64 = 6000

	var jsonHead pbEnc
	jsonHead.fieldBytes(3, []byte("baml.json.json"))
	jsonAliasPb := pbMsg(25, jsonHead.b)

	jsonListPb := pbMsg(14, jsonAliasPb)
	intListPb := pbMsg(14, pbUnit(1))
	unknownListPb := pbMsg(14, pbUnit(28))

	var optJsonUnion pbEnc
	optJsonUnion.fieldBytes(1, jsonAliasPb)
	optJsonUnion.fieldBytes(1, pbUnit(6))
	optJsonElemPb := pbMsg(16, optJsonUnion.b)
	optJsonListPb := pbMsg(14, optJsonElemPb)

	var jsonMapEnc pbEnc
	jsonMapEnc.fieldBytes(1, pbUnit(4))
	jsonMapEnc.fieldBytes(2, jsonAliasPb)
	jsonMapPb := pbMsg(15, jsonMapEnc.b)

	var intMapEnc pbEnc
	intMapEnc.fieldBytes(1, pbUnit(4))
	intMapEnc.fieldBytes(2, pbUnit(1))
	intMapPb := pbMsg(15, intMapEnc.b)

	var optJsonMapEnc pbEnc
	optJsonMapEnc.fieldBytes(1, pbUnit(4))
	optJsonMapEnc.fieldBytes(2, optJsonElemPb)
	optJsonMapPb := pbMsg(15, optJsonMapEnc.b)

	handleTypes := map[uint64][]byte{}
	api := &stubCapi{
		allocTypedFn: func(b *opBuf) int32 {
			allocatedTypeJSONs = append(allocatedTypeJSONs, string(b.inA))
			nextHID++
			b.outU64 = nextHID
			return rcOK
		},
		handleTypeFn: func(handle uint64, b *opBuf) int32 {
			if raw, ok := handleTypes[handle]; ok {
				return copyIntoOpBuf(b, raw)
			}
			return rcErrInvalidOperation
		},
	}
	lib := newStubLib(api, Description{Format: DescribeFormat})
	prog := &Program{loaded: true, lib: lib}
	ctx := context.Background()

	const wantJSONListJSON = `{"kind":"list","of":{"kind":"alias","qualified_name":"baml.json.json"}}`
	const wantJSONMapJSON = `{"key":{"kind":"string"},"kind":"map","value":{"kind":"alias","qualified_name":"baml.json.json"}}`

	// 1. Global TypeArgOf[any] MUST still fail (CodecFor[any] remains unknownCodec).
	if _, err := TypeArgOf[any](prog); err == nil {
		t.Fatal("TypeArgOf[any] unexpectedly succeeded; CodecFor[any]() must remain unknownCodec")
	}

	// 2. AllocListRef[any] / AllocOptionalListRef[any] / AllocMapRef[string, any] / AllocOptionalMapRef[string, any]
	// all allocate JSON containers that agree 100% with their BAMLCodec(), TypeArgOf, TypeArgOfValue, and baml_go.TypeOf.
	listAny, err := AllocListRef[any](ctx, prog, "a", int64(1), nil)
	if err != nil {
		t.Fatalf("AllocListRef[any] failed: %v", err)
	}
	defer listAny.Release()
	if got := allocatedTypeJSONs[len(allocatedTypeJSONs)-1]; got != wantJSONListJSON {
		t.Fatalf("AllocListRef[any] typeJSON = %s, want %s", got, wantJSONListJSON)
	}

	optListAny, err := AllocOptionalListRef[any](ctx, prog, "b", nil)
	if err != nil {
		t.Fatalf("AllocOptionalListRef[any] failed: %v", err)
	}
	defer optListAny.Release()
	if got := allocatedTypeJSONs[len(allocatedTypeJSONs)-1]; got != wantJSONListJSON {
		t.Fatalf("AllocOptionalListRef[any] typeJSON = %s, want %s", got, wantJSONListJSON)
	}

	mapAny, err := AllocMapRef[string, any](ctx, prog, MapEntry[string, any]{Key: "k", Value: nil})
	if err != nil {
		t.Fatalf("AllocMapRef[string, any] failed: %v", err)
	}
	defer mapAny.Release()
	if got := allocatedTypeJSONs[len(allocatedTypeJSONs)-1]; got != wantJSONMapJSON {
		t.Fatalf("AllocMapRef[string, any] typeJSON = %s, want %s", got, wantJSONMapJSON)
	}

	optMapAny, err := AllocOptionalMapRef[string, any](ctx, prog, MapEntry[string, any]{Key: "k", Value: int64(2)})
	if err != nil {
		t.Fatalf("AllocOptionalMapRef[string, any] failed: %v", err)
	}
	defer optMapAny.Release()
	if got := allocatedTypeJSONs[len(allocatedTypeJSONs)-1]; got != wantJSONMapJSON {
		t.Fatalf("AllocOptionalMapRef[string, any] typeJSON = %s, want %s", got, wantJSONMapJSON)
	}

	for _, tc := range []struct {
		name string
		fn   func() (any, error)
		want string
	}{
		{"TypeArgOf[*ListRef[any]]", func() (any, error) { return TypeArgOf[*ListRef[any]](prog) }, wantJSONListJSON},
		{"TypeArgOfValue(*ListRef[any])", func() (any, error) { return TypeArgOfValue(prog, listAny) }, wantJSONListJSON},
		{"TypeArgOf[*OptionalListRef[any]]", func() (any, error) { return TypeArgOf[*OptionalListRef[any]](prog) }, wantJSONListJSON},
		{"TypeArgOfValue(*OptionalListRef[any])", func() (any, error) { return TypeArgOfValue(prog, optListAny) }, wantJSONListJSON},
		{"TypeArgOf[*MapRef[string, any]]", func() (any, error) { return TypeArgOf[*MapRef[string, any]](prog) }, wantJSONMapJSON},
		{"TypeArgOfValue(*MapRef[string, any])", func() (any, error) { return TypeArgOfValue(prog, mapAny) }, wantJSONMapJSON},
		{"TypeArgOf[*OptionalMapRef[string, any]]", func() (any, error) { return TypeArgOf[*OptionalMapRef[string, any]](prog) }, wantJSONMapJSON},
		{"TypeArgOfValue(*OptionalMapRef[string, any])", func() (any, error) { return TypeArgOfValue(prog, optMapAny) }, wantJSONMapJSON},
	} {
		desc, err := tc.fn()
		if err != nil {
			t.Fatalf("%s failed: %v", tc.name, err)
		}
		raw, err := json.Marshal(desc)
		if err != nil {
			t.Fatal(err)
		}
		if string(raw) != tc.want {
			t.Fatalf("%s = %s, want %s", tc.name, raw, tc.want)
		}
	}

	wantJSONListBAML := baml_go.ListBAMLType(baml_go.TypeAliasBAMLType("baml.json.json"))
	wantJSONMapBAML := baml_go.MapBAMLType(baml_go.TypeOf[string](), baml_go.TypeAliasBAMLType("baml.json.json"))
	if got := baml_go.TypeOf[*ListRef[any]](); !got.Equal(wantJSONListBAML) {
		t.Fatalf("TypeOf[*ListRef[any]] = %v, want %v", got, wantJSONListBAML)
	}
	if got := baml_go.TypeOf[*OptionalListRef[any]](); !got.Equal(wantJSONListBAML) {
		t.Fatalf("TypeOf[*OptionalListRef[any]] = %v, want %v", got, wantJSONListBAML)
	}
	if got := baml_go.TypeOf[*MapRef[string, any]](); !got.Equal(wantJSONMapBAML) {
		t.Fatalf("TypeOf[*MapRef[string, any]] = %v, want %v", got, wantJSONMapBAML)
	}
	if got := baml_go.TypeOf[*OptionalMapRef[string, any]](); !got.Equal(wantJSONMapBAML) {
		t.Fatalf("TypeOf[*OptionalMapRef[string, any]] = %v, want %v", got, wantJSONMapBAML)
	}

	// 3. Nesting JSON containers inside outer AllocListRef works and emits exact descriptors.
	nestedList, err := AllocListRef[*ListRef[any]](ctx, prog, listAny)
	if err != nil {
		t.Fatalf("AllocListRef[*ListRef[any]] failed: %v", err)
	}
	defer nestedList.Release()
	if got, want := allocatedTypeJSONs[len(allocatedTypeJSONs)-1], `{"kind":"list","of":`+wantJSONListJSON+`}`; got != want {
		t.Fatalf("AllocListRef[*ListRef[any]] typeJSON = %s, want %s", got, want)
	}

	nestedOptList, err := AllocListRef[*OptionalListRef[any]](ctx, prog, optListAny)
	if err != nil {
		t.Fatalf("AllocListRef[*OptionalListRef[any]] failed: %v", err)
	}
	defer nestedOptList.Release()
	if got, want := allocatedTypeJSONs[len(allocatedTypeJSONs)-1], `{"kind":"list","of":`+wantJSONListJSON+`}`; got != want {
		t.Fatalf("AllocListRef[*OptionalListRef[any]] typeJSON = %s, want %s", got, want)
	}

	nestedMap, err := AllocListRef[*MapRef[string, any]](ctx, prog, mapAny)
	if err != nil {
		t.Fatalf("AllocListRef[*MapRef[string, any]] failed: %v", err)
	}
	defer nestedMap.Release()
	if got, want := allocatedTypeJSONs[len(allocatedTypeJSONs)-1], `{"kind":"list","of":`+wantJSONMapJSON+`}`; got != want {
		t.Fatalf("AllocListRef[*MapRef[string, any]] typeJSON = %s, want %s", got, want)
	}

	nestedOptMap, err := AllocListRef[*OptionalMapRef[string, any]](ctx, prog, optMapAny)
	if err != nil {
		t.Fatalf("AllocListRef[*OptionalMapRef[string, any]] failed: %v", err)
	}
	defer nestedOptMap.Release()
	if got, want := allocatedTypeJSONs[len(allocatedTypeJSONs)-1], `{"kind":"list","of":`+wantJSONMapJSON+`}`; got != want {
		t.Fatalf("AllocListRef[*OptionalMapRef[string, any]] typeJSON = %s, want %s", got, want)
	}

	// 4. RealizedTy, MatchesHandle, and Decode agree on baml.json.json containers
	// while preserving strict invariance against non-JSON and wrapped-optional handles.
	listAnyCodec, err := CodecFor[*ListRef[any]]()
	if err != nil {
		t.Fatal(err)
	}
	optListAnyCodec, err := CodecFor[*OptionalListRef[any]]()
	if err != nil {
		t.Fatal(err)
	}
	mapAnyCodec, err := CodecFor[*MapRef[string, any]]()
	if err != nil {
		t.Fatal(err)
	}
	optMapAnyCodec, err := CodecFor[*OptionalMapRef[string, any]]()
	if err != nil {
		t.Fatal(err)
	}

	wantJSONListRT := RTList(RTJson())
	wantJSONMapRT := RTMap(RTString(), RTJson())

	for _, tc := range []struct {
		name string
		fn   func(*Program) (*RealizedTy, error)
		want *RealizedTy
	}{
		{"ListRef[any]", listAnyCodec.RealizedTy, wantJSONListRT},
		{"OptionalListRef[any]", optListAnyCodec.RealizedTy, wantJSONListRT},
		{"MapRef[string, any]", mapAnyCodec.RealizedTy, wantJSONMapRT},
		{"OptionalMapRef[string, any]", optMapAnyCodec.RealizedTy, wantJSONMapRT},
	} {
		got, err := tc.fn(prog)
		if err != nil || !got.Equal(tc.want) {
			t.Fatalf("%s.RealizedTy = %v (%v), want %v", tc.name, got, err, tc.want)
		}
	}

	// Positive MatchesHandle checks.
	if !listAnyCodec.MatchesHandle(prog, wantJSONListRT) {
		t.Fatal("ListRef[any] must match baml.json.json[]")
	}
	if !optListAnyCodec.MatchesHandle(prog, wantJSONListRT) {
		t.Fatal("OptionalListRef[any] must match baml.json.json[]")
	}
	if !mapAnyCodec.MatchesHandle(prog, wantJSONMapRT) {
		t.Fatal("MapRef[string, any] must match map<string, baml.json.json>")
	}
	if !optMapAnyCodec.MatchesHandle(prog, wantJSONMapRT) {
		t.Fatal("OptionalMapRef[string, any] must match map<string, baml.json.json>")
	}

	// Strict invariance checks: non-baml.json.json containers must be rejected.
	for _, badListRT := range []*RealizedTy{
		RTList(RTInt()),
		RTList(RTUnknown()),
		RTList(RTOptional(RTJson())),
		RTList(RTOptional(RTInt())),
	} {
		if listAnyCodec.MatchesHandle(prog, badListRT) {
			t.Fatalf("ListRef[any] must NOT match %v", badListRT)
		}
		if optListAnyCodec.MatchesHandle(prog, badListRT) {
			t.Fatalf("OptionalListRef[any] must NOT match %v", badListRT)
		}
	}
	for _, badMapRT := range []*RealizedTy{
		RTMap(RTString(), RTInt()),
		RTMap(RTString(), RTUnknown()),
		RTMap(RTString(), RTOptional(RTJson())),
		RTMap(RTString(), RTOptional(RTInt())),
	} {
		if mapAnyCodec.MatchesHandle(prog, badMapRT) {
			t.Fatalf("MapRef[string, any] must NOT match %v", badMapRT)
		}
		if optMapAnyCodec.MatchesHandle(prog, badMapRT) {
			t.Fatalf("OptionalMapRef[string, any] must NOT match %v", badMapRT)
		}
	}

	// Non-any container invariance stays intact.
	intListCodec, err := CodecFor[*ListRef[int64]]()
	if err != nil {
		t.Fatal(err)
	}
	if intListCodec.MatchesHandle(prog, wantJSONListRT) {
		t.Fatal("ListRef[int64] must NOT match baml.json.json[]")
	}
	optIntListCodec, err := CodecFor[*OptionalListRef[int64]]()
	if err != nil {
		t.Fatal(err)
	}
	if optIntListCodec.MatchesHandle(prog, wantJSONListRT) || optIntListCodec.MatchesHandle(prog, RTList(RTInt())) {
		t.Fatal("OptionalListRef[int64] must stay invariant to (int | null)[]")
	}

	// Wire Decode checks for all 4 JSON container codecs.
	const (
		jsonListHID    uint64 = 7001
		jsonListHID2   uint64 = 7002
		jsonMapHID     uint64 = 7003
		jsonMapHID2    uint64 = 7004
		intListHID     uint64 = 7005
		unknownListHID uint64 = 7006
		optJsonListHID uint64 = 7007
		intMapHID      uint64 = 7008
		optJsonMapHID  uint64 = 7009
	)
	handleTypes[jsonListHID] = jsonListPb
	handleTypes[jsonListHID2] = jsonListPb
	handleTypes[jsonMapHID] = jsonMapPb
	handleTypes[jsonMapHID2] = jsonMapPb
	handleTypes[intListHID] = intListPb
	handleTypes[unknownListHID] = unknownListPb
	handleTypes[optJsonListHID] = optJsonListPb
	handleTypes[intMapHID] = intMapPb
	handleTypes[optJsonMapHID] = optJsonMapPb

	rList := Reader{B: encodeSlotRefHandle(jsonListHID, HandleKindList, ^uint32(0)), prog: prog}
	gotList := listAnyCodec.Decode(&rList, 0)
	if err := rList.Done(); err != nil || gotList == nil || gotList.Handle().ID() != jsonListHID {
		t.Fatalf("ListRef[any].Decode(baml.json.json[]) = %v, %v", gotList, err)
	}
	defer gotList.Release()

	rOptList := Reader{B: encodeSlotRefHandle(jsonListHID2, HandleKindList, ^uint32(0)), prog: prog}
	gotOptList := optListAnyCodec.Decode(&rOptList, 0)
	if err := rOptList.Done(); err != nil || gotOptList == nil || gotOptList.Handle().ID() != jsonListHID2 {
		t.Fatalf("OptionalListRef[any].Decode(baml.json.json[]) = %v, %v", gotOptList, err)
	}
	defer gotOptList.Release()

	rMap := Reader{B: encodeSlotRefHandle(jsonMapHID, HandleKindMap, ^uint32(0)), prog: prog}
	gotMap := mapAnyCodec.Decode(&rMap, 0)
	if err := rMap.Done(); err != nil || gotMap == nil || gotMap.Handle().ID() != jsonMapHID {
		t.Fatalf("MapRef[string, any].Decode(map<string, baml.json.json>) = %v, %v", gotMap, err)
	}
	defer gotMap.Release()

	rOptMap := Reader{B: encodeSlotRefHandle(jsonMapHID2, HandleKindMap, ^uint32(0)), prog: prog}
	gotOptMap := optMapAnyCodec.Decode(&rOptMap, 0)
	if err := rOptMap.Done(); err != nil || gotOptMap == nil || gotOptMap.Handle().ID() != jsonMapHID2 {
		t.Fatalf("OptionalMapRef[string, any].Decode(map<string, baml.json.json>) = %v, %v", gotOptMap, err)
	}
	defer gotOptMap.Release()

	// Wire Decode rejection checks.
	for _, hid := range []uint64{intListHID, unknownListHID, optJsonListHID} {
		r1 := Reader{B: encodeSlotRefHandle(hid, HandleKindList, ^uint32(0)), prog: prog}
		_ = listAnyCodec.Decode(&r1, 0)
		if r1.Err() == nil || !strings.Contains(r1.Err().Error(), "handle type mismatch") {
			t.Fatalf("ListRef[any].Decode(hid=%d) err = %v, want handle type mismatch", hid, r1.Err())
		}
		r2 := Reader{B: encodeSlotRefHandle(hid, HandleKindList, ^uint32(0)), prog: prog}
		_ = optListAnyCodec.Decode(&r2, 0)
		if r2.Err() == nil || !strings.Contains(r2.Err().Error(), "handle type mismatch") {
			t.Fatalf("OptionalListRef[any].Decode(hid=%d) err = %v, want handle type mismatch", hid, r2.Err())
		}
	}
	for _, hid := range []uint64{intMapHID, optJsonMapHID} {
		r1 := Reader{B: encodeSlotRefHandle(hid, HandleKindMap, ^uint32(0)), prog: prog}
		_ = mapAnyCodec.Decode(&r1, 0)
		if r1.Err() == nil || !strings.Contains(r1.Err().Error(), "handle type mismatch") {
			t.Fatalf("MapRef[string, any].Decode(hid=%d) err = %v, want handle type mismatch", hid, r1.Err())
		}
		r2 := Reader{B: encodeSlotRefHandle(hid, HandleKindMap, ^uint32(0)), prog: prog}
		_ = optMapAnyCodec.Decode(&r2, 0)
		if r2.Err() == nil || !strings.Contains(r2.Err().Error(), "handle type mismatch") {
			t.Fatalf("OptionalMapRef[string, any].Decode(hid=%d) err = %v, want handle type mismatch", hid, r2.Err())
		}
	}

	// 5. Verify jsonAnyCodec element Encode/Decode round-trips for nil and scalars.
	jc := jsonAnyCodec[any]()
	for _, v := range []any{nil, "hello", int64(42), true} {
		w := Writer{prog: prog}
		jc.Encode(&w, v, 0)
		if err := w.Err(); err != nil {
			t.Fatalf("jsonAnyCodec.Encode(%#v) failed: %v", v, err)
		}
		r := Reader{B: w.B, prog: prog}
		got := jc.Decode(&r, 0)
		if err := r.Done(); err != nil {
			t.Fatalf("jsonAnyCodec.Decode(%#v) failed: %v", v, err)
		}
		if got != v {
			t.Fatalf("jsonAnyCodec round-trip(%#v) = %#v", v, got)
		}
	}
}
