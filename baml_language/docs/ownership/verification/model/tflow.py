"""`Clone`, `match`, optionals, maps, leaving early, taking apart and walking a linked list. (program, accepted?)
tflow.py            : programs with a known answer; accepted ones are also run on every branch
tflow.py small K N/M: every program of up to K statements over the alphabet below, on every branch"""
import sys, time, itertools
from concurrent.futures import ProcessPoolExecutor
from syntax import parse, ParseError
from checker import Checker
from interp import execute
PP = parse('''
class Node { mut next: Node? mut l: int[]
  implements Clone {}
  function child(mut self) -> Node lends mut { mut self.next } { lend self.next } }
class Circle { mut r: int[] }
class Square { side: int[] }
class Box { mut s: Circle | Square mut o: Circle? }
class Log { mut l: int[]
  implements baml.Drop { function drop(last self) -> void throws never { print(self.l); } } }
class Text { mut l: int[]
  function add(own self, k: int) -> Text { self.l.push(k); self } }
class Writer { mut list: int[] mut at: int }
function archive(own xs: int[]) -> void { drop xs; }
function eat(own s: Circle | Square) -> void { drop s; }
function view(mut b: Box) -> Circle | Square lends mut { mut b.s } { lend b.s }
function shut(mut b: Box) -> Box lends mut { mut b } { defer { b.o = null; } lend b }
''')
I = ('arr', ('int',)); SH = ('union', ('Circle',), ('Square',))
GT = dict(xs=I, ys=I, n=('int',), list=('Node',), shape=SH, box=('Box',), log=('Log',), m=I)
node = lambda *ls: {'_': 'Node', 'next': node(*ls[1:]) if ls[1:] else None, 'l': [ls[0]]}
def worlds():
    for sh in ({'_': 'Circle', 'r': [1]}, {'_': 'Square', 'side': [2]}):
        yield lambda sh=sh: dict(xs=[1, 2], ys=[4], n=2, list=node(1, 2, 3), shape=dict(sh), log={'_': 'Log', 'l': [1]}, m=[5, 6],
            box={'_': 'Box', 's': dict(sh), 'o': {'_': 'Circle', 'r': [3]} if '1' in str(sh) else None})
def errs(s): return Checker(s, PP).check(GT)
def goes_wrong(s, bits=3):
    for w in worlds():
        for late in ((False, True) if 'spawn' in s else (False,)):
            for f in itertools.product((0, 1), repeat=bits if 'coin' in s else 1):
                b = execute(PP, s, w(), late, f, 120)
                if b: return b
