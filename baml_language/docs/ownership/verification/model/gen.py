"""Random programs over the whole rule set: moves, borrows, reborrows, loans, views of views, closures, tasks, locks."""
import random
from syntax import parse
import os
PRE = open(os.path.dirname(os.path.abspath(__file__)) + '/prelude_fuzz.baml').read()
EXTRA = PRE + '''
class Pair { mut c: Cursor z: Zip<int, int> }
class Hold { mut z: Zip<int, int> }
class Tape { mut items: int[] mut at: int
  implements baml.Drop { function drop(last self) -> void throws never { self.items.push(self.at); self.items = []; } } }
class Rack { mut tape: Tape z: int[] }
function tape() -> Tape { Tape { items: [1], at: 0 } }
function tlend(a: int[]) -> Tape lends mut { a } { own t = tape(); defer { t.items.push(a.length()); } lend t }
function ident(mut c: Cursor) -> Cursor lends mut { mut c } { lend c }
function inner(mut c: Cursor) -> int[] lends mut { mut c.items } { lend c.items }
function peek(z: Zip<int, int>) -> int[] lends { z.first } { lend z.first }
function cur(mut z: Zip<int, int>) -> int lends mut { mut z.curr } { lend z.curr }
function wrap(mut xs: int[]) -> Cursor lends mut { mut xs } { borrow mut c = Cursor { items: mut xs, at: 0 }; lend c }
function grow(mut xs: int[]) -> int[] lends { xs } { xs.push(1); lend xs }
function either(mut a: int[], mut b: int[]) -> int[] lends mut { mut a, mut b } { if (a.length() < b.length()) { lend a } else { lend b } }
function made() -> int[] lends mut { } { own t = [1]; defer { t.push(2); } lend t }
function open(mut f: Foo) -> Car[] lends mut { mut f } { f.items.push(Car { name: "door" }); defer { f.items = []; } lend f.items }
function tail(a: int[], b: int[]) -> int[] lends { a, b } { defer { print(b); } lend a }
function lent(own c: Cursor, a: int[]) -> Cursor lends mut { a } { defer { c.items.push(a.length()); } lend c }
function mlock(h: Handle<Cursor>) -> Cursor lends mut { h } { defer { print(h); } lend h.lock() }
function eat(own f: Foo) -> int { f.car_counts() }
'''
PP = parse(EXTRA)
A = 'int[]'
START = {'xs': A, 'ys': A, 'foo': 'Foo', 'cars': 'Car[]', 'n': 'int'}
VALS = lambda: {'xs': [1, 2, 3], 'ys': [4], 'n': 2, 'cars': [{'_': 'Car', 'name': 'b'}],
                'foo': {'_': 'Foo', 'items': [{'_': 'Car', 'name': 'd'}, {'_': 'Car', 'name': 'e'}], 'name': 'g'}}
FIELDS = {'Foo': [('items', 'Car[]')], 'Zip': [('first', A), ('second', A), ('curr', 'int')], 'Cursor': [('items', A), ('at', 'int')],
          'Pair': [('c', 'Cursor'), ('z', 'Zip')], 'Hold': [('z', 'Zip')], 'Tape': [('items', A), ('at', 'int')], 'Rack': [('tape', 'Tape'), ('z', A)], 'Car': [('name', 'string')]}
START_CODE = 'own m = Mutex.new([1]);\nown mz = Mutex.new(Cursor { items: [1], at: 0 });\nown mf = Mutex.new(Foo { items: [Car { name: "m" }], name: "m" });\n'

LISTS = {'int[][]': A, 'Cursor[]': 'Cursor'}            # mostly built from borrows


