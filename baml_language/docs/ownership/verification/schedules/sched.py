"""Step-by-step interpreter for tasks, and an explorer of ALL schedules. Shares only the parser with the checker.

Every task is a Python generator that stops before each step another task could notice. A step is one lock,
unlock, send, receive, await, join, cancel or IO, and in FULL mode also every read or write of memory a second task
can reach. `x += 1`, `push` and `remove` are a read step and then a write step.

  FULL mode  a switch may happen before every shared read and write, and before every sync step
  FAST mode  a switch may happen only before sync steps whose order can matter. Vector clocks look for conflicting
             accesses that nothing orders. With none, moving data steps past each other changes nothing,
             so FAST covers the same outcomes. `crosscheck` in run.py compares the two.

The explorer replays the program from the start along each choice sequence, and stops at a state it has seen.
A state is what every task has done and seen (each step hashes in the history of what it touched), plus cancel flags
and which tasks sit on a worker.

Bad things it looks for (kind):
  dead        a value is used after it was given away, dropped, replaced, or its owner ended
  two-owners  one value sits in two live owning places
  conflict    somebody changes what a live borrow of another name or task points at, or reads what is lent for change
  race        two tasks touch one place, one of them writes, nothing orders them (vector clocks)
  lost        `x += 1` wrote back a stale value
  dangling    an owner ended while a borrow into it was live
  defer       a `defer` ran zero times, twice, or only half
  outlived    a task was still running after its scope ended, or a background task after the program ended
  lock        a lock was let go by an exit path zero or two times
Deadlocks and schedule-dependent results are reported apart.

MUT: faults put into the RUNTIME on purpose, to show the obligations the design puts on it:
  nojoin          a scope does not wait for its tasks
  nojoin-error    a scope left by an error does not wait
  defer-cancel    a cancel may interrupt a running `defer`
  no-unwind       a cancelled task just stops: no defers, no lock release
  early-free      a scope left by an error frees outer locals before it waits
  refill          not a fault: the old rules, where assigning to a name that was given away filled it again
  exit-early      the program ends with its main task and does not wait for background tasks
  own-shares      an `own` capture keeps using the parent's variable instead of getting its own (today's BAML runtime)
  hide-shares     own-shares, and `own x = ...` for a name of the same block reuses the variable of the `x` it hides
"""
from syntax import N, parse

PRIM = (int, str, type(None))


class Bad(Exception):
    def __init__(s, kind, line, msg): super().__init__(f'{kind} (line {line}): {msg}'); s.kind, s.line = kind, line
class Stop(Exception): pass            # the program makes no sense (wrong type) or runs too long: not a result
class NeedCancel(Exception): pass      # a cancel happened while the explorer assumed there are none
class Throw(Exception):
    def __init__(s, v): s.v = v
class Cancel(Exception): pass
class Ret(Exception):
    def __init__(s, r): s.r = r
def newer(old, new):
    """the error that comes out when cleanup fails with `new`. Nothing replaces a cancel, because a cancel can't be caught"""
    return old if isinstance(old, Cancel) else new


class Slot:
    __slots__ = ('v', 'dead', 'name', 'sh', 'tid', 'wr', 'rd', 'wh', 'ver')
class Obj:
    __slots__ = ('c', 'f', 'own', 'mb', 'home')
    def __init__(s, c, f, own, mb=()): s.c, s.f, s.own, s.mb, s.home = c, f, own, mb, None
class Arr:
    """`bor`: elements a list built under `borrow` only borrows; `mb`: the ones it borrows for change"""
    __slots__ = ('e', 'home', 'bor', 'mb')
    def __init__(s, e, bor=(), mb=()): s.e, s.home, s.bor, s.mb = e, None, bor, mb
    own = property(lambda s: [x for x in s.e if not any(x is y for y in s.bor)])
class Clo:
    def __init__(s, ps, body, env, owned, mb): s.ps, s.body, s.env, s.owned, s.mb, s.home = ps, body, env, owned, mb, None
class Box:                              # what every copy of a Mutex handle reaches
    def __init__(s, slot, n): s.slot, s.owner, s.vc, s.wh, s.n = slot, None, {}, hash(('box', n)), n
class Chan:
    def __init__(s, n): s.q, s.wh, s.n = [], hash(('chan', n)), n
class Sender:
    def __init__(s, ch): s.ch, s.home = ch, None
class Fut:
    def __init__(s, task=None, ch=None): s.task, s.ch, s.home = task, ch, None

class Hold:
    """a live borrow: the places it points at, and the borrows it came through"""
    __slots__ = ('tg', 'par', 'name', 'live', 'tid', 'rel', 'park')
class Unlock:
    def __init__(s, box, hold): s.box, s.hold = box, hold
class Park:
    """a function that ended in `loan`: its names and defers wait for the caller"""
    def __init__(s, env): s.env = env
class Ref:
    """a borrow that has no name yet"""
    def __init__(s, slot, via, tg, park=(), guard=(), whole=False):
        s.slot, s.via, s.tg, s.park, s.guard, s.whole = slot, [v for v in via if v], tg, list(park), list(guard), whole
class B:
    __slots__ = ('slot', 'own', 'hold', 'given')
    def __init__(s, slot, own, hold=None): s.slot, s.own, s.hold, s.given = slot, own, hold, False
class Defer:
    __slots__ = ('body', 'runs', 'full', 'line')
    def __init__(s, body, line): s.body, s.runs, s.full, s.line = body, 0, 0, line
class Scope:
    def __init__(s): s.kids = []; s.over = False


def kids(v):
    t = type(v)
    if t is Obj: return list(v.f.values())
    if t is Arr: return v.e
    if t is Clo: return [b.slot for _, b in v.env]
    return ()

def region(slot, write=False):
    """places reachable from here; for a write, the look-only parts of a view don't count"""
    if type(slot.v) in PRIM: return (slot,)
    out, st = {}, [slot]
    while st:
        s = st.pop()
        if s in out: continue
        out[s] = 1; v = s.v; t = type(v)
        if t is Arr: st += (v.own + list(v.mb)) if write else v.e
        elif t is Obj: st += [k for k in v.f.values() if k in v.own or k in v.mb] if write else v.f.values()
        elif t is Clo: st += [b.slot for b in v.owned] + v.mb if write else [b.slot for _, b in v.env]
    return out

def owned_slots(slot):
    out, st = [], [slot]
    while st:
        s = st.pop(); out.append(s); v = s.v; t = type(v)
        if t is Arr or t is Obj: st += v.own
        elif t is Clo: st += [b.slot for b in v.owned]
    return out

def show(v):
    t = type(v)
    if t is Obj: return v.c + '{' + ','.join(f'{k}:{show(s.v)}' for k, s in v.f.items()) + '}'
    if t is Arr: return '[' + ','.join(show(s.v) for s in v.e) + ']'
    if t in (Box, Chan, Sender, Fut, Clo): return t.__name__
    return repr(v)

def anc(hs):
    out, st = set(), list(hs)
    while st:
        h = st.pop()
        if h in out: continue
        out.add(h); st += h.par
    return out


class Task:
    def __init__(s, tid, parent=None):
        s.id, s.env, s.scopes, s.tmp = tid, [], [], []
        s.vc, s.h, s.clk = dict(parent.vc) if parent else {}, hash((parent.h if parent else 0, len(tid))), 1
        s.vc[tid] = 1
        s.cancel, s.shield, s.done, s.res, s.err, s.seen, s.scope = False, 0, False, None, None, False, None
        s.op, s.n, s.kn, s.log, s.hold = ('begin', None, 0), 0, 0, [], None


