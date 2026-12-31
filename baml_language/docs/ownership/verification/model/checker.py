"""Static ownership checker for the rules in ownership.md.

State: each name has a mode (own / look / mut) and a status (live / moved / dropped), and there is a
list of open loans (path, kind, holder). A path is a root name plus fields, cut off at the first
array index with '*', because positions in an array are not told apart.

Every rule is guarded by `self.on(rule)` so that evidence.py can switch one off and show that
the interpreter then finds a real failure.
"""
import copy
from syntax import N, parse, Fn, Cls, at, free, pnames, subst

RULES = {
    'use-after-give': 'a name is dead once its value was given away or dropped',
    'read-lent-mut': 'nobody else reads a place lent for change',
    'write-lent': 'nobody else changes, gives away or drops a place that is lent',
    'need-mut': 'changing something needs an owner or a `mut` borrow',
    'give-borrowed': 'only an owner can give a value away',
    'take-part': 'a field or element cannot be taken by naming it',
    'frozen-field': 'a field without `mut` never changes',
    'own-view': 'an object made of borrows cannot be owned',
    'view-mut-from-look': 'a `mut` field cannot be filled from a look under `borrow mut`',
    'loans-clause': 'everything lent is listed in `lends`',
    'defer-needs': 'a name a defer uses cannot be given away or dropped',
    'cleanup-clause': 'what runs after a loan touches only what the clause lists',
    'result-mut': 'a changeable result says `lends mut`, and comes from something changeable',
    'escape-block': 'a borrow cannot leave the block its source lives in',
    'store-borrow': 'a borrow cannot be stored',
    'drop-owns': 'an object whose class has a `drop` owns all its parts',
    'list-part': 'a borrow names a whole list or single elements, never part of a list',
    'array-owns': 'a list that can change owns its elements',
    'scope-holds': 'a task keeps its borrows until the scope ends',
    'task-local': 'a task cannot borrow what was made inside its scope',
    'detached-borrow': 'a background task cannot borrow',
    'once': 'a closure that gives away or drops something is called once',
    'closure-kind': 'a closure that changes something is not passed where one that only looks is expected',
    'mut-exact': 'what is lent for change has exactly the type asked for',
    'no-copy': 'only a type that implements `Clone` can be cloned',
    'guard': 'to keep a borrow, what it came from needs a name in the same block',
    'mark': '`own` / `mut` must be written at the call',
    'capture-mut': 'a closure lists what it changes',
    'catch-dead': 'what may have been given away before a throw is dead in the `catch`',
    'global-look': 'a global lives for the whole program and is only looked at',
    'defer-any-exit': 'second opinion on `defer-needs`: run every pending `defer` at every place an error or a cancel can leave',  # off by default
}
DOC = ('defer-any-exit',)           # off by default; `second=True` turns it on
PLAIN = DOC  # off=DOC checks exactly the documented rules
LEVELS = ['DoesNotExist', 'Blocked', 'Borrows', 'BorrowMut', 'Owns']
COPY = ('BindingLifetime', 'int', 'string', 'bool', 'void', 'float', 'null')
UNK = ('?',)
FN = ('fn', 'Any')
KINDS = ('look', 'mut', 'once')
BUILT_IN = COPY + FN + ('arr', 'Handle', 'Channel', 'Sender', 'Future')


def is_copy(t): return t[0] in COPY or t[0] == 'union' and all(is_copy(x) for x in t[1:])


def parts(t): return [p for x in t[1:] for p in parts(x)] if t[0] == 'union' else [t]


def overlap(a, b):
    if a[0] != b[0]: return False
    for x, y in zip(a[1], b[1]):
        if x == '*' or y == '*': return True
        if x != y: return False
    return True


class Var:
    def __init__(s, uid, name, mode, ty, depth, param=False):
        s.uid, s.name, s.mode, s.ty, s.depth, s.param = uid, name, mode, ty, depth, param
        s.status, s.why, s.allowed, s.frozen_own, s.guard, s.waits = 'live', '', None, False, False, False; s.imm = False; s.new = False


class Loan:
    __slots__ = ('path', 'mut', 'holder', 'what')
    def __init__(s, path, mut, holder, what): s.path, s.mut, s.holder, s.what = path, mut, holder, what
    def key(s): return (s.path, s.mut, s.holder)


class Val:
    """Result of an expression that isn't a plain place."""
    def __init__(s, ty, srcs=(), mut=True, fn=None): s.ty, s.srcs, s.mut, s.fn, s.lent = ty, list(srcs), mut, fn, False; s.guard = ''; s.whole = None; s.new = False       # new: nobody named it, and it owns something


