package bamllib

import (
	"context"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"runtime"
	"sync"
	"sync/atomic"

	baml_go "github.com/boundaryml/baml-go"
)

var opBufPool = sync.Pool{New: func() any { return newOpBuf() }}

func getOpBuf() *opBuf {
	ob := opBufPool.Get().(*opBuf)
	ob.reset()
	return ob
}

func putOpBuf(ob *opBuf) {
	ob.reset()
	opBufPool.Put(ob)
}

type lastErrorPayload struct {
	Code     int32  `json:"code"`
	Kind     string `json:"kind"`
	Message  string `json:"message"`
	Expected string `json:"expected"`
	Actual   string `json:"actual"`
}

func sentinelForCode(rc int32) error {
	switch rc {
	case rcUnknownHandle:
		return baml_go.ErrStaleHandle
	case rcErrNotInitialized:
		return baml_go.ErrRuntimeShutdown
	case rcErrInvalidArgument:
		return baml_go.ErrInvalidArgument
	case rcErrTypeMismatch:
		return baml_go.ErrTypeMismatch
	case rcErrIndexOutOfBounds:
		return baml_go.ErrIndexOutOfBounds
	case rcErrKeyNotFound:
		return baml_go.ErrKeyNotFound
	case rcErrInvalidOperation:
		return baml_go.ErrInvalidOperation
	case rcErrFieldNotFound:
		return baml_go.ErrFieldNotFound
	case rcErrInternal:
		return baml_go.ErrInternal
	default:
		return baml_go.ErrInternal
	}
}

func (l *Library) readLastError() lastErrorPayload {
	ob := getOpBuf()
	defer putOpBuf(ob)
	n := l.api.lastError(ob)
	if n == 0 {
		return lastErrorPayload{}
	}
	if n > uintptr(len(ob.out)) {
		ob.grow(n)
		n = l.api.lastError(ob)
	}
	if n == 0 || n > uintptr(len(ob.out)) {
		return lastErrorPayload{}
	}
	var p lastErrorPayload
	_ = json.Unmarshal(ob.out[:n], &p)
	return p
}

func (l *Library) handleError(op string, rc int32) error {
	detail := l.readLastError()
	return &baml_go.HandleError{
		Op:       op,
		Code:     rc,
		Kind:     detail.Kind,
		Message:  detail.Message,
		Expected: detail.Expected,
		Actual:   detail.Actual,
		Sentinel: sentinelForCode(rc),
	}
}

func staleError(op string) error {
	return &baml_go.HandleError{
		Op:       op,
		Code:     rcUnknownHandle,
		Kind:     "stale_handle",
		Message:  "handle has already been released",
		Sentinel: baml_go.ErrStaleHandle,
	}
}

// finishOut completes a variable-size handle operation using Option A1 atomic
// staging: fast-path copy on rcOK, or baml_lib_take on rcTooSmall.
func (l *Library) finishOut(op string, rc int32, ob *opBuf) ([]byte, error) {
	switch rc {
	case rcOK:
		return append([]byte(nil), ob.out[:ob.outLen]...), nil
	case rcTooSmall:
		need := ob.outLen
		takeID := ob.outTakeID
		ob.grow(need)
		l.takes.Add(1)
		trc := l.api.takeBuf(takeID, ob)
		if trc != rcOK {
			return nil, l.handleError(op+" (take)", trc)
		}
		return append([]byte(nil), ob.out[:ob.outLen]...), nil
	default:
		return nil, l.handleError(op, rc)
	}
}

func checkContextAndPin(ctx context.Context, h *Handle, op string) error {
	if ctx == nil {
		return errors.New("BAML handle op: nil context")
	}
	if err := ctx.Err(); err != nil {
		return err
	}
	if h == nil || !h.pin() {
		return staleError(op)
	}
	return nil
}

// InterfaceDigest returns the 64-character lowercase hex SHA-256 interface
// digest reported by baml_lib_interface_digest.
func (l *Library) InterfaceDigest() string {
	ob := getOpBuf()
	defer putOpBuf(ob)
	ob.grow(64)
	n := l.api.interfaceDigest(ob)
	if n == 0 || n > uintptr(len(ob.out)) {
		return ""
	}
	return hex.EncodeToString(ob.out[:n])
}

