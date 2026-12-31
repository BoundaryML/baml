"""evidence.py knock   : switch each rule off; the fuzzer must then find a program that really goes wrong
   evidence.py small K : check EVERY program of up to K statements over a fixed alphabet"""
import sys, json, subprocess, time
from concurrent.futures import ThreadPoolExecutor, ProcessPoolExecutor
from checker import RULES, Checker
from fuzz import ok, bad, PP, GT

# found by hand where random search is slow; each is accepted only with the rule off
WITNESS = {
 'mut-exact': 'function s(mut g: once () -> void, own ys: int[]) -> void { g = () -> |own ys| { archive(own ys); }; }\nown f = () -> { print(1); };\ns(mut f, own xs);\nf();\nf();',
 'drop-owns': 'class V { mut l: int[] implements baml.Drop { function drop(last self) -> void throws never { self.l = []; } } }\nfunction f(a: int[]) -> void { borrow v = V { l: a }; }\nf(xs);\nprint(xs);',
 'array-owns': 'borrow mut z = [xs];\nown a = z.remove(0);\nprint(xs);',
 'once': 'own f = () -> |own xs| { archive(own xs); };\nf();\nf();',
 'detached-borrow': '{ own t = [1];\nglobal_spawn { print(t); };\n}',
 'escape-block': 'borrow x = {\n  own t = [1, 2];\n  borrow y = t;\n  y\n};\nprint(x);',
 'cleanup-clause': 'function f(a: int[], b: int[]) -> int[] lends { a } { defer { print(b); } lend a }\nborrow x = f(xs, ys);\ndrop ys;\nprint(x);',
 'result-mut': 'function f(mut p: int[]) -> Two lends mut { mut p } { borrow t = Two { l: p, r: p }; lend t }\nclass Two { mut l: int[] mut r: int[] }\nborrow mut t = f(mut xs);\nborrow a = t.l;\nt.r.push(1);\nprint(a);',
 'task-local': 'scope {\n own t = [1];\n spawn { print(t); };\n}',
 'store-borrow': 'own x = smallest(xs, ys);\nprint(xs);',
 'guard': 'own q = Mutex.new(Cursor { items: [1], at: 0 });\nborrow mut c = q.lock().items;\nborrow mut d = q.lock();\nd.step();\nprint(c);',
 'capture-mut': 'xs.for_each((q) -> { xs.push(1); });',
 'loans-clause': 'function f(a: int[], b: int[]) -> int[] lends { a } { lend b }\nborrow x = f(xs, ys);\nys.push(1);\nprint(x);',
}

def knock1(rule):
    w = WITNESS.get(rule)
    if w and not ok(w) and ok(w, (rule,)):
        b = bad(w)
        if b: return rule, 'by hand', str(b), w
    for seed in range(3):
        o = subprocess.run([sys.executable, 'fuzz.py', str(100 + seed), '9', rule], capture_output=True, text=True).stdout
        try: d = json.loads(o)
        except Exception: continue
        if d['found'] and not ok(d['src']): return rule, f"random, program {d['n']}", d['found'], d['src']
    return rule, None, None, None

def knock():
    miss = 0
    with ThreadPoolExecutor(4) as ex:
        for r, how, b, src in ex.map(knock1, RULES):
            print(f'{r:20} {how or "NOTHING FOUND":22} {b or ""}')
            miss += how is None
            if '-v' in sys.argv and src: print('    ' + src.replace('\n', '\n    '))
    print(f'{len(RULES) - miss} of {len(RULES)} rules shown necessary (`mark` only makes calls readable)')

ALPHA = '''own A = xs;|borrow A = xs;|borrow mut A = xs;|borrow A = foo.items;|borrow mut A = foo.items[0];|borrow A = foo.get(0);|borrow mut A = zip(xs, ys);
borrow mut A = Cursor { items: mut xs, at: 0 };|borrow A = smallest(xs, ys);|borrow A = B;|borrow mut A = B;|borrow mut A = B.items;|borrow A = B.first;|own A = B;
drop A;|drop xs;|xs.push(1);|ys.push(1);|print(xs);|print(A);|print(B);|A.push(1);|A.curr += 1;|A.step();|foo.register(0, "s");|foo.name;|foo.items = [];|print(foo);
borrow mut A = () -> |mut xs| { xs.push(1); };|borrow A = () -> { print(xs); };|A();|scope { spawn { print(xs); }; xs.push(1); }|archive(own xs);'''.replace('\n', '|').split('|')
# '|mut xs|' was split; rebuild it
ALPHA = [a for a in ALPHA if a and not a.startswith((' { xs', 'mut xs')) and a != 'borrow mut A = () -> '] + ['borrow mut A = () -> |mut xs| { xs.push(1); };', 'scope { spawn |mut xs| { xs.push(1); }; print(ys); }',
    'borrow A = [xs, ys];', 'borrow A = [mut xs];', 'borrow mut A = [own xs, [2]];', 'borrow mut A = [xs];', 'borrow A = B[0];', 'own A = B.remove(0);', 'print([xs, ys]);',
    'borrow mut A = made();', 'borrow A = open(mut foo);', 'borrow A = tail(xs, ys);', 'borrow A = tail(made(), ys);', 'drop foo;']
G = lambda: {'xs': [1, 2], 'ys': [4], 'foo': {'_': 'Foo', 'items': [{'_': 'Car', 'name': 'd'}], 'name': 'g'}}
GG = {k: GT[k] for k in ('xs', 'ys', 'foo')}

def alphabet():
    out = []
    for a in ALPHA:
        for n in ('p', 'q'):
            if 'A' not in a.replace('Array', '') and n == 'q': continue
            s = a.replace('A', n) if 'A' in a else a
            for m in ('p', 'q'):
                if 'B' not in s:
                    out.append(s); break
                if m != n: out.append(s.replace('B', m))
    return list(dict.fromkeys(out))

def grow(args):
    first, K = args
    from interp import execute
    n = acc = 0; fails = []
    st = [first]
    AL = alphabet()
    while st:
        p = st.pop(); n += 1
        src = '\n'.join(AL[i] for i in p)
        if any(AL[i].split()[0] in ('own', 'borrow') and any(AL[j].split('=')[0].split()[-1] == AL[i].split('=')[0].split()[-1] and AL[j].split()[0] in ('own', 'borrow') for j in p[:k]) for k, i in enumerate(p) if k == len(p) - 1): continue
        if Checker(src, PP).check(GG): continue              # a rejected prefix rejects everything after it
        acc += 1
        for late in (False, True):
            b = execute(PP, src, G(), late)
            if b: fails.append((str(b), src)); break
        if len(p) < K: st += [p + (i,) for i in range(len(AL))]
    return n, acc, fails

def small(K):
    AL = alphabet(); t = time.time()
    with ProcessPoolExecutor(4) as ex: rs = list(ex.map(grow, [((i, j), K) for i in range(len(AL)) for j in range(len(AL))], chunksize=8))
    f = [x for r in rs for x in r[2]]
    print(f'alphabet {len(AL)}, up to {K} statements: {sum(r[0] for r in rs)} programs tried, {sum(r[1] for r in rs)} accepted, {len(f)} went wrong, {time.time() - t:.0f}s')
    for b, s in sorted(f, key=lambda x: len(x[1]))[:3]: print(b, '\n' + s)

if __name__ == '__main__':
    if sys.argv[1] == 'knock': knock()
    else: small(int(sys.argv[2]))
