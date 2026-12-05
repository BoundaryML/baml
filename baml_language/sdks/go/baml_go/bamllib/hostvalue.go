package bamllib

// Host values (`baml.host.Value`): Go values BAML holds and passes on but
// cannot look into. On the wire each is tag 17 and a u64 token chosen here.
//
// Counting (crate README, "Host values"): every time a token is sent the
// library makes one object and later sends exactly one HOST_VALUE_DROPPED
// for it, so a token is counted up per send and down per event, and the
// value is forgotten at zero. One Go value (a baml_go.HostValue) keeps its
// token while the count is open, so sending it twice sends the same token;
// tokens are never given to another value.
//
// A token can still be in result bytes Go has not read yet when its count
// reaches zero (BAML returned the value, then collected its own object).
// Every reader of library bytes (a call, a host call's arguments, a failure
// nobody awaited) is therefore registered for its whole read, and a token
// whose count reached zero is forgotten only once every reader that started
// before that has finished: two generations of reader counters, flipped
// only when the previous flip's readers are gone.

import (
	"reflect"
	"sync"
	"sync/atomic"
)

func newPool(f func() any) *sync.Pool { return &sync.Pool{New: f} }

type hostVal struct {
	value any
	key   any // the identity it is found by (nil: none)
	count int64
	// retired numbers the count's latest fall to zero: a token sent again
	// and dropped again is forgotten for its latest one only.
	retired uint64
}

// retirement is a token whose count fell to zero (the fall's number).
type retirement struct {
	token, seq uint64
}

type hostValues struct {
	mu      sync.Mutex
	next    uint64
	byToken map[uint64]*hostVal
	byKey   map[any]uint64

	gen       atomic.Uint64
	active    [2]atomic.Int64
	fresh     []retirement // reached zero since the last flip
	waiting   []retirement // reached zero before the last flip: wait for its readers
	parity    uint64       // the generation parity `waiting` waits for
	retireSeq uint64
	pending   atomic.Bool
}

// epochRead is a registered reader (its generation).
type epochRead uint64

func (h *hostValues) init() {
	h.byToken = map[uint64]*hostVal{}
	h.byKey = map[any]uint64{}
}

func (h *hostValues) beginRead() epochRead {
	for {
		g := h.gen.Load()
		h.active[g&1].Add(1)
		if h.gen.Load() == g {
			return epochRead(g)
		}
		h.active[g&1].Add(-1)
	}
}

func (h *hostValues) endRead(r epochRead) {
	h.active[uint64(r)&1].Add(-1)
	if h.pending.Load() {
		h.sweep()
	}
}

// send counts one send of value and returns its token.
func (h *hostValues) send(key, value any) uint64 {
	if key != nil && !reflect.TypeOf(key).Comparable() {
		key = nil
	}
	h.mu.Lock()
	defer h.mu.Unlock()
	if key != nil {
		if token, ok := h.byKey[key]; ok {
			if v := h.byToken[token]; v != nil {
				v.count++
				return token
			}
		}
	}
	h.next++
	token := h.next
	h.byToken[token] = &hostVal{value: value, key: key, count: 1}
	if key != nil {
		h.byKey[key] = token
	}
	return token
}

// retain counts one more send of a token BAML sent Go (a BAML error thrown
// on), registering its value again if it was forgotten meanwhile.
func (h *hostValues) retain(token uint64, value any) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if v := h.byToken[token]; v != nil {
		v.count++
		return
	}
	h.byToken[token] = &hostVal{value: value, count: 1}
}

// lookup is the value of a token BAML sent.
func (h *hostValues) lookup(token uint64) (any, bool) {
	h.mu.Lock()
	defer h.mu.Unlock()
	v := h.byToken[token]
	if v == nil {
		return nil, false
	}
	return v.value, true
}

// drop counts one HOST_VALUE_DROPPED (or a send that never reached BAML).
func (h *hostValues) drop(token uint64) {
	h.mu.Lock()
	v := h.byToken[token]
	if v != nil {
		v.count--
		if v.count <= 0 {
			v.count = 0
			h.retireSeq++
			v.retired = h.retireSeq
			h.fresh = append(h.fresh, retirement{token, v.retired})
			h.pending.Store(true)
		}
	}
	h.mu.Unlock()
	h.sweep()
}

// sweep forgets the tokens no reader can still hold.
func (h *hostValues) sweep() {
	h.mu.Lock()
	defer h.mu.Unlock()
	if len(h.waiting) > 0 && h.active[h.parity].Load() == 0 {
		h.forgetWaiting()
	}
	if len(h.waiting) == 0 && len(h.fresh) > 0 {
		g := h.gen.Add(1) - 1
		h.parity = g & 1
		h.waiting, h.fresh = h.fresh, nil
		if h.active[h.parity].Load() == 0 {
			h.forgetWaiting()
		}
	}
	h.pending.Store(len(h.waiting)+len(h.fresh) > 0)
}

// forgetWaiting forgets the tokens of `waiting` still at zero since that
// fall (one sent again and dropped again waits for its newer fall's
// readers). Called with mu held.
func (h *hostValues) forgetWaiting() {
	for _, e := range h.waiting {
		if v := h.byToken[e.token]; v != nil && v.count == 0 && v.retired == e.seq {
			delete(h.byToken, e.token)
			if v.key != nil && h.byKey[v.key] == e.token {
				delete(h.byKey, v.key)
			}
		}
	}
	h.waiting = nil
}

// count is the number of tokens held (for tests).
func (h *hostValues) count() int {
	h.mu.Lock()
	defer h.mu.Unlock()
	return len(h.byToken)
}

// HostValueCount is the number of host values the library still holds a
// count for (for tests: drop notices bring it down).
func (l *Library) HostValueCount() int { return l.hv.count() }

// heldValue is a host value read from library bytes, kept with a BAML error
// that carries it so the error can be thrown on later.
type heldValue struct {
	token uint64
	value any
}