// AbiInfo returns the loaded library's ABI version, handle capability,
// interface digest, and capabilities list.
func (l *Library) AbiInfo() baml_go.AbiInfo {
	caps := append([]string(nil), l.desc.Capabilities...)
	return baml_go.AbiInfo{
		Format:          l.desc.Format,
		Handles:         l.desc.has("handles"),
		InterfaceDigest: l.InterfaceDigest(),
		Capabilities:    caps,
	}
}

// Alloc allocates a live heap instance of class typeID from flat Format v7
// field slots (u32 count + count flat slots) and returns its interned *Handle.
func (l *Library) Alloc(ctx context.Context, typeID uint32, data []byte) (*Handle, error) {
	if ctx == nil {
		return nil, errors.New("BAML alloc: nil context")
	}
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	ob := getOpBuf()
	defer putOpBuf(ob)
	ob.inA = data
	rc := l.api.alloc(typeID, ob)
	if rc != rcOK {
		return nil, l.handleError("alloc", rc)
	}
	return l.newHandle(ob.outU64), nil
}

// AllocTyped allocates a live heap object described by typeJSON from flat
// Format v7 slots and returns its interned *Handle.
func (l *Library) AllocTyped(ctx context.Context, typeJSON, data []byte) (*Handle, error) {
	if ctx == nil {
		return nil, errors.New("BAML alloc_typed: nil context")
	}
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	ob := getOpBuf()
	defer putOpBuf(ob)
	ob.inA = typeJSON
	ob.inB = data
	rc := l.api.allocTyped(ob)
	if rc != rcOK {
		return nil, l.handleError("alloc_typed", rc)
	}
	return l.newHandle(ob.outU64), nil
}

// releaseRaw decrements one C handle refcount directly for an un-interned raw
// handle id (used when discarding unread results of abandoned calls or
// materializing temporary wire handles without touching Library.intern).
func (l *Library) releaseRaw(rawID uint64) {
	if l != nil && rawID != 0 {
		l.api.release(rawID)
	}
}

func checkRawContext(ctx context.Context, rawID uint64, op string) error {
	if ctx != nil {
		if err := ctx.Err(); err != nil {
			return err
		}
	}
	if rawID == 0 {
		return staleError(op)
	}
	return nil
}

// fieldGetRaw reads field fieldIdx from an un-interned raw handle id owned
// exclusively by the caller's temporary wire count.
func (l *Library) fieldGetRaw(ctx context.Context, rawID uint64, expectedTypeID, fieldIdx uint32) ([]byte, error) {
	if err := checkRawContext(ctx, rawID, "field_get"); err != nil {
		return nil, err
	}
	ob := getOpBuf()
	defer putOpBuf(ob)
	rc := l.api.fieldGet(rawID, expectedTypeID, fieldIdx, ob)
	return l.finishOut("field_get", rc, ob)
}

func (l *Library) listLenRaw(ctx context.Context, rawID uint64) (int, error) {
	if err := checkRawContext(ctx, rawID, "list_len"); err != nil {
		return 0, err
	}
	ob := getOpBuf()
	defer putOpBuf(ob)
	if rc := l.api.listLen(rawID, ob); rc != rcOK {
		return 0, l.handleError("list_len", rc)
	}
	return int(ob.outU64), nil
}

func (l *Library) listGetRaw(ctx context.Context, rawID uint64, index int) ([]byte, error) {
	if err := checkRawContext(ctx, rawID, "list_get"); err != nil {
		return nil, err
	}
	if index < 0 {
		return nil, &baml_go.HandleError{Op: "list_get", Code: rcErrIndexOutOfBounds, Message: fmt.Sprintf("negative index %d", index), Sentinel: baml_go.ErrIndexOutOfBounds}
	}
	ob := getOpBuf()
	defer putOpBuf(ob)
	rc := l.api.listGet(rawID, uint64(index), ob)
	return l.finishOut("list_get", rc, ob)
}

func (l *Library) mapEntriesRaw(ctx context.Context, rawID uint64) ([]byte, error) {
	if err := checkRawContext(ctx, rawID, "map_entries"); err != nil {
		return nil, err
	}
	ob := getOpBuf()
	defer putOpBuf(ob)
	rc := l.api.mapEntries(rawID, ob)
	return l.finishOut("map_entries", rc, ob)
}