SUSPEND = ('start', 'lock', 'await', 'recv', 'io', 'join')     # a task may leave its worker here

def free(e):
    """[(name, fields, node)] used in a closure body but not declared there"""
    if '_fv' in e.__dict__: return e._fv
    out = []
    def pn(pt): return [pt[1]] if pt[0] == 'var' else pt[1] if pt[0] == 'tuple' else [n for _, n in pt[2]]
    def go(x, bd):
        if isinstance(x, (list, tuple)):
            for y in x: go(y, bd)
        elif isinstance(x, N):
            if x.k == 'block':
                bd = set(bd)
                for s in x.ss:
                    go(s, bd)
                    if s.k == 'own': bd.add(s.x)
                    elif s.k == 'borrow': bd.update(pn(s.pat))
                return
            if x.k == 'for': go(x.e, bd); go(x.b, bd | set(pn(x.pat))); return
            if x.k in ('lambda', 'spawn'):
                b2 = bd | {n for n, _ in getattr(x, 'ps', [])}
                for m, n, fs in x.caps:
                    if n not in bd: out.append((n, fs, _node(n, fs, x.line)))
                go(x.b, b2); return
            r, path = x, []
            while r.k == 'field': path.insert(0, r.f); r = r.e
            if r.k == 'var' and x.k in ('field', 'var'):
                if r.x not in bd: out.append((r.x, tuple(path), x))
                return
            if x.k == 'call' and x.f not in bd: out.append((x.f, (), N('var', x.line, x=x.f)))
            if x.k == 'drop' and x.x not in bd: out.append((x.x, (), N('var', x.line, x=x.x)))
            for a, y in x.__dict__.items():
                if a not in ('k', 'line', '_fv'): go(y, bd)
    go(e.b, {n for n, _ in getattr(e, 'ps', [])})
    e._fv = out; return out
def _node(n, fs, line):
    x = N('var', line, x=n)
    for f in fs: x = N('field', line, e=x, f=f)
    return x


