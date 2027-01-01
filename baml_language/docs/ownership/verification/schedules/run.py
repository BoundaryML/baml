"""run.py small K [part/parts] [core|await]     every program of `scope {` + up to K statements, and of up to K-1 without it
   run.py random SEED SECONDS [plain|await]  larger random programs
   run.py crosscheck SEED SECONDS         FULL against FAST against no state caching, on accepted and broken programs
   run.py workers SEED SECONDS            1, 2, 3 workers against unlimited
   run.py knock [name ...]                each concurrency rule off, and each runtime duty broken
Exploring one program stops at a fixed number of states. `explored in full` counts the programs that stayed below it both
with and without a cancel, `not explored in full` the rest.
Exits with an error if anything went wrong, if two ways of exploring disagree, or if a rule could not be shown necessary.
Every line of output is JSON or a program; seeds make it repeatable (a time limit only decides where it stops)."""
import json, random, sys, time
from collections import Counter
from base import *
from sched import _explore, NeedCancel
import small as sm, gen

RSTART = GLOBALS + START          # random programs also use the globals
SYNC = ('lock()', 'grab(', 'part(', 'send(', 'receive(', 'global_spawn', 'throw', 'risky(', 'Mutex')

def judge(src, C, full=False, fails=None, limit=4000, START=START):
    """explore one accepted program with and without a cancel; count, and collect what went wrong"""
    p = prog(START + src); plain = not any(w in src for w in SYNC); C['accepted'] += 1
    if 'spawn' not in src and 'throw' not in src and 'risky' not in src and 'defer' not in src: C['no tasks, skipped'] += 1; return
    C['with tasks'] += 1; bad = {}; whole = True
    for kill in (0, 1):
        r = explore(p, VALS, kill=kill, full=full, soft=True, limit=limit)
        C['states'] += r.states; C['schedules'] += r.paths; C['stops'] += r.stops
        whole &= not (r.cut or r.stops)
        if r.stops and r.why != 'fuel': fails.append(('stopped halfway', src, r.why))
        if r.cut: C['cut off with a cancel' if kill else 'cut off without a cancel'] += 1
        bad.update({k: v for k, v in r.bads.items()})
        if kill:
            for x in r.hits: C[f'programs with a defer pending when a cancel or failure reached: {x}'] += 1
        if kill == 0 and not r.cut:
            C['deadlock possible'] += bool(r.deadlocks); C['only a background task hangs, program never exits'] += any(not any(x.startswith('m:') for x in d) for d in r.deadlocks); C['more than one outcome'] += len(r.outcomes) > 1; C[f'tasks {r.maxtasks - 1}' if r.outcomes else 'every schedule deadlocks'] += 1
            if plain:
                C['plain (claim: one outcome)'] += 1
                if len(r.outcomes) != 1 or r.deadlocks: C['CLAIM BROKEN'] += 1; fails.append(('claim', src, str(list(r.outcomes)[:2]) + str(list(r.deadlocks))))
    C['explored in full' if whole else 'not explored in full'] += 1
    if bad:
        (kind, line), (msg, path, trace) = next(iter(bad.items()))
        fixed = errs(START + src, ())
        if fixed: C['bad, and the second-opinion defer check rejects it'] += 1; C['  kinds: ' + kind] += 1
        else: C['BAD, UNEXPLAINED'] += 1
        fails.append(('defer hole' if fixed else 'UNEXPLAINED', src, msg + ' | ' + '; '.join(explain(trace))))
    elif 'defer' in src and errs(START + src, ()): C['only the second-opinion defer check rejects it'] += 1
    return bad

def report(C, fails, t0):
    print(json.dumps(dict(C, secs=round(time.time() - t0)), indent=1)); best = {}
    for k, s, m in fails:
        if k not in best or len(s) < len(best[k][0]): best[k] = (s, m)
    for k, (s, m) in best.items(): print(f'--- {k}: {sum(f[0] == k for f in fails)}, smallest:\n{s}\n    => {m}')
    return bool(fails)

def small(K, part='0/1', which=''):
    AL = {'core': sm.CORE, 'await': sm.AWAIT, '': sm.ALPHA}[which]; i, n = map(int, part.split('/')); C, fails, t0 = Counter(), [], time.time()
    sc = AL.index('scope {'); firsts = [(sc, a, b) for a in range(len(AL)) for b in range(len(AL))]
    if i == 0: firsts += [(a,) for a in range(len(AL)) if a != sc] + [(sc,)] + [(sc, a) for a in range(len(AL))]
    for j, f in enumerate(firsts):
        if len(f) == 3 and (f[1] * len(AL) + f[2]) % n != i: continue
        grow = len(f) == 3 or len(f) == 1 and f[0] != sc; top = K + 1 if len(f) == 3 else K - 1
        if len(f) > K + 1: continue
        st = [f]
        while st:
            p = st.pop(); src = sm.text(p, AL)
            if src is None: continue
            C['tried'] += 1
            if sm.twice(p, AL): C['name used twice, skipped'] += 1; continue
            if errs(START + src): continue                       # a rejected prefix rejects everything after it
            judge(src, C, fails=fails)
            if grow and len(p) < top: st += [p + (x,) for x in range(len(AL))]
    return report(C, fails, t0)