// FieldGet reads field fieldIdx of class instance h (checking expectedTypeID).
func (l *Library) FieldGet(ctx context.Context, h *Handle, expectedTypeID, fieldIdx uint32) ([]byte, error) {
	if err := checkContextAndPin(ctx, h, "field_get"); err != nil {
		return nil, err
	}
	defer h.unpin()
	ob := getOpBuf()
	defer putOpBuf(ob)
	rc := l.api.fieldGet(h.id, expectedTypeID, fieldIdx, ob)
	return l.finishOut("field_get", rc, ob)
}

// FieldSet writes field fieldIdx of class instance h (checking expectedTypeID).
func (l *Library) FieldSet(ctx context.Context, h *Handle, expectedTypeID, fieldIdx uint32, val []byte) error {
	if err := checkContextAndPin(ctx, h, "field_set"); err != nil {
		return err
	}
	defer h.unpin()
	ob := getOpBuf()
	defer putOpBuf(ob)
	ob.inA = val
	rc := l.api.fieldSet(h.id, expectedTypeID, fieldIdx, ob)
	if rc != rcOK {
		return l.handleError("field_set", rc)
	}
	return nil
}

// RawFieldGet invokes baml_lib_field_get directly on a raw handle id (used by
// stale-handle tests to observe rc == 5 directly).
func (l *Library) RawFieldGet(rawID uint64, expectedTypeID, fieldIdx uint32) int32 {
	ob := getOpBuf()
	defer putOpBuf(ob)
	return l.api.fieldGet(rawID, expectedTypeID, fieldIdx, ob)
}

func (l *Library) ListLen(ctx context.Context, h *Handle) (int, error) {
	if err := checkContextAndPin(ctx, h, "list_len"); err != nil {
		return 0, err
	}
	defer h.unpin()
	ob := getOpBuf()
	defer putOpBuf(ob)
	if rc := l.api.listLen(h.id, ob); rc != rcOK {
		return 0, l.handleError("list_len", rc)
	}
	return int(ob.outU64), nil
}

func (l *Library) ListGet(ctx context.Context, h *Handle, index int) ([]byte, error) {
	if err := checkContextAndPin(ctx, h, "list_get"); err != nil {
		return nil, err
	}
	defer h.unpin()
	if index < 0 {
		return nil, &baml_go.HandleError{Op: "list_get", Code: rcErrIndexOutOfBounds, Message: fmt.Sprintf("negative index %d", index), Sentinel: baml_go.ErrIndexOutOfBounds}
	}
	ob := getOpBuf()
	defer putOpBuf(ob)
	rc := l.api.listGet(h.id, uint64(index), ob)
	return l.finishOut("list_get", rc, ob)
}

func (l *Library) ListSet(ctx context.Context, h *Handle, index int, val []byte) error {
	if err := checkContextAndPin(ctx, h, "list_set"); err != nil {
		return err
	}
	defer h.unpin()
	if index < 0 {
		return &baml_go.HandleError{Op: "list_set", Code: rcErrIndexOutOfBounds, Message: fmt.Sprintf("negative index %d", index), Sentinel: baml_go.ErrIndexOutOfBounds}
	}
	ob := getOpBuf()
	defer putOpBuf(ob)
	ob.inA = val
	if rc := l.api.listSet(h.id, uint64(index), ob); rc != rcOK {
		return l.handleError("list_set", rc)
	}
	return nil
}

func (l *Library) ListInsert(ctx context.Context, h *Handle, index int, val []byte) error {
	if err := checkContextAndPin(ctx, h, "list_insert"); err != nil {
		return err
	}
	defer h.unpin()
	if index < 0 {
		return &baml_go.HandleError{Op: "list_insert", Code: rcErrIndexOutOfBounds, Message: fmt.Sprintf("negative index %d", index), Sentinel: baml_go.ErrIndexOutOfBounds}
	}
	ob := getOpBuf()
	defer putOpBuf(ob)
	ob.inA = val
	if rc := l.api.listInsert(h.id, uint64(index), ob); rc != rcOK {
		return l.handleError("list_insert", rc)
	}
	return nil
}

func (l *Library) ListPush(ctx context.Context, h *Handle, val []byte) error {
	if err := checkContextAndPin(ctx, h, "list_push"); err != nil {
		return err
	}
	defer h.unpin()
	ob := getOpBuf()
	defer putOpBuf(ob)
	ob.inA = val
	if rc := l.api.listPush(h.id, ob); rc != rcOK {
		return l.handleError("list_push", rc)
	}
	return nil
}

