package bamllib

import (
	"context"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"reflect"
	"runtime"
	"strings"
	"sync"
	"time"

	baml_go "github.com/boundaryml/baml-go"
)

// Manifest is what a generated package knows about the program it was
// generated from. Function ids and type ids are positions in the library's
// description, stable for one build only, so the generated code names
// functions and types and looks the ids up when the library loads.
type Manifest struct {
	// DefaultLibrary is the file name (without lib prefix or extension) the
	// library is looked for next to the executable.
	DefaultLibrary string
	// DefaultLibraryDir is an optional fallback directory (typically the
	// generated SDK's directory) searched when the library is not found next
	// to the running executable.
	DefaultLibraryDir string
	Functions         []FuncSpec
	Types             []TypeSpec
	// NewError builds the Go error for a thrown or panicking BAML value
	// (kind is "error" or "panic"), so it is the same error the package's
	// other back end returns. payload is the raw Format v7 slot bytes and
	// held the host values/handles it carries: a callback that returns the
	// error forwards it unchanged.
	NewError func(kind, className, message string, value any, payload []byte, held any) error
	// Classify tells a callback's error apart (see Failure).
	Classify func(err error) Failure
	// HostValue wraps a value Go sent as a host value in the Go type
	// generated code and errors expose (baml_go.HostValue).
	HostValue func(value any) any
}

// FuncSpec names one function as `describe` lists it, with the canonical
// key (canonicalKey) of each parameter's type and of the result's, and the
// type indices its values reach.
type FuncSpec struct {
	Name string
	// Owner is the class of a method (its describe name): `describe` lists
	// a method as `Class.method` with the class's id in method_of.
	Owner string
	// Interface is set for a method of an `implements` block: the
	// interface with its arguments (implementsKey). Such a method is found
	// by its class, name and interface.
	Interface string
	Params    []string
	Returns   string
	Types     []int
	// ParamNames and Defaulted name each parameter and say whether it has a
	// default: arguments go by position, so a library whose parameters were
	// reordered (or lost a default) must be refused, not called.
	ParamNames []string
	Defaulted  []bool
}

// TypeSpec names one class (with its field names in declaration order and
// the canonical key of each field's type), one enum (with its variants), or
// one interface (with its field names and types).
type TypeSpec struct {
	Name       string
	Enum       bool
	Opaque     bool // an opaque class: crosses as a handle
	Interface  bool // a BAML interface: crosses as a live handle
	Fields     []string
	FieldTypes []string
	Variants   []string
}

// DescribeFormat is the version of `describe` (and of the flat Format v7 wire
// protocol) this runtime reads. A library that reports another one is refused.
const DescribeFormat = 7

// Program is a generated package's view of its library: the manifest, the
// loaded library, and the ids resolved from its description.
type Program struct {
	m Manifest

	mu             sync.Mutex
	loaded         bool
	path           string
	cfg            Config
	lib            *Library
	err            error
	funcs          []funcSlot
	typeIDs        []uint32                          // type index → library type id
	typeErrs       []error                           // type index → manifest layout/existence mismatch error
	decoders       map[uint32]func(*Reader, int) any // library type id → decoder of a generated enum/class
	encoders       map[uint32]int                    // library type id → type index
	refDecoders    map[uint32]func(*Handle) any      // library type id → Bridge3 *FooRef constructor
	thrownWrappers map[uint32]func(error, any) error // library type id → *baml_go.ThrownError[*FooRef] wrapper

	pendingDecoders    map[int]func(*Reader, int) any // type index → decoder, until load
	pendingRefDecoders map[int]refDecoderEntry
	// instances holds generic functions' instances (see InstanceOf).
	instances sync.Map
	// realizedTypes caches decoded canonical *RealizedTy by realized_type_id (uint32).
	realizedTypes sync.Map
	// isTypeCache caches baml_lib_handle_is_type answers by (rtid, typeJSON).
	isTypeCache sync.Map
	anyEncoders map[reflect.Type]func(*Writer, any, int)
}

type refDecoderEntry struct {
	decode     func(*Handle) any
	wrapThrown func(error, any) error
}

type funcSlot struct {
	id      uint32
	mayWait bool
	err     error
}