class Gen:
    def __init__(g, r): g.r, g.k, g.env = r, 0, [dict(START)]
    def fresh(g): g.k += 1; return f'v{g.k}'
    def all(g):
        d = {}
        for e in g.env: d.update(e)
        return d

    def places(g, ty):
        out = []
        def go(p, t, d):
            if t == ty: out.append(p)
            if d: [go(f'{p}.{f}', ft, d - 1) for f, ft in FIELDS.get(t, [])]
            if t == 'Car[]' and d: go(f'{p}[{g.r.randrange(2)}]', 'Car', d - 1)
            if t in LISTS and d: go(f'{p}[{g.r.randrange(2)}]', LISTS[t], d - 1)
        for n, t in g.all().items(): go(n, t, 3)
        return out

    def pl(g, ty):
        ps = g.places(ty)
        if not ps: return None
        # favour recent names
        return g.r.choice(ps[-6:] if g.r.random() < .6 else ps)

    def a(g): return g.pl(A) or '[7]'

    def expr(g):
        """(text, type) usable on the right of borrow / own"""
        r, a = g.r, g.a
        m = r.choice(['', 'mut '])
        c = [lambda: (a(), A), lambda: (a(), A), lambda: (g.pl('Foo'), 'Foo'), lambda: (g.pl('Car'), 'Car'), lambda: (g.pl('Zip'), 'Zip'),
             lambda: (g.pl('Cursor'), 'Cursor'), lambda: (g.pl('Car[]'), 'Car[]'), lambda: (g.pl('Pair'), 'Pair'), lambda: (g.pl('int'), 'int'),
             lambda: (f'smallest({a()}, {a()})', A), lambda: (f'zip({a()}, {a()})', 'Zip'), lambda: (f'zip({a()}, {a()})', 'Zip'),
             lambda: (f'{g.pl("Foo")}.get({r.randrange(2)})', 'Car'),
             lambda: (f'Zip {{ first: {a()}, second: {a()}, curr: 0 }}', 'Zip'),
             lambda: (f'Cursor {{ items: {m}{a()}, at: 0 }}', 'Cursor'), lambda: (f'Cursor {{ items: mut {a()}, at: 0 }}', 'Cursor'),
             lambda: (f'Pair {{ c: {m}{g.pl("Cursor")}, z: {g.pl("Zip")} }}', 'Pair'),
             lambda: (f'Pair {{ c: Cursor {{ items: mut {a()}, at: 0 }}, z: zip({a()}, {a()}) }}', 'Pair'),
             lambda: (f'Hold {{ z: {r.choice(["", "mut "])}{g.pl("Zip")} }}', 'Hold'), lambda: (f'Hold {{ z: zip({a()}, {a()}) }}', 'Hold'),
             lambda: (f'ident(mut {g.pl("Cursor")})', 'Cursor'), lambda: (f'inner(mut {g.pl("Cursor")})', A),
             lambda: (f'peek({g.pl("Zip")})', A), lambda: (f'cur(mut {g.pl("Zip")})', 'int'), lambda: (f'wrap(mut {a()})', 'Cursor'),
             lambda: ('made()', A), lambda: (f'open(mut {g.pl("Foo")})', 'Car[]'), lambda: (f'tail({a()}, {a()})', A), lambda: (f'tail(made(), {a()})', A),
             lambda: (f'lent(Cursor {{ items: [3], at: 0 }}, {a()})', 'Cursor'), lambda: (f'lent(own {g.pl("Cursor")}, {a()})', 'Cursor'),
             lambda: r.choice([('mlock(mz)', 'Cursor'), ('mlock(mz).items', A), (f'open(mut {g.pl("Foo")})[0]', 'Car')]),
             lambda: (f'grow(mut {a()})', A), lambda: (f'either(mut {a()}, mut {a()})', A), lambda: (f'{g.pl(A)}.clone()', A),
             lambda: (f'{g.pl("Car[]")}.remove_at(0)', 'Car'), lambda: ('m.lock()', A), lambda: ('mz.lock()', 'Cursor'), lambda: r.choice([('mz.lock().items', A),  ('mf.lock().get(0)', 'Car'), ('mf.lock().items', 'Car[]'), ('ident(mut mz.lock())', 'Cursor'), ('grow(mut m.lock())', A), ('Cursor { items: m.lock(), at: 0 }', 'Cursor')]), lambda: (f'Foo {{ items: {g.pl("Car[]")}, name: "w" }}', 'Foo')]
        w = lambda: r.choice(['', '', '', 'mut ', 'own '])
        c += [lambda: ('tape()', 'Tape'), lambda: (f'Tape {{ items: {w()}{a()}, at: 0 }}', 'Tape'), lambda: (g.pl('Tape'), 'Tape'), lambda: (f'tlend({a()})', 'Tape'), lambda: (f'Rack {{ tape: {w()}{g.pl("Tape")}, z: {a()} }}', 'Rack'), lambda: (f'Rack {{ tape: tape(), z: {a()} }}', 'Rack'), lambda: (g.pl('Rack'), 'Rack')]
        c += 2 * [lambda: (f'[{w()}{a()}, {w()}{a()}]', 'int[][]'), lambda: (f'[{w()}{a()}]', 'int[][]'), lambda: (f'[{w()}{g.pl("Cursor")}, Cursor {{ items: {w()}{a()}, at: 0 }}]', 'Cursor[]'),
              lambda: (g.pl('int[][]'), 'int[][]'), lambda: (g.pl('Cursor[]'), 'Cursor[]'), lambda: (f'{g.pl("int[][]")}.{r.choice(["remove(0)", "pop()", "copy()[0]"])}', A)]
        t, ty = r.choice(c)()
        return (None, None) if t is None or 'None' in t else (t, ty)

    def simple(g):
        r, a = g.r, g.a
        z, c, f = g.pl('Zip'), g.pl('Cursor'), g.pl('Foo')
        i = g.pl('int')
        names = list(g.all())
        c = [f'print({a()});', f'{a()}.push({r.randrange(9)});', f'{a()}.push({a()}.length());', f'{a()} = [{r.randrange(9)}];', f'{i} += 1;', f'print({i});',
             f'{c}.step();', f'{f}.register(0, "z");', f'print({f});', f'{g.pl("Car")}.name = "k";', f'print({g.pl("Car")});', f'{z}.curr += 1;', f'print({z});',
             f'archive(own {a()});', f'eat(own {f});', f'append(mut {a()}, {a()});', f'{f}.items.push(own {g.pl("Car")});', f'{f}.items = [];',
             f'drop {r.choice(names)};', f'drop {r.choice(names)};', f'{c} = Cursor {{ items: {a()}, at: 1 }};', f'{z} = Zip {{ first: {a()}, second: [1], curr: 0 }};',
             f'{f}.items.swap(0, 1);', f'print({z}.first);', f'{z}.first.push(1);',
             f'{a()}.for_each((q) -> {{ print(q, {a()}); }});', f'{a()}.for_each((q) -> |mut {a().split("[")[0] or "xs"}| {{ {a()}.push(1); }});']
        t = g.pl('Tape'); c += [f'print({t});', f'{t} = tape();', f'{t}.items = [2];', f'{t}.items.push(1);', f'drop {t};', f'print({g.pl("Rack")});']
        l, k = g.pl('int[][]'), g.pl('Cursor[]')
        c += [f'print({l});', f'{l}.push({r.choice(["", "own "])}{a()});', f'{l}.swap(0, 1);', f'{l} = [{a()}];', f'{l}[0] = [1];', f'print([{a()}, {a()}]);', f'{k}[0].step();', f'{k}.remove_at(0);',
              f'for ({r.choice(["borrow", "borrow", "borrow mut", "own"])} p in [{a()}, {a()}]) {{ {a()}.push(1); print(p); }}', f'for (borrow p in [{a()}, {a()}]) {{ print(p); }}', f'for ({r.choice(["borrow", "borrow mut", "own"])} p in {l}) {{ print(p); }}']
        return r.choice(c)

    def caps(g, body):
        """a capture list that sometimes matches the body"""
        r = g.r; cs = []
        for w in set(body.replace('(', ' ').replace(';', ' ').replace(',', ' ').split()):
            base = w.split('.push')[0].split('.step')[0].split('[')[0].split('.length')[0].split('.register')[0].split('.items.swap')[0].rstrip(')]')
            if base.split('.')[0] in g.all():
                q = r.random()
                if '.' in w and q < .8: cs.append('mut ' + base)
                elif q < .35: cs.append('own ' + base.split('.')[0])
        return f'|{", ".join(sorted(set(cs)))}|' if cs else ''

    def line(g):
        """(text, opens a block?, closes?, new names)"""
        r = g.r; q = r.random()
        if q < .28:
            t, ty = g.expr()
            if not t: return None
            n = g.fresh(); return (f'borrow {r.choice(["", "mut ", "mut "])}{n} = {t};', 0, {n: ty})
        if q < .38:
            t, ty = g.expr()
            if not t: return None
            n = g.fresh(); return (f'own {n} = {t};', 0, {n: ty})
        if q < .41:
            z = g.pl('Zip')
            if not z: return None
            x, y, c = g.fresh(), None, None
            return (f'borrow Zip {{ first, {r.choice(["", "mut "])}curr }} = {z};', 0, {'first': A, 'curr': 'int'})
        if q < .47:
            b = g.simple()
            if 'None' in b or 'drop' in b: return None
            n = g.fresh(); return (f'{r.choice(["own", "borrow", "borrow mut", "borrow mut"])} {n} = () -> {g.caps(b)} {{ {b} }};', 0, {n: 'fn'})
        if q < .52:
            fs = [n for n, t in g.all().items() if t == 'fn']
            return (f'{r.choice(fs)}();', 0, {}) if fs else None
        if q < .60:
            b = g.simple()
            if 'None' in b or 'drop' in b: return None
            d = 'global_' if r.random() < .15 else ''
            if r.random() < .5: return (f'{d}spawn {g.caps(b)} {{ {b} }};', 0, {})
            n = g.fresh(); return (f'own {n} = {d}spawn {g.caps(b)} {{ {b} }};', 0, {n: 'fut'})
        if q < .62:
            fs = [n for n, t in g.all().items() if t == 'fut']
            return (f'await {r.choice(fs)};', 0, {}) if fs else None
        if q < .72 and len(g.env) < 4:
            k = r.randrange(7)
            n = g.fresh()
            if k == 0: return (f'if ({r.choice(["n", "1", "0"])} > 0) {{', 1, {})
            if k == 1: return (f'for (borrow {r.choice(["", "mut "])}{n} in {g.pl("Car[]")}) {{', 1, {n: 'Car'}) if g.pl('Car[]') else None
            if k == 2: return (f'for (own {n} in {g.pl("Car[]")}) {{', 1, {n: 'Car'}) if g.pl('Car[]') else None
            if k == 3: return ('{', 1, {})
            if k == 4: return ('while (n > 0) { n -= 1;', 1, {})
            return ('scope {', 1, {})
        if q < .78 and len(g.env) > 1: return ('}', -1, {})
        if q < .80 and len(g.env) > 1:
            b = g.simple()
            return None if 'None' in b else (f'defer {{ {b} }}', 0, {})
        b = g.simple()
        return None if 'None' in b else (b, 0, {})

    def rand_fn(g):
        """a random lending function: random parameters, random clause, random body"""
        r = g.r; g.env = [{}]
        ps, tys = [], ['int[]', 'int[]', 'Foo', 'Cursor', 'Zip', 'Zip']
        for i in range(r.randrange(1, 4)):
            t = r.choice(tys); m = r.choice(['', 'mut ', 'mut ', 'own ']); n = 'pqr'[i]; g.env[-1][n] = t; ps.append((m, n, t))
        cl = []
        for m, n, t in ps:
            if r.random() < .7:
                f = r.choice(FIELDS.get(t, [('', '')]))[0] if r.random() < .4 else ''
                cl.append(r.choice(['', m if m == 'mut ' else '']) + n + ('.' + f if f else ''))
        return ps, cl