func (l *Library) ListPop(ctx context.Context, h *Handle) ([]byte, bool, error) {
	if err := checkContextAndPin(ctx, h, "list_pop"); err != nil {
		return nil, false, err
	}
	defer h.unpin()
	ob := getOpBuf()
	defer putOpBuf(ob)
	rc := l.api.listPop(h.id, ob)
	if rc == rcEmpty {
		return nil, false, nil
	}
	data, err := l.finishOut("list_pop", rc, ob)
	if err != nil {
		return nil, false, err
	}
	return data, true, nil
}

func (l *Library) ListRemove(ctx context.Context, h *Handle, index int) ([]byte, error) {
	if err := checkContextAndPin(ctx, h, "list_remove"); err != nil {
		return nil, err
	}
	defer h.unpin()
	if index < 0 {
		return nil, &baml_go.HandleError{Op: "list_remove", Code: rcErrIndexOutOfBounds, Message: fmt.Sprintf("negative index %d", index), Sentinel: baml_go.ErrIndexOutOfBounds}
	}
	ob := getOpBuf()
	defer putOpBuf(ob)
	rc := l.api.listRemove(h.id, uint64(index), ob)
	return l.finishOut("list_remove", rc, ob)
}

func (l *Library) ListSlice(ctx context.Context, h *Handle, start, end int) ([]byte, error) {
	if err := checkContextAndPin(ctx, h, "list_slice"); err != nil {
		return nil, err
	}
	defer h.unpin()
	if start < 0 || end < 0 {
		return nil, &baml_go.HandleError{Op: "list_slice", Code: rcErrIndexOutOfBounds, Message: fmt.Sprintf("negative slice bounds [%d:%d]", start, end), Sentinel: baml_go.ErrIndexOutOfBounds}
	}
	ob := getOpBuf()
	defer putOpBuf(ob)
	rc := l.api.listSlice(h.id, uint64(start), uint64(end), ob)
	return l.finishOut("list_slice", rc, ob)
}

func (l *Library) ListClear(ctx context.Context, h *Handle) error {
	if err := checkContextAndPin(ctx, h, "list_clear"); err != nil {
		return err
	}
	defer h.unpin()
	if rc := l.api.listClear(h.id); rc != rcOK {
		return l.handleError("list_clear", rc)
	}
	return nil
}

func (l *Library) MapLen(ctx context.Context, h *Handle) (int, error) {
	if err := checkContextAndPin(ctx, h, "map_len"); err != nil {
		return 0, err
	}
	defer h.unpin()
	ob := getOpBuf()
	defer putOpBuf(ob)
	if rc := l.api.mapLen(h.id, ob); rc != rcOK {
		return 0, l.handleError("map_len", rc)
	}
	return int(ob.outU64), nil
}

func (l *Library) MapHas(ctx context.Context, h *Handle, key []byte) (bool, error) {
	if err := checkContextAndPin(ctx, h, "map_has"); err != nil {
		return false, err
	}
	defer h.unpin()
	ob := getOpBuf()
	defer putOpBuf(ob)
	ob.inA = key
	if rc := l.api.mapHas(h.id, ob); rc != rcOK {
		return false, l.handleError("map_has", rc)
	}
	return ob.outU8 != 0, nil
}

func (l *Library) MapGet(ctx context.Context, h *Handle, key []byte) ([]byte, bool, error) {
	if err := checkContextAndPin(ctx, h, "map_get"); err != nil {
		return nil, false, err
	}
	defer h.unpin()
	ob := getOpBuf()
	defer putOpBuf(ob)
	ob.inA = key
	rc := l.api.mapGet(h.id, ob)
	if rc == rcOK && ob.outU8 == 0 {
		return nil, false, nil
	}
	data, err := l.finishOut("map_get", rc, ob)
	if err != nil {
		return nil, false, err
	}
	return data, ob.outU8 != 0, nil
}

func (l *Library) MapSet(ctx context.Context, h *Handle, key, val []byte) error {
	if err := checkContextAndPin(ctx, h, "map_set"); err != nil {
		return err
	}
	defer h.unpin()
	ob := getOpBuf()
	defer putOpBuf(ob)
	ob.inA = key
	ob.inB = val
	if rc := l.api.mapSet(h.id, ob); rc != rcOK {
		return l.handleError("map_set", rc)
	}
	return nil
}