class World:
    def __init__(w, prog, globals_=None, full=False, cv=False, workers=None, policy='always', mut=(), soft=False, fuel=3000):
        w.cls, w.fns, w.main = prog
        w.full, w.cv, w.N, w.policy, w.mut, w.soft, w.fuel = full, cv, workers, policy, mut, soft, fuel
        w.tasks, w.order, w.holds, w.defers, w.boxes = {}, [], [], [], []
        w.bads, w.mounted, w.kills, w.multi, w.trace, w.snap = [], set(), 0, False, [], None
        w.imm = {}; w.hits = set()        # hits: a cancel arrived at such a step while a `defer` was pending
        T = w.add(Task('m')); T.gen = w.root(T, globals_ or {})

    def add(w, T): w.tasks[T.id] = T; w.order.append(T); return T

    # ------------------------------------------------------------ reporting
    def bad(w, kind, line, msg):
        b = Bad(kind, line, msg)
        if w.soft and kind in ('race', 'conflict', 'lost', 'dangling', 'outlived'):
            w.bads.append((kind, line, msg)); return
        raise b

    # ------------------------------------------------------------ memory
    def slot(w, T, v, name=''):
        s = Slot(); s.v, s.dead, s.name, s.sh, s.tid = v, '', name, False, T.id
        s.wr, s.rd, s.wh, s.ver = (T.id, T.clk), None, 0, 0
        if type(v) not in PRIM: w.place_in(v, s)
        return s

    def place_in(w, v, s, line=0):
        if type(v) in (Obj, Arr, Clo, Fut, Sender):
            h = v.home
            if h is not None and h is not s and h.v is v and not h.dead:
                w.bad('two-owners', line, f'one value is owned by `{h.name}` and by `{s.name}`')
            v.home = s

    def share(w, slot):
        for s in region(slot): s.sh = True

    def bump(w, T): T.clk += 1; T.vc[T.id] = T.clk
    def join_vc(w, T, vc):
        for k, c in vc.items():
            if T.vc.get(k, 0) < c: T.vc[k] = c

    def touch(w, T, slot, write, via, line, deep=True, acc=True):
        """one read or write step of `slot`, reached through the borrows `via` ([] = the owner).
        acc=False: only a new borrow is made. That reads and writes nothing, so it is no step and no race,
        but it must not clash with a live borrow, or with an access that nothing orders before it."""
        reg = region(slot, write) if deep else (slot,)
        if acc and w.full and any(s.sh for s in reg):
            T.op = ('write' if write else 'read', slot.name, line); yield
            reg = region(slot, write) if deep else (slot,)
        if slot.dead: raise Bad('dead', line, f'`{slot.name}` {slot.dead}')
        vc = T.vc; tid = T.id
        for s in reg:
            if s.dead: raise Bad('dead', line, f'`{s.name}` {s.dead}')
            if w.multi:
                if w.full and not s.sh and s.tid != tid: raise AssertionError(f'harness: `{s.name}` is not marked shared, line {line}')
                a, c = s.wr
                if vc.get(a, 0) < c: w.bad('race' if acc else 'conflict', line, f'`{s.name}` {"written" if write else "read"} by {tid}, written by {a}, nothing orders them')
                if write and s.rd:
                    for a, c in s.rd.items():
                        if vc.get(a, 0) < c: w.bad('race' if acc else 'conflict', line, f'`{s.name}` written by {tid}, read by {a}, nothing orders them'); break
                if acc and w.full and s.sh: T.h = hash((T.h, s.wh, write))
            if not acc: continue
            if write: s.wr = (tid, T.clk); s.rd = None; s.wh = hash((T.h, 'w')); s.ver += 1
            else:
                if s.rd is None: s.rd = {}
                s.rd[tid] = T.clk
        if w.holds:
            ok = None
            for h in w.holds:
                if not h.live and vc.get(h.rel[0], 0) >= h.rel[1]: continue
                for t, m in h.tg:
                    if not (m or write): continue
                    if t in reg or slot in region(t, m):
                        if ok is None: ok = anc(via)
                        if h in ok: break
                        w.bad('conflict', line, f'`{slot.name}` {"changed" if write else "read"} by {tid} while `{h.name}` of {h.tid} holds it'); break

    def hold(w, T, tg, par, name, park=()):
        h = Hold(); h.tg, h.par, h.name, h.live, h.tid, h.rel, h.park = tg, [p for p in par if p], name, True, T.id, None, list(park)
        w.holds.append(h); return h

    def unhold(w, T, h):
        if h.live:
            h.live = False; h.rel = (T.id, T.clk)
            if sum(not t.done for t in w.order) <= 1: w.holds = [x for x in w.holds if x.live]

    def kill(w, slot, why):
        for s in owned_slots(slot):
            if not s.dead: s.dead = why

    # ------------------------------------------------------------ cleanup
    def close(w, T, x):
        """end a borrow, a lock or a waiting function"""
        if isinstance(x, Hold):
            w.unhold(T, x); pk, x.park = x.park, []
            yield from w.closeall(T, pk)
        elif isinstance(x, Unlock):
            if 'norelease' in w.mut and T.shield: return
            if w.full: T.op = ('unlock', x.box.n, 0); yield
            b = x.box; w.unhold(T, x.hold)
            if b.owner is None: raise Bad('lock', 0, 'a lock was opened twice')
            b.owner = None; b.vc = dict(T.vc); w.bump(T); b.wh = hash((T.h, 'u'))
        else:
            env, T.env = T.env, x.env
            try: yield from w.unwind(T, 0)
            finally: T.env = env

    def closeall(w, T, xs, err=None):
        """all of them, also when one fails"""
        for x in xs:
            try: yield from w.close(T, x)
            except (Throw, Cancel) as e: err = newer(err, e)
        if err: raise err

    def cleantmp(w, T, mark, err=None):
        def rest():
            while len(T.tmp) > mark: yield T.tmp.pop()
        yield from w.closeall(T, rest(), err)

    def unwind(w, T, depth, err=None):
        """end blocks down to `depth`: names end and defers run, last one first; an error in one doesn't skip the rest"""
        while len(T.env) > depth:
            blk = T.env[-1]
            while blk:
                n, b = blk.pop()
                try:
                    if isinstance(b, Defer): yield from w.run_defer(T, b)
                    elif b.own:
                        if not b.slot.dead and not b.given: yield from w.end_owner(T, b, 0, 'ended with its block')
                    elif b.hold: yield from w.close(T, b.hold)
                except (Throw, Cancel) as e: err = newer(err, e)
            T.env.pop()
        if err: raise err

    def run_defer(w, T, d):
        d.runs += 1; sc, T.scopes = T.scopes, []; sh = 'defer-cancel' not in w.mut
        T.shield += sh
        if not sh: keep, T.shield = T.shield, 0
        try: yield from w.block(T, d.body); d.full += 1
        except Throw: d.full += 1; raise                    # it failed by itself: a panic, not a cancel
        finally:
            T.scopes = sc
            if sh: T.shield -= 1
            else: T.shield = keep

    def end_owner(w, T, b, line, why):
        own = set(owned_slots(b.slot))
        yield from w.touch(T, b.slot, True, [], line)
        for h in w.holds:
            if h.live and any(t in own for t, _ in h.tg): w.bad('dangling', line, f'`{b.slot.name}` {why} while `{h.name}` still points into it')
        w.kill(b.slot, why)

    # ------------------------------------------------------------ sync steps
    def sync(w, T, op, arg, line, check=True, h=0):
        """stop here until the explorer picks this task and the step can happen. True = go on, raises Cancel at a checkpoint"""
        T.op = (op, arg, line); yield
        if check and w.cv: T.h = hash((T.h, op, T.cancel, T.shield > 0))
        if check and T.cancel and not T.shield:
            if op in ('await', 'recv', 'lock', 'join') and any(isinstance(b, Defer) for blk in T.env for _, b in blk): w.hits.add(op)
            raise Cancel()

    def enabled(w, T):
        op, a, _ = T.op
        if T.cancel and not T.shield and op in SUSPEND: return True
        if op == 'lock': return a.owner is None or a.owner == T.id
        if op == 'await': return a.done
        if op == 'join': return all(k.done for k in a.kids)
        if op == 'recv': return bool(a.q)
        return True

    def io(w, T, line):
        if w.cv or w.N: yield from w.sync(T, 'io', None, line)

    def lock(w, T, box, via, line):
        yield from w.sync(T, 'lock', box, line)
        if box.owner == T.id: raise Throw('locked twice')          # the doc: "panics on the same task"
        T.h = hash((T.h, box.wh)); w.join_vc(T, box.vc); box.owner = T.id; box.wh = hash((T.h, 'l'))
        h = w.hold(T, [(box.slot, True)], via, 'the lock')
        u = Unlock(box, h); T.tmp.append(u)
        return Ref(box.slot, [h], [(box.slot, True)], guard=[u], whole=True)

    # ------------------------------------------------------------ names and places
    def look(w, T, n):
        for blk in reversed(T.env):
            for m, b in reversed(blk):
                if m == n: return b
        return w.imm.get(n)

    def place(w, T, e):
        """(slot, via, binding or None) for a place, else None"""
        k = e.k
        if k == 'var':
            b = w.look(T, e.x); return (b.slot, [b.hold] if b.hold else [], b) if b else None
        if k == 'field' or k == 'index':
            p = yield from w.place(T, e.e)
            if not p: return None
            s = p[0]
            if s.dead: raise Bad('dead', e.line, f'`{s.name}` {s.dead}')
            if k == 'field':
                if type(s.v) is not Obj or e.f not in s.v.f: raise Stop('field')
                return (s.v.f[e.f], p[1], None)
            i = yield from w.val(T, e.i)
            if type(s.v) is not Arr or type(i) is not int: raise Stop('index')
            if s.dead: raise Bad('dead', e.line, f'`{s.name}` {s.dead}')
            if not 0 <= i < len(s.v.e):
                yield from w.touch(T, s, False, p[1], e.line, deep=False); raise Throw('no such element')
            return (s.v.e[i], p[1], None)
        return None

    def settle(w, T, e):
        """a place whose indexes are worked out now, so that what is in the `[ ]` runs only once"""
        if e.k not in ('field', 'index') or not w.root_name(T, e): return e
        r = yield from w.settle(T, e.e)
        if e.k == 'field': return N('field', e.line, e=r, f=e.f)
        return N('index', e.line, e=r, i=N('int', e.line, v=(yield from w.val(T, e.i))))

    # ------------------------------------------------------------ expressions
    def drop_ref(w, T, r):
        """a borrow nobody named is over"""
        for x in r.park + r.guard:
            if x in T.tmp: T.tmp.remove(x)
        yield from w.closeall(T, r.park + r.guard); r.park, r.guard = [], []

    def val(w, T, e, take=False):
        """a value, ready to be stored if `take`"""
        k = e.k
        if k == 'int' or k == 'str': return e.v
        if k in ('var', 'field', 'index'):
            p = yield from w.place(T, e)
            if p:
                s, via, b = p; t = type(s.v)
                if t in PRIM or t in (Box, Chan): yield from w.touch(T, s, False, via, e.line, deep=False); return s.v
                if take:
                    yield from w.touch(T, s, True, via, e.line); v = s.v
                    if b and b.own:
                        s.dead = 'was given away'
                        if getattr(v, 'home', None) is s: v.home = None
                    return v
                yield from w.touch(T, s, False, via, e.line); return s.v
        if k == 'bin':
            a = yield from w.val(T, e.l); b = yield from w.val(T, e.r)
            if type(a) is not int or type(b) is not int: raise Stop('bin')
            return {'+': a + b, '-': a - b, '*': a * b, '<': int(a < b), '>': int(a > b), '<=': int(a <= b), '>=': int(a >= b), '==': int(a == b), '!=': int(a != b)}[e.op]
        r = yield from w.ev(T, e)
        if isinstance(r, Ref):
            prim = type(r.slot.v) in PRIM
            yield from w.touch(T, r.slot, take and not prim, r.via, e.line); v = r.slot.v
            yield from w.drop_ref(T, r); return v
        return r

    def ev(w, T, e):
        """like val, but a loan stays a Ref"""
        w.fuel -= 1
        if w.fuel < 0: raise Stop('fuel')
        k = e.k
        if k in ('int', 'str', 'bin'): return (yield from w.val(T, e))
        if k == 'array':
            vs = []
            for _, x in e.es: vs.append((yield from w.val(T, x, True)))
            return Arr([w.slot(T, v, '[]') for v in vs])
        if k == 'lit':
            o, _, _, _ = yield from w.lit(T, e, False, False); return o
        if k == 'lambda':
            c, _, _ = yield from w.clo(T, e); return c
        if k == 'spawn': return (yield from w.spawn(T, e))
        if k == 'await':
            f = yield from w.val(T, e.e, True)
            if type(f) is not Fut: raise Stop('await')
            return (yield from w.await_(T, f, e.line))
        if k == 'call':
            b = w.look(T, e.f)
            if b: return (yield from w.call_clo(T, b, e))
            if e.f in w.fns: return (yield from w.call(T, w.fns[e.f], e.args, None, e.line))
            frame, passed = yield from w.args(T, w.marked([f'argument {i + 1}' for i in range(len(e.args))], e.args), e.line)
            return (yield from w.framed(T, [frame], 0, passed, w.write(T, frame, e.line)))
        if k == 'method': return (yield from w.method(T, e))
        if k in ('field', 'index'):
            r = yield from w.ev(T, e.e)
            if not isinstance(r, Ref): r = Ref(w.slot(T, r, 'tmp'), [], [])
            s = r.slot
            if k == 'field':
                if type(s.v) is not Obj or e.f not in s.v.f: raise Stop('field')
                t = s.v.f[e.f]
            else:
                i = yield from w.val(T, e.i)
                if type(s.v) is not Arr: raise Stop('index')
                if not 0 <= i < len(s.v.e): raise Throw('no such element')
                t = s.v.e[i]
            return Ref(t, r.via, [(t, True)], r.park, r.guard, False)
        if k == 'block':
            d = len(T.env); T.env.append([]); r = None
            try:
                for i, s in enumerate(e.ss):
                    if i == len(e.ss) - 1 and s.k == 'expr' and s.tail: r = yield from w.tail(T, s.e)
                    else: yield from w.stmt(T, s)
            except (Throw, Cancel) as x: yield from w.fail(T, d, x)
            yield from w.unwind(T, d); return r
        raise Stop(k)

    def tail(w, T, e):
        if e.k == 'var':
            b = w.look(T, e.x)
            if b and not b.own and type(b.slot.v) not in PRIM: return Ref(b.slot, [b.hold], b.hold.tg if b.hold else [])
        return (yield from w.val(T, e, True))

    def fail(w, T, depth, err):
        """an error or a cancel leaves these blocks. Raises it, or what replaced it"""
        if 'no-unwind' in w.mut and T.cancel: del T.env[depth:]; raise err
        T.shield += 1
        try: yield from w.unwind(T, depth, err)
        finally: T.shield -= 1

    def lit(w, T, e, borrow, mut):
        """(object, targets, parents, what waits). Under `borrow`, a named field IS the place it came from"""
        fs, own, tg, par, pk = {}, [], [], [], []; ls = e.k == 'array'
        for n, mk, x in [(i, a, b) for i, (a, b) in enumerate(e.es)] if ls else e.fs:
            if borrow and mk != 'own': x = yield from w.settle(T, x)
            p = (yield from w.place(T, x)) if borrow and mk != 'own' else None
            if p and type(p[0].v) not in PRIM:
                yield from w.touch(T, p[0], mk == 'mut', p[1], x.line, acc=False)
                fs[n] = p[0]; tg.append((p[0], mk == 'mut')); par += p[1]
            elif borrow and x.k in ('call', 'method'):
                r = yield from w.ev(T, x)
                if isinstance(r, Ref) and type(r.slot.v) not in PRIM:
                    fs[n] = r.slot; tg += r.tg; par += r.via; pk += r.park + r.guard
                else:
                    if isinstance(r, Ref): v = r.slot.v; yield from w.drop_ref(T, r); r = v
                    fs[n] = w.slot(T, r, n); own.append(fs[n])
            elif borrow and x.k in ('lit', 'array'):
                o, t, pp, q = yield from w.lit(T, x, True, mut); fs[n] = w.slot(T, o, n); own.append(fs[n]); tg += t; par += pp; pk += q
            else: fs[n] = w.slot(T, (yield from w.val(T, x, True)), n); own.append(fs[n])
        ms = [t for t, m in tg if m]
        if ls:
            es = list(fs.values()); bor = [s for s in es if not any(s is o for o in own)]
            return Arr(es, bor, [s for s in bor if any(s is t for t in ms)]), tg, par, pk
        return Obj(e.c, fs, own, ms), tg, par, pk

    def borrow(w, T, e, mut, name, passed=False):
        """(slot, hold). The hold is on T.tmp until somebody names it. `passed`: an argument, so an unnamed lock stays shut for the call"""
        p = yield from w.place(T, e)
        if p:
            yield from w.touch(T, p[0], mut, p[1], e.line, acc=False); h = w.hold(T, [(p[0], mut)], p[1], name); T.tmp.append(h); return p[0], h
        if e.k in ('lit', 'array'):
            o, tg, par, pk = yield from w.lit(T, e, True, mut); s = w.slot(T, o, name); h = w.hold(T, tg, par, name, pk)
        elif e.k == 'lambda':
            c, tg, par = yield from w.clo(T, e); s = w.slot(T, c, name); h = w.hold(T, tg, par, name); pk = []
        else:
            r = yield from w.ev(T, e)
            if isinstance(r, Ref):
                keep = r.whole or passed; pk = r.park + (r.guard if keep else []); s = r.slot
                h = w.hold(T, r.tg, r.via, name, pk)
                if not keep and r.guard: r.park = []; T.tmp.append(h); yield from w.drop_ref(T, r); T.tmp.remove(h)   # a lock nobody named
            else: pk = []; s = w.slot(T, r, name); h = w.hold(T, [], [], name)
        for x in pk:
            if x in T.tmp: T.tmp.remove(x)
        T.tmp.append(h); return s, h

    def named(w, T, h): T.tmp.remove(h) if h in T.tmp else None

    def args(w, T, items, line):
        """(names of the call, what each argument leaves waiting). Values first, then borrows of what has a name"""
        frame, later, passed = [], [], []
        for (mode, n, t), x in items:
            if mode == 'own': frame.append((n, B(w.slot(T, (yield from w.val(T, x, True)), n), True)))
            elif isinstance(x, Ref) or w.root_name(T, x): later.append((mode, n, x if isinstance(x, Ref) else (yield from w.settle(T, x)))); frame.append((n, None))
            else:
                s, h = yield from w.borrow(T, x, mode == 'mut', n, True); pk, h.park = h.park, []
                T.tmp += pk; passed.append((n, pk)); frame.append((n, B(s, False, h)))
        got = {}
        for mode, n, x in later:
            if isinstance(x, Ref):
                yield from w.touch(T, x.slot, mode == 'mut', x.via, line, acc=False)
                h = w.hold(T, [(x.slot, mode == 'mut')], x.via, n); T.tmp.append(h); passed.append((n, x.park + x.guard)); got[n] = B(x.slot, False, h)
            else: s, h = yield from w.borrow(T, x, mode == 'mut', n); got[n] = B(s, False, h)
        frame = [(n, got.get(n) or b) for n, b in frame]
        for _, b in frame:
            if b.hold: w.named(T, b.hold)
        return frame, passed

    def marked(w, names, args):
        """arguments of a closure, `print` or `log`: a look, unless the call says `own`"""
        return [(('own' if m == 'own' else 'look', n, None), x) for n, (m, x) in zip(names, args)]

    def write(w, T, frame, line):
        """the body of `print` and `log`"""
        out = []
        for _, b in frame: yield from w.touch(T, b.slot, False, [b.hold], line); out.append(show(b.slot.v))
        yield from w.io(T, line); T.log.append(' '.join(out))

    def framed(w, T, env, depth, passed, body):
        """run a body with its own names. They end down to `depth`, then what was passed in without a name ends"""
        saved, T.env = T.env, env
        try:
            try: r = yield from body
            except (Throw, Cancel) as x: yield from w.fail(T, depth, x)
            yield from w.unwind(T, depth)
        finally: T.env = saved
        for _, p in passed: yield from w.drop_ref(T, Ref(None, [], [], p))
        return r

    def call(w, T, f, args, recv, line):
        ps, items = list(f.params), []
        if recv is not None: items.append((ps.pop(0), recv))
        items += [(p, x) for p, (m, x) in zip(ps, args)]
        frame, passed = yield from w.args(T, items, line); env = [frame, []]
        try: return (yield from w.framed(T, env, 0, passed, w.fbody(T, f.body.ss, f)))
        except Ret as x:
            r = x.r
            for blk in env:
                for _, b in blk:
                    if isinstance(b, B) and b.hold and not b.hold.park: w.unhold(T, b.hold)
            pk = Park(env); T.tmp.append(pk)
            # `loan m.lock()`: the lock now waits like any other cleanup. A lock nobody named is over here.
            if r.whole: r.park += r.guard
            else:
                g, r.guard = r.guard, []; q = Ref(None, [], [], g); yield from w.drop_ref(T, q)
            r.guard, r.whole = [], False; r.park.append(pk)
            for n, p in passed:
                if any(n == q for _, q, _ in f.loans):
                    g = [y for y in p if isinstance(y, Unlock)]; r.guard += g; r.park += [y for y in p if y not in g]
                else: yield from w.drop_ref(T, Ref(None, [], [], p))
            return r

    def root_name(w, T, x):
        while x.k in ('field', 'index'): x = x.e
        return x.k == 'var' and w.look(T, x.x) is not None

    def fbody(w, T, ss, f):
        for i, s in enumerate(ss):
            if i == len(ss) - 1:
                if s.k == 'expr' and s.tail: return (yield from w.val(T, s.e, f.ret != ('void',)))
                if s.k == 'if':
                    c = yield from w.val(T, s.c); b = s.a if c else s.b
                    if not b: return None
                    d = len(T.env); T.env.append([])
                    try: r = yield from w.fbody(T, b.ss, f)
                    except (Throw, Cancel) as x: yield from w.fail(T, d, x)
                    yield from w.unwind(T, d); return r
            yield from w.stmt(T, s, f)

    def loan(w, T, e, f):
        need = f.ret_mut
        p = yield from w.place(T, e)
        if p:
            if not (e.k == 'var' and p[2].own): yield from w.touch(T, p[0], need, p[1], e.line, acc=False)
            b = p[2]
            if b and not b.own and b.hold and b.hold.tg and not any(b is q for _, q in T.env[0]): return Ref(p[0], p[1], b.hold.tg)
            return Ref(p[0], p[1], [(p[0], need)])
        if e.k in ('lit', 'array'):
            o, tg, par, pk = yield from w.lit(T, e, True, need); return Ref(w.slot(T, o, 'view'), par, tg, pk)
        r = yield from w.ev(T, e)
        return r if isinstance(r, Ref) else Ref(w.slot(T, r, 'tmp'), [], [])

    def clone(w, T, v):
        if type(v) is Obj:
            fs = {k: w.slot(T, w.clone(T, s.v), k) for k, s in v.f.items()}; return Obj(v.c, fs, list(fs.values()))
        if type(v) is Arr: return Arr([w.slot(T, w.clone(T, s.v), '[]') for s in v.e])
        return v

    def method(w, T, e):
        n = e.name
        if e.r.k == 'var' and not w.look(T, e.r.x):
            if e.r.x == 'Mutex':
                s = w.slot(T, (yield from w.val(T, e.args[0][1], True)), 'the boxed value'); w.share(s); T.kn += 1
                b = Box(s, f'{T.id}#{T.kn}'); w.boxes.append(b); return b
            if e.r.x == 'Channel': T.kn += 1; return Chan(f'{T.id}#{T.kn}')
            if e.r.x not in w.cls: raise Stop('name')
            return (yield from w.call(T, w.cls[e.r.x].methods[n], e.args, None, e.line))
        recv = yield from w.settle(T, e.r); p = yield from w.place(T, recv); r = None
        if not p:
            r = yield from w.ev(T, recv)
            if not isinstance(r, Ref): r = Ref(w.slot(T, r, 'tmp'), [], [])
            p = (r.slot, r.via, None)
        s, via, _ = p
        if s.dead: raise Bad('dead', e.line, f'`{s.name}` {s.dead}')
        v = s.v; t = type(v)
        if n == 'clone' and not (t is Obj and n in w.cls[v.c].methods): yield from w.touch(T, s, False, via, e.line); out = w.clone(T, v)
        elif t is Obj:
            if n in w.cls[v.c].methods: return (yield from w.call(T, w.cls[v.c].methods[n], e.args, r if r else recv, e.line))
            else: raise Stop('method')
        elif t is Box and n == 'lock':
            yield from w.touch(T, s, False, via, e.line, deep=False); return (yield from w.lock(T, v, via, e.line))
        elif t is Chan and n in ('sender', 'receive'):
            yield from w.touch(T, s, False, via, e.line, deep=False); out = Sender(v) if n == 'sender' else Fut(ch=v)
        elif t is Sender and n == 'send':
            m, x = e.args[0]; a = yield from w.val(T, x, True)
            yield from w.touch(T, s, False, via, e.line, deep=False)
            yield from w.sync(T, 'send', v.ch, e.line, check=False)
            q = w.slot(T, a, 'a message'); w.share(q); v.ch.q.append((q, dict(T.vc))); w.bump(T)
            T.h = hash((T.h, v.ch.wh)); v.ch.wh = hash((T.h, 's')); out = None
        elif t is Arr:
            if n == 'length': yield from w.touch(T, s, False, via, e.line); out = len(v.e)
            elif n in ('push', 'remove', 'pop'):
                a = []
                for m, x in e.args: a.append((yield from w.val(T, x, True)))
                yield from w.touch(T, s, False, via, e.line); ver, old = s.ver, list(v.e)       # reads the length ...
                if n == 'push': i = None
                else:
                    i = a[0] if a else len(old) - 1
                    if type(i) is not int: raise Stop('index')
                    if not 0 <= i < len(old): raise Throw('no such element')
                yield from w.touch(T, s, True, via, e.line)                                      # ... then writes
                if s.ver != ver + 1: w.bad('lost', e.line, f'`{n}` on `{s.name}` wrote back a stale list')
                if n == 'push':
                    q = w.slot(T, a[0], '[]')
                    if s.sh: w.share(q)
                    v.e = old + [q]; out = None
                else:
                    q = old.pop(i); q.dead = 'was removed'; v.e = old; out = q.v
                    if getattr(out, 'home', None) is q: out.home = None
            else: raise Stop('method')
        else: raise Stop('method')
        if r: yield from w.drop_ref(T, r)
        return out

    # ------------------------------------------------------------ closures and tasks
    def clo(w, T, e):
        """(closure, targets, parents). Listed names as listed; everything else is a look; numbers and strings are copied"""
        env, own, tg, par, muts, names = {}, [], [], [], [], set()
        for m, n, fs in e.caps:
            b = w.look(T, n)
            if not b: raise Stop('capture')
            if m == 'own' and ('own-shares' in w.mut or 'hide-shares' in w.mut):
                nb = B(b.slot, True); b.given = True; own.append(nb); env[n] = nb
            elif m == 'own':
                v = yield from w.val(T, N('var', e.line, x=n), True); nb = B(w.slot(T, v, n), True); own.append(nb); env[n] = nb
            else:
                p = yield from w.place(T, _node(n, fs, e.line)); yield from w.touch(T, p[0], True, p[1], e.line, acc=False)
                tg.append((p[0], True)); par += p[1]; muts.append((n, fs)); env.setdefault(n, B(b.slot, False))
        for n, path, x in free(e):
            b = w.look(T, n)
            if not b or b is w.imm.get(n) or (n in env and env[n].own): continue
            if any(n == mn and path[:len(fs)] == fs for mn, fs in muts): continue
            p = yield from w.place(T, x)
            if n not in env and type(b.slot.v) in PRIM:
                env[n] = B(w.slot(T, (yield from w.val(T, x)), n), False); names.add(n); continue
            if n in names: continue
            shallow = type(p[0].v) in (Box, Chan, Sender)
            yield from w.touch(T, p[0], False, p[1], e.line, deep=not shallow, acc=False); tg.append((p[0], False)); par += p[1]; env.setdefault(n, B(b.slot, False))
        return Clo([n for n, _ in getattr(e, 'ps', [])], e.b, list(env.items()), own, [t for t, m in tg if m]), tg, par

    def call_clo(w, T, b, e):
        c = b.slot.v
        if type(c) is not Clo: raise Stop('call')
        yield from w.touch(T, b.slot, False, [b.hold] if b.hold else [], e.line, deep=False)
        caps = [(n, B(x.slot, x.own, b.hold if not x.own else None)) for n, x in c.env]
        frame, passed = yield from w.args(T, w.marked(c.ps, e.args), e.line)
        for x in c.owned:
            if x.slot.dead: raise Bad('dead', e.line, f'`{x.slot.name}` {x.slot.dead}')
        return (yield from w.framed(T, [caps, frame, []], 1, passed, w.body(T, c.body.ss)))      # what it captured outlives the call

    def body(w, T, ss):
        r = None
        for i, s in enumerate(ss):
            if i == len(ss) - 1 and s.k == 'expr' and s.tail: r = yield from w.val(T, s.e, True)
            else: yield from w.stmt(T, s)
        return r

    def spawn(w, T, e):
        c, tg, par = yield from w.clo(T, e)
        w.multi = True; T.n += 1; K = Task(f'{T.id}.{T.n}', T)
        for _, b in c.env: w.share(b.slot)
        for t, _ in tg: w.share(t)
        K.hold = w.hold(K, tg, par, f'task {K.id}')
        K.env = [[(n, B(b.slot, b.own, None if b.own else K.hold)) for n, b in c.env], []]
        K.gen = w.task(K, c); K.gen.send(None); w.bump(T); w.add(K)
        if not e.detached and T.scopes: K.scope = T.scopes[-1]; K.scope.kids.append(K)
        return Fut(K)

    def task(w, T, c):
        try:
            try:
                yield from w.sync(T, 'start', None, 0)
                v = yield from w.body(T, c.body.ss)
            except (Throw, Cancel) as x: yield from w.fail(T, 0, x)
            yield from w.unwind(T, 0)
            T.res = w.slot(T, v, 'a result'); w.share(T.res)
        except Throw as x: T.err = x
        except Cancel as x: T.err = x
        w.unhold(T, T.hold); w.end(T)

    def end(w, T):
        T.done = True; T.h = hash((T.h, 'end'))
        if T.tmp: raise AssertionError('harness: leftovers ' + repr(T.tmp))

    def await_(w, T, f, line):
        if f.ch:
            yield from w.sync(T, 'recv', f.ch, line)
            s, vc = f.ch.q.pop(0); w.join_vc(T, vc); T.h = hash((T.h, f.ch.wh)); f.ch.wh = hash((T.h, 'r'))
            v = s.v; s.dead = 'was received'
            if getattr(v, 'home', None) is s: v.home = None
            return v
        K = f.task
        yield from w.sync(T, 'await', K, line)
        w.join_vc(T, K.vc); T.h = hash((T.h, K.h)); K.seen = True
        if K.err and any(isinstance(b, Defer) for blk in T.env for _, b in blk): w.hits.add('failed await')
        if K.err: raise Throw('cancelled' if isinstance(K.err, Cancel) else K.err.v)
        s = K.res; v = s.v; s.dead = 'was awaited'
        if getattr(v, 'home', None) is s: v.home = None
        return v

    # ------------------------------------------------------------ statements
    def block(w, T, b, f=None):
        d = len(T.env); T.env.append([])
        try:
            for s in b.ss: yield from w.stmt(T, s, f)
        except (Throw, Cancel) as x: yield from w.fail(T, d, x)
        yield from w.unwind(T, d)

    def stmt(w, T, s, f=None):
        """a statement; what it left unnamed ends with it, also when it fails"""
        w.fuel -= 1
        if w.fuel < 0: raise Stop('fuel')
        mark = len(T.tmp)
        try: yield from w.stmt_(T, s, f)
        except (Throw, Cancel) as x:
            if 'no-unwind' in w.mut and T.cancel: del T.tmp[mark:]; raise
            T.shield += 1
            try: yield from w.cleantmp(T, mark, x)
            finally: T.shield -= 1
        if len(T.tmp) > mark: yield from w.cleantmp(T, mark)

    def bind(w, T, n, b): T.env[-1].append((n, b))

    def stmt_(w, T, s, f):
        k, line = s.k, s.line
        if k == 'expr':
            if s.e.k in ('call', 'method'):
                r = yield from w.ev(T, s.e)
                if isinstance(r, Ref): yield from w.drop_ref(T, r)
            else: yield from w.val(T, s.e)
        elif k == 'own':
            v = yield from w.val(T, s.e, True); old = next((b for n, b in reversed(T.env[-1]) if n == s.x), None)
            if 'hide-shares' in w.mut and old and old.own and old.given and not old.slot.dead:
                yield from w.touch(T, old.slot, True, [], line); old.slot.v = v; old.given = False
                if type(v) not in PRIM: w.place_in(v, old.slot, line)
                if old.slot.sh: w.share(old.slot)
            else: w.bind(T, s.x, B(w.slot(T, v, s.x), True))
        elif k == 'borrow':
            if s.pat[0] != 'var': raise Stop('pattern')
            sl, h = yield from w.borrow(T, s.e, s.m, s.pat[1]); w.named(T, h); w.bind(T, s.pat[1], B(sl, False, h))
        elif k == 'drop':
            b = w.look(T, s.x)
            if not b: raise Stop('name')
            if b.own:
                if b.slot.dead: raise Bad('dead', line, f'`{s.x}` {b.slot.dead}')
                yield from w.end_owner(T, b, line, 'was dropped')
            else:
                h, b.hold = b.hold, None; b.slot = w.slot(T, None, s.x); b.slot.dead = 'was dropped'
                if h: T.tmp.append(h); T.tmp.pop(); yield from w.close(T, h)
        elif k == 'assign': yield from w.assign(T, s)
        elif k == 'if':
            c = yield from w.val(T, s.c); b = s.a if c else s.b
            if b: yield from w.block(T, b, f)
        elif k == 'while':
            while (yield from w.val(T, s.c)): yield from w.block(T, s.b, f)
        elif k == 'for': yield from w.for_(T, s, f)
        elif k == 'blockstmt': yield from w.block(T, s.b, f)
        elif k == 'scope': yield from w.scope(T, s, f)
        elif k == 'global':
            sl = w.slot(T, (yield from w.val(T, s.e, True)), s.x); w.share(sl); w.imm[s.x] = B(sl, True)
        elif k == 'defer':
            d = Defer(s.b, line); w.defers.append((T, d)); w.bind(T, '', d)
        elif k == 'throw':
            v = yield from w.val(T, s.e, True); raise Throw(show(v))
        elif k == 'try':
            sc = len(T.scopes)
            try: yield from w.block(T, s.b, f)
            except Throw as x: T.log.append(f'caught {x.v}')
            else: return
            if len(T.scopes) != sc: raise AssertionError('harness: scopes')
            yield from w.block(T, s.c, f)
        elif k == 'loan':
            r = yield from w.loan(T, s.e, f); raise Ret(r)
        else: raise Stop(k)

    def assign(w, T, s):
        v = yield from w.val(T, s.r, True); p = yield from w.place(T, s.l); r = None
        if not p:
            r = yield from w.ev(T, s.l)
            if not isinstance(r, Ref): raise Stop('assign')
            p = (r.slot, r.via, None)
        sl, via, b = p
        if s.op == '=' and b and b.own and sl.dead in ('was given away', 'was dropped'):
            if 'refill' in w.mut: b.slot = w.slot(T, v, s.l.x); return               # the old rules: an empty name could be filled again
            raise Bad('dead', s.line, f'`{s.l.x}` {sl.dead}')
        if b and b.given: b.given = False
        ver = None
        if s.op != '=':
            yield from w.touch(T, sl, False, via, s.line); ver = sl.ver              # the read step
            if type(sl.v) is not int or type(v) is not int: raise Stop('+=')
            v = sl.v + v if s.op == '+=' else sl.v - v
        yield from w.touch(T, sl, True, via, s.line)                                 # the write step
        if ver is not None and sl.ver != ver + 1: w.bad('lost', s.line, f'`{sl.name} {s.op}` wrote back a stale number')
        for x in owned_slots(sl)[1:]: x.dead = 'was replaced'
        old = sl.v
        if getattr(old, 'home', None) is sl: old.home = None
        sl.v = v
        if type(v) not in PRIM: w.place_in(v, sl, s.line)
        if sl.sh: w.share(sl)
        if r: yield from w.drop_ref(T, r)

    def for_(w, T, s, f):
        d = len(T.env); T.env.append([])
        try:
            if s.mode == 'own':
                v = yield from w.val(T, s.e, True)
                if type(v) is not Arr: raise Stop('for')
                for sl in v.e:
                    x = sl.v; sl.dead = 'was taken by the loop'
                    if getattr(x, 'home', None) is sl: x.home = None
                    T.env.append([(s.pat[1], B(w.slot(T, x, s.pat[1]), True))])
                    yield from w.block(T, s.b, f); yield from w.unwind(T, d + 1)
            else:
                sl, h = yield from w.borrow(T, s.e, s.mode == 'mut', 'the loop')
                if type(sl.v) is not Arr or s.pat[0] != 'var': raise Stop('for')
                w.named(T, h); w.bind(T, ' loop', B(sl, False, h)); i = 0
                while i < len(sl.v.e):
                    x = sl.v.e[i]; i += 1
                    T.env.append([(s.pat[1], B(x, False, w.hold(T, [(x, s.mode == 'mut')], [h], s.pat[1])))])
                    yield from w.block(T, s.b, f); yield from w.unwind(T, d + 1)
        except (Throw, Cancel) as x: yield from w.fail(T, d, x)
        yield from w.unwind(T, d)

    def cancel_kids(w, T, S):
        if S.kids and not w.cv: raise NeedCancel()             # even if all are done here: in another order one may not be
        ks = [k for k in S.kids if not k.done and not k.cancel]
        if ks:
            yield from w.sync(T, 'cancel', S, 0, check=False)
            T.h = hash((T.h, tuple(k.cancel or k.done and 2 for k in S.kids)))
            for k in S.kids:
                if not k.done: k.cancel = True

    def join(w, T, S, line, shield=False, failed=False):
        if 'nojoin' in w.mut or failed and 'nojoin-error' in w.mut: S.over = True; return
        T.shield += shield
        try: yield from w.sync(T, 'join', S, line)
        finally: T.shield -= shield
        for k in S.kids: w.join_vc(T, k.vc); T.h = hash((T.h, k.h))
        S.over = True

    def scope(w, T, s, f):
        S = Scope(); T.scopes.append(S); d = len(T.env); T.env.append([]); lent = None
        try:
            for x in s.b.ss: yield from w.stmt(T, x, f)
            yield from w.unwind(T, d)                                   # locals end first, tasks may still run
            yield from w.join(T, S, s.b.end)
        except (Throw, Cancel) as x:
            # the doc: "Leaving a scope by an error cancels its tasks, then waits for them. Only then do the borrows end."
            yield from w.cancel_kids(T, S)
            try: yield from w.fail(T, d, x)
            except (Throw, Cancel) as e: x = e
            if 'early-free' in w.mut:
                for blk in T.env:
                    for n, b in blk:
                        if isinstance(b, B) and b.own and not b.slot.dead: w.kill(b.slot, 'was freed early')
            yield from w.join(T, S, 0, True, True); T.scopes.pop(); raise x
        except Ret as x: lent = x; yield from w.join(T, S, 0, True)       # `loan` out of a scope: the tasks finish first
        T.scopes.pop()
        for k in S.kids:
            if k.err and not k.seen: k.seen = True; yield from w.fail(T, d, Throw('cancelled' if isinstance(k.err, Cancel) else k.err.v))
        if lent: raise lent

    # ------------------------------------------------------------ the whole program
    def build(w, T, v):
        if isinstance(v, list): return Arr([w.slot(T, w.build(T, x), '[]') for x in v])
        if isinstance(v, dict):
            fs = {k: w.slot(T, w.build(T, x), k) for k, x in v.items() if k != '_'}; return Obj(v['_'], fs, list(fs.values()))
        return v

    def root(w, T, g):
        T.env = [[(n, B(w.slot(T, w.build(T, v), n), True)) for n, v in g.items()]]; err = None
        w.multi = False
        try:
            try:
                for s in w.main: yield from w.stmt(T, s)
            except (Throw, Cancel) as x: err = x
            # what the caller sees: the names of the program's own block, before they end
            w.snap = tuple((n, show(b.slot.v)) for n, b in T.env[0] if isinstance(b, B) and b.own and not b.slot.dead)
            if err: yield from w.fail(T, 0, err)
            else: yield from w.unwind(T, 0)
        except (Throw, Cancel) as x: err = x
        w.snap += (('failed', 'cancelled' if isinstance(err, Cancel) else repr(err.v) if err else ''),)
        w.end(T)
        if 'exit-early' in w.mut:
            left = [K.id for K in w.order if not K.done]
            if left: raise Bad('outlived', 0, f'the program ended while {", ".join(left)} still had work')

    def finish(w):
        """nothing left to run: every defer exactly once, every lock open"""
        for T, d in w.defers:
            if (d.runs, d.full) != (1, 1): w.bads.append(('defer', d.line, f'a `defer` of {T.id} started {d.runs} times and finished {d.full} times'))
        for b in w.boxes:
            if b.owner: w.bads.append(('lock', 0, f'{b.owner} ended without opening its lock'))

    def outcome(w):
        return (w.snap, tuple((t.id, tuple(t.log)) for t in sorted(w.order, key=lambda t: t.id) if t.log), tuple((b.n, show(b.slot.v)) for b in sorted(w.boxes, key=lambda b: b.n)))

    # ------------------------------------------------------------ choices
    def choices(w, kill):
        live = [T for T in w.order if not T.done]
        if w.N is None:
            en = [T.id for T in live if w.enabled(T)]
            if not w.cv:
                for T in live:                                  # commutes with every other step: no need to try orders
                    if T.op[0] in ('begin', 'start', 'await', 'join') and w.enabled(T): return [T.id]
        else:
            mnt = set()
            for t in w.mounted:
                T = w.tasks[t]
                if not T.done and (w.enabled(T) or w.policy == 'blocking' and T.op[0] == 'lock'): mnt.add(t)
            w.mounted = mnt
            en = [T.id for T in live if w.enabled(T) and (T.id in mnt or len(mnt) < w.N)]
        if kill and w.kills < kill:
            en += ['!' + T.id for T in live if not T.cancel and w.stoppable(T)]
        return en

    def stoppable(w, T): return T.scope is not None or T.id == 'm'        # nobody can cancel a detached task

    def step(w, c):
        if c[0] == '!': w.tasks[c[1:]].cancel = True; w.kills += 1; w.trace.append(f'cancel {c[1:]}'); return
        T = w.tasks[c]; w.trace.append((c,) + T.op)
        if T.scope and T.scope.over: w.bad('outlived', T.op[2], f'{T.id} still runs after its scope ended')
        T.h = hash((T.h, 'step'))
        try: T.gen.send(None)
        except StopIteration: pass
        except Bad as b: w.bads.append((b.kind, b.line, str(b))); raise
        if w.N is not None:
            w.mounted.add(c)
            if T.done or T.op[0] in SUSPEND and (w.policy == 'always' or T.op[0] == 'io' or not w.enabled(T) and not (w.policy == 'blocking' and T.op[0] == 'lock')): w.mounted.discard(c)

    def key(w): return (tuple(sorted((T.id, T.h, T.cancel) for T in w.order)), w.kills, frozenset(w.mounted) if w.N is not None else None)