// NewProgram wraps a manifest. Nothing is loaded until the first call or Load.
func NewProgram(m Manifest) *Program {
	return &Program{m: m}
}

// RegisterDecoder tells the program how to build the generated Go value of
// type index t from a Format v7 flat slot (used for enums and snapshot/dynamic
// value decoding). Called from generated init code.
func (p *Program) RegisterDecoder(t int, decode func(*Reader, int) any) {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.pendingDecoders == nil {
		p.pendingDecoders = map[int]func(*Reader, int) any{}
	}
	p.pendingDecoders[t] = decode
}

// RegisterRefDecoder registers the Bridge3 *FooRef wrapper and typed
// *baml_go.ThrownError[*FooRef] constructor for class type slot t.
func (p *Program) RegisterRefDecoder(t int, decode func(*Handle) any, wrapThrown func(error, any) error) {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.pendingRefDecoders == nil {
		p.pendingRefDecoders = map[int]refDecoderEntry{}
	}
	p.pendingRefDecoders[t] = refDecoderEntry{decode: decode, wrapThrown: wrapThrown}
}

// Ensure loads the library if it has not been loaded yet.
func (p *Program) Ensure() error {
	if p.ready() {
		return nil
	}
	return p.ensure()
}

// AbiInfo returns the loaded library's ABI format, handle capability,
// interface digest, and capability list.
func (p *Program) AbiInfo() (baml_go.AbiInfo, error) {
	if err := p.Ensure(); err != nil {
		return baml_go.AbiInfo{}, err
	}
	return p.lib.AbiInfo(), nil
}

// SetConfig sets how the library is started. Call it before the first call.
func (p *Program) SetConfig(cfg Config) {
	p.mu.Lock()
	defer p.mu.Unlock()
	p.cfg = cfg
}

// Load loads the library at path. Without it, the first call loads the file
// named by $BAML_LIBRARY, or else lib<DefaultLibrary>.<so|dylib|dll> next to
// the executable. A library that fails to open leaves the program unloaded,
// so Load can be retried.
func (p *Program) Load(path string) error {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.loaded {
		if p.path == path {
			return p.err
		}
		return fmt.Errorf("a BAML library is already loaded (%s)", p.path)
	}
	return p.load(path)
}

// DefaultPath is where the library is looked for when Load is not called.
func (p *Program) DefaultPath() string {
	if env := os.Getenv("BAML_LIBRARY"); env != "" {
		return env
	}
	ext := ".so"
	switch runtime.GOOS {
	case "darwin":
		ext = ".dylib"
	case "windows":
		ext = ".dll"
	}
	name := "lib" + p.m.DefaultLibrary + ext
	exePath := name
	if exe, err := os.Executable(); err == nil {
		exePath = filepath.Join(filepath.Dir(exe), name)
		if _, err := os.Stat(exePath); err == nil {
			return exePath
		}
	}
	if p.m.DefaultLibraryDir != "" {
		pkgPath := filepath.Join(p.m.DefaultLibraryDir, name)
		if _, err := os.Stat(pkgPath); err == nil {
			return pkgPath
		}
	}
	return exePath
}

func (p *Program) ensure() error {
	p.mu.Lock()
	defer p.mu.Unlock()
	if !p.loaded {
		if err := p.load(p.DefaultPath()); err != nil {
			return err
		}
	}
	return p.err
}

// Library is the loaded library (nil before the first call or Load).
func (p *Program) Library() *Library {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.lib
}