func (l *Library) MapDelete(ctx context.Context, h *Handle, key []byte) ([]byte, bool, error) {
	if err := checkContextAndPin(ctx, h, "map_delete"); err != nil {
		return nil, false, err
	}
	defer h.unpin()
	ob := getOpBuf()
	defer putOpBuf(ob)
	ob.inA = key
	rc := l.api.mapDelete(h.id, ob)
	if rc == rcOK && ob.outU8 == 0 {
		return nil, false, nil
	}
	data, err := l.finishOut("map_delete", rc, ob)
	if err != nil {
		return nil, false, err
	}
	return data, ob.outU8 != 0, nil
}

func (l *Library) MapKeys(ctx context.Context, h *Handle) ([]byte, error) {
	if err := checkContextAndPin(ctx, h, "map_keys"); err != nil {
		return nil, err
	}
	defer h.unpin()
	ob := getOpBuf()
	defer putOpBuf(ob)
	rc := l.api.mapKeys(h.id, ob)
	return l.finishOut("map_keys", rc, ob)
}

func (l *Library) MapEntries(ctx context.Context, h *Handle) ([]byte, error) {
	if err := checkContextAndPin(ctx, h, "map_entries"); err != nil {
		return nil, err
	}
	defer h.unpin()
	ob := getOpBuf()
	defer putOpBuf(ob)
	rc := l.api.mapEntries(h.id, ob)
	return l.finishOut("map_entries", rc, ob)
}

func (l *Library) MapClear(ctx context.Context, h *Handle) error {
	if err := checkContextAndPin(ctx, h, "map_clear"); err != nil {
		return err
	}
	defer h.unpin()
	if rc := l.api.mapClear(h.id); rc != rcOK {
		return l.handleError("map_clear", rc)
	}
	return nil
}

func (l *Library) TupleLen(ctx context.Context, h *Handle) (int, error) {
	if err := checkContextAndPin(ctx, h, "tuple_len"); err != nil {
		return 0, err
	}
	defer h.unpin()
	ob := getOpBuf()
	defer putOpBuf(ob)
	if rc := l.api.tupleLen(h.id, ob); rc != rcOK {
		return 0, l.handleError("tuple_len", rc)
	}
	return int(ob.outU64), nil
}

func (l *Library) TupleGet(ctx context.Context, h *Handle, index int) ([]byte, error) {
	if err := checkContextAndPin(ctx, h, "tuple_get"); err != nil {
		return nil, err
	}
	defer h.unpin()
	if index < 0 {
		return nil, &baml_go.HandleError{Op: "tuple_get", Code: rcErrIndexOutOfBounds, Message: fmt.Sprintf("negative tuple index %d", index), Sentinel: baml_go.ErrIndexOutOfBounds}
	}
	ob := getOpBuf()
	defer putOpBuf(ob)
	rc := l.api.tupleGet(h.id, uint64(index), ob)
	return l.finishOut("tuple_get", rc, ob)
}

func (l *Library) HandleKind(ctx context.Context, h *Handle) (uint8, error) {
	if err := checkContextAndPin(ctx, h, "handle_kind"); err != nil {
		return 0, err
	}
	defer h.unpin()
	ob := getOpBuf()
	defer putOpBuf(ob)
	if rc := l.api.handleKind(h.id, ob); rc != rcOK {
		return 0, l.handleError("handle_kind", rc)
	}
	return ob.outU8, nil
}

func (l *Library) HandleTypeID(ctx context.Context, h *Handle) (uint32, error) {
	if err := checkContextAndPin(ctx, h, "handle_type_id"); err != nil {
		return 0, err
	}
	defer h.unpin()
	ob := getOpBuf()
	defer putOpBuf(ob)
	if rc := l.api.handleTypeID(h.id, ob); rc != rcOK {
		return 0, l.handleError("handle_type_id", rc)
	}
	return ob.outU32, nil
}

// HandleType fetches the raw Borsh-encoded RealizedTy bytes for handle h via
// baml_lib_handle_type using Option A1 staging.
func (l *Library) HandleType(ctx context.Context, h *Handle) ([]byte, error) {
	if err := checkContextAndPin(ctx, h, "handle_type"); err != nil {
		return nil, err
	}
	defer h.unpin()
	ob := getOpBuf()
	defer putOpBuf(ob)
	rc := l.api.handleType(h.id, ob)
	return l.finishOut("handle_type", rc, ob)
}

