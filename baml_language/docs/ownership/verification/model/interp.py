"""Interpreter with a memory oracle. It does not know the checker's rules or any static path.

Memory is slots. A slot holds a number, a string, or an object whose fields/elements are slots.
A borrow is a pointer to a slot. A view's borrowed field IS the original slot.
It raises Bad when something really goes wrong:
  dead      a slot is used after its value was given away, dropped, or its owner ended
  race      a live borrow really points at memory that somebody else changes, or that somebody
            else reads while the borrow may change it (tasks count as live until awaited or scope end)
  2-owners  one object sits in two live owning slots
  frozen    a finished object's non-`mut` field changed
  once      a closure gave the same value away twice
Real indexes and real branches are used, so it is exact where the checker is approximate.
A bad index, a second lock in one task and a refused call are errors like any `throw`: cleanup runs, and a `catch` gets them.
Too many steps, or a type that makes no sense, ends the program quietly.
Anything the interpreter can't run raises Unsupported, which nothing here catches.
"""
from contextlib import contextmanager
import operator
from syntax import N, parse, at, free, scoped, subst

OPS = {'+': operator.add, '-': operator.sub, '*': operator.mul, '<': operator.lt, '>': operator.gt, '<=': operator.le, '>=': operator.ge, '==': operator.eq, '!=': operator.ne}
BODIES = {'blockstmt', 'if', 'while', 'for', 'walk', 'match', 'try', 'scope', 'spawn', 'defer', 'lambda'}          # their blocks run for what they do


class Bad(Exception):
    def __init__(s, kind, line, msg): super().__init__(f'{kind} at line {line}: {msg}'); s.kind, s.line = kind, line


class Stop(Exception): pass          # wrong types, or the step limit


class Unsupported(Exception): pass


class Slot:
    __slots__ = ('v', 'dead', 'name')
    def __init__(s, v, name=''): s.v, s.dead, s.name = v, '', name


class Obj:
    __slots__ = ('c', 'f', 'home', 'own', 'mb', 'ended')       # own: slots it owns, mb: slots it borrows for change
    def __init__(s, c, f, own=(), mb=()): s.c, s.f, s.home, s.own, s.mb, s.ended = c, f, None, own, mb, False


class Arr:
    """`bor`: elements a list built under `borrow` only borrows; `mb`: the ones it borrows for change"""
    __slots__ = ('e', 'home', 'bor', 'mb', 'k')      # k: a map's keys, one per element
    def __init__(s, e, bor=(), mb=(), k=None): s.e, s.home, s.bor, s.mb, s.k = e, None, bor, mb, k
    own = property(lambda s: [x for x in s.e if not any(x is y for y in s.bor)])


class Clo:
    def __init__(s, ps, types, body, env, owned): s.ps, s.types, s.body, s.env, s.owned, s.home, s.mb = ps, types, body, env, owned, None, []


class FnRef:                          # a declared function used as a value
    def __init__(s, f): s.f = f


class Box:                            # Mutex contents, shared by handles
    def __init__(s, slot): s.slot = slot


class Fut:
    def __init__(s, v, holds): s.v, s.holds, s.home = v, holds, None


class Ref:
    """what evaluating a borrow gives: slots pointed at, may-change, and the borrow it came through"""
    def __init__(s, slot, mut, via, targets=None, park=()):
        s.new = None; s.fz = False; s.park = list(park); s.slot, s.mut, s.via, s.targets = slot, mut, via, targets if targets is not None else [(slot, mut)]


class Hold:
    """a live borrow"""
    __slots__ = ('targets', 'parents', 'name', 'live', 'fz', 'park', 'new', 'n')      # new: the unnamed value this borrow keeps alive
    def __init__(s, targets, parents, name, park=()): s.new = None; s.fz, s.park = False, list(park); s.targets, s.parents, s.name, s.live = targets, parents, name, True


def kids(v):
    if isinstance(v, Obj): return list(v.f.values())
    if isinstance(v, Arr): return v.e
    if isinstance(v, Clo): return [b.slot for b in v.env.values() if isinstance(b, B)]
    return []


def region(slot, writing=False):
    """slots reachable from here; for writing, a view's look-only parts don't count"""
    out, st = {}, [slot]
    while st:
        s = st.pop()
        if id(s) in out: continue
        out[id(s)] = s
        ks = kids(s.v)
        if writing and isinstance(s.v, (Obj, Arr)): ks = [k for k in ks if k in s.v.own or k in s.v.mb]
        if writing and isinstance(s.v, Clo): ks = [b.slot for b in s.v.owned] + s.v.mb
        st += ks
    return out


class B:
    """a name: its slot, whether it owns it, and its live borrow"""
    def __init__(s, slot, own, hold=None, mut=True, ty=None): s.slot, s.own, s.hold, s.mut = slot, own, hold, mut


class Env(dict):
    """names of one block; a shadowed name stays alive until the block ends"""
    def __setitem__(s, k, v):
        if k in s:
            old = list(s.items()); s.clear()
            for a, b in old: dict.__setitem__(s, (a, len(s)) if a == k else a, b)
        dict.__setitem__(s, k, v)


class Defer:
    """a cleanup block, and the names it could see"""
    def __init__(s, body, names): s.body, s.names = body, names
    hold = None; own = False


class Park:
    """what a function that ended in `loan` still has to do: its names and defers"""
    def __init__(s, envs, start):
        s.envs, s.start, s.n = envs, start, 0
        s.mine, s.inner, s.keep = [], set(), []             # borrows that go through this loan; loans it passed on, whose cleanups run first


OWNS, MUT, LOOK = 3, 2, 1


