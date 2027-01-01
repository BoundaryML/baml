"""usage: fuzz.py seed seconds [rule to switch off]      fails if it found something"""
import random, sys, time, json
from gen import *
from checker import Checker
from syntax import ParseError
from interp import Interp, Bad, Stop, execute

GT = {'xs': ('arr', ('int',)), 'ys': ('arr', ('int',)), 'foo': ('Foo',), 'cars': ('arr', ('Car',)), 'n': ('int',)}
TY = {'Zip': 'Zip<int, int>'}

def ok(src, off=()):
    try: return not Checker(src, PP, off).check(GT)
    except ParseError: return False

def bad(src):
    for late in (False, True):
        b = execute(PP, src, VALS(), late)
        if b: return b

def make(r, off, n):
    g = Gen(r); head = START_CODE; f = None
    if r.random() < .5:                              # add a random lending function, and one call that binds its result
        for _ in range(12):
            h = Gen(r); ps, cl = h.rand_fn(); body = ''
            for _ in range(r.randrange(0, 4)):
                l = h.line()
                if l and l[1] == 0 and 'spawn' not in l[0] and ' m' not in l[0].replace(' mut', '') and 'n' not in l[0].split():
                    body += l[0] + ' '; h.env[-1].update(l[2])
            for _ in range(r.choice([0, 0, 1, 1, 2])):          # own values, defers, a lend from inside a loop
                q = r.random(); b = h.simple()
                if q < .3: v = h.fresh(); body += f'own {v} = [{r.randrange(9)}]; '; h.env[-1][v] = 'int[]'
                elif q < .8 and 'None' not in b: body += f'defer {{ {b} }} '
                elif h.pl('Car[]'): body += f'for (borrow w in {h.pl("Car[]")}) {{ LOOP }} '
            t, ty = h.expr()
            if 'LOOP' in body: body = body.replace('LOOP', 'lend w;' if ty == 'Car' else 'print(w);')
            if not t or ty in ('fn', 'fut') or 'lock' in t: continue
            t2, ty2 = h.expr()
            tail = f'if ({r.randrange(2)} > 0) {{ lend {t} }} else {{ lend {t2} }}' if t2 and ty2 == ty and r.random() < .5 and 'lock' not in t2 else f'lend {t}'
            f = f'function f0({", ".join(m + k + ": " + TY.get(q, q) for m, k, q in ps)}) -> {TY.get(ty, ty)} lends {r.choice(["", "mut "])}{{ {", ".join(cl)} }} {{ {body}{tail} }}\n'
            try:
                if ok(f + head, off): head = f + head; break
            except Exception: pass
            f = None
    lines, depth = [], 0
    if f:
        args = [((m if m else '') + str(g.pl(q)), q) for m, _, q in ps]
        pre = ''
        for m, k, q in ps:
            if q in ('Cursor', 'Zip'):
                v = g.fresh(); g.env[0][v] = q
                pre += (f'own {v} = Cursor {{ items: [5], at: 0 }};\n' if q == 'Cursor' else f'own {v} = Zip {{ first: [1], second: [2, 3], curr: 0 }};\n')
        a = ', '.join(m + str(g.pl(q)) for m, _, q in ps); v = g.fresh()
        for bm in ('mut ', ''):
            s = f'{pre}borrow {bm}{v} = f0({a});'
            if ok(head + s, off): lines.append(s); g.env[0][v] = ty; break
    tries = 0
    while len(lines) < n and tries < n * 5:
        tries += 1; l = g.line()
        if not l: continue
        t, d, new = l
        nd = depth + d
        src = head + '\n'.join(lines + [t]) + '\n' + '}' * nd
        if not ok(src, off): continue
        lines.append(t); depth = nd
        if d < 0: g.env.pop()
        if d > 0: g.env.append({})
        g.env[-1].update(new)
    return head, lines + ['}'] * depth

def shrink(head, lines, off):
    i = 0
    while i < len(lines):
        for w in range(min(len(lines) - i, 6), 0, -1):
            c = lines[:i] + lines[i + w:]
            try:
                if ok(head + '\n'.join(c), off) and bad(head + '\n'.join(c)): lines = c; break
            except Exception: pass
        else: i += 1
    return lines

def main():
    seed, secs = int(sys.argv[1]), float(sys.argv[2]); off = tuple(sys.argv[3:])
    r = random.Random(seed); t0 = time.time(); n = st = 0; crashes = {}; feats = {}
    while time.time() - t0 < secs:
        try: head, lines = make(r, off, r.randrange(4, 16))
        except RecursionError: continue
        src = head + '\n'.join(lines)
        n += 1; st += len(lines)
        for k in ('borrow mut', 'spawn', 'scope', ') ->', 'f0(', 'for (', 'while', 'if (', 'Pair {', 'Hold {', 'lock()', 'await', 'defer', 'lend w', 'tape()', 'Tape {', 'Rack {'):
            feats[k] = feats.get(k, 0) + (k in src)
        b = bad(src)
        if b:
            try: lines = shrink(head, lines, off); b = bad(head + '\n'.join(lines))
            except Exception: pass
            print(json.dumps(dict(found=str(b), src=head + '\n'.join(lines), n=n, secs=round(time.time() - t0, 1)))); return 1
    print(json.dumps(dict(found=None, n=n, statements=st, feats=feats)))
if __name__ == '__main__': sys.exit(main())