// handleTypeRaw fetches Borsh-encoded RealizedTy bytes for a raw handle id
// (used before adopting a wire REF_HANDLE or when querying a pinned handle).
func (l *Library) handleTypeRaw(rawID uint64) ([]byte, error) {
	if l == nil || rawID == 0 {
		return nil, staleError("handle_type")
	}
	ob := getOpBuf()
	defer putOpBuf(ob)
	rc := l.api.handleType(rawID, ob)
	return l.finishOut("handle_type", rc, ob)
}

// HandleIsType reports whether live handle h satisfies typeJSON via
// baml_lib_handle_is_type (including interface conformance).
func (l *Library) HandleIsType(ctx context.Context, h *Handle, typeJSON []byte) (bool, error) {
	if err := checkContextAndPin(ctx, h, "handle_is_type"); err != nil {
		return false, err
	}
	defer h.unpin()
	ob := getOpBuf()
	defer putOpBuf(ob)
	ob.inA = typeJSON
	if rc := l.api.handleIsType(h.id, ob); rc != rcOK {
		return false, l.handleError("handle_is_type", rc)
	}
	return ob.outU8 != 0, nil
}

// handleIsTypeRaw checks whether a raw (pinned or wire) handle id satisfies
// typeJSON via baml_lib_handle_is_type.
func (l *Library) handleIsTypeRaw(rawID uint64, typeJSON []byte) (bool, error) {
	if l == nil || rawID == 0 {
		return false, staleError("handle_is_type")
	}
	ob := getOpBuf()
	defer putOpBuf(ob)
	ob.inA = typeJSON
	if rc := l.api.handleIsType(rawID, ob); rc != rcOK {
		return false, l.handleError("handle_is_type", rc)
	}
	return ob.outU8 != 0, nil
}

// RealizedTypeBytes fetches the pre-encoded Borsh RealizedTy bytes for an
// interned realized_type_id via baml_lib_realized_type (lock-only on Rust side).
func (l *Library) RealizedTypeBytes(realizedTypeID uint32) ([]byte, error) {
	if l == nil {
		return nil, &baml_go.HandleError{Op: "realized_type", Code: rcErrNotInitialized, Sentinel: baml_go.ErrRuntimeShutdown}
	}
	ob := getOpBuf()
	defer putOpBuf(ob)
	rc := l.api.realizedType(realizedTypeID, ob)
	return l.finishOut("realized_type", rc, ob)
}

func (l *Library) Repr(ctx context.Context, h *Handle) (string, error) {
	if err := checkContextAndPin(ctx, h, "repr"); err != nil {
		return "", err
	}
	defer h.unpin()
	ob := getOpBuf()
	defer putOpBuf(ob)
	rc := l.api.repr(h.id, ob)
	data, err := l.finishOut("repr", rc, ob)
	if err != nil {
		return "", err
	}
	return string(data), nil
}

// WeakHandle owns a weak handle issued by baml_lib_handle_downgrade. It does
// not keep the target BAML object alive across GC.
type WeakHandle struct {
	id       uint64
	lib      *Library
	pins     atomic.Int64
	released atomic.Bool
	freed    atomic.Bool
}

func (w *WeakHandle) pin() bool {
	if w == nil {
		return false
	}
	w.pins.Add(1)
	if w.released.Load() {
		w.unpin()
		return false
	}
	return true
}

func (w *WeakHandle) unpin() {
	if w.pins.Add(-1) == 0 && w.released.Load() {
		w.free()
	}
}

func (w *WeakHandle) free() {
	if w.freed.Swap(true) {
		return
	}
	runtime.SetFinalizer(w, nil)
	w.lib.api.handleWeakRelease(w.id)
}

func (l *Library) Downgrade(ctx context.Context, h *Handle) (*WeakHandle, error) {
	if err := checkContextAndPin(ctx, h, "handle_downgrade"); err != nil {
		return nil, err
	}
	defer h.unpin()
	ob := getOpBuf()
	defer putOpBuf(ob)
	if rc := l.api.handleDowngrade(h.id, ob); rc != rcOK {
		return nil, l.handleError("handle_downgrade", rc)
	}
	w := &WeakHandle{id: ob.outU64, lib: l}
	runtime.SetFinalizer(w, func(w *WeakHandle) { w.Release() })
	return w, nil
}

