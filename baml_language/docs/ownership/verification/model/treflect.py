"""Calls on a function whose shape is only known at run time, `mut` needs the exact type, and `binding_lifetime x`.
treflect.py            : programs with a known answer, then with the run-time check off
treflect.py small K    : every program of up to K statements; more words switch rules off
treflect.py unchecked K: the same with the run-time check off
treflect.py lax K      : the same when a `match` on a function ignores its kind
treflect.py perm K     : does `binding_lifetime x` agree with what the checker then accepts, after every program of up to K statements?"""
import sys, time, itertools
from concurrent.futures import ProcessPoolExecutor
from checker import Checker, LEVELS, DOC
import interp
from interp import execute
from syntax import parse, ParseError
PP = parse('''
class Cart { mut items: int[] name: string }
class View { mut items: int[] }
function looks(a: int[]) -> int { a.length() }
function adds(mut a: int[], n: int) -> void { a.push(n); }
function takes(own a: int[]) -> int[] { a.push(9); a }
function eats(own a: int[]) -> void { drop a; }
function both(a: int[], mut b: int[]) -> void { b.push(a.length()); }
function lends_it(a: int[]) -> int[] lends { a } { lend a }
function named(s: string) -> string { s }
function shows(c: Cart) -> void { print(c); }
function keeps(own c: View) -> View { c }
function archive(own xs: int[]) -> void { drop xs; }
function run(f: SharedFunction, mut a: int[]) -> void { f(mut a, 3); f(a); }
function once_(own f: OnceFunction) -> void { f(); }
function many(mut f: MutFunction) -> void { f(); f(); }
''')
I = ('arr', ('int',)); GT = dict(xs=I, ys=I, n=('int',))
W = lambda: dict(xs=[1, 2], ys=[4], n=2)
def errs(s, off=DOC): return Checker(s, PP, off).check(GT)
def wrong(s): return next((b for f in itertools.product((0, 1), repeat=2 if 'coin' in s else 1) for late in ((False, True) if 'spawn' in s else (False,)) for b in [execute(PP, s, W(), late, f, 200)] if b), None)
F = lambda n: f'own f: SharedFunction = {n};\n'
ANY3 = '''function any(own f: AnyFunction) -> void { match (f) { own g: OnceFunction => { g(); }, borrow g: SharedFunction => { g(); g(); }, borrow mut g: MutFunction => { g(); g(); } } }
'''