def rand(seed, secs, plain=False, focus=False):
    r, C, fails, t0 = random.Random(seed), Counter(), [], time.time()
    while time.time() - t0 < secs:
        lines, end = gen.program(r, lambda s: not errs(RSTART + s), r.randrange(4, 13), plain, focus)
        src = '\n'.join(lines) + '\n' + end; C['statements'] += src.count(';'); C['programs'] += 1; C['has await'] += 'await' in src; C['has await and defer'] += 'await' in src and 'defer' in src
        b = judge(src, C, fails=fails, limit=1500, START=RSTART)
        for kill in (0, 1):                                      # and single random schedules, switching at every shared read and write
            for _ in range(6):
                w, how, _ = random_run(prog(RSTART + src), VALS, r, kill=kill, full=True, soft=True); C['random schedules: ' + how] += 1
                if w.bads and not b:
                    fx = errs(RSTART + src, ()); fails.append(('defer hole' if fx else 'UNEXPLAINED random', src, str(w.bads[0]) + ' | ' + '; '.join(explain(w.trace)))); C['random schedule bad' + ', UNEXPLAINED' * (not fx)] += 1; b = 1
    return report(C, fails, t0)

def crosscheck(seed, secs):
    r, C, t0 = random.Random(seed), Counter(), time.time(); off = [x for x in RULES if x not in ('mark', 'defer-any-exit')]
    while time.time() - t0 < secs:
        o = DOC + (tuple(r.sample(off, r.choice((1, 3, 6)))) if r.random() < .6 else ()); kill = r.random() < .3
        if r.random() < .5: lines, end = gen.program(r, lambda s: not errs(RSTART + s, o), r.randrange(3, 6)); src = '\n'.join(lines) + '\n' + end
        else:
            p = (sm.ALPHA.index('scope {'),); src = None
            for _ in range(30):
                q = p + (r.randrange(len(sm.ALPHA)),); s = sm.text(q, sm.ALPHA)
                if s and not errs(RSTART + s, o): p, src = q, s
                if len(p) > 4: break
        if not src or 'spawn' not in src: continue
        P = prog(RSTART + src); a, b = (explore(P, VALS, kill=kill, full=f, soft=True, limit=4000) for f in (True, False))
        if a.cut or b.cut: C['too big'] += 1; continue
        C['compared'] += 1; C['FULL states'] += a.states; C['FAST states'] += b.states; C['FULL schedules'] += a.paths; C['one goes wrong'] += bool(a.bads)
        ba, bb = bool(a.bads), bool(b.bads)
        if ba != bb: C['DISAGREE bad'] += 1; print('DISAGREE', src, a.bads.keys(), b.bads.keys())
        if not ba and (set(a.outcomes) != set(b.outcomes) or set(a.deadlocks) != set(b.deadlocks)): C['DISAGREE outcomes'] += 1; print('OUTCOMES', src, a, b)
        if b.paths < 400:
            c = explore(P, VALS, kill=kill, full=False, soft=True, cache=False, limit=20000)
            if not c.cut:
                C['also without caching'] += 1
                if bool(c.bads) != bb or not bb and set(c.outcomes) != set(b.outcomes): C['DISAGREE caching'] += 1; print('CACHE', src)
    print(json.dumps(dict(C, secs=round(time.time() - t0)), indent=1))
    return any(k.startswith('DISAGREE') for k in C)

def workers(seed, secs):
    r, C, t0, ex = random.Random(seed), Counter(), time.time(), {}
    while time.time() - t0 < secs:
        plain = r.random() < .2; lines, end = gen.program(r, lambda s: not errs(RSTART + s), r.randrange(3, 7), plain); src = '\n'.join(lines) + '\n' + end
        if src.count('spawn') < 2: continue
        P = prog(RSTART + src); base = explore(P, VALS, soft=True, limit=1500, cv=True)
        if base.cut: C['too big'] += 1; continue
        C['programs'] += 1; ch = 'send(' in src
        try: _explore(P, VALS, 0, 1500, False, True, dict(soft=True)); can = False
        except NeedCancel: can = True                            # some schedule cancels a task
        C['with neither send nor cancel'] += not ch and not can
        for pol in ('always', 'block', 'blocking'):
            prev = None
            for N in (1, 2, 3):
                x = explore(P, VALS, soft=True, limit=6000, workers=N, policy=pol)
                if x.cut: C['too big'] += 1; break
                C[f'{pol}, {N} workers: bad'] += bool(x.bads)
                o, d = set(x.outcomes), bool(x.deadlocks)
                if not o <= set(base.outcomes): C[f'{pol}, {N}: OUTCOME UNLIMITED LACKS'] += 1; print('EXTRA', src)
                if prev is not None and not prev <= o: C[f'{pol}: MORE WORKERS LOST AN OUTCOME'] += 1
                prev = o
                if o != set(base.outcomes): k = f'{pol}, {N}: fewer outcomes' + (' (sends)' if ch else ' (cancels)' if can else ' (NEITHER)'); C[k] += 1; ex[k] = min(ex.get(k, src), src, key=len)
                if d != bool(base.deadlocks): k = f'{pol}, {N}: deadlock differs'; C[k] += 1; ex[k] = min(ex.get(k, src), src, key=len)
    print(json.dumps(dict(sorted(C.items()), secs=round(time.time() - t0)), indent=1))
    for k, s in ex.items(): print(f'--- {k}:\n{s}')
    return any(n for k, n in C.items() if k.endswith(('bad', 'LACKS', 'LOST AN OUTCOME')))

if __name__ == '__main__':
    c, a = sys.argv[1], sys.argv[2:]
    if c == 'small': wrong = small(int(a[0]), a[1] if len(a) > 1 else '0/1', a[2] if len(a) > 2 else '')
    elif c == 'random': wrong = rand(int(a[0]), float(a[1]), 'plain' in a, 'await' in a)
    elif c == 'crosscheck': wrong = crosscheck(int(a[0]), float(a[1]))
    elif c == 'workers': wrong = workers(int(a[0]), float(a[1]))
    elif c == 'knock': import knock; wrong = knock.main(a)
    else: sys.exit(__doc__)
    sys.exit(wrong)
