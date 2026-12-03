package bamllib

import (
	"context"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"reflect"
	"runtime"
	"strconv"
	"strings"
	"sync"
	"time"
)

// Manifest is what a generated package knows about the program it was
// generated from. Function ids and type ids are positions in the library's
// description, stable for one build only, so the generated code names
// functions and types and looks the ids up when the library loads.
type Manifest struct {
	// DefaultLibrary is the file name (without lib prefix or extension) the
	// library is looked for next to the executable.
	DefaultLibrary string
	Functions      []FuncSpec
	Types          []TypeSpec
	Sites          []SiteSpec
	// NewError builds the Go error for a thrown or panicking BAML value
	// (kind is "error" or "panic"), so it is the same error the package's
	// other back end returns.
	NewError func(kind, className, message string, value any) error
}

// FuncSpec names one function as `describe` lists it.
type FuncSpec struct {
	Name   string
	Params int
}

// TypeSpec names one class (with its field names in declaration order) or
// one enum (with its variants).
type TypeSpec struct {
	Name     string
	Enum     bool
	Fields   []string
	Variants []string
}

// SiteSpec is one place where the library writes a union (or a value the
// generated code decodes from the description, Members == nil). The site is
// found from its root (a function's result, or a class field) by Path, a
// list of steps: "o" (the inside of an optional), "l" (list element), "k" /
// "v" (map key / value), "t<i>" (tuple item i), "m<i>" (member i, in the
// generated order, of the union site Parent).
type SiteSpec struct {
	Func   int // function index whose result holds the site, or -1
	Type   int // type index whose field holds the site, when Func is -1
	Field  int
	Parent int // site the path starts from, or -1
	Path   []string
	// Members are the keys of the union's members in the order the
	// generated code numbers its arms (see TypeNode.key). nil: the site is
	// decoded from the description (Reader.Dynamic).
	Members []string
}

// Program is a generated package's view of its library: the manifest, the
// loaded library, and the ids and union orders resolved from its description.
type Program struct {
	m Manifest

	mu       sync.Mutex
	loaded   bool
	path     string
	cfg      Config
	lib      *Library
	err      error
	funcs    []funcSlot
	typeIDs  []uint32 // type index → library type id
	sites    []site
	decoders map[uint32]func(*Reader, int) any // library type id → decoder of a generated type
	encoders map[uint32]int                    // library type id → type index

	pendingDecoders map[int]func(*Reader, int) any // type index → decoder, until load
	anyEncoders     map[reflect.Type]func(*Writer, any, int)
}

type funcSlot struct {
	id      uint32
	mayWait bool
	err     error
}

type site struct {
	node      *TypeNode
	arms      []int // library member index → generated arm (-1: null)
	toLib     []int // generated arm → library member index
	optional  bool  // the library writes the union inside an optional
	collapsed bool  // the library writes one member type, not a union
	err       error
}

// NewProgram wraps a manifest. Nothing is loaded until the first call or Load.
func NewProgram(m Manifest) *Program {
	return &Program{m: m}
}

// RegisterDecoder tells the program how to build the generated Go value of
// type index t, for values the library sends self-describing (a thrown
// class, a class inside `unknown`). Called from generated init code.
func (p *Program) RegisterDecoder(t int, decode func(*Reader, int) any) {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.pendingDecoders == nil {
		p.pendingDecoders = map[int]func(*Reader, int) any{}
	}
	p.pendingDecoders[t] = decode
}

// SetConfig sets how the library is started. Call it before the first call.
func (p *Program) SetConfig(cfg Config) {
	p.mu.Lock()
	defer p.mu.Unlock()
	p.cfg = cfg
}

// Load loads the library at path. Without it, the first call loads the file
// named by $BAML_LIBRARY, or else lib<DefaultLibrary>.<so|dylib|dll> next to
// the executable.
func (p *Program) Load(path string) error {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.loaded {
		if p.path == path {
			return p.err
		}
		return fmt.Errorf("a BAML library is already loaded (%s)", p.path)
	}
	p.load(path)
	return p.err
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
	exe, err := os.Executable()
	if err != nil {
		return name
	}
	return filepath.Join(filepath.Dir(exe), name)
}

func (p *Program) ensure() error {
	p.mu.Lock()
	defer p.mu.Unlock()
	if !p.loaded {
		p.load(p.DefaultPath())
	}
	return p.err
}

// Library is the loaded library (nil before the first call or Load).
func (p *Program) Library() *Library {
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.lib
}