func (p *Program) load(path string) error {
	if os.Getenv("BAML_LIBRARY_ASYNC_ONLY") == "1" {
		p.cfg.AsyncOnly = true
	}
	lib, err := Open(path, p.cfg)
	if err != nil {
		return err
	}
	p.loaded = true
	p.path = path
	p.lib = lib
	p.realizedTypes = sync.Map{}
	p.isTypeCache = sync.Map{}
	lib.mu.Lock()
	lib.progs = append(lib.progs, p)
	lib.mu.Unlock()
	_ = lib.startPump()
	d := &lib.desc
	if d.Format != DescribeFormat {
		p.err = fmt.Errorf("BAML library %s has describe format %d; this runtime reads format %d (update baml-go or repack the library)", path, d.Format, DescribeFormat)
		return p.err
	}
	p.funcs = make([]funcSlot, len(p.m.Functions))
	for i, spec := range p.m.Functions {
		p.funcs[i] = p.checkFunc(spec)
	}
	p.typeIDs = make([]uint32, len(p.m.Types))
	p.typeErrs = make([]error, len(p.m.Types))
	p.encoders = map[uint32]int{}
	typeErr := p.typeErrs
	for i, spec := range p.m.Types {
		p.typeIDs[i] = ^uint32(0)
		t, ok := d.typeByName(spec.Name)
		if !ok {
			typeErr[i] = mismatch("type %s is not in the library", spec.Name)
			continue
		}
		p.typeIDs[i] = t.ID
		typeErr[i] = p.checkType(spec, t)
		if typeErr[i] == nil {
			p.encoders[t.ID] = i
		}
	}
	// A mismatched type fails only the functions whose values reach it.
	for i, spec := range p.m.Functions {
		if p.funcs[i].err != nil {
			continue
		}
		for _, t := range spec.Types {
			if t < len(typeErr) && typeErr[t] != nil {
				p.funcs[i].err = typeErr[t]
				break
			}
		}
	}
	p.decoders = map[uint32]func(*Reader, int) any{}
	for t, decode := range p.pendingDecoders {
		if t < len(p.typeIDs) && typeErr[t] == nil {
			p.decoders[p.typeIDs[t]] = decode
		}
	}
	p.refDecoders = map[uint32]func(*Handle) any{}
	p.thrownWrappers = map[uint32]func(error, any) error{}
	for t, entry := range p.pendingRefDecoders {
		if t < len(p.typeIDs) && typeErr[t] == nil {
			tid := p.typeIDs[t]
			if entry.decode != nil {
				p.refDecoders[tid] = entry.decode
			}
			if entry.wrapThrown != nil {
				p.thrownWrappers[tid] = entry.wrapThrown
			}
		}
	}
	return nil
}

func (p *Program) checkFunc(spec FuncSpec) funcSlot {
	var f *FuncDesc
	ok := false
	if spec.Interface != "" {
		f, ok = p.lib.desc.implMethod(p, spec.Owner, spec.Name[strings.LastIndexByte(spec.Name, '.')+1:], spec.Interface)
	} else if spec.Owner != "" {
		f, ok = p.lib.desc.methodByName(spec.Owner, spec.Name[strings.LastIndexByte(spec.Name, '.')+1:])
	} else {
		f, ok = p.lib.desc.funcByName(spec.Name)
	}
	if !ok {
		if otherPackage(spec.Name) {
			return funcSlot{err: fmt.Errorf("%s is not available natively: this BAML library does not export it (a library exports the project's functions and baml.spawn.CancelToken; BAML_BOUNDARY_EXPORT_PACKAGES at pack time exports more)", spec.Name)}
		}
		return funcSlot{err: mismatch("function %s is not in the library", spec.Name)}
	}
	if len(f.Params) != len(spec.Params) {
		return funcSlot{err: mismatch("function %s takes %d parameters in the library, %d here", spec.Name, len(f.Params), len(spec.Params))}
	}
	for i, want := range spec.Params {
		if i < len(spec.ParamNames) && f.Params[i].Name != spec.ParamNames[i] {
			return funcSlot{err: mismatch("parameter %d of %s is %s in the library, %s here", i+1, spec.Name, f.Params[i].Name, spec.ParamNames[i])}
		}
		if i < len(spec.Defaulted) && f.Params[i].HasDefault != spec.Defaulted[i] {
			return funcSlot{err: mismatch("parameter %s of %s has a default in one of the library and the package, not the other", f.Params[i].Name, spec.Name)}
		}
		if got := f.Params[i].Type.canonicalKey(p); got != want {
			return funcSlot{err: mismatch("parameter %s of %s is %s in the library, %s here", f.Params[i].Name, spec.Name, got, want)}
		}
	}
	if got := f.Returns.canonicalKey(p); got != spec.Returns {
		return funcSlot{err: mismatch("%s returns %s in the library, %s here", spec.Name, got, spec.Returns)}
	}
	return funcSlot{id: f.ID, mayWait: f.MayWait}
}