class Interp:
    lax = False                       # True: a `match` on a function ignores its kind, to show that it matters
    unchecked = False                 # True: skip the run-time check of a dynamic call, to show it is needed
    def __init__(self, prelude, src, tasks_late=False, fuel=4000, pick=0):
        c0, f0, _ = parse(prelude) if isinstance(prelude, str) else prelude
        self.cls, self.fns = dict(c0), dict(f0)
        c, f, self.main = parse(src)
        self.cls.update(c); self.fns.update(f)
        self.holds, self.env, self.fuel, self.scopes, self.late = [], [Env()], fuel, [], tasks_late
        self.temps = []; self.stack, self.parked, self.log, self.running = [], [], [], []; self.flips = [1, 0]; self.globals, self.made = {}, 0

    def run(self, globals_=None):
        for n, v in (globals_ or {}).items(): self.env[-1][n] = B(self.newslot(self.build(v), n), True)
        for s in self.main:                             # they are there before anything runs
            if s.k == 'global': self.globals[s.x] = B(self.newslot(self.val(s.e, True), s.x), False, None, False)
        try:
            for s in self.main: self.stmt(s)
        except Jump: pass                               # nobody caught it

    def build(self, v):
        if isinstance(v, list): return Arr([self.newslot(self.build(x)) for x in v])
        if isinstance(v, dict):
            v = dict(v); c = v.pop('_'); fs = {k: self.newslot(self.build(x), k) for k, x in v.items()}
            return Obj(c, fs, tuple(fs.values()))
        return v

    # ---- memory
    def newslot(self, v, name=''):
        s = Slot(v, name); self.place_in(v, s, 0); return s

    def place_in(self, v, s, line):
        if isinstance(v, (Obj, Arr, Clo, Fut)):
            h = v.home
            if h is not None and h is not s and h.v is v and not h.dead:
                raise Bad('2-owners', line, f'one value owned by `{h.name}` and `{s.name}`')
            v.home = s

    def anc(self, h):
        out, st = set(), [x for x in h if x] if isinstance(h, list) else [h] if h else []
        while st:
            x = st.pop()
            if id(x) in out: continue
            out.add(id(x)); st += x.parents
        return out

    def touch(self, slot, write, via, line, deep=True):
        """someone reads or changes `slot`, reached through borrow `via` (None = the owner)"""
        if slot.dead: raise Bad('dead', line, f'`{slot.name}` {slot.dead}')
        mine = region(slot, write) if deep else {id(slot): slot}
        for s in mine.values():
            if s.dead: raise Bad('dead', line, f'`{s.name}` {s.dead}')
        ok = self.anc(via)
        for p, end in self.running:                     # a waiting cleanup, against what the caller did meanwhile
            thru = {id(h) for h in p.mine}
            for sl, reg, w, a, ln, by in self.log[p.start:end]:
                if (w or write) and not (a & thru) and not (by & p.inner) and (id(sl) in mine or id(slot) in reg):
                    raise Bad('race', ln, f'{"change" if w else "read"} of `{sl.name}` while a cleanup that uses it was waiting')
        if self.parked: self.log.append((slot, mine, write, ok, line, {id(q) for q, _ in self.running}))
        if write:
            for h in self.holds:
                if h.live and id(h) in ok:
                    for t, m in h.targets:
                        if not m and (id(t) in mine or id(slot) in region(t)):
                            raise Bad('race', line, f'`{slot.name}` changed through `{h.name}`, which is only a look')
        for h in self.holds:
            if not h.live or id(h) in ok: continue
            for t, m in h.targets:
                if not (m or write): continue
                if id(t) in mine or id(slot) in region(t, m):
                    raise Bad('race', line, f'{"change" if write else "read"} of `{slot.name}` while `{h.name}` holds it')

    def cleanup(self, slot, via=None):
        """run the `drop` of what is in this slot, then of everything it owns"""
        v = slot.v; go = []
        if slot.dead: return
        if isinstance(v, Obj):
            f = self.cls[v.c].methods.get('drop')
            if f and f.drops:
                if v.ended: raise Bad('2-drops', f.line, f'`{v.c}` was cleaned up twice')
                v.ended = True; go.append(lambda: self.inside([{'self': B(slot, True, via)}], lambda: self.block(f.body)))
        own = v.own if isinstance(v, (Obj, Arr)) else [b.slot for b in v.owned] if isinstance(v, Clo) else ()
        if isinstance(v, Obj) and v.c in self.cls:       # in the order the class declares them, not the order they were written
            at = {id(v.f[n]): i for i, n in enumerate(self.cls[v.c].fields) if n in v.f}; own = sorted(own, key=lambda s: at.get(id(s), len(at)))
        self.each(go + [lambda s=s: self.cleanup(s, via) for s in own])

    def kill(self, slot, why, clean=True):
        if slot.dead: return
        def end():
            slot.dead = why
            v = slot.v
            own = v.own if isinstance(v, (Obj, Arr)) else [b.slot for b in v.owned] if isinstance(v, Clo) else ()
            for s in own: self.kill(s, why, False)
        self.each([lambda: clean and self.cleanup(slot), end])

    # ---- names
    def look(self, n):
        for d in reversed(self.env):
            if n in d: return d[n]
        return self.globals.get(n)

    def each(self, todo, err=None):
        """do all of it, also when a part fails. The newest error comes out, and the one it replaces is its `cause`"""
        for go in todo:
            try: go()
            except Jump as j: err = self.replace(err, j)
        if err: raise err

    @contextmanager
    def making(self):
        """collects what was made for a call or an object. If the rest of it fails, that goes away, last one first"""
        made = []
        try: yield made
        except Jump as j: self.each([lambda s=s: self.kill(s, 'was made for something that failed') for s in reversed(made)], j)

    def replace(self, old, new):
        """`new` comes out instead of `old`, which was on its way"""
        if old and old.k == 'throw':
            last = new
            while last.cause: last = last.cause
            last.cause = old
        elif old: self.lost(old.r)
        return new

    def lost(self, r):
        """a result that an error kept from its caller ends with the statement"""
        if not isinstance(r, Ref): self.temps.append(Slot(r, 'a result nobody got'))
        elif r.new: self.temps.append(r.new)

    def then(self, go, end):
        """go, and then end, also when go leaves early"""
        out = []
        try: self.each([lambda: out.append(go()), end])
        except Jump:
            for r in out: self.lost(r)
            raise
        return out[0]

    def inside(self, env, go):
        """go, with only these names"""
        self.stack.append(self.env); keep = self.scopes, self.temps; self.env, self.scopes, self.temps = env, [], []
        try: go()
        finally: self.env = self.stack.pop(); self.scopes, self.temps = keep

    def end_env(self, line):
        d = self.env[-1]
        def end(n, b):
            try:
                if isinstance(b, Defer): self.inside([b.names], lambda: self.block(b.body))
                elif b.own:
                    if not b.slot.dead: self.end_owner(b, line, 'ended with its block')
                elif b.hold: self.release(b.hold)
            finally: del d[n]
        def rest():
            self.env.pop(); self.holds = [h for h in self.holds if h.live]
            self.endtmp()
        self.each([lambda n=n, b=b: end(n, b) for n, b in reversed(list(d.items()))] + [rest])          # one reverse order for names and defers

    def end_envs(self, line, down=0, err=None):
        """end the blocks above the first `down`"""
        self.each([lambda: self.end_env(line)] * (len(self.env) - down), err)

    def release(self, h):
        s, h.new = h.new, None; ps, h.park = h.park, []
        def end(): h.live = False
        self.each([lambda: s and self.cleanup(s, h), lambda: s and self.kill(s, 'ended with its name', False), end, lambda: self.close(ps)])

    def close(self, ps):
        """the loan is over: run what the functions that made it left behind"""
        def end(p):
            self.running.append((p, len(self.log)))
            try: self.inside(p.envs, lambda: self.end_envs(0))
            finally: self.running.pop(); self.parked.remove(p)
        self.each([lambda p=p: end(p) for p in ps])

    def park(self, r):
        """the function ended in `loan`. Its names are done; its defers and values wait"""
        for d in self.env:
            for b in d.values():
                if b.hold and not any(p and p.name == 'lock' for p in b.hold.parents): b.hold.live = False
        via = [v for v in (r.via if isinstance(r.via, list) else [r.via]) if v]
        for i, h in enumerate(via):
            if h.name == 'lock':
                via[i] = self.hold(h.targets, [h], 'the lock'); self.env[0]['#lock'] = B(h.targets[0][0], False, via[i])
        p = Park(self.env, len(self.log)); self.made += 1; p.n = self.made; p.mine = [b.hold for d in self.env for b in d.values() if b.hold]; self.parked.append(p)
        for q in r.park: p.inner |= {id(q)} | q.inner; p.keep.append(q)
        return Ref(r.slot, r.mut, via, r.targets, r.park + [p])

    def end_owner(self, b, line, why):
        mine = region(b.slot)
        for h in self.holds:
            if h.live and any(id(t) in mine for t, _ in h.targets if t in self.owned_slots(b.slot)):
                raise Bad('dead', line, f'`{b.slot.name}` {why} while `{h.name}` still points into it')
        self.kill(b.slot, why)

    def owned_slots(self, slot):
        out, st = [], [slot]
        while st:
            s = st.pop(); out.append(s); v = s.v
            st += list(v.own) if isinstance(v, (Obj, Arr)) else [b.slot for b in v.owned] if isinstance(v, Clo) else []
        return out

    # ---- places -> (slot, via, frozen, mut)
    def settle(self, e):
        """a place whose indexes are worked out now, so that what is in the `[ ]` runs only once"""
        r = e
        while r.k in ('field', 'index'): r = r.e
        if r is e or r.k != 'var' or not self.look(r.x): return e
        if e.k == 'field': return N('field', e.line, e=self.settle(e.e), f=e.f)
        return N('index', e.line, e=self.settle(e.e), i=N('int', e.line, v=self.val(e.i)))

    def at(self, v, i):
        if not isinstance(v, Arr): raise Stop
        if v.k is not None: i = v.k.index(i) if i in v.k else -1
        if not isinstance(i, int): raise Stop
        if not 0 <= i < len(v.e): raise Jump('throw', 'no such element')
        return v.e[i]

    def place(self, e):
        if e.k == 'var':
            b = self.look(e.x)
            return (b.slot, b.hold, bool(b.hold and b.hold.fz), b.mut) if b else None
        if e.k == 'field':
            p = self.place(e.e)
            if not p: return None
            self.alive(p[0], e.line)
            if not isinstance(p[0].v, Obj): raise Stop
            c = self.cls[p[0].v.c]
            if e.f not in p[0].v.f: raise Stop
            return (p[0].v.f[e.f], p[1], p[2] or not c.fields[e.f][0], p[3])
        if e.k == 'index':
            p = self.place(e.e)
            if not p: return None
            self.alive(p[0], e.line)
            return (self.at(p[0].v, self.val(e.i)), p[1], p[2], p[3])

    def alive(self, s, line):
        if s.dead: raise Bad('dead', line, f'`{s.name}` {s.dead}')

    # ---- expressions: val() gives a value ready to be stored; borrow() gives a Ref
    def val(self, e, take=False):
        p = self.place(e)
        if p:
            s = p[0]; v = s.v
            if isinstance(v, (int, str, Box, FnRef)) or v is None:
                self.touch(s, False, p[1], e.line, deep=False); return v
            if take:
                self.touch(s, True, p[1], e.line)
                if e.k == 'var' and self.look(e.x).own: s.dead = 'was given away'; self.unhome(v, s)
                return v                              # taking a part leaves the old owner in place
            self.touch(s, False, p[1], e.line); return v
        k = e.k
        if k in ('int', 'str'): return e.v
        if k == 'null' or k == 'perm': return None
        if k == 'var' and e.x in self.fns: return FnRef(self.fns[e.x])
        if k == 'bin' and 'null' in (e.l.k, e.r.k): return int((self.val(e.r if e.l.k == 'null' else e.l) is None) == (e.op == '=='))
        if k == 'bin':
            return self.apply(e.op, self.val(e.l), self.val(e.r), e.line)
        if k == 'array':
            ks, new = getattr(e, 'keys', None), []
            with self.making() as out:
                for i, (m, x) in enumerate(e.es):
                    if m != '...': out.append(self.newslot(self.val(x, True), '[]')); new.append(ks and ks[i]); continue
                    a = self.spread(x)
                    if not isinstance(a, Arr): raise Stop
                    out += [self.newslot(s, '[]') for s in a.e]; new += a.k or [None] * len(a.e)
            if ks:                                  # a later key wins
                keep = {n: i for i, n in enumerate(new)}; out = [out[i] for i in keep.values()]; new = list(keep)
            return Arr(out, k=new if ks else None)
        if k == 'lit': return self.lit(e, False, False)[0]
        if k == 'lambda': return self.clo(e)[0]
        if k == 'spawn': return self.spawn(e)
        if k == 'await':
            v = self.val(e.e, True)
            if not isinstance(v, Fut): raise Stop
            for h in v.holds: h.live = False
            d = v.v() if v.v else [None, None]; err, d[1] = d[1], None
            if err: raise err
            return d[0]
        if k == 'var': raise Unsupported(f'line {e.line}: no name `{e.x}`')
        r = self.ev(e)
        if isinstance(r, Ref):
            self.touch(r.slot, take and not isinstance(r.slot.v, (int, str)), r.via, e.line)
            v = r.slot.v; return self.then(lambda: v, lambda: self.close(r.park))
        return r

    def apply(self, op, a, b, line):
        if a is None or b is None: raise Stop
        if op not in OPS or type(a) not in (int, str) or type(a) is not type(b) or isinstance(a, str) and op in '-*': raise Unsupported(f'line {line}: `{op}` on these values')
        r = OPS[op](a, b); return int(r) if isinstance(r, bool) else r

    def spread(self, x, named=()):
        """the pieces of x as values; it is used up if one of them is more than a number or a string"""
        x = self.settle(x); p = self.place(x); v = p[0].v if p else None
        if p and isinstance(v, (Arr, Obj)):
            self.alive(p[0], x.line); ps = v.e if isinstance(v, Arr) else [s for f, s in v.f.items() if f not in named]
            if all(isinstance(s.v, (int, str)) or s.v is None for s in ps):
                self.touch(p[0], False, p[1], x.line)
                r = [s.v for s in ps]
                if isinstance(v, Obj): return {f: s.v for f, s in v.f.items() if f not in named}
                a = Arr([], k=v.k); a.e = r; return a
        v = self.val(x, True)
        if isinstance(v, Arr):
            r = []
            for s in v.e: r.append(s.v); self.unhome(s.v, s); s.dead = 'was spread'
            a = Arr([], k=v.k); a.e = r; return a
        if not isinstance(v, Obj): raise Stop
        r = {}
        for f, s in v.f.items():
            if f in named: self.kill(s, 'ended when its object was spread')
            else: r[f] = s.v; self.unhome(s.v, s); s.dead = 'was spread'
        return r

    def fits(self, pt, v):
        return isinstance(v, Arr) and v.k is None and (len(v.e) == len(pt[2]) or pt[3] is not None and len(v.e) >= len(pt[2]))

    def split(self, pt, xs):
        """(one per name, what is left in the middle)"""
        n, k = pt[1], len(pt[2]) - pt[1]; return xs[:n] + xs[len(xs) - k:], xs[n:len(xs) - k]

    def unhome(self, v, s):
        if isinstance(v, (Obj, Arr, Clo, Fut)) and v.home is s: v.home = None

    def lit(self, e, borrow, mut):
        """(object, targets, parents, what waits)"""
        with self.making() as own: return self.lit_(e, borrow, mut, own)

    def lit_(self, e, borrow, mut, own):
        fs, tg, par, pk = {}, [], [], []; ls = e.k == 'array'
        if not borrow and not ls and any(n == '...' for n, _, _ in e.fs):
            named = {n for n, _, _ in e.fs}
            for n, mk, x in e.fs:
                for q, w in (self.spread(x, named) if n == '...' else {n: self.val(x, True)}).items(): fs[q] = self.newslot(w, q); own.append(fs[q])
            return Obj(e.c, fs, tuple(fs.values())), [], [], []
        for n, mk, x in [(i, a, b) for i, (a, b) in enumerate(e.es)] if ls else e.fs:
            if mk == '...':
                q = self.place(x)
                if not q or not isinstance(q[0].v, Arr if ls else Obj): raise Stop
                self.touch(q[0], False, q[1], x.line)
                for i, sl in ([((n, i), sl) for i, sl in enumerate(q[0].v.e)] if ls else [(f, sl) for f, sl in q[0].v.f.items() if f not in {a for a, _, _ in e.fs}]):
                    if isinstance(sl.v, (int, str)) or sl.v is None: fs[i] = self.newslot(sl.v, '[]'); own.append(fs[i])
                    else: fs[i] = sl; tg.append((sl, False)); par.append(q[1])
                continue
            if borrow and mk != 'own': x = self.settle(x)
            p = self.place(x) if borrow and mk != 'own' else None
            if p and not isinstance(p[0].v, (int, str)):
                self.touch(p[0], mk == 'mut', p[1], x.line)
                m = mk == 'mut' or (mut and (ls or self.cls[e.c].fields[n][0]))       # what the view could really do with it
                fs[n] = p[0]; tg.append((p[0], mk == 'mut')); par.append(p[1])
            elif borrow and x.k in ('call', 'method'):
                r = self.ev(x)
                if isinstance(r, Ref) and not isinstance(r.slot.v, (int, str)):
                    fs[n] = r.slot; tg += r.targets; par += r.via if isinstance(r.via, list) else [r.via]; pk += r.park
                else:
                    if isinstance(r, Ref): self.close(r.park); r = r.slot.v
                    fs[n] = self.newslot(r, n); own.append(fs[n])
            elif borrow and x.k in ('lit', 'array'):
                o, t, pp, q = self.lit(x, True, mut); pk += q; fs[n] = self.newslot(o, n); own.append(fs[n]); tg += t; par += pp
            else: fs[n] = self.newslot(self.val(x, True), n); own.append(fs[n])
        targets = {id(t) for t, m in tg if m}
        if ls:
            es = list(fs.values()); bor = [s for s in es if not any(s is o for o in own)]
            return Arr(es, bor, [s for s in bor if id(s) in targets], getattr(e, 'keys', None)), tg, [q for q in par if q], pk
        return Obj(e.c, fs, tuple(own), tuple(s for s in fs.values() if s not in own and id(s) in targets)), tg, [q for q in par if q], pk

    def hold(self, targets, parents, name, park=()):
        h = Hold(targets, [q for p in parents if p for q in (p if isinstance(p, list) else [p]) if q], name, park); self.made += 1; h.n = self.made; self.holds.append(h)
        for p in h.park: p.mine.append(h)
        return h

    def borrow(self, e, mut, name):
        """evaluate under borrow: (slot, hold)"""
        p = self.place(e)
        if p:
            self.touch(p[0], mut, p[1], e.line)
            h = self.hold([(p[0], mut)], [p[1]], name); h.fz = p[2]; return p[0], h
        if e.k in ('lit', 'array'):
            o, tg, par, pk = self.lit(e, True, mut)
            s = self.newslot(o, name); h = self.hold(tg, par, name, pk); h.new = s; return s, h
        if e.k == 'lambda':
            c, tg, par = self.clo(e); s = self.newslot(c, name); h = self.hold(tg, par, name); h.new = s; return s, h
        r = self.ev(e)
        if isinstance(r, Ref):
            h = self.hold(r.targets, r.via if isinstance(r.via, list) else [r.via], name, r.park); h.new, h.fz = r.new, r.fz; return r.slot, h
        s = self.newslot(r, name); h = self.hold([], [], name); h.new = s; return s, h

    def ev(self, e):
        """calls and blocks; may give a Ref"""
        self.fuel -= 1
        if self.fuel < 0: raise Stop
        k = e.k
        if k == 'block':
            hs = []
            def go():
                r = None
                for i, s in enumerate(e.ss):
                    if i == len(e.ss) - 1 and s.k == 'expr' and s.tail: r = self.tail(s.e)
                    else: self.stmt(s)
                if not isinstance(r, Ref): return r
                pk = r.park; an = self.anc(r.via)
                for b in self.env[-1].values():
                    if b.hold and b.hold.park and id(b.hold) in an: pk, b.hold.park = b.hold.park + pk, []
                kept = None
                for b in self.env[-1].values():             # the value itself leaves, so the outer name keeps it
                    if b.hold and b.hold.new is r.slot: kept, b.hold.new = b.hold.new, None
                r = self.escape(r); r.new = kept; r.park = pk; hs.append(self.hold(r.targets, [r.via], 'the block value'))
                return r
            r = self.inblock(e, go)
            for h in hs: h.live = False
            return r
        if k == 'call':
            b = self.look(e.f)
            if b: return self.call_clo(b, e)
            if e.f == 'coin': self.flips.append(self.flips.pop(0)); return self.flips[-1]
            if e.f == 'replace' and e.f not in self.fns:      # on purpose: what a swap would do if the language had one
                p = self.place(e.args[0][1]); self.touch(p[0], True, p[1], e.line); v = self.val(e.args[1][1], True); old = p[0].v
                self.unhome(old, p[0]); p[0].v = v; self.place_in(v, p[0], e.line); return old
            if e.f in self.fns: return self.call(self.fns[e.f], e.args, None, e.line)
            self.let_go(self.args(e.args)); return None
        if k == 'method': return self.method(e)
        if k in ('field', 'index'):
            r = self.ev(e.e) if e.e.k in ('call', 'method', 'field', 'index') else self.val(e.e)
            if not isinstance(r, Ref): r = Ref(self.newslot(r, 'tmp'), True, None); self.temps.append(r.slot)
            v = r.slot.v
            if k == 'index':
                h = self.hold(r.targets, [r.via], 'this list'); i = self.val(e.i); h.live = False; t, fz = self.at(v, i), r.fz
            elif not isinstance(v, Obj) or e.f not in v.f: raise Stop
            else: t, fz = v.f[e.f], r.fz or not self.cls[v.c].fields[e.f][0]
            r = Ref(t, r.mut, r.via, park=r.park); r.fz = fz; return r
        return self.val(e)

    def tail(self, e):
        e = self.settle(e); p = self.place(e)
        if p and e.k == 'var' and not self.look(e.x).own:
            b = self.look(e.x); return Ref(p[0], b.mut, [b.hold], b.hold.targets if b.hold else [])
        r = e
        while p and r.k in ('field', 'index'): r = r.e
        if p and not self.look(r.x).own and not isinstance(p[0].v, (int, str)):       # a part of something borrowed is passed on as a borrow
            self.touch(p[0], False, p[1], e.line); b = self.look(r.x); return Ref(p[0], b.mut, [p[1]] if p[1] else [], [(p[0], b.mut)])
        if p or e.k not in ('call', 'method'): return self.val(e, True)
        return self.ev(e)

    def escape(self, r):
        """a Ref leaving a block keeps pointing at the same slots, through borrows that outlive it"""
        if isinstance(r, Ref):
            via = r.via if isinstance(r.via, list) else [r.via]
            here = {id(b.hold) for b in self.env[-1].values() if b.hold}
            out, st = [], [v for v in via if v]
            while st:
                h = st.pop()
                if id(h) in here: st += h.parents
                else: out.append(h)
            return Ref(r.slot, r.mut, out, r.targets, r.park)
        return r

    def call(self, f, args, recv, line):
        with self.making() as made: frame, tmp = self.frame(f, args, recv, line, made)
        r = self.enter(f, frame)
        if not isinstance(r, Ref): return self.then(lambda: r, lambda: self.each([lambda pk=pk: self.close(pk) for _, pk in tmp]))
        for n, pk in tmp:
            if any(n == q for _, q, _ in f.loans): r.park += pk
            else: held = self.hold(r.targets, [r.via], 'the result'); self.close(pk); held.live = False
        return r

    def frame(self, f, args, recv, line, made):
        """the parameters of a call, and what was passed straight in"""
        frame, items, ps = Env(), [], list(f.params)
        if recv is not None: items.append((ps.pop(0), '', recv))
        items += [(p, m, x) for p, (m, x) in zip(ps, args)]
        later, tmp = [], []                   # tmp: loans passed straight in, by parameter
        for (mode, n, t), mk, x in items:
            if mode == 'own' and isinstance(x, Ref):              # `own self` on an unnamed value
                self.touch(x.slot, True, x.via, line); v = x.slot.v; x.slot.dead = 'was given away'; self.unhome(v, x.slot); frame[n] = B(self.newslot(v, n), True); made.append(frame[n].slot)
            elif mode == 'own': frame[n] = B(self.newslot(self.val(x, True), n), True); made.append(frame[n].slot)
            elif isinstance(x, N) and self.place(x := self.settle(x)): later.append((mode, n, x))
            elif isinstance(x, N) and x.k != 'lambda':
                s, h = self.borrow(x, mode == 'mut', n); frame[n] = B(s, False, h, mode == 'mut')
                if h.park: tmp.append((n, h.park)); h.park = []
            else: later.append((mode, n, x))
        for mode, n, x in later:
            if isinstance(x, Ref): tmp.append((n, x.park)); s, h = x.slot, self.hold([(x.slot, mode == 'mut')], x.via if isinstance(x.via, list) else [x.via], n)
            else: s, h = self.borrow(x, mode == 'mut', n)
            frame[n] = B(s, False, h, mode == 'mut')
        return frame, tmp

    def enter(self, f, frame):
        """run a function's body with these names; what it lends is parked"""
        self.stack.append(self.env); self.env = [frame, Env()]
        def go():
            try: return self.fbody(f.body.ss, f)
            except Jump as x:
                if x.k == 'throw': raise
                return x.r
        try: return self.then(go, lambda: self.end_envs(f.body.end))
        except Ret as x: return self.park(x.r)
        finally: self.env = self.stack.pop()

    def fbody(self, ss, f):
        for i, s in enumerate(ss):
            if i == len(ss) - 1:
                if s.k == 'expr' and s.tail: return self.val(s.e, True) if f.ret != ('void',) else self.val(s.e)
                if s.k == 'if':
                    b = s.a if self.val(s.c) else s.b
                    if b:
                        return self.inblock(b, lambda: self.fbody(b.ss, f))
                    return None
                if s.k == 'match': return self.match_(s, f, lambda b: self.fbody(b.ss, f))
            self.stmt(s, f)

    def inblock(self, b, go):
        self.env.append(Env()); return self.then(go, lambda: self.end_env(b.end))         # a `lend` isn't a Jump: it leaves the names for park()

    def loan(self, e, f):
        need = f.ret_mut
        p = self.place(e)
        if p and e.k == 'var':
            b = self.look(e.x)
            if b.own or not b.hold: return Ref(p[0], need, [], [(p[0], need)])
            if any(id(b) == id(q) for q in self.env[0].values()): return Ref(p[0], need, [b.hold], [(p[0], need)])
            return Ref(p[0], b.mut or need, [b.hold], b.hold.targets if b.hold else [])
        if p: self.touch(p[0], need, p[1], e.line); return Ref(p[0], need, [p[1]] if p[1] else [])
        if e.k in ('lit', 'array'):
            o, tg, par, pk = self.lit(e, True, need); s = self.newslot(o, 'view'); h = self.hold(tg, par, 'the view', pk); h.new = s; self.env[-1]['#view'] = B(s, False, h)
            return Ref(s, need, [h], tg, pk)
        r = self.ev(e)
        return r if isinstance(r, Ref) else Ref(self.newslot(r, 'tmp'), need, [], [])

    def copy(self, v):
        if isinstance(v, Obj):
            fs = {k: self.newslot(self.copy(s.v), k) for k, s in v.f.items()}; return Obj(v.c, fs, tuple(fs.values()))
        if isinstance(v, Arr): return Arr([self.newslot(self.copy(s.v), '[]') for s in v.e], k=v.k and list(v.k))
        return v

    def method(self, e):
        pk = []; r = self.method_(e, pk)
        if isinstance(r, Ref): r.park += pk; return r
        return self.then(lambda: r, lambda: self.close(pk))

    def method_(self, e, pk):
        if e.r.k == 'var' and not self.look(e.r.x):
            if e.r.x == 'Mutex': return Box(self.newslot(self.val(e.args[0][1], True), 'boxed'))
            if e.r.x not in self.cls: raise Unsupported(f'line {e.line}: `{e.r.x}`')
            return self.call(self.cls[e.r.x].methods[e.name], e.args, None, e.line)
        recv = self.settle(e.r); p = self.place(recv)
        if not p:
            r = self.ev(e.r); recv = r if isinstance(r, Ref) else Ref(self.newslot(r, 'tmp'), True, [])
            if recv is not r: self.temps.append(recv.slot)
            pk += recv.park; recv.park = []
            p = (recv.slot, recv.via[0] if isinstance(recv.via, list) and recv.via else None, recv.fz, True)
        self.alive(p[0], e.line)
        v = p[0].v; n = e.name
        if n == 'clone' and not (isinstance(v, Obj) and n in self.cls[v.c].methods): self.touch(p[0], False, p[1], e.line); return self.copy(v)
        if n == 'call_dynamic':
            m = self.val(e.args[0][1], True); self.touch(p[0], False, p[1], e.line, deep=False); return self.call_dynamic(p, m, e.line)
        if isinstance(v, Box) and n == 'lock':
            self.touch(p[0], False, p[1], e.line, deep=False)
            if any(h.live and h.name == 'lock' and h.targets[0][0] is v.slot for h in self.holds): raise Jump('throw', 'locked twice')
            h = self.hold([(v.slot, True)], [p[1]], 'lock'); return Ref(v.slot, True, [h])
        if isinstance(v, Obj) and n in self.cls[v.c].methods:
            if self.cls[v.c].methods[n].drops:        # a value nobody named already has its slot
                self.kill(self.newslot(self.val(recv, True), 'dropped') if isinstance(recv, N) else p[0], 'was dropped'); return None
            if pk: recv.park = pk[:]; pk.clear()
            return self.call(self.cls[v.c].methods[n], e.args, recv, e.line)
        if not isinstance(v, Arr): raise Stop          # something only known while running turned out not to be a list
        if n == 'length': self.touch(p[0], False, p[1], e.line); return len(v.e)
        if n == 'for_each':
            f = e.args[0][1]; q = self.place(f)
            if f.k == 'lambda': clo, tg, par = self.clo(f)
            elif q and isinstance(q[0].v, Clo): clo, tg, par = q[0].v, [(q[0], False)], [q[1]]
            else: raise Unsupported(f'line {e.line}: `for_each` with this function')
            self.touch(p[0], False, p[1], e.line)
            a, b = self.hold([(p[0], False)], [p[1]], 'the walk'), self.hold(tg, par, 'closure')
            for s in list(v.e):
                fr = dict(clo.env); q = self.hold([(s, False)], [a], clo.ps[0]); fr[clo.ps[0]] = B(s, False, q, False); self.run_clo(clo, fr, b); q.live = False
            a.live = b.live = False; return None
        args = [self.val(x, True) for _, x in e.args]
        self.touch(p[0], True, p[1], e.line)
        if p[2]: raise Bad('frozen', e.line, f'`{n}` changed a frozen field')
        if n == 'take_all':
            old = Arr(v.e, v.bor, v.mb, v.k); v.e = []; v.k = v.k and []
            if old.bor: raise Bad('2-owners', e.line, 'a list made of borrows was taken as a value')
            return old
        if n == 'push': v.e.append(self.newslot(args[0], '[]')); return None
        if n in ('remove_at', 'pop'):
            i = args[0] if args else len(v.e) - 1
            if not 0 <= i < len(v.e): raise Jump('throw', 'no such element')
            if v.k: v.k.pop(i)
            s = v.e.pop(i); s.dead = 'was removed'; self.unhome(s.v, s); return s.v
        if n == 'swap':
            i, j = args
            if not (0 <= i < len(v.e) and 0 <= j < len(v.e)): raise Jump('throw', 'no such element')
            v.e[i], v.e[j] = v.e[j], v.e[i]; return None
        raise Unsupported(f'line {e.line}: `{n}`')

    # ---- closures and tasks
    def clo(self, e):
        """(closure, targets, parents): listed names as listed, everything else is a look"""
        env, own, tg, par = {}, [], [], []
        ps = [n for n, _ in getattr(e, 'ps', [])]
        used = {}
        for n, path, line in free(e.b, ps): used.setdefault(n, []).append(path)
        muts = [(n, fs) for m, n, fs in e.caps if m == 'mut']
        for m, n, fs in e.caps:
            b = self.look(n)
            if m == 'own':
                nb = B(self.newslot(self.val(N('var', e.line, x=n), True), n), True); own.append(nb); env[n] = nb
            else:
                p = self.place(at(e.line, n, fs)); self.touch(p[0], True, p[1], e.line); tg.append((p[0], True)); par.append(p[1])
                env[n] = B(b.slot, False, None, True)
        for n, us in used.items():
            b = self.look(n)
            if not b or n in env and env[n].own: continue
            for path in us:
                if any(n == mn and path[:len(fs)] == fs for mn, fs in muts): continue
                x = at(e.line, n, path); p = self.place(x)
                if n not in env and isinstance(b.slot.v, (int, str, Box)):
                    env[n] = B(self.newslot(self.val(x), n), False, None, False); continue
                self.touch(p[0], False, p[1], e.line); tg.append((p[0], False)); par.append(p[1])
                env.setdefault(n, B(b.slot, False, None, False))
        c = Clo(ps, [t for _, t in getattr(e, 'ps', [])], e.b, env, own); c.mb = [t for t, m in tg if m]
        return c, tg, [x for x in par if x]

    def run_clo(self, c, fr, hold):
        for b in fr.values():
            if not b.own and b.hold is None: b.hold = hold
        self.stack.append(self.env); self.env = [fr, Env()]
        def go():
            for i, s in enumerate(c.body.ss):
                if i == len(c.body.ss) - 1 and s.k == 'expr' and s.tail: return self.val(s.e, True)
                self.stmt(s)
        def end():
            try: self.end_env(c.body.end)
            finally: self.env = self.stack.pop()
        return self.then(go, end)

    def args(self, xs):
        """(slot, borrow) for arguments whose parameters have no marks: values first, then what is only lent"""
        out = [None] * len(xs); xs = [(m, x if m == 'own' else self.settle(x)) for m, x in xs]
        lent = [m != 'own' and self.place(x) is not None for m, x in xs]
        for i, (m, x) in sorted(enumerate(xs), key=lambda q: lent[q[0]]):
            if m == 'own' or lent[i] and isinstance(self.place(x)[0].v, (int, str)):
                out[i] = Slot(self.val(x, True), 'an argument'), None; self.temps.append(out[i][0])
            else: out[i] = self.borrow(x, False, 'an argument')
        return out

    def let_go(self, args):
        self.each([lambda h=h: self.release(h) for _, h in reversed(args) if h])

    def kind(self, v):
        """which of the three kinds a function really is"""
        if isinstance(v, FnRef): return 'look'
        mine = {n for n, b in v.env.items() if b.own and not isinstance(b.slot.v, (int, str))}; hit = []
        def mark(n, bd): n in mine and n not in bd and hit.append(n)
        def gives(x, bd):
            """`x` lands where something new owns it"""
            if not isinstance(x, N): return
            if x.k == 'var': mark(x.x, bd)
            if x.k == 'block' and x.ss and x.ss[-1].k == 'expr' and x.ss[-1].tail: gives(x.ss[-1].e, scoped(x, bd)[-1][1])
            for m, y in x.es if x.k == 'array' else [f[1:] for f in x.fs] if x.k == 'lit' else (): m == '...' or gives(y, bd)
        def go(x, bd, body=False):
            """`body`: x is a block that runs for what it does, so its last expression isn't given to anyone"""
            if isinstance(x, (list, tuple)):
                if len(x) == 2 and x[0] == 'own': gives(x[1], bd)
                for y in x: go(y, bd, body)
            elif isinstance(x, N):
                if x.k == 'block' and not body: gives(x, bd)
                if x.k == 'drop': mark(x.x, bd)
                for m, n, _ in getattr(x, 'caps', ()): m == 'own' and mark(n, bd)
                if (x.k in ('own', 'ownpat', 'return', 'throw') or x.k == 'for' and x.mode == 'own'
                        or x.k == 'match' and any(pt[0] == 'own' for pt, _ in x.arms)): gives(x.e, bd)
                if x.k == 'assign': gives(x.r, bd)
                for y, b in scoped(x, bd) or [(y, bd) for a, y in x.__dict__.items() if a not in ('k', 'line')]: go(y, b, x.k in BODIES and y is not getattr(x, 'e', None))
        go(v.body, set())
        if hit: return 'once'
        return 'mut' if any(b.mut and not b.own for b in v.env.values()) else 'look'

    def like(self, t, v):
        """is this value a `t`?"""
        if t[0] == 'union': return any(self.like(x, v) for x in t[1:])
        if t[0] == 'unknown': return True
        if t[0] == 'Clone': return self.clones(v)
        if t[0] in ('int', 'string'): return isinstance(v, int if t[0] == 'int' else str)
        if t[0] == 'arr': return isinstance(v, Arr) and all(self.like(t[1], s.v) for s in v.e)
        if t[0] in self.cls:
            c = self.cls[t[0]]; m = dict(zip(c.tparams, t[1:]))
            return isinstance(v, Obj) and v.c == t[0] and (not m or all(self.like(subst(c.fields[n][1], m), s.v) for n, s in v.f.items()))
        if t[0] == 'Any': return isinstance(v, (Clo, FnRef)) and (t[1] == 'any' or self.lax or t[1] == self.kind(v))
        if t[0] == 'fn': return isinstance(v, (Clo, FnRef)) and self.like_fn(t, v)
        raise Unsupported(f'is this value a `{t[0]}`?')

    def like_fn(self, t, v):
        """the same for a function's full type: it may do less than the type says, never more"""
        if isinstance(v, FnRef):
            if v.f.loans is not None or any(m != 'look' for m, _, _ in v.f.params): return False
            ps, ret = [p for _, _, p in v.f.params], v.f.ret
        else: last = v.body.ss and v.body.ss[-1]; ps, ret = v.types, None if last and last.k == 'expr' and last.tail else ('void',)
        order = ('look', 'mut', 'once')
        if len(ps) != len(t[2]) or order.index(self.kind(v)) > order.index(t[1]): return False
        if list(ps) != list(t[2]) or ret is None or 'void' not in (ret[0], t[3][0]) and ret != t[3]: raise Unsupported('do these two function types fit?')
        return ret == t[3]

    def refuse(self, line, why): raise Jump('throw', why)

    def dynamic(self, b, f, args, line):
        """each argument comes with a level; the function's own signature says which level each parameter needs"""
        got, keep = [], []
        self.touch(b.slot, False, b.hold, line, deep=False); hf = self.hold([(b.slot, False)], [b.hold], 'the function')
        for m, x in args:
            if m != 'own': x = self.settle(x)
            p = m != 'own' and self.place(x)
            if m == 'own' or not p and x.k not in ('lit', 'array', 'lambda', 'call', 'method'):
                s = self.newslot(self.val(x, True), 'an argument'); got.append((OWNS, s, None)); self.temps.append(s)
            elif p and isinstance(p[0].v, (int, str)) and m != 'mut': got.append((OWNS, self.newslot(self.val(x), 'an argument'), None))
            else:
                s, h = self.borrow(x, m == 'mut', 'an argument'); keep.append(h)
                new = h.new is s and not h.targets
                got.append((OWNS if new else MUT if m == 'mut' else LOOK, s, h))
        hf.live = False
        need = {'own': OWNS, 'mut': MUT, 'look': LOOK, 'last': 9}
        wrong = len(args) != len(f.params) or f.loans is not None or any(l < need[p[0]] or not self.like(p[2], s.v) for p, (l, s, h) in zip(f.params, got))
        if wrong and not (self.unchecked and len(args) == len(f.params)):
            for h in keep: self.release(h)
            self.refuse(line, 'the arguments do not fit')
        frame = Env()
        for (mode, n, t), (l, s, h) in zip(f.params, got):
            if mode == 'own':
                v = s.v; self.touch(s, True, h, line); s.dead = 'was given away' if not isinstance(v, (int, str)) else ''; self.unhome(v, s); frame[n] = B(self.newslot(v, n), True)
                if h: h.new = None; h.live = False
            else: frame[n] = B(s, False, h or self.hold([(s, mode == 'mut')], [], n), mode == 'mut')
        def end(): self.each([lambda h=h: h.live and self.release(h) for h in keep])
        r = self.then(lambda: self.enter(f, frame), end)
        if isinstance(r, Ref): v = r.slot.v; self.close(r.park); r = v
        return r

    def call_dynamic(self, p, m, line):
        """the map is used up: own parameters are taken out of it, the others borrow from it"""
        f = p[0].v
        if not isinstance(f, FnRef) or not isinstance(m, Arr) or not m.k: raise Stop
        f = f.f
        box = self.newslot(m, 'the map'); self.temps.append(box); d = Env(); self.env.append(d)
        for k, s in zip(m.k, m.e): d[k] = B(s, True)
        if sorted(m.k) != sorted(n for _, n, _ in f.params): self.env.pop(); self.refuse(line, 'the names do not fit')
        got = [d[n].slot for _, n, _ in f.params]; self.env.pop()
        if f.loans is not None or any(not self.like(q[2], s.v) for q, s in zip(f.params, got)): self.refuse(line, 'the values do not fit')
        frame = Env()
        for (mode, n, t), s in zip(f.params, got):
            if mode == 'own': v = s.v; self.touch(s, True, None, line); m.e.remove(s); s.dead = 'was taken from the map'; self.unhome(v, s); frame[n] = B(self.newslot(v, n), True)
            else: frame[n] = B(s, False, self.hold([(s, mode == 'mut')], [], n), mode == 'mut')
        return self.enter(f, frame)

    def call_clo(self, b, e):
        self.alive(b.slot, e.line); c = b.slot.v
        if isinstance(c, FnRef): return self.dynamic(b, c.f, e.args, e.line)
        if not isinstance(c, Clo): raise Stop
        muts = any(x.mut and not x.own for x in c.env.values())
        self.touch(b.slot, muts, b.hold, e.line, deep=False)
        fr = dict(c.env); args = self.args(e.args)
        for n, (s, h) in zip(c.ps, args): fr[n] = B(s, False, h, True)
        for x in c.env.values():
            if x.hold is None or not x.own: x.hold = b.hold
        for x in c.owned: self.alive(x.slot, e.line)
        return self.then(lambda: self.run_clo(c, fr, b.hold), lambda: self.let_go(args))

    def spawn(self, e):
        c, tg, par = self.clo(e)
        h = self.hold(tg, par, 'a task')
        done = []
        def go():
            """[result, error nobody has seen]"""
            if not done:
                def end(): self.each([lambda b=b: self.kill(b.slot, 'ended with its task') for b in c.owned])
                try: done[:] = self.then(lambda: self.run_clo(c, dict(c.env), h), end), None
                except Jump as j: done[:] = None, j
            return done
        if e.detached:                        # may run after everything here is gone
            self.detached = getattr(self, 'detached', []) + [go]
            return Fut(None, [])
        if not self.scopes: raise Stop
        self.scopes[-1].append((h, go))
        if not self.late: go()                # the task may still be running: h stays live until awaited
        return Fut(go, [h])

    # ---- statements
    def bind(self, name, slot, hold, mut): self.env[-1][name] = B(slot, False, hold, mut)

    def stmt(self, s, f=None):
        t, self.temps = self.temps, []; start, left = self.made, None
        try:
            try: self.stmt_(s, f)
            except Jump as j: self.each([lambda: self.abandon(start)], j)
        except Jump as j: left = j
        finally: new, self.temps = self.temps, t
        self.each([lambda x=x: self.kill(x, 'ended with its statement') for x in reversed(new)], left)

    def abandon(self, start):
        """a statement was left halfway: end the borrows it had made for itself. Those of a task end with its scope"""
        def end(h): h.live and self.release(h)
        self.each([lambda h=h: end(h) for h in reversed(self.holds) if h.n > start and h.name != 'a task']
                  + [lambda: self.close([p for p in reversed(self.parked) if p.n > start])])

    def stmt_(self, s, f=None):
        self.fuel -= 1
        if self.fuel < 0: raise Stop
        k, line = s.k, s.line
        if k == 'expr': e = self.settle(s.e); self.val(e) if self.place(e) else self.done(self.ev(e)); self.endtmp()
        elif k == 'defer':
            d = {}
            for x in self.env: d.update({n: b for n, b in x.items() if not isinstance(b, Defer)})
            self.env[-1][('defer', len(self.env[-1]), line)] = Defer(s.b, d)
        elif k == 'own':
            v = self.val(s.e, True); self.env[-1][s.x] = B(self.newslot(v, s.x), True); self.endtmp()
        elif k == 'borrow':
            if s.pat[0] == 'var':
                sl, h = self.borrow(s.e, s.m, s.pat[1]); self.bind(s.pat[1], sl, h, s.m); self.endtmp()
            elif s.pat[0] == 'arr':
                sl, h = self.borrow(s.e, any(m for m, _ in s.pat[2]), 'the list')
                if not self.fits(s.pat, sl.v): raise Stop
                h.live = False; one, mid = self.split(s.pat, sl.v.e); new = []       # from here every name stands alone
                for (m, n), x in zip(s.pat[2], one): new.append((n, x, [(x, m)], m, []))
                if s.pat[3]: new.append((s.pat[3], self.newslot(Arr(mid, mid), s.pat[3]), [(x, False) for x in mid], False, []))
                for n, x, tg, m, _ in new: q = self.hold(tg, h.parents, n, h.park); h.park = []; q.fz = h.fz; self.bind(n, x, q, m)
                self.endtmp()
            elif s.pat[0] == 'cls':
                p = self.place(s.e)
                if not p: raise Unsupported(f'line {line}: taking an unnamed object apart')
                if not isinstance(p[0].v, Obj) or p[0].v.c != s.pat[1]: raise Stop
                for m, n in s.pat[2]:
                    sl = p[0].v.f[n]; self.touch(sl, m, p[1], line)
                    q = self.hold([(sl, m)], [p[1]], n); q.fz = p[2] or not self.cls[s.pat[1]].fields[n][0]; self.bind(n, sl, q, m)
            else: raise Unsupported(f'line {line}: this pattern')
        elif k == 'drop':
            b = self.look(s.x)
            if b.hold and not b.own:
                h, b.hold = b.hold, None; b.slot = Slot(None, s.x); b.slot.dead = 'was dropped'
                self.each([lambda: self.release(h), self.endtmp])
            else: self.alive(b.slot, line); self.end_owner(b, line, 'was dropped')
        elif k == 'assign':
            v = self.val(s.r, True); l = self.settle(s.l); q = self.place(l.e) if l.k == 'index' else None
            if q and isinstance(q[0].v, Arr) and q[0].v.k is not None and l.i.v not in q[0].v.k:         # a map makes room for a new key
                self.touch(q[0], True, q[1], line); q[0].v.k.append(l.i.v); q[0].v.e.append(self.newslot(None, '[]'))
            p = self.place(l); pk = []
            if not p:
                r = self.ev(l)
                if not isinstance(r, Ref): raise Stop
                pk = r.park; p = (r.slot, r.via[0] if isinstance(r.via, list) and r.via else r.via or None, r.fz, r.mut)
            sl = p[0]
            if s.op != '=': v = self.apply(s.op[0], sl.v, v, line)
            if sl.dead in ('was given away', 'was dropped') and s.l.k == 'var' and self.look(s.l.x).own:
                self.look(s.l.x).slot = self.newslot(v, s.l.x); return
            self.touch(sl, True, p[1], line)
            if p[2]: raise Bad('frozen', line, 'a frozen field changed')
            def store():
                for x in self.owned_slots(sl)[1:]: x.dead = 'was replaced'
                self.unhome(sl.v, sl); sl.v = v; self.place_in(v, sl, line)
            self.each([lambda: self.cleanup(sl, p[1]), store, lambda: self.close(pk), self.endtmp])
        elif k == 'if': b = s.a if self.val(s.c) else s.b; self.block(b, f) if b else None
        elif k == 'while':
            while self.val(s.c):
                if self.pass_(lambda: self.block(s.b, f)): break
        elif k in ('break', 'continue'): raise Jump(k)
        elif k == 'return': raise Jump(k, self.val(s.e, True) if s.e else None)
        elif k == 'match': self.match_(s, f, lambda b: self.block(b, f))
        elif k == 'ownpat': self.take_apart(self.val(s.e, True), s.pat)
        elif k == 'walk':
            def go():
                sl, h = self.borrow(s.e, s.m, s.x); self.bind(s.x, sl, h, s.m); i = 0
                while self.val(s.c):
                    if self.pass_(lambda: self.block(s.b, f)): break
                    sl, h = self.borrow(s.n, s.m, s.x); i += 1; d = self.env[-1]; dict.__setitem__(d, (s.x, i), d.pop(s.x)); d[s.x] = B(sl, False, h, s.m)
            self.inblock(s.b, go)
        elif k == 'for': self.for_(s, f)
        elif k == 'global': pass                                  # made in run()
        elif k == 'throw': raise Jump(k, self.val(s.e, True))
        elif k == 'try':
            try: self.block(s.b, f)
            except Jump as j:
                if j.k != 'throw': raise
                while j: self.done(j.r); j = j.cause
                self.block(s.c, f)
        elif k == 'blockstmt': self.block(s.b, f)
        elif k == 'scope':
            self.scopes.append([]); ts = self.scopes[-1]; depth = len(self.env); left = lent = None
            def go():
                for x in s.b.ss: self.stmt(x, f)
            try: self.inblock(s.b, go)                       # locals end first, tasks may still run
            except Jump as j: left = j
            except Ret as x: lent = x
            err = next(iter(self.wait(ts)), None)
            if err and not (left and left.k == 'throw'):      # an error that is already leaving stays the one that comes out
                if lent: self.lost(lent.r)
                self.end_envs(s.b.end, depth, self.replace(left, err))         # a lend had left its names
            if left or lent: raise left or lent
        elif k == 'loan': raise Ret(self.loan(s.e, f))
        else: raise Unsupported(f'line {line}: `{k}`')

    def wait(self, ts):
        """a scope ends when all its tasks have; gives the errors nobody awaited"""
        errs = [go()[1] for h, go in ts]
        for h, go in ts: h.live = False
        self.scopes.pop(); return [x for x in errs if x]

    def done(self, r):
        if isinstance(r, Ref): self.close(r.park)
        else: self.temps.append(Slot(r, 'a result nobody kept'))

    def endtmp(self):
        """a lock is open while a name holds the whole boxed value; then it is released"""
        named = [b for d in self.env for b in d.values() if b.hold and b.hold.live] + [b for fr in self.stack for d in fr for b in d.values() if b.hold and b.hold.live] + [b for p in self.parked for d in p.envs for b in d.values() if b.hold and b.hold.live]
        for h in self.holds:
            if h.name != 'lock' or not h.live: continue
            box = h.targets[0][0]
            if any(b.slot is box and h in b.hold.parents for b in named): continue
            for x in self.holds:
                if x.live and x is not h and id(h) in self.anc(x): raise Bad('race', 0, f'the lock was released while `{x.name}` still points inside')
            h.live = False

    def clones(self, v): return self.cls[v.c].clone if isinstance(v, Obj) else all(self.clones(s.v) for s in v.e) if isinstance(v, Arr) else not isinstance(v, (Clo, Fut))

    def pass_(self, go):
        """one pass of a loop; True if it asked to stop"""
        try: go()
        except Jump as j:
            if j.k not in ('break', 'continue'): raise
            return j.k == 'break'

    def take_apart(self, v, pat):
        if pat[0] == 'arr':
            if not self.fits(pat, v): raise Stop
            one, mid = self.split(pat, v.e); xs = [s.v for s in v.e]
            for s in v.e: self.unhome(s.v, s); s.dead = 'was taken out'
            a, b = self.split(pat, xs)
            for (_, n), x in zip(pat[2], a): self.env[-1][n] = B(self.newslot(x, n), True)
            if pat[3] is None: return
            rest = self.newslot(Arr([self.newslot(x, '[]') for x in b]), pat[3])
            if pat[3]: self.env[-1][pat[3]] = B(rest, True)
            else: self.kill(rest, 'ended when its list was taken apart')
            return
        if not isinstance(v, Obj) or v.c != pat[1]: raise Stop
        for _, n in pat[2]:
            x = v.f[n].v; self.unhome(x, v.f[n]); v.f[n].dead = 'was taken out'; self.env[-1][n] = B(self.newslot(x, n), True)
        self.each([lambda s=s: self.kill(s, 'ended when its object was taken apart') for s in v.own])

    def match_(self, s, f, go):
        e = self.settle(s.e)
        def arms(e):
            if not self.place(e):
                r = self.ev(e); e = N('var', s.line, x='the matched value')
                if isinstance(r, Ref): self.env[-1][e.x] = B(r.slot, False, self.hold(r.targets, r.via if isinstance(r.via, list) else [r.via], e.x, r.park), r.mut)
                else: self.env[-1][e.x] = B(self.newslot(r, e.x), True)
            p = self.place(e); self.touch(p[0], False, p[1], s.line); v = p[0].v
            for pt, b in s.arms:
                if len(pt) > 2 and pt[2][0] == 'arr' and not self.fits(pt[2], v): continue
                if not (pt[0] == 'any' or pt[0] == 'null' and v is None or len(pt) > 2 and v is not None and (pt[3] is None or self.like(pt[3], v))): continue
                def arm():
                    if len(pt) > 2:
                        if pt[0] == 'own' and pt[2][0] in ('cls', 'arr'): self.take_apart(self.val(e, True), pt[2])
                        elif pt[0] == 'own': self.env[-1][pt[2][1]] = B(self.newslot(self.val(e, True), pt[2][1]), True)
                        else: self.stmt(N('borrow', b.line, m=pt[1], pat=pt[2], e=e))
                    return go(b)
                return self.inblock(b, arm)
            raise Stop
        return self.inblock(N('block', s.line, end=s.line), lambda: arms(e))

    def block(self, b, f=None):
        def go():
            for s in b.ss: self.stmt(s, f)
        self.inblock(b, go)

    def for_(self, s, f):
        if s.pat[0] != 'var': raise Unsupported(f'line {s.line}: a loop over an iterator')
        own = s.mode == 'own'; mut = s.mode == 'mut'
        if own: sl, h = self.newslot(self.val(s.e, True), 'the loop'), None
        else: sl, h = self.borrow(s.e, mut, 'the loop')
        if not isinstance(sl.v, Arr): raise Stop
        def element(x):
            if not own: return B(x, False, self.hold([(x, mut)], [h], s.pat[1]), mut)
            v = x.v; x.dead = 'was taken by the loop'; self.unhome(v, x); return B(self.newslot(v, s.pat[1]), True)
        def go():
            i = 0; self.env[-1]['the loop'] = B(sl, own, h, mut)          # what an early exit leaves in an owned list ends with it
            while i < len(sl.v.e):
                x = sl.v.e[i]; i += 1; self.fuel -= 1
                if self.fuel < 0: raise Stop
                self.env.append({s.pat[1]: element(x)})
                if self.then(lambda: self.pass_(lambda: self.block(s.b, f)), lambda: self.end_env(s.b.end)): break
        self.inblock(s.b, go)

    def finish(self, line=0):
        """the caller's frame ends, then detached tasks run"""
        try: self.end_envs(line)
        except Jump: pass                               # nobody is left to catch it
        for go in getattr(self, 'detached', []): self.env = [Env()]; go()


class Jump(Exception):              # break, continue, return, throw
    def __init__(s, k, r=None): s.k, s.r, s.cause = k, r, None


class Ret(Exception):
    def __init__(s, r): s.r = r


def execute(prelude, src, globals_=None, late=False, flips=(1, 0), fuel=4000):
    """None if fine, Bad if memory went wrong"""
    it = Interp(prelude, src, late, fuel); it.flips = list(flips)
    try: it.run(globals_); it.finish()
    except Bad as b: return b
    except Stop: return None
    except RecursionError: return None
    return None