class Result:
    def __init__(s):
        s.states = s.runs = s.stops = 0; s.outcomes, s.deadlocks, s.bads, s.cut, s.paths, s.maxtasks = {}, {}, {}, False, 0, 0; s.hits = {}
    def __repr__(s): return f'{s.states} states, {s.paths} schedules, {len(s.outcomes)} outcomes, {len(s.deadlocks)} deadlocks, bad {sorted({k for k, _ in s.bads})}'


def explore(prog, globals_=None, kill=0, limit=20000, first=False, cache=True, **kw):
    """every schedule of a program. kill=1: also a cancel of any one task (or the program) at any moment"""
    kw = dict(kw); cv = kw.pop('cv', False) or kill > 0
    while True:
        try: return _explore(prog, globals_, kill, limit, first, cache, dict(kw, cv=cv))
        except NeedCancel: cv = True

def _explore(prog, globals_, kill, limit, first, cache, kw):
    R = Result(); stack, seen, edges = [([], None)], set(), {}; root = None; leaf = 0
    while stack:
        pre, last = stack.pop(); w = World(prog, globals_, **kw); R.runs += 1; path = []
        try:
            for c in pre: w.step(c); path.append(c)
            while True:
                k = w.key() if cache else tuple(path)
                if last is not None: edges[last].append(k)
                else: root = k
                if k in seen: break
                seen.add(k); R.states += 1; edges[k] = []
                if R.states > limit: R.cut = True; return R
                cs = w.choices(kill)
                live = [T for T in w.order if not T.done]
                if live and not [c for c in cs if c[0] != '!']:
                    R.deadlocks.setdefault(tuple(sorted(f'{T.id}:{T.op[0]}' for T in live)), list(path))
                if not live:
                    w.finish(); R.outcomes.setdefault(w.outcome(), list(path)); R.maxtasks = max(R.maxtasks, len(w.order)); break
                if not cs: break
                for c in cs[1:]: stack.append((path + [c], k))
                last = k; w.step(cs[0]); path.append(cs[0])
        except Bad: leaf += 1; edges.setdefault(last, []).append(leaf)
        except (Stop, RecursionError) as x: R.stops += 1; R.why = str(x); leaf += 1; edges.setdefault(last, []).append(leaf)
        for x in w.hits: R.hits[x] = R.hits.get(x, 0) + 1
        for kind, line, msg in w.bads: R.bads.setdefault((kind, line), (msg, list(path), list(w.trace)))
        if first and R.bads: return R
    n = {}; st = [root]                                   # complete schedules = paths through the state graph
    while st:
        k = st[-1]
        if k in n: st.pop(); continue
        todo = [x for x in edges.get(k, ()) if x not in n and not isinstance(x, int)]
        if todo: st += todo
        else: n[k] = sum(1 if isinstance(x, int) else n[x] for x in edges.get(k, ())) or 1; st.pop()
    R.paths = n[root]
    return R