func (p *Program) load(path string) {
	p.loaded = true
	p.path = path
	if os.Getenv("BAML_LIBRARY_ASYNC_ONLY") == "1" {
		// For measurements: every call through baml_lib_call.
		p.cfg.AsyncOnly = true
	}
	lib, err := Open(path, p.cfg)
	if err != nil {
		p.err = err
		return
	}
	p.lib = lib
	d := &lib.desc
	p.funcs = make([]funcSlot, len(p.m.Functions))
	for i, spec := range p.m.Functions {
		f, ok := d.funcByName(spec.Name)
		switch {
		case !ok:
			p.funcs[i].err = mismatch("function %s is not in the library", spec.Name)
		case len(f.Params) != spec.Params:
			p.funcs[i].err = mismatch("function %s takes %d parameters in the library, %d here", spec.Name, len(f.Params), spec.Params)
		default:
			p.funcs[i] = funcSlot{id: f.ID, mayWait: f.MayWait}
		}
	}
	p.typeIDs = make([]uint32, len(p.m.Types))
	p.encoders = map[uint32]int{}
	typeErr := make([]error, len(p.m.Types))
	for i, spec := range p.m.Types {
		t, ok := d.typeByName(spec.Name)
		if !ok {
			p.typeIDs[i] = ^uint32(0)
			typeErr[i] = mismatch("type %s is not in the library", spec.Name)
			continue
		}
		p.typeIDs[i] = t.ID
		p.encoders[t.ID] = i
		if spec.Enum {
			if strings.Join(t.Variants, ",") != strings.Join(spec.Variants, ",") {
				typeErr[i] = mismatch("enum %s has variants %v in the library, %v here", spec.Name, t.Variants, spec.Variants)
			}
			continue
		}
		names := make([]string, len(t.Fields))
		for j, f := range t.Fields {
			names[j] = f.Name
		}
		if strings.Join(names, ",") != strings.Join(spec.Fields, ",") {
			typeErr[i] = mismatch("class %s has fields %v in the library, %v here", spec.Name, names, spec.Fields)
		}
	}
	p.decoders = map[uint32]func(*Reader, int) any{}
	for t, decode := range p.pendingDecoders {
		if t < len(p.typeIDs) && typeErr[t] == nil {
			p.decoders[p.typeIDs[t]] = decode
		}
	}
	p.sites = make([]site, len(p.m.Sites))
	for i := range p.m.Sites {
		p.resolveSite(i)
	}
	// A type mismatch makes every function that reaches the type wrong; the
	// generated code does not record that reach, so a mismatch in any type
	// fails every call. Names are checked here, shapes by the sites.
	for _, err := range typeErr {
		if err != nil {
			p.err = err
			return
		}
	}
	// A site that cannot be resolved fails the function that holds it.
	for i, spec := range p.m.Sites {
		if p.sites[i].err == nil {
			continue
		}
		if spec.Func >= 0 && spec.Func < len(p.funcs) {
			if p.funcs[spec.Func].err == nil {
				p.funcs[spec.Func].err = p.sites[i].err
			}
		} else {
			p.err = p.sites[i].err
			return
		}
	}
}

func (p *Program) resolveSite(i int) {
	spec := p.m.Sites[i]
	s := &p.sites[i]
	d := &p.lib.desc
	var node *TypeNode
	where := ""
	switch {
	case spec.Parent >= 0:
		parent := &p.sites[spec.Parent]
		if parent.err != nil {
			s.err = parent.err
			return
		}
		node = parent.node
		where = fmt.Sprintf("inside site %d", spec.Parent)
	case spec.Func >= 0:
		slot := p.funcs[spec.Func]
		if slot.err != nil {
			s.err = slot.err
			return
		}
		f := &d.Functions[slot.id]
		node = f.Returns
		where = "the result of " + f.QualifiedName
	default:
		id := p.typeIDs[spec.Type]
		if int(id) >= len(d.Types) || spec.Field >= len(d.Types[id].Fields) {
			s.err = mismatch("type %s has no field %d", p.m.Types[spec.Type].Name, spec.Field)
			return
		}
		t := &d.Types[id]
		node = t.Fields[spec.Field].Type
		where = "field " + t.Fields[spec.Field].Name + " of " + t.QualifiedName
	}
	for _, step := range spec.Path {
		if node == nil {
			break
		}
		switch {
		case step == "o" && node.Kind == "optional":
			node = node.Of
		case step == "l" && node.Kind == "list":
			node = node.Of
		case step == "k" && node.Kind == "map":
			node = node.Key
		case step == "v" && node.Kind == "map":
			node = node.MapValue()
		case strings.HasPrefix(step, "t") && node.Kind == "tuple":
			k, _ := strconv.Atoi(step[1:])
			if k < len(node.Items) {
				node = node.Items[k]
			} else {
				node = nil
			}
		case strings.HasPrefix(step, "m") && node.Kind == "union" && spec.Parent >= 0:
			k, _ := strconv.Atoi(step[1:])
			parent := &p.sites[spec.Parent]
			if k < len(parent.toLib) && parent.toLib[k] >= 0 {
				node = node.Members[parent.toLib[k]]
			} else {
				node = nil
			}
		default:
			node = nil
		}
	}
	if node == nil {
		s.err = mismatch("%s does not have the shape the generated code expects (path %v)", where, spec.Path)
		return
	}
	s.node = node
	if spec.Members == nil {
		return
	}
	// A nullable union is written as an optional around the union, or as a
	// union with a null member; the generated decoder asks which.
	if node.Kind == "optional" {
		s.optional = true
		node = node.Of
		s.node = node
	}
	if node != nil && node.Kind != "union" {
		// The library can collapse a union whose members it carries alike
		// (bigint literals are bigints): the generated code then picks the
		// member by value.
		key := node.key(p)
		for _, want := range spec.Members {
			if want == key {
				s.collapsed = true
				return
			}
		}
	}
	if node == nil || node.Kind != "union" {
		s.err = mismatch("%s is %s in the library, a union here", where, node.String())
		return
	}
	s.arms = make([]int, len(node.Members))
	s.toLib = make([]int, len(spec.Members))
	for k := range s.toLib {
		s.toLib[k] = -1
	}
	for j, member := range node.Members {
		key := member.key(p)
		s.arms[j] = -2
		if key == "null" {
			s.arms[j] = -1
			continue
		}
		for k, want := range spec.Members {
			if want == key && s.toLib[k] < 0 {
				s.arms[j] = k
				s.toLib[k] = j
				break
			}
		}
		if s.arms[j] == -2 {
			s.err = mismatch("%s: union member %s is not one of %v", where, key, spec.Members)
			return
		}
	}
}