func (p *Program) checkType(spec TypeSpec, t *TypeDesc) error {
	if spec.Opaque {
		if t.Kind != "opaque" {
			return mismatch("%s is a %s in the library, an opaque class here", spec.Name, t.Kind)
		}
		return nil
	}
	if spec.Enum {
		if t.Kind != "enum" || strings.Join(t.Variants, ",") != strings.Join(spec.Variants, ",") {
			return mismatch("enum %s has variants %v in the library, %v here", spec.Name, t.Variants, spec.Variants)
		}
		return nil
	}
	if spec.Interface {
		if t.Kind != "interface" {
			return mismatch("%s is a %s in the library, an interface here", spec.Name, t.Kind)
		}
		names := make([]string, len(t.Fields))
		for j, f := range t.Fields {
			names[j] = f.Name
		}
		if strings.Join(names, ",") != strings.Join(spec.Fields, ",") {
			return mismatch("interface %s has fields %v in the library, %v here", spec.Name, names, spec.Fields)
		}
		for j, want := range spec.FieldTypes {
			if got := t.Fields[j].Type.canonicalKey(p); got != want {
				return mismatch("field %s of %s is %s in the library, %s here", t.Fields[j].Name, spec.Name, got, want)
			}
		}
		return nil
	}
	if t.Kind != "class" {
		return mismatch("%s is a %s in the library, a class here", spec.Name, t.Kind)
	}
	names := make([]string, len(t.Fields))
	for j, f := range t.Fields {
		names[j] = f.Name
	}
	if strings.Join(names, ",") != strings.Join(spec.Fields, ",") {
		return mismatch("class %s has fields %v in the library, %v here", spec.Name, names, spec.Fields)
	}
	for j, want := range spec.FieldTypes {
		if got := t.Fields[j].Type.canonicalKey(p); got != want {
			return mismatch("field %s of %s is %s in the library, %s here", t.Fields[j].Name, spec.Name, got, want)
		}
	}
	return nil
}

// discardResult releases any handle carried by an abandoned Format v7 call result
// (every returned/thrown/panicked payload is one flat slot).
func (p *Program) discardResult(status uint32, data []byte) {
	if status != StatusReturned && status != StatusThrew && status != StatusPanicked {
		return
	}
	r := Reader{B: data, prog: p, discard: true}
	r.SkipSlot()
}

// TypeID is the library's id of type index t.
func (p *Program) TypeID(t int) uint32 { return p.typeIDs[t] }

// checkTypeSlot validates that type slot resolved in the loaded library and
// passed manifest layout checking before performing positional class operations.
func (p *Program) checkTypeSlot(slot int) error {
	if p == nil {
		return errors.New("BAML program is nil")
	}
	if slot < 0 || slot >= len(p.typeIDs) {
		return fmt.Errorf("BAML type slot %d out of range", slot)
	}
	if slot < len(p.typeErrs) && p.typeErrs[slot] != nil {
		return p.typeErrs[slot]
	}
	if p.typeIDs[slot] == ^uint32(0) {
		name := "?"
		if slot < len(p.m.Types) {
			name = p.m.Types[slot].Name
		}
		return mismatch("type %s is not in the library", name)
	}
	return nil
}

// ResolveRealizedType resolves a handle's canonical *RealizedTy using the
// session-scoped cache keyed by realized_type_id. On cache miss it calls
// baml_lib_realized_type(rtid) (falling back to baml_lib_handle_type(hid) if
// needed), decodes the Borsh RealizedTy bytes, canonicalizes, and caches the result.
func (p *Program) ResolveRealizedType(hid uint64, rtid uint32) (*RealizedTy, error) {
	if p == nil {
		return nil, errors.New("BAML program is nil")
	}
	if rtid != ^uint32(0) {
		if v, ok := p.realizedTypes.Load(rtid); ok {
			return v.(*RealizedTy), nil
		}
	}
	if !p.ready() {
		if err := p.ensure(); err != nil {
			return nil, err
		}
	}
	var raw []byte
	var err error
	if rtid != ^uint32(0) {
		raw, err = p.lib.RealizedTypeBytes(rtid)
	}
	if (err != nil || len(raw) == 0) && hid != 0 {
		raw, err = p.lib.handleTypeRaw(hid)
	}
	if err != nil {
		return nil, err
	}
	rt, err := DecodeRealizedTy(raw)
	if err != nil {
		return nil, err
	}
	rt = rt.Canonicalize()
	if rtid != ^uint32(0) {
		p.realizedTypes.Store(rtid, rt)
	}
	return rt, nil
}

