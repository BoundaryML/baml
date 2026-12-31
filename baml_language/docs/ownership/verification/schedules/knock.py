"""Switch each rule off, and break each runtime duty: a bad schedule must then turn up.
For a rule: the smallest program from the statement set (plus a few extra statements) that all rules together reject,
that is accepted without this one, that uses a task, and that goes wrong in some schedule. WITNESS is used where the set has none."""
import random, sys, time
from base import *
import small as sm

EXTRA = {'guard': ['spawn { borrow mut c = k.lock().a; c.push(1); };'], 'detached-borrow': ['global_spawn { print(xs); };'],
 'capture-mut': ['spawn { n += 1; };', 'spawn { xs.push(1); };'], 'escape-block': ['spawn { print(xs); };'],
 'need-mut': ['borrow b = xs;', 'spawn |mut b| { b.push(5); };'], 'store-borrow': ['tx.send(lent(xs));', 'own t = lent(xs);', 'spawn |mut t| { t.push(5); };'],
 'give-borrowed': ['spawn { tx.send(own xs); };', 'tx.send(own b);', 'spawn |own b| { b.push(5); };'], 'take-part': ['spawn { tx.send(s.a); };', 'own t = s.a;', 'spawn |mut s| { s.a.push(1); };', 'spawn |mut t| { t.push(1); };'],
 'global-look': ['spawn { g.a.push(1); };', 'global_spawn { borrow mut v = g.a; v.push(1); };', 'print(g);']}
WITNESS = {
 'closure-kind': 'function both(say: () -> void) -> void { scope { spawn { say(); }; spawn { say(); }; } }\nboth(() -> |mut xs| { xs.push(1); });',
 'no-copy': 'scope { own f = spawn { [1] }; own h = f.clone(); own a = await f; own b = await h; a.push(1); print(b); }',
 'once': 'own f = () -> |own xs| { eat(own xs); };\nscope { spawn |own f| { f(); f(); }; }',
 'loans-clause': 'function f(a: int[], mut b: int[]) -> int[] lends { a } { lend b }\nborrow x = f(xs, mut ys);\nscope { spawn |mut ys| { ys.push(1); }; print(x); }',
 'cleanup-clause': 'function f(a: int[], b: int[]) -> int[] lends { a } { defer { print(b); } lend a }\nborrow x = f(xs, ys);\nscope { spawn |mut ys| { ys.push(1); }; drop x; }',
 'result-mut': 'function f(a: int[]) -> int[] lends mut { a } { lend a }\nscope { spawn { borrow mut v = f(xs); v.push(1); }; spawn { print(xs); }; }',
 'own-view': 'own f = () -> { print(xs); };\nglobal_spawn |own f| { f(); };',
 'view-mut-from-look': 'class V { mut l: int[] }\nfunction f(a: int[]) -> void { borrow mut v = V { l: a }; v.l.push(1); }\nscope { spawn { f(xs); }; spawn { f(xs); }; }',
 'frozen-field': 'class Z { items: int[] }\nscope { spawn { print(xs); }; borrow mut v = Z { items: xs }; v.items.push(1); }',
 'defer-needs': 'scope { spawn { own t = [1, 2]; defer { print(t); } if (n < 1) { eat(own t); throw "e"; } }; }',
 'hide-shares': 'scope { own t = [1]; spawn |own t| { print(t); }; own t = [9]; }',
 'no-unwind': 'scope { spawn { borrow mut g = m.lock(); g += 1; log("io"); g += 1; }; }',
 'read-lent-mut': 'scope { spawn |mut xs| { xs.push(1); }; print(xs); }', 'write-lent': 'scope { spawn { print(xs); }; xs.push(1); }',
}
# left out: sched.py doesn't run a class's `drop` and has no union types, so it can't show what `drop-owns` and `mut-exact` prevent
CONCURRENT = [r for r in RULES if r not in ('mark', 'array-owns', 'defer-any-exit', 'drop-owns', 'mut-exact')]
DUTY = {'nojoin': 0, 'nojoin-error': 0, 'early-free': 0, 'defer-cancel': 1, 'no-unwind': 1, 'norelease': 0, 'exit-early': 0, 'own-shares': 0, 'hide-shares': 0}
S0 = GLOBALS + START