T = {
# AnyFunction is any of the three. Find out which one it is before calling
'any: called directly': ('function g(f: AnyFunction) -> void { f(); }', 0),
'any: called with a map': ('function g(f: AnyFunction) -> void { f.call_dynamic(own { "a": [1] }); }', 0),
'any: closures that borrow are not given away': (ANY3 + 'any(() -> |mut xs| { xs.push(1); });', 0),
'any: match, all three': (ANY3 + 'own h = () -> { print(1); };\nany(own h);\nany(() -> |own xs| { archive(own xs); });', 1),
'any: the changing one': ('function any(mut f: AnyFunction) -> void { match (f) { borrow mut g: MutFunction => { g(); g(); }, borrow g: SharedFunction => { g(); }, _ => {} } }\nany(() -> |mut xs| { xs.push(1); });\nprint(xs);', 1),
'any: the changing one, through a look': ('function any(f: AnyFunction) -> void { match (f) { borrow mut g: MutFunction => { g(); }, _ => {} } }', 0),
'any: the changing one, looked at and called': ('function any(mut f: AnyFunction) -> void { match (f) { borrow g: MutFunction => { g(); }, _ => {} } }', 0),
'any: the one-time one, borrowed': ('function any(mut f: AnyFunction) -> void { match (f) { own g: OnceFunction => { g(); }, _ => {} } }', 0),
'any: the one-time one, twice': ('function any(own f: AnyFunction) -> void { match (f) { own g: OnceFunction => { g(); g(); }, _ => {} } }', 0),
'any: gone after it was called once': ('function any(own f: AnyFunction) -> void { match (f) { own g: OnceFunction => { g(); }, _ => {} }\nprint(f); }', 0),
'any: lent for change needs the umbrella': ('function s(mut g: AnyFunction, own ys: int[]) -> void { g = () -> |own ys| { archive(own ys); }; }\nown f: SharedFunction = looks;\ns(mut f, own xs);\nf(ys);', 0),
'any: replaced, then matched again': ('function s(mut g: AnyFunction, own ys: int[]) -> void { g = () -> |own ys| { archive(own ys); }; }\nown f: AnyFunction = looks;\ns(mut f, own xs);\nmatch (f) { own g: OnceFunction => { g(); }, borrow g: SharedFunction => { g(ys); }, _ => {} }', 1),
'any: replaced while matched': ('own f: AnyFunction = looks;\nmatch (f) { borrow g: SharedFunction => { f = () -> { print(1); }; g(ys); }, _ => {} }', 0),
'a type does not lie': ('own f: SharedFunction = () -> |own xs| { archive(own xs); };', 0),
# marks at a dynamic call
'look': (F('looks') + 'f(xs);\nf(xs);\nprint(xs);', 1),
'change': (F('adds') + 'f(mut xs, 3);\nprint(xs);', 1),
'give': (F('takes') + 'own r = f(own xs);\nprint(r);', 1),
'give, then use': (F('takes') + 'f(own xs);\nprint(xs);', 0),
'forgot mut: refused at run time': (F('adds') + 'f(xs, 3);\nprint(xs);', 1),
'forgot own: refused at run time': (F('takes') + 'f(xs);\nprint(xs);', 1),
'more than it needs': (F('looks') + 'f(mut xs);\nprint(xs);', 1),
'own where a look is wanted': (F('looks') + 'f(own xs);\nprint(ys);', 1),
'same list twice, once for change': (F('both') + 'f(xs, mut xs);', 0),
'two lists': (F('both') + 'f(xs, mut ys);\nprint(xs, ys);', 1),
'change something lent': (F('adds') + 'borrow a = xs;\nf(mut xs, 1);\nprint(a);', 0),
'change through a look': ('function g(a: int[], f: SharedFunction) -> void { f(mut a, 1); }', 0),
'give what is borrowed': ('function g(a: int[], f: SharedFunction) -> void { f(own a); }', 0),
'new value to own': (F('takes') + 'own r = f([1]);\nr.push(2);\nprint(r);', 1),
'new value to mut': (F('adds') + 'f([1], 2);', 1),
'view to a look': (F('shows') + 'f(Cart { items: xs, name: "a" });\nprint(xs);', 1),
'view to own: refused at run time': (F('keeps') + 'own r = f(View { items: xs });\nprint(r, xs);', 1),
'lending function: refused': (F('lends_it') + 'own r = f(xs);\nxs.push(1);\nprint(r);', 1),
'result is yours': (F('takes') + 'own r = f(own xs);\nr = [2];\nprint(r);', 1),
'wrong type': (F('named') + 'f(mut xs);\nprint(xs);', 1),
'in two tasks, look': (F('looks') + 'scope { spawn { f(xs); }; spawn { f(xs); }; }', 1),
'in two tasks, change': (F('adds') + 'scope { spawn |mut xs| { f(mut xs, 1); }; spawn |mut xs| { f(mut xs, 1); }; }', 0),
'the function changes and is passed': ('function g(mut f: MutFunction) -> void { f(mut f); }', 0),
# a map
'map: all three': (F('both') + 'f.call_dynamic(own { "a": [1], "b": own xs });\nprint(ys);', 1),
'map: give': (F('takes') + 'own m = { "a": own xs };\nown r = f.call_dynamic(own m);\nr.push(1);\nprint(r);', 1),
'map: used after': (F('looks') + 'own m = { "a": own xs };\nf.call_dynamic(own m);\nprint(m);', 0),
'map: made of borrows': (F('looks') + 'borrow m = { "a": xs };\nf.call_dynamic(own m);', 0),
'map: no mark': (F('looks') + 'own m = { "a": [1] };\nf.call_dynamic(m);', 0),
'map: wrong name': (F('looks') + 'f.call_dynamic(own { "b": [1] });', 1),
# the three kinds
'look does not fit mut': ('own f = () -> { print(1); };\nfunction g(f: SharedFunction) -> void { h(f); }\nfunction h(f: MutFunction) -> void { print(1); }', 0),
'look does not fit once': ('own f: SharedFunction = looks;\nonce_(own f);', 0),
'mut does not fit look': ('function g(f: MutFunction) -> void { h(f); }\nfunction h(f: SharedFunction) -> void { print(1); }', 0),
'once does not fit look': ('function g(own f: OnceFunction) -> void { h(f); }\nfunction h(f: SharedFunction) -> void { print(1); }', 0),
'once does not fit mut': ('function g(own f: OnceFunction) -> void { many(mut f); }', 0),
'once called once': ('once_(() -> |own xs| { archive(own xs); });', 1),
'once called twice': ('function g(own f: OnceFunction) -> void { f(); f(); }', 0),
'once, only borrowed': ('function g(f: OnceFunction) -> void { f(); }', 0),
'mut called through a look': ('function g(f: MutFunction) -> void { f(); }', 0),
'mut called': ('many(() -> |mut xs| { xs.push(1); });\nprint(xs);', 1),
'mut closure for look': ('function g(f: SharedFunction) -> void { f(); }\ng(() -> |mut xs| { xs.push(1); });', 0),
'look given to own mut: separate': ('function g(own f: MutFunction) -> void { f(); f(); }\nown h: SharedFunction = looks;\ng(own h);', 0),
'look given to own once': ('function g(own f: once () -> void) -> void { f(); }\nown h = () -> { print(1); };\ng(own h);', 1),
'look lent as mut, by name': ('function g(mut f: mut () -> void) -> void { f(); f(); }\nown h = () -> { print(1); };\ng(mut h);', 0),
'look lent as mut, written in place': ('function g(mut f: mut () -> void) -> void { f(); f(); }\ng(() -> { print(1); });', 1),
'look lent as mut, wrapped': ('function g(mut f: mut () -> void) -> void { f(); f(); }\nown h = () -> { print(1); };\ng(() -> { h(); });\nh();', 1),
'mut given to own once: separate': ('function g(own f: MutFunction) -> void { once_(own f); }', 0),
# `mut` needs the exact type
'once put where look was': ('function s(mut g: once () -> void, own ys: int[]) -> void { g = () -> |own ys| { archive(own ys); }; }\nown f = () -> { print(1); };\ns(mut f, own xs);\nf();\nf();', 0),
'the same with AnyFunction': ('function s(mut g: OnceFunction, own ys: int[]) -> void { g = () -> |own ys| { archive(own ys); }; }\nown f: SharedFunction = looks;\ns(mut f, own xs);\nf(ys);', 0),
'exact type': ('function s(mut g: SharedFunction) -> void { g = looks; }\nown f: SharedFunction = adds;\ns(mut f);\nf(ys);', 1),
'once assigned to look': ('own f = () -> { print(1); };\nf = () -> |own xs| { archive(own xs); };', 0),
'one of a union, for change': ('class A { x: int[] }\nclass B { y: int[] }\nfunction s(mut u: A | B) -> void { u = B { y: [1] }; }\nown a = A { x: [1] };\ns(mut a);\nprint(a.x);', 0),
'one of a union, to look': ('class A { x: int[] }\nclass B { y: int[] }\nfunction s(u: A | B) -> void { print(u); }\nown a = A { x: [1] };\ns(a);\nprint(a.x);', 1),
'asking is not using': ('borrow mut a = xs;\nown p = binding_lifetime xs;\na.push(1);\nprint(p);', 1),
'asking about something given away': ('archive(own xs);\nown p = binding_lifetime xs;\nprint(p);', 1),
}
P = {   # the last `binding_lifetime` line, then the level, what it borrows from, and why it is less
'own': ('binding_lifetime xs;', 'Owns', [], 0), 'field': ('own c = Cart { items: [1], name: "a" };\nbinding_lifetime c.items;', 'BorrowMut', [], 0),
'frozen field': ('own c = Cart { items: [1], name: "a" };\nbinding_lifetime c.name;', 'Borrows', [], 0),
'lent to look': ('borrow a = xs;\nbinding_lifetime xs;', 'Borrows', [], 1), 'lent for change': ('borrow mut a = xs;\nbinding_lifetime xs;', 'Blocked', [], 1),
'the look': ('borrow a = xs;\nbinding_lifetime a;', 'Borrows', ['xs'], 0), 'the change': ('borrow mut a = xs;\nbinding_lifetime a;', 'BorrowMut', ['xs'], 0),
'two sources': ('borrow a = [xs, ys];\nbinding_lifetime a;', 'Borrows', ['xs', 'ys'], 0), 'given away': ('archive(own xs);\nbinding_lifetime xs;', 'DoesNotExist', [], 1),
'dropped borrow gives it back': ('borrow mut a = xs;\ndrop a;\nbinding_lifetime xs;', 'Owns', [], 0),
'given on one path': ('if (coin()) { archive(own xs); }\nbinding_lifetime xs;', 'DoesNotExist', [], 1),
'needed by a defer': ('defer { print(xs); }\nbinding_lifetime xs;', 'BorrowMut', [], 0), 'a task looks': ('scope { spawn { print(xs); };\nbinding_lifetime xs;\n}', 'Borrows', [], 1),
'later in a loop': ('while (coin()) {\nbinding_lifetime xs;\narchive(own xs); }', 'DoesNotExist', [], 1),
}
AL = '''own A: AnyFunction = () -> { print(1); };|own A: AnyFunction = () -> |own xs| { archive(own xs); };|own A: AnyFunction = adds;|any(own f);|anym(mut f);|anym(() -> |mut xs| { xs.push(1); });|match (f) { borrow g: SharedFunction => { BODY g(); }, _ => {} }|match (f) { own g: OnceFunction => { g(); BODY }, _ => {} }|match (f) { borrow mut g: MutFunction => { g(); BODY g(); }, _ => {} }|setu(mut f);|setuo(mut f, own xs);|own A: SharedFunction = looks;|own A: SharedFunction = adds;|own A: SharedFunction = takes;|own A: SharedFunction = both;|own A: SharedFunction = lends_it;|own A: SharedFunction = keeps;|f(xs);|f(mut xs);|f(own xs);|f(mut xs, 1);|f(xs, mut ys);|f(xs, mut xs);|f([1]);|f([1], 2);|f(View { items: xs });|f(g);|f(mut g);|f(own g);
own A = f(xs);|own A = f(own xs);|own A = f([1]);|own A = f(View { items: xs });|borrow A = f(xs);|own A = f.call_dynamic(own { "a": own xs });|own A = f.call_dynamic(own { "a": xs });|f.call_dynamic(own { "a": [1], "b": own ys });|f.call_dynamic(own m);|own m = { "a": own xs };|borrow m = { "a": xs };|print(m);
run(f, mut xs);|many(mut f);|once_(own f);|once_(() -> |own xs| { archive(own xs); });|many(() -> |mut xs| { xs.push(1); });|set1(mut f);|setm(mut f, own xs);|set0(mut f);|own A = () -> { print(1); };|own A = () -> |own xs| { archive(own xs); };|borrow mut A = () -> |mut xs| { xs.push(1); };|borrow A = () -> { print(xs); };|f();|f = g;
xs.push(1);|print(xs);|print(f);|print(g);|drop f;|drop xs;|archive(own xs);|borrow A = xs;|borrow mut A = xs;|f.push(1);|scope { spawn { f(xs); }; xs.push(1); }|scope { spawn |mut xs| { f(mut xs, 1); }; print(ys); }|if (coin()) { BODY }|while (coin()) { BODY }|{ BODY }'''
H = ANY3 + 'function anym(mut f: AnyFunction) -> void { match (f) { borrow mut g: MutFunction => { g(); g(); }, borrow g: SharedFunction => { g(); }, _ => {} } }\nfunction setu(mut a: AnyFunction) -> void { a = () -> { print(1); }; }\nfunction setuo(mut a: AnyFunction, own ys: int[]) -> void { a = () -> |own ys| { archive(own ys); }; }\n' + 'function set1(mut a: once () -> void) -> void { a = () -> { print(1); }; }\nfunction setm(mut a: OnceFunction, own ys: int[]) -> void { a = () -> |own ys| { archive(own ys); }; }\nfunction set0(mut a: SharedFunction) -> void { a = looks; }\n'
def alphabet():
    out, cur, d = [], '', 0
    for ch in AL.replace('\n', '|'):
        d += (ch == '{') - (ch == '}')
        if ch == '|' and d == 0 and not cur.endswith('-> ') and not (cur.count('|') % 2): out.append(cur); cur = ''
        else: cur += ch
    r = []
    for a in out + [cur]: r += [a.replace(' A ', f' {n} ').replace(' A:', f' {n}:') for n in ('fg' if ' A' in a and 'Any' not in a.split(' A')[0][-1:] and (' A ' in a or ' A:' in a) else 'f')]
    return list(dict.fromkeys(r))