// NominalHead returns the WireHead for manifest type slot t.
func (p *Program) NominalHead(slot int) WireHead {
	if p == nil || slot < 0 || slot >= len(p.typeIDs) {
		return WireHead{}
	}
	tid := p.typeIDs[slot]
	if tid == ^uint32(0) {
		return WireHead{}
	}
	qn := ""
	if p.lib != nil && int(tid) < len(p.lib.desc.Types) {
		qn = p.lib.desc.Types[tid].QualifiedName
	}
	return WireHead{DescribeTypeID: &tid, QualifiedName: qn}
}

// ClassHeadByName looks up the WireHead for a type by its qualified name.
func (p *Program) ClassHeadByName(qn string) WireHead {
	if p != nil && p.lib != nil {
		if t, ok := p.lib.desc.typeByName(qn); ok && t != nil {
			tid := t.ID
			return WireHead{DescribeTypeID: &tid, QualifiedName: t.QualifiedName}
		}
	}
	return WireHead{QualifiedName: qn}
}

type isTypeCacheKey struct {
	rtid     uint32
	typeJSON string
}

// HandleIsType checks whether raw handle hid (with optional realized_type_id
// rtid, or ^uint32(0) if unknown) satisfies typeJSON (including interface
// conformance), caching answers by (rtid, typeJSON) per loaded program.
func (p *Program) HandleIsType(hid uint64, rtid uint32, typeJSON []byte) (bool, error) {
	if p == nil {
		return false, errors.New("BAML program is nil")
	}
	var key isTypeCacheKey
	if rtid != ^uint32(0) {
		key = isTypeCacheKey{rtid: rtid, typeJSON: string(typeJSON)}
		if v, ok := p.isTypeCache.Load(key); ok {
			return v.(bool), nil
		}
	}
	if !p.ready() {
		if err := p.ensure(); err != nil {
			return false, err
		}
	}
	matched, err := p.lib.handleIsTypeRaw(hid, typeJSON)
	if err != nil {
		return false, err
	}
	if rtid != ^uint32(0) {
		p.isTypeCache.Store(key, matched)
	}
	return matched, nil
}

// InterfaceRealizedTy returns the canonical *RealizedTy for interface slot with args.
func (p *Program) InterfaceRealizedTy(slot int, args ...*RealizedTy) (*RealizedTy, error) {
	if p == nil {
		return nil, errors.New("BAML program is nil")
	}
	if !p.ready() {
		if err := p.ensure(); err != nil {
			return nil, err
		}
	}
	if slot < 0 || slot >= len(p.typeIDs) || p.typeIDs[slot] == ^uint32(0) {
		name := "?"
		if slot >= 0 && slot < len(p.m.Types) {
			name = p.m.Types[slot].Name
		}
		return nil, fmt.Errorf("type %s is not in the BAML library", name)
	}
	return RTInterface(p.NominalHead(slot), args, nil), nil
}

// ClassRealizedTy returns the canonical *RealizedTy for class slot with args.
func (p *Program) ClassRealizedTy(slot int, args ...*RealizedTy) (*RealizedTy, error) {
	if p == nil {
		return nil, errors.New("BAML program is nil")
	}
	if !p.ready() {
		if err := p.ensure(); err != nil {
			return nil, err
		}
	}
	if slot < 0 || slot >= len(p.typeIDs) || p.typeIDs[slot] == ^uint32(0) {
		name := "?"
		if slot >= 0 && slot < len(p.m.Types) {
			name = p.m.Types[slot].Name
		}
		return nil, fmt.Errorf("type %s is not in the BAML library", name)
	}
	return RTClass(p.NominalHead(slot), args...).Canonicalize(), nil
}

// EnumRealizedTy returns the canonical *RealizedTy for enum slot.
func (p *Program) EnumRealizedTy(slot int) (*RealizedTy, error) {
	if p == nil {
		return nil, errors.New("BAML program is nil")
	}
	if !p.ready() {
		if err := p.ensure(); err != nil {
			return nil, err
		}
	}
	if slot < 0 || slot >= len(p.typeIDs) || p.typeIDs[slot] == ^uint32(0) {
		name := "?"
		if slot >= 0 && slot < len(p.m.Types) {
			name = p.m.Types[slot].Name
		}
		return nil, fmt.Errorf("type %s is not in the BAML library", name)
	}
	return RTEnum(p.NominalHead(slot)), nil
}