class Checker:
    def __init__(self, src='', prelude='', off=(), second=False):
        self.perms = {}
        self.held, self.seen, self.last = [], set(), None
        self.cls, self.fns, self.main = {}, {}, []
        self.off, self.errs, self.uid = set(off) | set(() if second else DOC), [], 0; self.imm = {}
        self.quiet = False; self.nodefer = False; self.exits = 0
        if prelude: self.load(prelude)
        self.quiet = False
        if src: self.load(src)

    def load(self, src):
        c, f, self.main = parse(src) if isinstance(src, str) else src
        self.cls.update(c); self.fns.update(f)
        self.newc = [(k, src.count('\n', 0, src.find('class ' + k.name)) + 1 if isinstance(src, str) else 1) for k in c.values()]
        self.new = [m for k in c.values() for m in k.methods.values()] + list(f.values())

    def on(self, r):
        assert r in RULES, r
        return r not in self.off

    def err(self, line, rule, msg):
        if self.on(rule) and not any(l == line for l, _, _ in self.errs):
            self.errs.append((line, rule, msg))

    # ---------------------------------------------------------------- driver
    def check(self, globals_=None):
        self.start()  # globals are known everywhere
        for s in self.main:
            if s.k == 'global':
                t = self.owned(s.e, f'`{s.x}`'); self.imm[s.x] = t
        for c, line in self.newc:
            if not c.clone or 'clone' in c.methods: continue
            if any(m.drops for m in c.methods.values()): self.err(line, 'no-copy', f'`{c.name}` has a `drop`, so write its `clone` yourself')
            for n, (_, t) in c.fields.items():
                if t[0] not in c.tparams and not self.cloneable(t): self.err(line, 'no-copy', f'field `{n}` does not implement `Clone`')
        for f in self.new: self.check_fn(f)
        self.start()
        for n, t in (globals_ or {}).items(): self.declare(n, 'own', t)
        self.fn = None
        self.stmts(self.main); self.pop(0)
        return self.errs

    def start(self):
        self.vars, self.loans, self.depth, self.scopes, self.frames = {}, [], 0, [], [[]]
        self.leaving = None; self.dead, self.loops = False, []; self.names = [{}]; self.track = None; self.catches = []; self.immv = {}

    def check_fn(self, f):
        self.start(); self.fn = f
        for mode, n, t in f.params:
            v = self.declare(n, 'own' if mode == 'last' else mode, t); v.param = True
            if (mode == 'last') != (f.drops and n == 'self'): self.errs.append((f.line, 'type', 'a class\'s `drop` takes `last self`, and nothing else does'))
            if mode == 'last': self.held.append({v.uid}); self.last = v.uid     # like a name a `defer` uses, it stays to the end
        if f.loans is not None:
            for m, r, fs in f.loans:
                v = self.look(r)
                if v and v.mode == 'own': self.errs.append((f.line, 'type', f'`{r}` is yours, a clause lists what the caller still owns'))
                if m and v and (v.mode != 'mut' or not self.mutable_fields(v.ty, fs)):
                    self.err(f.line, 'need-mut', f'`mut {r}` in `lends` needs `mut` all the way')
        self.push()
        t = self.stmts(f.body.ss, want=f)
        self.pop(f.body.end)
        self.held = []; self.last = None

    # ---------------------------------------------------------------- names
    def declare(self, n, mode, ty, line=0):
        self.uid += 1
        v = Var(self.uid, n, mode, ty or UNK, self.depth)
        self.vars[v.uid] = v; self.names[-1][n] = v.uid; self.frames[-1].append(v.uid)
        return v

    def look(self, n):
        for d in reversed(self.names):
            if n in d:
                self.seen.add(d[n]); return self.vars[d[n]]
        if n in self.imm:  # each body looks at a global by itself
            if n not in self.immv:
                self.uid += 1; v = Var(self.uid, n, 'look' if self.on('global-look') else 'mut', self.imm[n], 0); v.imm = True
                self.vars[v.uid] = v; self.immv[n] = v
            return self.immv[n]

    def push(self):
        self.depth += 1; self.names.append({}); self.frames.append([])

    def pop(self, line):
        fr = self.frames[-1]; n0 = self.exits; waits = any(not isinstance(u, tuple) and self.vars[u].waits and self.vars[u].status == 'live' for u in fr)
        while fr:                                   # names end and defers run in one reverse order
            u = fr.pop()
            if isinstance(u, tuple): self.held.pop(); self.run_defer(*u)
            else: self.end_var(self.vars[u], line, 'escape-block')
        for gone, held in self.catches:  # a `defer` gave it away, or failed while tasks still run
            gone.update(u for u, v in self.vars.items() if v.status != 'live')
            if waits or self.exits > n0: self.hold_tasks(held)
        self.frames.pop()
        self.names.pop(); self.depth -= 1

    def run_defer(self, body, names):
        keep = self.names, self.scopes, self.fn, self.frames, self.depth, self.loops, self.dead; self.loops, self.dead = [], False
        self.names, self.scopes, self.fn, self.frames = names + [{}], [], None, [[]]
        self.depth += 1; nd, self.nodefer = self.nodefer, True
        self.body(body); self.nodefer = nd
        self.names, self.scopes, self.fn, self.frames, self.depth, self.loops, self.dead = keep

    def after_loan(self, line):
        """a loan ends the function; what is left to run waits for the caller, so the clause must cover it"""
        s0 = self.snap(); clause = self.clause(self.fn); stop = lambda u: u.param and u.mode != 'own'
        def need(path, m, at, held=''):
            for q, qm in self.resolve(path, m, at, 'guard', stop):
                if not q[1] and is_copy(self.vars[q[0]].ty) and not qm and self.vars[q[0]].mode != 'mut': continue      # a parameter's own copy
                if not any(cq[0] == q[0] and cq[1] == q[1][:len(cq[1])] and (cm or not qm) for cm, cq in clause):
                    self.err(at, 'cleanup-clause', (f'`{held}` ends after the loan, drop it or' if held else 'this runs after the loan ends,') + f' add `{"mut " * qm}{".".join((self.vars[q[0]].name,) + q[1])}` to `lends`')
        for fr in self.frames:
            for u in fr:
                if not isinstance(u, tuple) and self.vars[u].waits and self.vars[u].status == 'live':
                    for l in list(self.loans):
                        if l.holder == u: need(l.path, l.mut, line, self.vars[u].name)
        saved, self.track = self.track, need; h0 = list(self.held)
        for fr in reversed(self.frames):
            for u in reversed(fr):
                if isinstance(u, tuple): self.held.pop(); self.run_defer(*u)
                else: self.loans = [l for l in self.loans if l.holder != u]
        self.track = saved; self.held = h0; self.restore(s0)

  # an error or a cancel may leave from here
    def hold_tasks(self, held): held.update({l.key(): l for l in self.loans if any(l.holder == sid for sid, _ in self.scopes)})

    def exitpoint(self, line):
        self.exits += 1
        for gone, held in self.catches:                          # tasks of a scope around the `catch` still run in it
            gone.update(u for u, v in self.vars.items() if v.status != 'live')
            self.hold_tasks(held)
        if not self.on('defer-any-exit') or not any(isinstance(u, tuple) for fr in self.frames for u in fr): return
        s0 = self.snap(); errs, self.errs = self.errs, []; h0 = list(self.held); cs, self.catches = self.catches, []; off = self.depth - (len(self.frames) - 1)
        sids = {sid: d for sid, d in self.scopes}
        self.loans = [l for l in self.loans if not isinstance(l.holder, str) or l.holder in sids]
        for i in range(len(self.frames) - 1, -1, -1):
            for u in reversed(list(self.frames[i])):
                if isinstance(u, tuple): self.held.pop(); self.run_defer(*u)
                else: self.end_var(self.vars[u], line, 'escape-block')
            self.loans = [l for l in self.loans if sids.get(l.holder, -1) != i + off]
        new, self.errs = self.errs, errs; self.held = h0; self.catches = cs; self.restore(s0)
        if new: self.err(line, 'defer-any-exit', f'if this fails, the `defer` that then runs is wrong: {new[0][2]}')

    def end_var(self, v, line, rule):
        if v.status == 'live':
            for l in self.loans:
                if l.path[0] == v.uid and l.holder != v.uid:
                    self.err(line, rule, f'`{v.name}` is lent to {l.what}')
        self.loans = [l for l in self.loans if l.holder != v.uid]
        if v.status == 'live': v.status, v.why = 'dead', 'ended'

    def keep_for_defer(self, v, line):
        """True if a pending `defer` uses this name, so it stays alive"""
        if not self.on('defer-needs') or not any(v.uid in h for h in self.held): return False
        self.err(line, 'defer-needs', 'this is the last owner of `self`' if v.uid == self.last else f'a `defer` above still needs `{v.name}`'); return True

    def cloneable(self, t):
        if is_copy(t) or t[0] in ('Handle', '?', 'Sender', 'Clone'): return True      # `Clone`: checked by a `match` while running
        if t[0] == 'arr': return self.cloneable(t[1])
        if t[0] == 'union': return all(self.cloneable(x) for x in t[1:])
        c = self.cls.get(t[0])
        if c: return c.clone and all(self.cloneable(x) for x in t[1:] if isinstance(x, tuple))
        return bool(self.fn and self.fn.bounds.get(t[0]) == 'Clone')

    def leave(self, n, line):
        """break, continue or return: end everything above frame n on the way out, and say what is left"""
        s0, h0 = self.snap(), list(self.held); off = self.depth - (len(self.frames) - 1); sids = dict(self.scopes)
        for i in range(len(self.frames) - 1, n - 1, -1):
            for u in reversed(list(self.frames[i])):
                if isinstance(u, tuple): self.held.pop(); self.run_defer(*u)
                else: self.end_var(self.vars[u], line, 'escape-block')
            self.loans = [l for l in self.loans if sids.get(l.holder, -1) != i + off]
        r = self.snap(); self.restore(s0); self.held = h0; self.dead = True
        return r

    def loop(self, body, after=None, test=None):
        """two passes are enough: the second sees everything the first left behind"""
        out = []
        for _ in range(2):
            if test: test()
            s0 = self.snap(); self.loops.append((len(self.frames), out, [])); body(); nexts = self.loops.pop()[2]
            if self.dead: self.restore(nexts.pop() if nexts else s0)
            for s in nexts: self.join(s)
            if after and (nexts or not self.dead): self.dead = False; after()
            self.dead = False; self.join(s0)
        if test: test()
        for s in out: self.join(s)

    def snap(self): return ({u: (v.status, v.why) for u, v in self.vars.items()}, list(self.loans))

    def restore(self, s):
        for u, (st, w) in s[0].items(): self.vars[u].status, self.vars[u].why = st, w
        self.loans = list(s[1])

    def join(self, s):
        for u, (st, w) in s[0].items():
            if st != 'live': self.vars[u].status, self.vars[u].why = st, w
        ks = {l.key() for l in self.loans}
        self.loans += [l for l in s[1] if l.key() not in ks]

    # ---------------------------------------------------------------- types
    def ftype(self, t, f):
        if t[0] == 'union':
            r = [self.ftype(x, f) for x in parts(t) if self.cls.get(x[0]) and f in self.cls[x[0]].fields]
            ty = UNK
            for _, q in r: ty = self.wider(ty, q)
            return all(m for m, _ in r), ty
        c = self.cls.get(t[0])
        if not c or f not in c.fields: return (False, UNK) if c else (True, UNK)
        m, ft = c.fields[f]
        return m, subst(ft, dict(zip(c.tparams, t[1:])))

    def unify(self, a, b, m):
        if not (isinstance(a, tuple) and isinstance(b, tuple) and a and b): return
        if isinstance(a[0], tuple):                  # a closure's parameters
            for x, y in zip(a, b): self.unify(x, y, m)
            return
        if len(a) == 1 and len(a[0]) == 1 and a[0].isupper(): m[a[0]] = self.wider(m.get(a[0], b), b); return
        if a[0] == 'union':                          # `T | int`: each case of b goes to the case it is, or else to `T`
            for y in parts(b): self.unify(next((x for x in parts(a) if x[0] == y[0]), next((x for x in parts(a) if self.open(x)), a[1])), y, m)
            return
        if a[0] == b[0]:
            for x, y in zip(a[1:], b[1:]): self.unify(x, y, m)

    def holds(self, t, kinds, seen=()):
        """is one of these kinds of thing anywhere inside a value of type t?"""
        if t[0] in kinds: return True
        if t[0] == 'fn' or t in seen: return False
        c = self.cls.get(t[0])
        return any(self.holds(self.ftype(t, f)[1], kinds, seen + (t,)) for f in (c.fields if c else ())) or any(isinstance(x, tuple) and x and self.holds(x, kinds, seen + (t,)) for x in t[1:])

    def all_fit(self, found, m):
        """found: (check, type asked for, type given, line). They wait until every value has said what the type parameters are"""
        for check, want, got, line in found: check(subst(want, m), got, line)

    def fits(self, want, got, line):
        """a closure may do less than its type says, never more"""
        why = self.misfit(want, got)
        if why: self.err(line, 'closure-kind', why)

    def open(self, t):
        """`unknown` or a type parameter: it may hold anything"""
        return t[0] not in BUILT_IN and t[0] not in self.cls and t[0] != 'union'

    def fixed(self, t):
        """not even a look accepts another type here"""
        c = self.cls.get(t[0])
        return self.holds(t, ('Handle', 'Channel', 'Sender')) or bool(c and c.tparams) and any(self.holds(x, ('fn',)) for _, x in c.fields.values())

    def misfit(self, want, got):
        """why `got` can't go where `want` is asked for, anywhere inside the type. Numbers and strings are not compared"""
        if not want or not got or UNK in (want, got) or want == ('Any', 'any') or self.open(want): return None
        if got[0] == 'union': return next(filter(None, (self.misfit(want, g) for g in parts(got))), None)
        if want[0] == 'union':
            whys = [self.misfit(w, got) for w in sorted(parts(want), key=lambda w: w[0] != got[0]) if w[0] not in COPY or w[0] == got[0]]
            return whys[0] if whys and all(whys) else None
        if want[0] in FN and got[0] in FN:
            if got == ('Any', 'any') or 'Any' in (want[0], got[0]) and want[1] != got[1]: return '`match` it first, to find out which kind of function this is'
            if got[0] == 'Any' and want[0] == 'fn': return '`match` it on its full type first'
            if KINDS.index(got[1]) > KINDS.index(want[1]):
                return f'this closure {"changes something" if got[1] == "mut" else "can be called only once"}, the type says it {"only looks" if want[1] == "look" else "can be called again"}'
            return self.misfit(want[3], got[3]) or next(filter(None, map(self.misfit, got[2], want[2])), None) if want[0] == got[0] == 'fn' else None
        if want[0] != got[0]: return None if want[0] in COPY or got[0] in COPY else 'not everything of this type fits here, `match` it first'
        if self.fixed(want): return 'this needs exactly the same type, also for a look' if self.differs(want, got) else None
        return next(filter(None, map(self.misfit, want[1:], got[1:])), None)

    def exact(self, want, got, line):
        """the callee may put anything of its own type there, so the owner must expect all of that"""
        if got == UNK and any(w[0] in FN for w in parts(want)) or self.differs(want, got): self.err(line, 'mut-exact', 'lent for change, so it needs exactly this type')

    def differs(self, want, got):
        """not the same type, anywhere inside"""
        if not want or not got or UNK in (want, got) or {want[0], got[0]} == {'int', 'bool'}: return False          # `true` is read as a number
        if want[0] in FN or got[0] in FN:
            return want[:2] != got[:2] or want[0] == 'fn' and (self.differs(want[3], got[3]) or any(map(self.differs, want[2], got[2])))
        if 'union' in (want[0], got[0]):
            return any(all(self.differs(x, y) for y in parts(b)) for a, b in ((want, got), (got, want)) for x in parts(a))
        return want[0] != got[0] or any(map(self.differs, want[1:], got[1:]))

    def narrower(self, a, b):
        """the one of the two that fits where the other is asked for, if there is one"""
        if not a or not b: return a or b or UNK
        return b if not self.misfit(a, b) else a if not self.misfit(b, a) else None

    def wider(self, a, b):
        """the type of a value that may be an `a` or a `b`"""
        if a == b or b in (UNK, ('null',)): return a
        if a in (UNK, ('null',)): return b
        if a[0] == b[0] == 'fn':
            ps = tuple(map(self.narrower, a[2], b[2]))                   # only what both of them take
            if len(a[2]) == len(b[2]) and None not in ps: return ('fn', max(a[1], b[1], key=KINDS.index), ps, self.wider(a[3], b[3]))
        elif a[0] == b[0] and a[0] not in ('union', 'Any') and not (self.fixed(a) and self.differs(a, b)): return (a[0],) + tuple(map(self.wider, a[1:], b[1:]))
        return ('union', a, b)

    # ---- binding_lifetime x: what may be done with x here. It is worked out from the state, and is not a use of x
    def permission(self, p):
        path, t, frozen, v = p[:4]; lv = lambda n: LEVELS.index(n)
        if v.status != 'live': return 'DoesNotExist', [], [f'{v.why or v.status}']
        if v.mode == 'own' and not path[1] and not v.frozen_own and not any(v.uid in h for h in self.held): r = 'Owns'
        elif v.mode == 'look' or frozen or v.frozen_own or v.allowed is not None and not any(overlap((0, a), (0, path[1])) and len(a) <= len(path[1]) for a in v.allowed): r = 'Borrows'
        else: r = 'BorrowMut'
        by = [l for l in self.loans if overlap(l.path, path)]
        for l in by: r = min(r, 'Blocked' if l.mut else 'Borrows', key=lv)
        on = ['.'.join((self.vars[l.path[0]].name,) + l.path[1]).replace('.*', '[..]') for l in self.loans if l.holder == v.uid]
        return r, on, [f'lent to {l.what}' for l in by], is_copy(t)

    def mutable_fields(self, t, fs):
        for f in fs:
            m, t = self.ftype(t, f)
            if not m: return False
        return True

    # ---------------------------------------------------------------- places
    def settle(self, e):
        """a place with an index in it, worked out now, so that what is in the `[ ]` runs only once"""
        r = e
        while r.k == 'field': r = r.e
        p = r.k == 'index' and self.place(e)
        return N('place', e.line, p=p) if p else e

    def place(self, e):
        """(path, type, frozen, var) for a place expression, else None"""
        if e.k == 'place': return e.p
        if e.k == 'var':
            v = self.look(e.x)
            return ((v.uid, ()), v.ty, False, v, ()) if v else None
        if e.k == 'field':
            p = self.place(e.e)
            if not p: return None
            m, t = self.ftype(p[1], e.f)
            if not any(self.cls.get(q[0]) and e.f in self.cls[q[0]].fields for q in parts(p[1])) and p[1] != UNK: self.errs.append((e.line, 'type', f'no field `{e.f}`'))
            path = p[0] if p[0][1][-1:] == ('*',) else (p[0][0], p[0][1] + (e.f,))
            return (path, t, p[2] or not m, p[3], p[4] + (e.f,))
        if e.k == 'as':                                # the same place, seen as one member of a union
            p = self.place(e.e); return p and (p[0], self.case(p[1], e.ty)) + p[2:]
        if e.k == 'index':
            p = self.place(e.e)
            if not p: return None
            self.value(e.i); t = self.element(p[1], e.line)
            self.exitpoint(e.line)
            path = p[0] if p[0][1][-1:] == ('*',) else (p[0][0], p[0][1] + ('*',))
            return (path, t, p[2], p[3], p[4] + ('*',))
        return None

    def case(self, t, ty):
        """the type of a `t` that turned out to be a `ty`. A pattern may leave out the type arguments"""
        if not ty: return t
        fit = [q for q in parts(t) if len(ty) == 1 and q[0] == ty[0]]
        return fit[0] if len(fit) == 1 else ('union', *fit) if fit else ty

    def element(self, t, line=0):
        """the type of what is in a list. With a line: it is an error if this may be something else"""
        ty = UNK
        for q in parts(t):
            if q[0] == 'arr': ty = self.wider(ty, q[1])
            elif line and q != UNK: self.errs.append((line, 'type', 'this is not a list'))
        return ty

    def pname(self, p): return '.'.join([p[3].name] + [f for f in p[4] if f != '*'])

    def access(self, p, write, line, holder=None, rule=None):
        if p is None: self.errs.append((line, 'unknown', 'no such name')); return
        path, _, frozen, v = p[:4]
        if self.track: self.track(path, bool(write), line)
        nm = self.pname(p)
        if v.status != 'live':
            self.err(line, 'use-after-give', f'`{v.name}` {v.why or v.status}')
        for l in self.loans:
            if l.holder == holder: continue
            if overlap(l.path, path):
                if write: self.err(line, 'write-lent', f'`{nm}` is lent to {l.what}')
                elif l.mut: self.err(line, 'read-lent-mut', f'`{nm}` is lent to {l.what} for change')
        if write == 'change':
            if v.allowed is not None and not any(overlap((0, a), (0, path[1])) and len(a) <= len(path[1]) for a in v.allowed):
                self.err(line, 'capture-mut', f'list `|mut {nm}|`')
            elif v.mode == 'look': self.err(line, 'need-mut', f'`{v.name}` is only a look')
            if frozen: self.err(line, 'frozen-field', f'`{nm}` goes through a frozen field')
            if v.frozen_own: self.err(line, 'frozen-field', f'`{v.name}` is owned by the closure and frozen')

    def writable(self, p): return p[3].mode != 'look' and not p[2] and not p[3].frozen_own

    def give(self, p, line, to):
        """move a non-copy place"""
        v = p[3]
        if v.mode != 'own': self.err(line, 'give-borrowed', f'`{v.name}` is borrowed, not owned')
        elif p[4]: self.err(line, 'take-part', f'`{self.pname(p)}` is still owned by `{v.name}`')
        self.access(p, 'give', line)
        if v.mode == 'own' and not p[4]:
            if self.keep_for_defer(v, line): return
            v.status, v.why = 'moved', f'was given to {to}'
            self.gave.append(v.uid) if hasattr(self, 'gave') else None

    # ---------------------------------------------------------------- expressions
    def owned(self, e, to, need_mark=False, mark=''):
        """evaluate e where an owned value is needed; returns its type"""
        p = self.place(e)
        if p:
            if is_copy(p[1]):
                self.access(p, False, e.line); return p[1]
            if need_mark and mark != 'own' and p[3].mode == 'own' and not p[4]:
                self.err(e.line, 'mark', f'write `own {p[3].name}`')
            self.give(p, e.line, to); return p[1]
        if e.k == 'array':
            t = UNK
            for m, x in e.es: t = self.wider(t, self.spread(x, to) if m == '...' else self.owned(x, to))
            return ('arr', t)
        if e.k == 'lit': return self.lit_owned(e)
        if e.k == 'lambda':
            v = self.lam(e)
            if v.srcs: self.err(e.line, 'own-view', 'this closure borrows')
            return v.ty
        v = self.value(e)
        if (v.srcs or v.lent) and not is_copy(v.ty): self.err(e.line, 'store-borrow', 'this is a borrow, it cannot be kept')
        return v.ty

    def spread(self, x, to, named=()):
        """...x is every piece written out. Pieces that copy are only read; one that doesn't uses up all of x"""
        x = self.settle(x); p = self.place(x); t = p[1] if p else None
        if p is None: return self.owned(x, to)[1] if not named else self.taken(self.owned(x, to), x.line)
        c = self.cls.get(t[0])
        left = [self.ftype(t, f)[1] for f in c.fields if f not in named] if c else [self.element(t)]
        if all(is_copy(q) for q in left): self.access(p, False, x.line)
        else: self.give(p, x.line, to); c and self.taken(t, x.line)
        return t if c else left[0]

    def has_drop(self, c): return c in self.cls and any(m.drops for m in self.cls[c].methods.values())

    def taken(self, t, line):
        if self.has_drop(t[0]): self.errs.append((line, 'type', f'`{t[0]}` has a `drop`, it cannot be taken apart'))
        return t

    def lit_owned(self, e):
        c = self.cls[e.c]; m = {}; named = {n for n, _, _ in e.fs}; found = []
        for n, mk, x in e.fs:
            if n == '...':
                t = self.spread(x, f'`{e.c}`', named)
                if t[0] == e.c: m.update(zip(c.tparams, t[1:]))
                continue
            t = self.owned(x, f'`{e.c}`'); self.unify(c.fields[n][1], t, m); found.append((self.fits, c.fields[n][1], t, x.line))
        self.all_fit(found, m)
        return (e.c,) + tuple(m.get(t, UNK) for t in c.tparams)

    def value(self, e, line=None):
        """evaluate as an rvalue. Places are read."""
        p = self.place(e)
        if p:
            self.access(p, False, e.line)
            return Val(p[1])
        k = e.k
        if k == 'val': return e.v
        if k == 'int': return Val(('int',))
        if k == 'str': return Val(('string',))
        if k == 'perm':
            p = self.place(e.e)
            if not p: self.errs.append((e.line, 'unknown', 'no such name')); return Val(('BindingLifetime',))
            r = self.permission(p); old = self.perms.get(e.line)
            if not old or LEVELS.index(r[0]) < LEVELS.index(old[0]): self.perms[e.line] = r       # a loop or a `defer` is checked more than once: keep the least
            return Val(('BindingLifetime',))
        if k == 'null': return Val(('null',))
        if k == 'bin':
            a = self.value(e.l); self.value(e.r)
            return Val(a.ty if e.op in '+-*/%' else ('bool',))
        if k in ('array', 'lit'): return Val(self.owned(e, ''))
        if k == 'call': return self.call(e, None if self.look(e.f) else self.fns.get(e.f), None)      # a local name hides a function
        if k == 'method': return self.method(e)
        if k == 'field' or k == 'index':       # part of a temporary, e.g. foo.get(0).name
            v = self.value(e.e); m, t = self.ftype(v.ty, e.f) if k == 'field' else (True, self.element(v.ty, e.line))
            if k == 'index': self.during(v, 'this list', lambda: self.value(e.i)); self.exitpoint(e.line)
            r = Val(t, v.srcs, v.mut and m); r.guard, r.lent = '' if is_copy(t) else 'part', not is_copy(t)
            return r
        if k == 'block': return self.block_value(e)
        if k == 'await':
            q = self.place(e.e)
            if q:
                self.give(q, e.line, '`await`'); t = q[1]
            else: t = self.value(e.e).ty
            self.exitpoint(e.line)
            if t != UNK and t[0] != 'Future': self.errs.append((e.line, 'type', 'only a future can be awaited'))
            return Val(t[1] if t[0] == 'Future' else UNK)
        if k == 'spawn': return self.spawn(e)
        if k == 'lambda': return self.lam(e)
        if k == 'var' and e.x in self.fns: return Val(('Any', 'look'))        # a function used as a value
        if k == 'var': self.errs.append((e.line, 'unknown', f'no name `{e.x}`')); return Val(UNK)
        raise Exception(f'value {k}')

    def block_value(self, e, want=None):
        self.push()
        v = self.stmts(e.ss, value=True) or Val(('void',))
        v = self.lift(v, e.ss[-1].line if e.ss else e.line)
        self.during(v, "this block's value", lambda: self.pop(e.end))         # the block's defers run while its value is already out
        return v

    def during(self, v, what, go):
        """go, while v still holds what it came from"""
        tmp = 'value%d' % self.uid; self.uid += 1
        self.loans += [Loan(path, m, tmp, what) for path, m in v.srcs]
        go(); self.loans = [l for l in self.loans if l.holder != tmp]

    def lift(self, v, line):
        """rewrite sources rooted in this block's names to what they came from"""
        out = []
        for path, m, in v.srcs:
            self.leaving = v.whole; out += self.resolve(path, m, line, 'escape-block', lambda u: u.depth < self.depth)
        r = Val(v.ty, out, v.mut, v.fn); r.lent, r.guard = v.lent, v.guard
        r.new = v.new or v.whole is not None
        return r

    def resolve(self, path, m, line, rule, stop):
        u = self.vars[path[0]]
        if u.imm: return []  # outlives everything
        if stop(u): return [(path, m)]
        if u.mode == 'own':                         # a function's own values wait for the loan, a block's don't
            if rule == 'escape-block': self.err(line, rule, f'`{u.name}` ends here')
            return []
        if u.new and rule == 'escape-block' and u.uid != self.leaving: self.err(line, rule, f'`{u.name}` ends here, and nothing else owns what it holds')
        if (u.guard or u.waits) and rule == 'escape-block': self.err(line, 'guard', f'the loan held by `{u.name}` ends here')
        out = []
        for l in self.loans:
            if l.holder == u.uid: out += self.resolve(l.path, l.mut, line, rule, stop)
        return out

    # ---- calls
    def call(self, e, f, recv):
        name = e.f if e.k == 'call' else e.name
        if f is None and e.k == 'call':
            v = self.look(name)
            if v: return self.call_closure(e, v)
            return self.unlisted(e, name, e.args, UNK if name not in ('print', 'log') else ('void',))
        params = list(f.params); binds = {}; tys = {}; tmp = 'tmp%d' % self.uid; self.uid += 1
        items = []
        if recv is not None:
            items.append((params.pop(0), ('recv', recv)))
        if len(params) != len(e.args): self.errs.append((e.line, 'type', f'`{name}` takes {len(params)}, not {len(e.args)}'))
        items += list(zip(params, e.args))
        # values first, then gives, then borrows: xs.push(xs.length()) is fine
        borrows = []; guards = set(); found = []
        def give(check, t, ty, line): self.unify(t, ty, tys); found.append((check, t, ty, line))
        for (mode, n, t), (mk, x) in items:
            x = self.settle(x); p = self.place(x)
            if mode == 'own':
                ty = self.owned(x, f'`{name}`', need_mark=mk != 'recv', mark=mk)
                give(self.fits, t, ty, x.line); binds[n] = ('val', [])
            elif p or x.k == 'lambda':
                if p: give(self.exact if mode == 'mut' and mk != 'recv' else self.fits, t, p[1], x.line)
                borrows.append((mode, n, mk, x, p, t))
            else:
                if x.k in ('lit', 'array'): v = self.view(x, mode == 'mut')
                else: v = self.value(x)
                give(self.exact if mode == 'mut' and v.lent and mk != 'recv' else self.fits, t, v.ty, x.line)
                if mode == 'mut' and not v.mut: self.err(x.line, 'need-mut', 'only a look')
                for s, m in v.srcs: self.add_loan(s, m, tmp, 'this call', x.line)
                binds[n] = ('val', v.srcs); guards |= set() if is_copy(v.ty) else {n}      # nobody named this value
        borrows.sort(key=lambda b: b[4] is None)
        for mode, n, mk, x, p, t in borrows:
            if p is None:
                v = self.lam(x); give(self.fits, t, v.ty, x.line)
                for s, m in v.srcs: self.add_loan(s, m, tmp, 'this call', x.line)
                binds[n] = ('val', v.srcs); continue
            if mode == 'mut' and mk != 'recv' and mk != 'mut': self.err(x.line, 'mark', f'write `mut {self.pname(p)}`')
            self.access(p, 'change' if mode == 'mut' else False, x.line)
            self.loans.append(Loan(p[0], mode == 'mut', tmp, 'this call'))
            binds[n] = ('place', p)
        self.all_fit(found, tys)
        self.loans = [l for l in self.loans if l.holder != tmp]
        if name not in ('length', 'push', 'sender', 'send', 'receive'): self.exitpoint(e.line)
        rt = subst(f.ret, tys)
        if f.loans is None: return Val(rt)
        srcs = []
        for m, r, fs in f.loans:
            k, b = binds[r]
            if k == 'place':
                path = b[0]
                for x in fs:
                    if path[1][-1:] == ('*',): break
                    path = (path[0], path[1] + (x,))
                srcs.append((path, m))
            else: srcs += [(s, mm or m) for s, mm in b]
        mut = f.ret_mut
        if not mut and not self.on('result-mut'): mut = True
        r = Val(rt, srcs, mut); r.lent = True
        if any(q in guards for _, q, _ in f.loans): r.guard = 'part'
        return r

    def unlisted(self, e, name, args, ret=UNK, recv=None, kind='look', types=()):
        """a call to something whose parameters have no marks here: the marks at the call are the signature"""
        ps = [(kind, 'self', UNK)] * bool(recv) + [(m or 'look', f'a{i}', types[i] if i < len(types) else UNK) for i, (m, _) in enumerate(args)]
        return self.call(N('call', e.line, f=name, args=args), Fn(name, ps, ret, False, None, None, e.line, False), recv)

    def dynamic(self, e, kind, recv, args):
        """f(mut a, b) on an AnyFunction: the marks at the call are the signature, checked against the real one at run time"""
        if kind == 'any': self.err(e.line, 'closure-kind', '`match` it first, to find out which kind of function this is')
        return self.unlisted(e, 'the function', args, recv=recv, kind=self.to_call(kind))

    def to_call(self, kind): return {'any': 'look', 'once': 'own' if self.on('once') else 'look'}.get(kind, kind)

    def call_closure(self, e, v):
        if v.ty[0] == 'Any': return self.dynamic(e, v.ty[1], N('var', e.line, x=v.name), e.args)
        if v.ty[0] != 'fn' and v.ty != UNK: self.errs.append((e.line, 'type', 'not a closure'))
        _, kind, types, ret = v.ty if v.ty[0] == 'fn' else ('fn', 'look', (), UNK)
        return self.unlisted(e, 'its first call', e.args, ret, N('var', e.line, x=v.name), self.to_call(kind), types)

    BUILTIN = {
        ('arr', 'length'): ('look', [], ('int',)), ('arr', 'push'): ('mut', [('own', 'T')], ('void',)),
        ('arr', 'remove_at'): ('mut', [('look', ('int',))], 'T'), ('arr', 'pop'): ('mut', [], 'T'),
        ('arr', 'swap'): ('mut', [('look', ('int',))] * 2, ('void',)), ('arr', 'take_all'): ('mut', [], 'L'),
        ('arr', 'for_each'): ('look', [('look', 'each')], ('void',)), ('arr', 'par_each'): ('look', [('look', ('fn', 'look', (UNK,), UNK))], ('void',)),
        ('Channel', 'sender'): ('look', [], ('Sender',)), ('Sender', 'send'): ('look', [('own', 'T')], ('void',)),
        ('Channel', 'receive'): ('look', [], ('Future', UNK)),  # the element type of a declared `Channel<T>`
    }

    def method(self, e):
        if e.r.k == 'var' and not self.look(e.r.x):          # Class.fn(...)
            if e.r.x == 'Mutex': return Val(('Handle', self.owned(e.args[0][1], '`Mutex`')))
            if e.r.x == 'Channel': return Val(('Channel',))
            if e.r.x not in self.cls or e.name not in self.cls[e.r.x].methods: return self.value(e.r)
            return self.call(e, self.cls[e.r.x].methods[e.name], None)
        recv = self.settle(e.r); p = self.place(recv)
        rv = None
        if p: rt = p[1]
        else: rv = self.value(e.r); rt = rv.ty; recv = N('val', e.line, v=rv)
        if rt[0] == 'Any' and e.name == 'call_dynamic': return self.dynamic(e, rt[1], recv, [('own', x) if self.place(x) is None or m == 'own' else self.err(e.line, 'mark', 'write `own`') or ('own', x) for m, x in e.args])
        if e.name == 'clone' and not (self.cls.get(rt[0]) and 'clone' in self.cls[rt[0]].methods):
            if not self.cloneable(rt): self.err(e.line, 'no-copy', f'`{rt[0]}` does not implement `Clone`')
            if p: self.access(p, False, e.line)
            return Val(rt)
        if rt[0] == 'Handle' and e.name == 'lock':
            if p: self.access(p, False, e.line)
            self.exitpoint(e.line)
            r = Val(rt[1], [(p[0], False)] if p else rv.srcs, True); r.guard, r.lent = 'part' if rv else 'whole', True
            return r
        c = self.cls.get(rt[0])
        if c and e.name in c.methods:
            if c.methods[e.name].drops: self.owned(recv, 'a call'); self.exitpoint(e.line); return Val(('void',))   # the call is its new, last owner
            return self.call(e, c.methods[e.name], recv)
        b = self.BUILTIN.get((rt[0], e.name))
        if not b:
            if rt != UNK: self.errs.append((e.line, 'type', f'no method `{e.name}`'))
            return self.unlisted(e, e.name, e.args, recv=recv)
        mode, ps, ret = b
        el = rt[1] if len(rt) > 1 else UNK
        if rt[0] == 'Channel': ret = (ret[0], el)
        # `for_each` calls a closure written in place one at a time, and only looks at one with a name
        special = {'T': el, 'each': ('fn', 'mut' if e.args and e.args[0][1].k == 'lambda' else 'look', (UNK,), UNK)}
        ps = [(m, special.get(t, t)) for m, t in ps]
        f = Fn(e.name, [(mode, 'self', rt)] + [(m, f'a{i}', t) for i, (m, t) in enumerate(ps)],
               el if ret == 'T' else rt if ret == 'L' else ret, False, None, None, e.line, False)
        if rt[0] == 'arr':
            for m, x in e.args:
                if x.k == 'lambda' and x.ps and x.ps[0][1] is None: x.ps = [(x.ps[0][0], rt[1])] + x.ps[1:]
        return self.call(e, f, recv)

    # ---- closures: a view over the names used
    def lam(self, e, spawn=False):
        ps = getattr(e, 'ps', [])
        srcs, kind = [], 'look'
        listed = {}
        for m, n, fs in e.caps: listed.setdefault(n, []).append((m, fs))
        uses = [(n, fs, line) for n, fs, line in free(e.b, {n for n, _ in ps}) if self.look(n)]
        inner, copies = {}, set()
        for n, cs in listed.items():
            v = self.look(n)
            for m, fs in cs:
                x = at(e.line, n, fs); p = self.place(x)
                if not p: self.access(p, False, e.line); continue
                if m == 'own':
                    self.err(e.line, 'take-part', 'capture a whole name with `own`') if fs else None; self.owned(x, 'the closure'); inner[n] = ('own', v.ty, None)
                else:
                    kind = 'mut'; self.access(p, 'change', e.line)
                    if not p: continue
                    srcs.append((p[0], True))
                    old = inner.get(n)
                    inner[n] = ('mut', v.ty, (old[2] if old else []) + [p[0][1]])
        for n, path, line in uses:
            p = self.place(at(line, n, path)); v = p[3]
            if v.imm: continue  # not a capture
            if n in listed:
                if any(m == 'own' or path[:len(fs)] == fs for m, fs in listed[n]): continue
                if any(overlap((0, path), (0, fs)) for m, fs in listed[n]): self.err(line, 'read-lent-mut', 'looks at more than the listed field')
            elif is_copy(p[1]) and not path:
                self.access(p, False, line); inner[n] = ('look', v.ty, []); continue
            else: inner.setdefault(n, ('look', v.ty, []))
            self.access(p, False, line); srcs.append((p[0], False))
        # body, in its own world
        sub = Checker(off=self.off, second=True); sub.imm = self.imm; sub.cls, sub.fns, sub.errs, sub.perms = self.cls, self.fns, self.errs, self.perms
        sub.start(); sub.fn = None; sub.gave = []; sub.uid = self.uid + 1000
        for n, (m, t, allowed) in inner.items():
            w = sub.declare(n, m, t); w.param = True
            w.allowed = allowed if m != 'own' else None
            w.frozen_own = m == 'own' and not spawn
        owned = {w.uid for w in sub.vars.values() if w.mode == 'own'}
        for n, t in ps: sub.declare(n, 'own' if t and is_copy(t) else 'look', t)
        sub.push(); r = sub.stmts(e.b.ss, value=True) or Val(('void',)); sub.pop(e.b.end)
        self.uid = sub.uid + 1
        if owned & set(sub.gave): kind = 'once'
        if (r.srcs or r.lent) and not is_copy(r.ty): self.err(e.b.line, 'store-borrow', 'a closure cannot return a borrow')
        uniq = list(dict.fromkeys(srcs))
        return Val(('fn', kind, tuple(t for _, t in ps), r.ty), uniq, kind == 'mut' or True)

    def spawn(self, e):
        v = self.lam(e, True)
        if e.detached:
            if v.srcs: self.err(e.line, 'detached-borrow', 'a background task cannot borrow')
        else:
            if not self.scopes: self.err(e.line, 'escape-block', '`spawn` needs a `scope`')
            else:
                sid, d = self.scopes[-1]
                for path, m in v.srcs:
                    u = self.vars[path[0]]
                    if u.depth >= d:
                        self.err(e.line, 'task-local', f'`{u.name}` ends before the task might')
                        continue
                    if self.on('scope-holds'): self.loans.append(Loan(path, m, sid, 'a task until the scope ends'))
        return Val(('Future', v.ty[3]))

    # ---- views
    def view(self, e, mut):
        """a literal built under borrow: named non-copy places are borrowed"""
        ls = e.k == 'array'; c = None if ls else self.cls[e.c]; srcs, m, lent = [], {}, False; found = []; tmp = 'view%d' % self.uid; self.uid += 1; el = UNK; own = False
        whole = lambda x, n: self.err(x.line, 'drop-owns', f'`{e.c}` has a `drop`, so it must own `{n}`') if not ls and self.has_drop(e.c) else None
        for n, mk, x in [('an element', a, b) for a, b in e.es] if ls else e.fs:
            if mk == '...':                         # borrows the pieces, or copies them
                p = self.place(x)
                if not p: self.err(x.line, 'guard', 'name this first'); continue
                rest = [(self.element(p[1]), '*')] if ls else [(self.ftype(p[1], f)[1], f) for f in c.fields if f not in {a for a, _, _ in e.fs}]
                for t, f in rest:
                    if ls: el = self.wider(el, t)
                    self.access(p, False, x.line)
                    if is_copy(t): continue
                    if mut and (ls or c.fields[f][0]): self.err(x.line, 'array-owns' if ls else 'view-mut-from-look', 'what can change owns its pieces')
                    if not ls: whole(x, f)
                    path = p[0] if p[0][1][-1:] == ('*',) else (p[0][0], p[0][1] + (f,))
                    self.loans.append(Loan(path, False, tmp, 'this object')); srcs.append((path, False))
                continue
            x = self.settle(x); fm, ft = (False, UNK) if ls else c.fields[n]; p = self.place(x); ty = p and p[1]
            if p and mk == 'mut':
                self.access(p, 'change', x.line); s = [(p[0], True)]; self.unify(ft, ty, m); found.append((self.exact, ft, ty, x.line))
            elif p and mk != 'own' and not is_copy(p[1]):
                self.access(p, False, x.line)
                if fm and mut: self.err(x.line, 'view-mut-from-look', f'`{n}` can change, `{self.pname(p)}` is only a look')
                s = [(p[0], False)]
            elif x.k in ('lit', 'array'):
                v = self.view(x, mut and (ls or fm)); s = v.srcs; ty = v.ty; lent |= v.lent; own |= v.new
            elif x.k in ('call', 'method'):
                v = self.value(x); self.err(x.line, 'guard', 'name this first') if (v.lent or v.srcs) and not is_copy(v.ty) else None; s = [] if is_copy(v.ty) else v.srcs; ty = v.ty; lent |= v.lent and not is_copy(v.ty); own |= not v.srcs and not v.lent and not is_copy(v.ty)
                if s and fm and mut and not v.mut: self.err(x.line, 'view-mut-from-look', f'`{n}` can change, this is only a look')
            else: s = []; ty = self.owned(x, 'the list' if ls else f'`{e.c}`'); own |= not is_copy(ty)
            if ls: el = self.wider(el, ty)
            else: self.unify(ft, ty, m); found.append((self.fits, ft, ty, x.line))
            if ls and mut and s: self.err(x.line, 'array-owns', f'a list that can change owns its elements' + (f', copy `{self.pname(p)}`' if p else ''))
            if s or x.k in ('lit', 'array', 'call', 'method') and v.lent and not is_copy(v.ty): whole(x, n)
            for path, k in s:
                self.loans.append(Loan(path, k, tmp, 'this object')); srcs.append((path, k))
        self.all_fit(found, m)
        self.loans = [l for l in self.loans if l.holder != tmp]
        r = Val(('arr', el) if ls else (e.c,) + tuple(m.get(t, UNK) for t in c.tparams), srcs, True); r.lent = lent; r.new = own or not ls and self.has_drop(e.c)
        return r

    def add_loan(self, path, mut, holder, what, line):
        for l in self.loans:
            if l.holder != holder and overlap(l.path, path) and (mut or l.mut):
                self.err(line, 'write-lent' if mut else 'read-lent-mut', f'already lent to {l.what}')
        self.loans.append(Loan(path, mut, holder, what))

    def borrowed(self, e, mut):
        """evaluate e under borrow / borrow mut: Val with sources"""
        p = self.place(e)
        if p:
            self.access(p, 'change' if mut else False, e.line)
            return Val(p[1], [(p[0], mut)], mut)
        if e.k in ('lit', 'array'): return self.view(e, mut)
        v = self.value(e)
        if v.guard == 'part' and (v.srcs or v.lent): self.err(e.line, 'guard', 'name what this came from first')
        if mut and not v.mut: self.err(e.line, 'result-mut', 'this result is only a look')
        return v

    # ---------------------------------------------------------------- statements
    def stmts(self, ss, want=None, value=False):
        r = None
        for i, s in enumerate(ss):
            last = i == len(ss) - 1
            r = self.stmt(s, want if last else None, value and last)
        return r

    def body(self, b, want=None):
        self.push(); r = self.stmts(b.ss, want); self.pop(b.end); return r

    def stmt(self, s, want=None, value=False):
        k, line = s.k, s.line
        if k == 'expr':
            if want is not None and s.tail and want.ret != ('void',): return self.ret(s, want)
            if value and s.tail: return self.tail_value(s.e)
            self.value(s.e)
        elif k == 'own':
            t = self.owned(s.e, f'`{s.x}`'); s.ty and self.fits(s.ty, t, line); self.declare(s.x, 'own', s.ty or t)
        elif k == 'borrow' and s.pat[0] == 'var': self.bind(s.pat[1], s.m, self.borrowed(s.e, s.m), line)
        elif k == 'borrow':
            e = self.settle(s.e)
            if not self.place(e):                       # each name would keep a piece of it
                self.value(e); self.err(line, 'guard', 'name this first')
                for n in pnames(s.pat): self.declare(n, 'look', UNK)
            elif s.pat[0] == 'arr': self.positions(s.pat, e, line)
            else:
                vs = [(m, n, self.borrowed(N('field', line, e=e, f=n), m)) for m, n in s.pat[2]]
                for m, n, v in vs: self.bind(n, m, v, line)
        elif k == 'drop':
            v = self.look(s.x); p = self.place(N('var', line, x=s.x))
            if not p: self.value(N('var', line, x=s.x)); return
            if v.imm: self.err(line, 'global-look', f'`{s.x}` is never dropped'); return
            self.access(p, 'drop', line)
            if self.keep_for_defer(v, line): return
            self.end_var(v, line, 'write-lent'); v.status, v.why = 'dropped', 'was dropped'
            if v.waits: self.exitpoint(line)  # the cleanup that waited may fail
            if hasattr(self, 'gave') and v.mode == 'own': self.gave.append(v.uid)
        elif k == 'assign':
            t = self.owned(s.r, 'an assignment') if s.op == '=' else self.value(s.r).ty
            p = self.place(s.l)
            if not p:
                v = self.value(s.l)
                if not v.mut: self.err(line, 'need-mut', 'this is only a look')
                self.fits(v.ty, t, line); return
            if s.op == '=': self.fits(p[1], t, line)
            self.access(p, 'change', line)
        elif k == 'if':
            self.value(s.c); s0 = self.snap()
            self.branches([lambda: self.body(s.a, want), lambda: s.b and self.body(s.b, want)], s0)
        elif k == 'match': self.match_(s, want)
        elif k in ('break', 'continue'):
            if not self.loops: self.errs.append((line, 'type', f'`{k}` outside a loop')); return
            n, brk, nxt = self.loops[-1]; (brk if k == 'break' else nxt).append(self.leave(n, line))
        elif k == 'return':
            if not self.fn: self.errs.append((line, 'type', '`return` belongs in a function')); return
            if s.e: self.ret(s, self.fn)
            elif self.fn.loans is not None: self.err(line, 'store-borrow', 'use `lend`')
            self.leave(0, line)
        elif k == 'ownpat':
            self.take_apart(s.e, s.pat, line)
        elif k == 'walk': self.walk(s)
        elif k == 'throw':
            if self.nodefer: self.errs.append((line, 'type', 'a `defer` cannot throw'))
            self.owned(s.e, 'the error'); self.exitpoint(line); self.dead = True
        elif k == 'try':
            s0 = self.snap(); self.catches.append((set(), {}))
            self.body(s.b); gone, held = self.catches.pop(); s1 = self.snap(); self.restore(s0); d1, self.dead = self.dead, False
            if self.on('catch-dead'):
                for u in gone:
                    if u in s0[0] and self.vars[u].status == 'live': self.vars[u].status, self.vars[u].why = 'moved', 'may have been given away before the error'
            ks = {l.key() for l in self.loans}; open_ = {sid for sid, _ in self.scopes}
            self.loans += [l for k, l in held.items() if k not in ks and l.holder in open_]
            self.body(s.c)
            if self.dead: self.restore(s1); self.dead = d1
            elif not d1: self.join(s1)
        elif k == 'while':
            self.loop(lambda: self.body(s.b), test=lambda: self.value(s.c))
        elif k == 'for': self.for_(s)
        elif k == 'scope':
            sid = 'scope%d' % self.uid; self.uid += 1
            self.scopes.append((sid, self.depth + 1)); self.body(s.b); self.scopes.pop()
            self.loans = [l for l in self.loans if l.holder != sid]
            self.exitpoint(line)
        elif k == 'blockstmt': self.body(s.b, want)
        elif k == 'global':
            if self.fn or self.depth: self.errs.append((line, 'type', f'`{s.x}` belongs at the top of the file'))  # done in check()
        elif k == 'defer':
            names = [dict(d) for d in self.names]; s0 = self.snap(); last = self.uid; keep, self.seen = self.seen, set()
            self.run_defer(s.b, names); used = {u for u in self.seen if u <= last}
            self.restore(s0); self.seen = keep | used
            self.frames[-1].append((s.b, names)); self.held.append(used)
        elif k == 'loan': self.loan(s, self.fn)
        else: raise Exception(k)

    def branches(self, bs, s0):
        """a branch that leaves (throw, break, continue, return, lend) never joins"""
        ends = []
        for b in bs:
            self.restore(s0); self.dead = False; b()
            if not self.dead: ends.append(self.snap())
        self.dead = not ends
        if ends: self.restore(ends[0]); [self.join(e) for e in ends[1:]]

    def take_apart(self, e, pat, line):
        """own C { a, b }: the object is used up, its fields get new owners"""
        t = self.owned(e, 'be taken apart')
        if pat[0] == 'arr':
            el = self.element(t)
            for _, n in pat[2]: self.declare(n, 'own', el)
            if pat[3]: self.declare(pat[3], 'own', ('arr', el))
            return
        self.taken((pat[1],), line)
        t = self.case(t, (pat[1],))
        for _, n in pat[2]: self.declare(n, 'own', self.ftype(t, n)[1])

    def positions(self, pat, e, line):
        """borrow [a, .., mut b] = xs: one check for the whole list, then every name has a place of its own"""
        if pat[3]: self.err(line, 'list-part', f'a borrow cannot name part of a list, write `..` for `{pat[3]}`')
        v = self.borrowed(e, any(m for m, _ in pat[2])); t = self.element(v.ty); path = self.place(e)[0]
        if path[1][-1:] != ('*',): path = (path[0], path[1] + ('*',))
        for m, n, ty in [(m, n, t) for m, n in pat[2]] + ([(False, pat[3], ('arr', t))] if pat[3] else []):  # the name still exists, so the error is one
            w = self.declare(n, 'mut' if m else 'look', ty); self.loans.append(Loan(path, m, w.uid, f'`{n}`'))

    def match_(self, s, want):
        self.push(); e = self.settle(s.e)
        if not self.place(e):                       # nobody named it, so the match holds it to its end
            v = self.value(e); e = N('var', s.line, x='the matched value')
            if (v.srcs or v.lent) and not is_copy(v.ty):
                if v.guard == 'part': self.err(s.line, 'guard', 'name what this came from first')
                self.bind(e.x, v.mut, v, s.line)
            else: self.declare(e.x, 'own', v.ty)
        else: self.access(self.place(e), False, s.line)
        def one(pt, b):
            self.push(); line = b.line
            if len(pt) > 2:
                x = N('as', line, e=e, ty=pt[3])
                if pt[1] and self.misfit(self.place(e)[1], pt[3]): self.err(line, 'mut-exact', 'something put in here might not fit where it came from')
                if pt[0] == 'own' and pt[2][0] in ('cls', 'arr'): self.take_apart(x, pt[2], line)
                elif pt[0] == 'own': self.declare(pt[2][1], 'own', self.owned(x, f'`{pt[2][1]}`'))
                elif pt[2][0] in ('cls', 'arr'): self.stmt(N('borrow', line, m=False, pat=pt[2], e=x))
                else: self.bind(pt[2][1], pt[1], self.borrowed(x, pt[1]), line)
            self.body(b, want); self.pop(b.end)
        self.branches([lambda pt=pt, b=b: one(pt, b) for pt, b in s.arms], self.snap())
        self.pop(s.line)

    def walk(self, s):
        """for (borrow x = a; cond; borrow x = x.next): each pass has a new `x`, which holds all that the last one held"""
        self.push(); self.bind(s.x, s.m, self.borrowed(s.e, s.m), s.line); w = self.look(s.x)
        def step():
            v = self.borrowed(s.n, s.m); w.waits |= v.lent
            if v.guard: self.err(s.line, 'guard', 'name what this came from first')
            for path, m in v.srcs:
                if path[0] != w.uid and not any(l.holder == w.uid and l.path == path and l.mut == m for l in self.loans): self.add_loan(path, m, w.uid, f'`{s.x}`', s.line)
        self.loop(lambda: self.body(s.b), after=step, test=lambda: self.value(s.c)); self.pop(s.b.end)

    def tail_value(self, e):
        e = self.settle(e); p = self.place(e)
        if p and is_copy(p[1]): self.access(p, False, e.line); return Val(p[1])
        if p and p[3].mode != 'own':
            self.access(p, False, e.line); r = Val(p[1], [(p[0], p[3].mode == 'mut')], self.writable(p)); r.lent = p[3].waits
            if p[3].new and not p[4]: r.whole = p[3].uid     # the new value itself moves on to the outer name
            return r
        if p: return Val(self.owned(e, 'the caller'))
        return self.value(e)

    def ret(self, s, f):
        if f.loans is not None:
            self.err(s.line, 'store-borrow', 'use `lend`'); return
        self.fits(f.ret, self.owned(s.e, 'the caller'), s.line)

    def bind(self, name, mut, v, line):
        w = self.declare(name, 'mut' if mut else 'look', v.ty); w.guard = v.guard == 'whole'; w.waits = v.lent; w.new = v.new or not v.srcs and not v.lent and not is_copy(v.ty)
        for path, m in v.srcs: self.add_loan(path, m, w.uid, f'`{name}`', line)

    def for_(self, s):
        hid = 'loop%d' % self.uid; self.uid += 1
        e = self.settle(s.e); p = self.place(e)
        t = p[1] if p else UNK
        et = self.element(t)
        if s.mode == 'own': et = self.element(self.owned(e, 'the loop')); srcs = []
        else:
            it = t[0] not in ('arr', '?')            # an iterator is stepped, so it must be changeable
            v = self.borrowed(e, s.mode == 'mut' or it); srcs = v.srcs
            if not p: et = self.element(v.ty)
            if v.lent: self.push(); w = self.declare('the loop', 'look', UNK); w.waits, hid = True, w.uid
            for path, m in srcs: self.add_loan(path, m, hid, 'the loop', s.line)
        def once():
            self.push()
            if s.mode == 'own': self.declare(s.pat[1], 'own', et)
            else:
                names = [s.pat[1]] if s.pat[0] == 'var' else s.pat[1]
                for n in names:
                    w = self.declare(n, 'mut' if s.mode == 'mut' else 'look', et)
                    self.loans += [Loan(path, m, w.uid, f'`{n}`') for path, m in srcs]
            self.body(s.b); self.pop(s.b.end)
        self.loop(once)
        if s.mode != 'own' and v.lent: self.pop(s.b.end)
        self.loans = [l for l in self.loans if l.holder != hid]

    def loan(self, s, f):
        if f is None or f.loans is None:
            self.errs.append((s.line, 'type', 'no `lends` in the signature')); return
        need = f.ret_mut
        e = self.settle(s.e); p = self.place(e)
        if p and p[3].mode != 'own' and not p[4] and not p[3].param:       # a named borrow is passed on whole
            v0 = p[3]; self.access(p, False, s.line)
            v = Val(p[1], [(l.path, l.mut) for l in self.loans if l.holder == v0.uid], v0.mode == 'mut')
        else:
            covered = need or p and any(m and overlap((q[0], q[1]), p[0]) for m, q in self.clause(f))
            if p and need and not self.writable(p):
                self.err(s.line, 'result-mut', f'`{self.pname(p)}` is only a look, the result says `mut`')
                v = Val(p[1], [(p[0], False)], True)
            else: v = self.borrowed(e, bool(covered and self.writable(p)) if p else need)
            if p and p[3].param and p[3].mode == 'mut' and need: v.srcs = [(p[0], True)]
        self.fits(f.ret, v.ty, s.line)
        if need and (p or v.lent): self.exact(f.ret, v.ty, s.line)
        if v.guard == 'part': self.err(s.line, 'guard', 'name what this came from first')
        if need and not v.mut: self.err(s.line, 'result-mut', 'this is only a look, the result says `mut`')
        for path, m in v.srcs:
            for q, qm in self.resolve(path, m, s.line, 'loans-clause', lambda u: u.param and u.mode != 'own'):
                ok = any(cq[0] == q[0] and cq[1] == q[1][:len(cq[1])] and (cm or not qm) for cm, cq in self.clause(f))
                if not ok: self.err(s.line, 'loans-clause', f'`{self.vars[q[0]].name}` is not in `lends`')
        self.after_loan(s.line); self.dead = True

    def clause(self, f):
        return [(m, (self.look(r).uid, fs)) for m, r, fs in f.loans]


def check(src, prelude='', globals_=None, off=()):
    return Checker(src, prelude, off).check(globals_)