A = alphabet()
def tree(k, inner=False):
    if k == 0: yield ''; return
    for a in A:
        if 'BODY' in a:
            if inner: continue
            for i in range(k):
                for b in tree(i, True):
                    for rest in tree(k - 1 - i, inner): yield a.replace('BODY', b) + '\n' + rest
        else:
            for rest in tree(k - 1, inner): yield a + '\n' + rest
def part(a):
    K, i, m, off, un, perm, lax = a; interp.Interp.unchecked = un; interp.Interp.lax = lax; t = n = 0; bad = []
    for k in range(1, K + 1):
        for j, s in enumerate(tree(k)):
            if j % m != i: continue
            t += 1; s = H + s
            try:
                if errs(s, DOC + off): continue
            except ParseError: continue
            n += 1
            if perm:
                b = agree(s)
                if b: bad.append((b, s[len(H):]))
                continue
            b = wrong(s)
            if b: bad.append((str(b), s[len(H):]))
    return t, n, len(bad), bad[:3]
def agree(s):
    """after s, may xs be given away, changed, read? `binding_lifetime` must say exactly that"""
    for x in ('xs', 'ys', 'a', 'f'):
        c = Checker(s + f'binding_lifetime {x};', PP); e = c.check(GT)
        if e: continue                                        # no such name here
        r = list(c.perms.values())[-1]; lv = LEVELS.index(r[0])
        if r[3:] == (True,): continue                         # a number is copied, whoever owns it
        for need, t in (('Owns', f'own q = {x};'), ('BorrowMut', f'borrow mut q = {x};'), ('Borrows', f'borrow q = {x};')):
            if (lv >= LEVELS.index(need)) != (not errs(s + t)): return f'binding_lifetime {x} says {LEVELS[lv]}, but `{t}` says {errs(s + t) or "fine"}'