// Call is one call in progress. Generated code gets it from Begin (or
// BeginValue), writes `u32 argCount + argCount flat slots` into Writer,
// calls Run, reads the single flat result slot from Reader, and calls End.
type Call struct {
	callBuf
	p              *Program
	kind           uint32
	target         uint64
	mayWait        bool
	timeoutMs      uint64
	ctx            context.Context
	cancel         context.CancelFunc
	value          *Handle     // the function value a BeginValue call calls
	returnType     *TypeNode   // instantiated return type when WithTypeArg overrides are active
	returnSlots    []*TypeNode // instantiated tuple return slots when WithTypeArg overrides are active
	optionDeadline bool
	options        bool
}

var callPool = sync.Pool{New: func() any { return newCall() }}

//go:noinline
func newCall() *Call {
	c := new(Call)
	c.args.B = make([]byte, 0, 256)
	c.out = make([]byte, initialOut)
	c.wt.ch = make(chan event, 1)
	return c
}

// Begin starts a Format v7 call of function index fn.
func (p *Program) Begin(ctx context.Context, fn int, timeout time.Duration, cancel ...any) (*Call, error) {
	if ctx == nil {
		return nil, errors.New("BAML call: nil context")
	}
	if fn >= 0 && fn < len(p.m.Functions) {
		if name := p.m.Functions[fn].Name; name == "baml.spawn.CancelToken.cancel" || name == "baml.spawn.CancelToken.is_cancelled" {
			ctx = context.WithoutCancel(ctx)
		}
	}
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	if !p.ready() {
		if err := p.ensure(); err != nil {
			return nil, err
		}
	}
	slot := &p.funcs[fn]
	if slot.err != nil {
		return nil, slot.err
	}
	c := p.newCall(ctx, timeout)
	c.kind, c.target, c.mayWait = targetExport, uint64(slot.id), slot.mayWait
	c.discard = p.discardResult
	if err := c.cancelTokens(cancel); err != nil {
		c.Abort()
		return nil, err
	}
	return c, nil
}

// BeginValue starts a Format v7 call of a BAML function value handle.
func (p *Program) BeginValue(ctx context.Context, h *Handle, timeout time.Duration, cancel ...any) (*Call, error) {
	if ctx == nil {
		return nil, errors.New("BAML call: nil context")
	}
	if err := ctx.Err(); err != nil {
		return nil, err
	}
	if h == nil || !h.pin() {
		return nil, errors.New("call BAML function: invalid or released function handle")
	}
	c := p.newCall(ctx, timeout)
	c.kind, c.target, c.mayWait = targetCallable, h.id, true
	c.discard = p.discardResult
	c.value = h
	if err := c.cancelTokens(cancel); err != nil {
		c.Abort()
		return nil, err
	}
	return c, nil
}

func (c *Call) cancelTokens(cancel []any) error {
	if len(cancel) == 0 {
		return nil
	}
	if !c.p.lib.desc.has("call_options") {
		return errors.New("this BAML library cannot take cancel tokens with a call (its describe has no call_options capability): repack it with a newer baml-cli")
	}
	w := &c.args
	w.U32(optionCancel)
	w.U32(uint32(len(cancel)))
	for _, owner := range cancel {
		h, ok := owner.(*Handle)
		if !ok {
			return fmt.Errorf("a cancel token must be a baml.spawn.CancelToken this BAML library made, got %T", owner)
		}
		w.Handle(h)
		if err := w.err; err != nil {
			return fmt.Errorf("cancel token: %w", err)
		}
	}
	c.options = true
	return nil
}