// Upgrade attempts to promote w to a strong *Handle. Returns (nil, false, nil)
// when the target BAML object has been garbage-collected (BAML_LIB_EMPTY).
func (w *WeakHandle) Upgrade(ctx context.Context) (*Handle, bool, error) {
	if ctx == nil {
		return nil, false, errors.New("BAML handle_upgrade: nil context")
	}
	if err := ctx.Err(); err != nil {
		return nil, false, err
	}
	if !w.pin() {
		return nil, false, staleError("handle_upgrade")
	}
	defer w.unpin()
	ob := getOpBuf()
	defer putOpBuf(ob)
	rc := w.lib.api.handleUpgrade(w.id, ob)
	runtime.KeepAlive(w)
	if rc == rcEmpty {
		return nil, false, nil
	}
	if rc != rcOK {
		return nil, false, w.lib.handleError("handle_upgrade", rc)
	}
	return w.lib.newHandle(ob.outU64), true, nil
}

// Release frees the weak handle immediately (idempotent); an in-flight Upgrade
// keeps the slot pinned until it returns.
func (w *WeakHandle) Release() {
	if w == nil || w.released.Swap(true) {
		return
	}
	if w.pins.Load() == 0 {
		w.free()
	}
}

// FutureCancel cancels a live FutureRef handle.
func (l *Library) FutureCancel(ctx context.Context, h *Handle) (bool, error) {
	if err := checkContextAndPin(ctx, h, "future_cancel"); err != nil {
		return false, err
	}
	defer h.unpin()
	ob := getOpBuf()
	defer putOpBuf(ob)
	if rc := l.api.futureCancel(h.id, ob); rc != rcOK {
		return false, l.handleError("future_cancel", rc)
	}
	return ob.outU8 != 0, nil
}

// FutureAwait awaits a live FutureRef handle asynchronously through the
// library's event pump with full ctx.Done() cancellation support.
// The returned `doneRead` closure must be deferred by the caller AFTER decoding
// any `HostValue` tokens in the returned bytes.
func (l *Library) FutureAwait(ctx context.Context, h *Handle, p *Program, timeoutMs uint64) (uint32, []byte, func(), error) {
	noop := func() {}
	if err := checkContextAndPin(ctx, h, "future_await"); err != nil {
		return 0, nil, noop, err
	}
	defer h.unpin()
	if err := l.startPump(); err != nil {
		return 0, nil, noop, err
	}
	l.mu.Lock()
	dead := l.pumpDead
	l.mu.Unlock()
	if dead != nil {
		return 0, nil, noop, dead
	}
	ob := getOpBuf()
	ch := make(chan event, 1)
	wt := &waiter{
		ch:  ch,
		ctx: ctx,
		discard: func(status uint32, data []byte) {
			if p != nil {
				p.discardResult(status, data)
			}
		},
	}
	l.mu.Lock()
	rc := l.api.futureAwait(h.id, 0, timeoutMs, ob)
	callID := ob.outU64
	putOpBuf(ob)
	if rc != rcOK {
		l.mu.Unlock()
		return 0, nil, noop, l.handleError("future_await", rc)
	}
	if l.pumpDead != nil {
		dead := l.pumpDead
		l.mu.Unlock()
		l.api.cancel(callID)
		return 0, nil, noop, dead
	}
	ev, arrived := l.early[callID]
	if arrived {
		delete(l.early, callID)
	} else {
		l.waiters[callID] = wt
	}
	l.mu.Unlock()
	finishEv := func(ev event) (uint32, []byte, func(), error) {
		end := noop
		if ev.reading {
			read := ev.read
			end = func() { l.hv.endRead(read) }
		}
		return ev.status, ev.data, end, ev.err
	}
	if arrived {
		return finishEv(ev)
	}
	done := ctx.Done()
	if done == nil {
		return finishEv(<-ch)
	}
	select {
	case ev = <-ch:
		return finishEv(ev)
	case <-done:
		l.mu.Lock()
		w, registered := l.waiters[callID]
		if registered {
			w.detached = true
		}
		l.mu.Unlock()
		if !registered {
			// The event pump already removed the waiter and delivered into ch:
			// drain it, release any returned handles, and close its HostValue read epoch.
			ev = <-ch
			if ev.err == nil && wt.discard != nil {
				wt.discard(ev.status, ev.data)
			}
			if ev.reading {
				l.hv.endRead(ev.read)
			}
		} else {
			l.api.cancel(callID)
		}
		return 0, nil, noop, ctx.Err()
	}
}