def search(ok, go, AL, secs, top=3):
    """shortest first over the statement set"""
    t0 = time.time(); level = [()]
    for size in range(1, top + 2):
        nxt = []
        for p in level:
            for x in range(len(AL)):
                if time.time() - t0 > secs: return None
                q = p + (x,); src = sm.text(q, AL)
                if src is None: continue
                if sm.twice(q, AL) or not ok(S0 + src): continue
                nxt.append(q)
                if 'spawn' in src:
                    r = go(src)
                    if r: return src.strip(), r
        level = nxt
    return None

def bads(src, kill=0, mut=()):
    r = explore(prog(S0 + src), VALS, kill=kill, soft=True, limit=1500, mut=mut)
    return r if r.bads else None

def rate(src, kill=0, mut=(), n=300):
    """how often one random schedule notices"""
    rnd = random.Random(1); hit = hurt = 0; P = prog(S0 + src); kinds = set()
    for _ in range(n):
        w, _, _ = random_run(P, VALS, rnd, kill=kill, full=True, soft=True, mut=mut)
        seen = {k for k, *_ in w.bads}; hit += bool(seen); hurt += bool(seen - {'race', 'conflict', 'dangling'}); kinds |= seen
    return hit, n, hurt

def tell(name, src, kill, mut, how):
    f = explore(prog(S0 + src), VALS, kill=kill, soft=True, mut=mut, full=True, limit=20000)
    if not f.bads: print(f'{name:20} NOT CONFIRMED IN FULL MODE'); return 0
    order = {'dead': 0, 'two-owners': 1, 'lost': 2, 'defer': 3, 'race': 4}
    (kind, _), (msg, _, trace) = min(f.bads.items(), key=lambda b: (order.get(b[0][0], 9), len(b[1][2])))
    h, n, hurt = rate(src, kill, mut)
    print(f'{name:20} {how}; saw {sorted({k for k, _ in f.bads})}; of {n} random schedules {h} are flagged, {hurt} show damage already done'); print('    ' + src.replace('\n', '\n    '))
    base = S0.count('\n'); print(f'    => {msg}   (program starts at line {base + 1})\n    schedule: ' + '; '.join(explain(trace)[-14:])); return 1

def one(rule, secs=35):
    al = EXTRA.get(rule, []) + sm.CORE
    ok = lambda s: not errs(s, DOC + (rule,))
    def go(src):
        if not errs(S0 + src): return None
        for kill in ((0, 1) if rule in ('defer-needs', 'catch-dead') else (0,)):
            if bads(src, kill): return kill
        return None
    w = WITNESS.get(rule)
    if w:
        if not ok(S0 + w) or not errs(S0 + w): print(f'{rule:20} WITNESS IS WRONG', errs(S0 + w, DOC + (rule,)), errs(S0 + w)); return 0
        if not bads(w): print(f'{rule:20} nothing found with the witness'); return 0
        return tell(rule, w, 0, (), 'by hand')
    def go2(src):
        k = go(src); return None if k is None else (k,)
    f = search(ok, go2, al, secs)
    if not f: print(f'{rule:20} NOTHING FOUND'); return 0
    return tell(rule, f[0], f[1][0], (), 'found by search')

def duty(m, kill, secs=35):
    w = WITNESS.get(m); f = (w, 0) if w and not errs(S0 + w) and bads(w, kill, (m,)) else search(lambda s: not errs(s), lambda src: bads(src, kill, (m,)), sm.CORE, secs)
    if not f: print(f'runtime {m:12} NOTHING FOUND'); return 0
    return tell('runtime ' + m, f[0], kill, (m,), 'by hand' if WITNESS.get(m) else 'found by search')

def main(args=()):
    todo = args or CONCURRENT + [d for d in DUTY if d != 'own-shares']; n = 0          # a dead name stays dead, so sharing it harms nobody
    for x in todo: n += one(x) if x in RULES else duty(x, DUTY[x]); sys.stdout.flush()
    print(f'{n} of {len(todo)} shown necessary'); return n < len(todo)