def random_run(prog, globals_, rng, kill=0, **kw):
    """one random schedule -> (world, how it ended)"""
    w = World(prog, globals_, cv=True, **kw); sticky = rng.random(); last = None; path = []
    pk = rng.random() * .2 if kill else 0
    try:
        while True:
            cs = w.choices(kill)
            if not any(not T.done for T in w.order): w.finish(); return w, 'done', path
            run = [c for c in cs if c[0] != '!']; ks = [c for c in cs if c[0] == '!']
            if not run and not ks: return w, 'deadlock', path
            c = rng.choice(ks) if ks and (not run or rng.random() < pk) else last if last in run and rng.random() < sticky else rng.choice(run)
            last = c; path.append(c); w.step(c)
    except Bad: return w, 'bad', path
    except (Stop, RecursionError): return w, 'stop', path


def explain(trace):
    """a schedule in words"""
    out = []
    for t in trace:
        if isinstance(t, str): out.append(t); continue
        c, op, a, line = t
        if op in ('read', 'write'): a = f' {a}'
        elif isinstance(a, (Box, Chan)): a = f' {a.n}'
        elif isinstance(a, Task): a = f' {a.id}'
        else: a = ''
        out.append(f'{c}: {op}{a}' + (f' (line {line})' if line else ''))
    return out


def load(src, prelude=''):
    c, f, _ = parse(prelude) if isinstance(prelude, str) else prelude
    c2, f2, m = parse(src); return {**c, **c2}, {**f, **f2}, m