func (p *Program) newCall(ctx context.Context, timeout time.Duration) *Call {
	c := callPool.Get().(*Call)
	c.p = p
	c.args.ctx = ctx
	c.args.lib = p.lib
	c.args.prog = p
	c.ctx = ctx
	c.timeoutMs = 0
	c.optionDeadline = false
	ms := func(left time.Duration) uint64 {
		m := (left + time.Millisecond - 1) / time.Millisecond
		if m < 1 {
			m = 1
		}
		return uint64(m)
	}
	if deadline, ok := ctx.Deadline(); ok {
		c.timeoutMs = ms(time.Until(deadline))
	}
	if timeout > 0 {
		if o := ms(timeout); c.timeoutMs == 0 || o < c.timeoutMs {
			c.timeoutMs = o
			c.optionDeadline = true
		}
	}
	return c
}

func (p *Program) ready() bool {
	p.mu.Lock()
	ok := p.loaded && p.err == nil
	p.mu.Unlock()
	return ok
}

// panicBytes encodes a Format v7 SlotPanicRecord for className and message.
func (p *Program) panicBytes(className, message string) []byte {
	w := Writer{lib: p.lib, prog: p}
	w.PanicReply(p, className, message)
	return append([]byte(nil), w.B...)
}

// Abort discards a call before Run, rolling back any callbacks, host values,
// or handles already encoded and returning the call to the pool.
func (c *Call) Abort() {
	c.args.rollback()
	c.release()
}

// Writer is where the flat Format v7 arguments go (`u32 count + count slots`).
func (c *Call) Writer() *Writer { return &c.args }

// Run sends the call and waits for it. On success it returns the reader of
// the single flat result slot; otherwise the call is over (no End).
func (c *Call) Run() (*Reader, error) {
	if err := c.args.err; err != nil {
		newError := c.p.m.NewError
		c.args.rollback()
		c.release()
		var mismatch *MismatchError
		if errors.As(err, &mismatch) && newError != nil {
			message := err.Error()
			return nil, newError("error", "baml.errors.TypeMismatch", message, map[string]any{"message": message}, nil, nil)
		}
		return nil, err
	}
	if err := c.ctx.Err(); err != nil {
		c.args.rollback()
		c.release()
		return nil, err
	}
	lib := c.p.lib
	kind := c.kind
	if c.options {
		kind |= targetOptions
	}
	status, data, err := lib.call(c.ctx, kind, c.target, c.mayWait, c.timeoutMs, &c.callBuf)
	if err != nil {
		c.release()
		return nil, err
	}
	if status == StatusReturned {
		c.reader = Reader{
			B:             data,
			ctx:           c.ctx,
			prog:          c.p,
			expectedType:  c.returnType,
			expectedSlots: c.returnSlots,
		}
		c.reader.trackWireHandles(1)
		return &c.reader, nil
	}
	tokenCancelled := status == StatusCancelled && c.options && c.ctx.Err() == nil
	if (tokenCancelled || status == StatusTimedOut && c.optionDeadline) && c.p.m.NewError != nil {
		err = c.p.m.NewError("panic", "baml.panics.Cancelled", "operation cancelled", map[string]any{"message": "operation cancelled"}, c.p.panicBytes("baml.panics.Cancelled", "operation cancelled"), nil)
		c.release()
		return nil, err
	}
	err = c.p.statusError(c.ctx, status, data)
	c.release()
	return nil, err
}

// End checks the result was read completely and gives the buffers back.
func (c *Call) End() error {
	err := c.reader.Done()
	c.release()
	return err
}

func (c *Call) release() {
	if c.reading {
		c.p.lib.hv.endRead(c.read)
		c.reading = false
	}
	if c.value != nil {
		c.value.unpin()
		c.value = nil
	}
	c.args.reset()
	c.reply.reset()
	c.reader.releaseUnclaimedWireHandles()
	c.reader = Reader{}
	c.discard = nil
	c.returnType = nil
	c.returnSlots = nil
	c.options = false
	if c.cancel != nil {
		c.cancel()
		c.cancel = nil
	}
	c.p, c.ctx = nil, nil
	if cap(c.out) > 1<<20 {
		c.out = make([]byte, initialOut)
	}
	if cap(c.args.B) > 1<<20 {
		c.args.B = make([]byte, 0, 256)
	}
	callPool.Put(c)
}

func otherPackage(name string) bool {
	for _, prefix := range []string{"baml.", "sys.", "ai.", "trace.", "reflect.", "openai.", "anthropic.", "vercel.", "google.", "aws."} {
		if strings.HasPrefix(name, prefix) {
			return true
		}
	}
	return false
}