T = {
# Clone
'clone a list': ('own a = xs.clone();\na.push(1);\nprint(xs);', 1),
'clone a class that says so': ('own a = list.clone();\na.l.push(1);\nprint(list);', 1),
'clone a class that does not': ('own a = shape.clone();', 0),
'clone a list of a class that does not': ('own a = [Circle { r: [1] }];\nown b = a.clone();', 0),
'clone something with a drop': ('own a = log.clone();', 0),
'clone a list of things with a drop': ('own a = [log];\nown b = a.clone();', 0),
'filled-in clone over a field that cannot': ('class B { l: Log implements Clone {} }\nprint(1);', 0),
'filled-in clone over a drop': ('class B { l: int[] implements Clone {} implements baml.Drop { function drop(last self) -> void throws never { print(self.l); } } }\nprint(1);', 0),
'clone written by hand over a drop': ('class B { l: int[] implements Clone { function clone(self) -> B { B { l: self.l.clone() } } } implements baml.Drop { function drop(last self) -> void throws never { print(self.l); } } }\nown a = B { l: [1] };\nown b = a.clone();\nprint(a, b);', 1),
'generic without a bound': ('function twice<T>(x: T) -> T { x.clone() }', 0),
'generic with a bound': ('function twice<T extends Clone>(x: T) -> T { x.clone() }', 1),
'generic, checked while running': ('function twice<T>(x: T) -> int { match (x) { borrow c: Clone => { own d = c.clone(); return 1; }, _ => { return 0; } } }\nprint(twice(xs), twice(log));', 1),
'generic gives away twice': ('function f<T>(own x: T) -> int { own a = x; own b = x; 1 }', 0),
'lock handle, given away': ('own q = Mutex.new([1]);\nown r = q;\nprint(q);', 0),
'lock handle, cloned': ('own q = Mutex.new([1]);\nown r = q.clone();\nprint(q, r);', 1),
'unknown': ('function f(x: unknown) -> int { own a = x.clone(); 1 }', 0),
# match
'look at each case': ('match (shape) { borrow c: Circle => { print(c.r); }, borrow s: Square => { print(s.side); } }\nprint(shape);', 1),
'change a case': ('match (shape) { borrow mut c: Circle => { c.r.push(1); }, _ => {} }\nprint(shape);', 1),
'change the whole while a case is borrowed': ('match (shape) { borrow c: Circle => { shape = Square { side: [1] }; print(c.r); }, _ => {} }', 0),
'change the whole while a part is borrowed': ('match (shape) { borrow Circle { mut r } => { shape = Square { side: [1] }; r.push(1); }, _ => {} }', 0),
'change the whole after': ('match (shape) { borrow c: Circle => { print(c.r); }, _ => {} }\nshape = Square { side: [1] };', 1),
'change the whole where nothing is borrowed': ('match (shape) { _ => { shape = Square { side: [1] }; } }', 1),
'own one case': ('match (shape) { own c: Circle => { archive([1]); print(c); }, _ => { print(1); } }', 1),
'own one case, used after': ('match (shape) { own c: Circle => { print(c); }, _ => { print(1); } }\nprint(shape);', 0),
'own one case, used in another': ('match (shape) { own c: Circle => { print(c); }, _ => { print(shape); } }', 1),
'own every case': ('match (shape) { own c: Circle => { print(c); }, own s: Square => { eat(own s); } }', 1),
'own a case of a field': ('match (box.s) { own c: Circle => { print(c); }, _ => {} }', 0),
'own a case of a borrow': ('borrow b = shape;\nmatch (b) { own c: Circle => { print(c); }, _ => {} }', 0),
'own the parts of a case': ('match (shape) { own Circle { r } => { archive(own r); }, _ => {} }', 1),
'own a case somebody looks at': ('borrow b = shape;\nmatch (shape) { own c: Circle => { print(c); }, _ => {} }\nprint(b);', 0),
'match on a lent value': ('match (view(mut box)) { borrow mut c: Circle => { c.r.push(1); }, _ => {} }\nprint(box);', 1),
'match on a lent value, source used': ('match (view(mut box)) { borrow c: Circle => { box.s = Square { side: [] }; print(c); }, _ => {} }', 0),
'match on a lent value, another field used': ('match (view(mut box)) { borrow c: Circle => { box.o = null; print(c); }, _ => {} }', 1),
'match on a new value': ('match (Circle { r: [1] }) { own c: Circle => { print(c); }, _ => {} }', 1),
'frozen part of a case': ('match (shape) { borrow mut s: Square => { s.side.push(1); }, _ => {} }', 0),
# if and optionals
'if with a pattern': ('if (borrow c: Circle = shape) { print(c.r); } else { shape = Circle { r: [] }; }', 1),
'if with own, used after': ('if (own c: Circle = shape) { print(c); }\nprint(shape);', 0),
'optional set to null while borrowed': ('if (borrow c: Circle = box.o) { box.o = null; print(c); }', 0),
'optional set to null after': ('if (borrow c: Circle = box.o) { print(c); }\nbox.o = null;', 1),
'optional taken out of a field': ('own o = box.o;\nbox.o = null;', 0),
'null check, then use': ('if (box.o != null) { box.o.r.push(1); }', 1),
# maps
'map from new values': ('own a = { "k": [1], "j": [2] };\na["k"].push(3);\na["new"] = [4];\nprint(a);', 1),
'map: change while an entry is borrowed': ('own a = { "k": [1] };\nborrow e = a["k"];\na["j"] = [2];\nprint(e);', 0),
'map of borrows, only looked at': ('borrow a = { "k": xs, "j": ys };\nprint(a["k"], xs);', 1),
'map of borrows, for change': ('borrow mut a = { "k": xs };', 0),
'map: take an entry by naming it': ('own a = { "k": [1] };\nown e = a["k"];', 0),
# leaving early
'give away, then break': ('while (coin()) { archive(own xs); break; }', 1),
'give away, then break, used after': ('while (coin()) { archive(own xs); break; }\nprint(xs);', 0),
'give away, then continue': ('while (coin()) { archive(own xs); continue; }', 0),
'give away on a path that breaks': ('while (coin()) { if (coin()) { archive(own xs); break; } print(xs); }', 1),
'give away on a path that goes on': ('while (coin()) { if (coin()) { archive(own xs); } print(xs); }', 0),
'break past a defer that uses it': ('while (coin()) { defer { print(xs); } archive(own xs); break; }', 0),
'break past a defer outside the loop': ('own t = [1];\ndefer { print(t); }\nwhile (coin()) { archive(own t); break; }', 0),
'break under a borrow': ('while (coin()) { borrow mut a = xs; a.push(1); if (coin()) { break; } }\nxs.push(1);', 1),
'break out of a scope': ('while (coin()) { scope { spawn { print(xs); }; break; } }\nxs.push(1);', 1),
'break out of a scope, defer changes it': ('while (coin()) { scope { defer { xs.push(1); } spawn { print(xs); }; break; } }', 0),
'return early': ('function f(own a: int[], b: int) -> int { if (b > 1) { archive(own a); return 1; } a.length() }\nprint(f(own xs, 2));', 1),
'return a value a defer needs': ('function f(own a: int[]) -> int[] { defer { print(a); } if (coin()) { return a; } [1] }', 0),
'return the value itself': ('function f(own a: int[]) -> int[] { if (coin()) { return a; } [1] }\nown k = f(own xs);\nk.push(1);', 1),
'return a borrow': ('function f(a: int[]) -> int[] { if (coin()) { return a; } [1] }', 0),
'return from a loop over owned': ('function f(own a: int[][]) -> int[] { for (own x in a) { if (coin()) { return x; } } [1] }\nprint(f([[1], [2]]));', 1),
'return from a match': ('function f(own s: Circle | Square) -> int[] { match (s) { own Circle { r } => { return r; }, _ => { return [1]; } } }\nprint(f(own shape));', 1),
'return from a scope': ('function f(a: int[]) -> int { scope { spawn { print(a); }; if (coin()) { return 1; } } 2 }\nprint(f(xs));\nxs.push(1);', 1),
'lend early, give away otherwise': ('function f(own t: int[], a: int[]) -> int[] lends { a } { if (coin()) { archive(own t); lend a } lend t }\nborrow k = f([1], xs);\nprint(k, xs);', 1),
'break in a closure': ('while (coin()) { borrow f = () -> { break; }; f(); }', 0),
'break in a defer': ('while (coin()) { defer { break; } }', 0),
# taking apart
'take apart': ('own Circle { r } = Circle { r: [1] };\nr.push(1);\narchive(own r);', 1),
'take apart, used after': ('own Node { l } = list;\nprint(list);', 0),
'take apart a borrow': ('borrow b = list;\nown Node { l } = b;', 0),
'take apart something with a drop': ('own Log { l } = log;', 0),
'look at the parts of something with a drop': ('borrow Log { l } = log;\nprint(l);', 1),
# using up the object
'chain that uses itself up': ('own t = Text { l: [] }.add(1).add(2);\nprint(t);', 1),
'used up by its own method': ('own t = Text { l: [] };\nown u = t.add(1);\nprint(t);', 0),
# walking a linked list
'walk by assigning': ('borrow p = list;\nwhile (p.next != null) { p = p.next; }', 0),
'walk by assigning, for change': ('borrow mut p = list;\nwhile (p.next != null) { p = p.next; }', 0),
'walk by recursion': ('function last_one(n: Node) -> int { if (n.next == null) { n.l.length() } else { last_one(n.next) } }\nprint(last_one(list));', 1),
'walk with for': ('for (borrow p = list; p != null; borrow p = p.next) { print(p.l, list); }\nlist.l.push(1);', 1),
'walk with for, change each': ('for (borrow mut p = list; p != null; borrow mut p = p.next) { p.l.push(1); }\nprint(list);', 1),
'walk with for, append at the end': ('for (borrow mut p = list; p != null; borrow mut p = p.next) { if (p.next == null) { p.next = Node { next: null, l: [9] }; break; } }\nprint(list);', 1),
'walk with for, source changed': ('for (borrow p = list; p != null; borrow p = p.next) { list.l.push(1); }', 0),
'walk with for, source cut off': ('for (borrow p = list; p != null; borrow p = p.next) { list.next = null; print(p); }', 0),
'walk with for, change through a look': ('for (borrow p = list; p != null; borrow p = p.next) { p.l.push(1); }', 0),
'walk with for, stale look in the body': ('for (borrow mut p = list; p != null; borrow mut p = p.next) { borrow q = p.l; p.next = null; print(q); }', 1),
'walk with for, look at what is cut': ('for (borrow mut p = list; p != null; borrow mut p = p.next) { borrow q = p.next; p.next = null; print(q); }', 0),
'walk with for, source given away': ('for (borrow p = list; p != null; borrow p = p.next) { own k = list; }', 0),
'walk with for, onto something in the body': ('for (borrow p = list; coin(); borrow p = t) { own t = list.clone(); }', 0),
'walk with for, onto a second list': ('own b = list.clone();\nfor (borrow p = list; coin(); borrow p = b) { b.l.push(1); }', 0),
'walk with for, through a method': ('for (borrow mut p = list; p.next != null; borrow mut p = p.child()) { p.l.push(1); }\nprint(list);', 1),
'walk with for, keep one past the end': ('borrow k = { for (borrow p = list; p != null; borrow p = p.next) { print(p); } p };', 0),
# swapping
'take everything out of a list': ('own a = box.o.r.take_all();\na.push(1);\nprint(box, a);', 1),
'take everything out through a view': ('borrow mut w = Writer { list: mut xs, at: 0 };\nown a = w.list.take_all();\ndrop w;\nxs.push(1);\na.push(2);\nprint(xs, a);', 1),
'take everything out while borrowed': ('borrow b = xs;\nown a = xs.take_all();\nprint(b);', 0),
'take everything out of a list of borrows': ('borrow z = [xs];\nown a = z.take_all();', 0),
'write your own replace': ('function replace<T>(mut slot: T, own new: T) -> T { own old = slot; slot = new; old }', 0),
}
A = '''borrow A = shape;|borrow mut A = shape;|own A = shape;|borrow A = box.o;|print(A);|A.r.push(1);|A.r = [];|shape = Circle { r: [1] };|shape = Square { side: [] };|print(shape);|eat(own shape);
box.o = null;|print(box);|drop A;|borrow mut A = view(mut box);|borrow mut A = shut(mut box);|defer { print(shape); }|defer { box.o = null; }|own Circle { r } = A;|print(r);
break;|continue;|if (coin()) { break; }|if (coin()) { eat(own shape); break; }|if (coin()) { eat(own shape); continue; }|if (coin()) { eat(own shape); return; }|return;
match (shape) { own c: Circle => { print(c); }, _ => { BODY } }|match (shape) { borrow mut c: Circle => { BODY c.r.push(1); }, _ => {} }|match (shape) { borrow Circle { mut r } => { BODY r.push(1); }, _ => { BODY } }|match (box.o) { borrow mut c: Circle => { BODY print(c); }, _ => {} }|match (view(mut box)) { borrow mut c: Circle => { BODY c.r.push(1); }, _ => {} }
while (coin()) { BODY }|for (borrow mut x in xss) { BODY print(x); }|for (own x in xss) { BODY print(x); }|scope { spawn { print(shape); }; BODY }|scope { spawn |mut box| { box.o = null; }; BODY }
for (borrow p = list; p != null; borrow p = p.next) { BODY print(p); }|for (borrow mut p = list; p != null; borrow mut p = p.next) { BODY p.l.push(1); }|for (borrow mut p = list; p.next != null; borrow mut p = p.child()) { BODY p.l.push(1); }
borrow A = p.l;|borrow mut A = p.next;|p.next = null;|list.next = null;|print(list);|own A = list;|A.next = null;|own A = p.l.clone();|own A = p.l.take_all();|A.l.push(1);|xss.push([1]);'''.replace('\n', '|')
def alphabet():
    out, cur, d = [], '', 0
    for ch in A:                                            # split on `|` outside braces
        d += (ch == '{') - (ch == '}')
        if ch == '|' and not d: out.append(cur); cur = ''
        else: cur += ch
    out.append(cur); r = []
    for a in out:
        for n in (('a', 'b') if ' A = ' in a or a.startswith('A') or '(A)' in a or 'A;' in a else ('',)): r.append(a.replace(' A ', f' {n} ').replace('(A)', f'({n})').replace('A;', n + ';') if not a.startswith('A') else n + a[1:])
    return list(dict.fromkeys(r))