if __name__ == '__main__':
    if sys.argv[1:]:
        k = sys.argv[1]; t0 = time.time(); K = int(sys.argv[2])
        with ProcessPoolExecutor(4) as ex: R = list(ex.map(part, [(K, i, 16, tuple(sys.argv[3:]), k == 'unchecked', k == 'perm', k == 'lax') for i in range(16)]))
        print(f'{k}: {len(A)} kinds of statement, up to {K}: {sum(r[0] for r in R)} tried, {sum(r[1] for r in R)} accepted, {sum(r[2] for r in R)} went wrong, {time.time() - t0:.0f}s')
        for b, s in [x for r in R for x in r[3]][:5]: print('---', b); print(s)
        sys.exit(any(r[2] for r in R))
    n = 0
    for name, (s, ok) in T.items():
        e = errs(s); b = None if e else wrong(s)
        if bool(ok) != (not e) or b or any(r == 'type' for _, r, _ in e): n += 1; print('WRONG', name, e, b)
    for name, (s, lv, on, why) in P.items():
        c = Checker(s, PP); e = c.check(GT); r = c.perms and list(c.perms.values())[-1]
        if e and 'later in a loop' != name or not r or r[0] != lv or r[1] != on or bool(r[2]) != bool(why): n += 1; print('WRONG permission', name, r, e)
    interp.Interp.unchecked = True; u = [k for k, (s, ok) in T.items() if ok and wrong(s)]; interp.Interp.unchecked = False
    print(f'{len(T) + len(P)} programs, {n} wrong; without the run-time check these go wrong: {u}')