func hasNull(n *TypeNode) bool {
	for _, m := range n.Members {
		if m.Kind == "null" {
			return true
		}
	}
	return false
}

func (p *Program) arm(siteIndex int, libIndex uint32) (int, bool) {
	s := &p.sites[siteIndex]
	if uint64(libIndex) >= uint64(len(s.arms)) {
		return 0, false
	}
	return s.arms[libIndex], true
}

// TypeID is the library's id of type index t, for self-describing values.
func (p *Program) TypeID(t int) uint32 { return p.typeIDs[t] }

// Call is one call in progress. Generated code gets it from Begin, writes
// the arguments into Writer, calls Run, reads the result from the Reader Run
// returns, and calls End. All of its memory comes from a pool of heap
// buffers and goes back there at End (or when Run fails).
type Call struct {
	callBuf
	p      *Program
	fn     *funcSlot
	ctx    context.Context
	cancel context.CancelFunc
}

var callPool = sync.Pool{New: func() any { return newCall() }}

//go:noinline
func newCall() *Call {
	c := new(Call)
	c.args.B = make([]byte, 0, 256)
	c.out = make([]byte, initialOut)
	c.ch = make(chan event, 1)
	return c
}

// Begin starts a call of function index fn. It loads the library on first
// use. A positive timeout (from WithOptions) bounds the call like a context
// deadline.
func (p *Program) Begin(ctx context.Context, fn int, timeout time.Duration) (*Call, error) {
	if ctx == nil {
		return nil, errors.New("BAML call: nil context")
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
	c := callPool.Get().(*Call)
	c.p = p
	c.fn = slot
	if timeout > 0 {
		c.ctx, c.cancel = context.WithTimeout(ctx, timeout)
	} else {
		c.ctx = ctx
	}
	return c, nil
}

func (p *Program) ready() bool {
	p.mu.Lock()
	ok := p.loaded && p.err == nil
	p.mu.Unlock()
	return ok
}

// Writer is where the arguments go: per parameter a presence byte, then the
// value in its typed form.
func (c *Call) Writer() *Writer { return &c.args }

// Run sends the call and waits for it. On success it returns the reader of
// the result; otherwise the call is over (no End) and the error says why.
func (c *Call) Run() (*Reader, error) {
	if err := c.args.err; err != nil {
		c.release()
		return nil, err
	}
	status, data, err := c.p.lib.call(c.ctx, c.fn.id, c.fn.mayWait, &c.callBuf)
	if err != nil {
		c.release()
		return nil, err
	}
	if status == StatusReturned {
		c.reader = Reader{B: data, prog: c.p}
		return &c.reader, nil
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
	c.args.reset()
	c.reader = Reader{}
	if c.cancel != nil {
		c.cancel()
		c.cancel = nil
	}
	c.p, c.fn, c.ctx = nil, nil, nil
	if cap(c.out) > 1<<20 {
		c.out = make([]byte, initialOut)
	}
	if cap(c.args.B) > 1<<20 {
		c.args.B = make([]byte, 0, 256)
	}
	callPool.Put(c)
}