AL = alphabet()
G2 = dict(GT, xss=('arr', I))
def ok2(s):
    try: return not Checker(s, PP).check({k: G2[k] for k in ('xss',)} if False else None)
    except ParseError: return False
HEAD = 'function go(own shape: Circle | Square, own box: Box, own list: Node, own xss: int[][]) -> void {\n'
CALL = '\n}\ngo(own shape, own box, own list, [[1], [2]]);'
def tree(k, inner=False):
    """statement lists of exactly k statements; a statement with a BODY holds some of them"""
    if k == 0: yield ''; return
    for a in AL:
        holes = a.count('BODY')
        if not holes:
            for rest in tree(k - 1): yield a + '\n' + rest
        else:
            for i in range(k):
                for b in tree(i):
                    for rest in tree(k - 1 - i): yield a.replace('BODY', b) + '\n' + rest
def part(a):
    K, i, m = a; t0 = time.time(); n = acc = 0; bad = []
    for k in range(1, K + 1):
        for j, body in enumerate(tree(k)):
            if j % m != i: continue
            n += 1; s = HEAD + body + CALL
            try:
                if Checker(s, PP).check(GT): continue
            except ParseError: continue
            acc += 1; b = goes_wrong(s, 4 if K < 3 else 3)
            if b: bad.append((str(b), body))
    return n, acc, bad
if __name__ == '__main__':
    if sys.argv[1:2] == ['small']:
        t = time.time(); K = int(sys.argv[2])
        with ProcessPoolExecutor(4) as ex: rs = list(ex.map(part, [(K, i, 16) for i in range(16)]))
        bad = sorted((x for r in rs for x in r[2]), key=lambda x: len(x[1]))
        print(f'{len(AL)} kinds of statement, up to {K}: {sum(r[0] for r in rs)} tried, {sum(r[1] for r in rs)} accepted, {len(bad)} went wrong, {time.time() - t:.0f}s')
        for b, s in bad[:6]: print('---', b); print(s)
        sys.exit(bool(bad))
    fail = 0
    for k, (s, want) in T.items():
        try: e = errs(s)
        except Exception as x: e = [('CRASH', repr(x))]
        b = goes_wrong(s) if not e else None
        g = (not e) == bool(want) and not b and not (e and e[0][0] == 'CRASH'); fail += not g
        if not g or '-v' in sys.argv: print('ok  ' if g else 'FAIL', k.ljust(44), e[:2], b or '')
    print(f'{len(T)} programs, {fail} wrong'); sys.exit(bool(fail))
