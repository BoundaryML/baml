"""`Clone`, `match`, optionals, maps, leaving early, taking apart and walking a linked list. (program, accepted?)
tflow.py            : programs with a known answer; accepted ones are also run on every branch
tflow.py small K    : every program of up to K statements over the alphabet below, on every branch
tflow.py drops K    : the same over objects whose class has a `drop`; more words switch rules off"""
import re, sys, time, itertools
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
class Tape { mut l: int[] mut n: int
  implements baml.Drop { function drop(last self) -> void throws never { self.l.push(self.n); self.n += 1; self.l = []; } } }
class Pack { mut t: Tape v: int[] }
function made() -> Tape { Tape { l: [1], n: 0 } }
function fresh() -> int[] lends { } { own t = [1]; lend t }
function held(a: int[]) -> Tape lends { a } { print(a); lend Tape { l: [1], n: 0 } }
function keep(own t: Tape) -> void { print(t); }
function smallest(a: int[], b: int[]) -> int[] lends { a, b } { if (a.length() < b.length()) { lend a } else { lend b } }
function archive(own xs: int[]) -> void { drop xs; }
function eat(own s: Circle | Square) -> void { drop s; }
function view(mut b: Box) -> Circle | Square lends mut { mut b.s } { lend b.s }
function shut(mut b: Box) -> Box lends mut { mut b } { defer { b.o = null; } lend b }
''')
I = ('arr', ('int',)); SH = ('union', ('Circle',), ('Square',))
GT = dict(xs=I, ys=I, n=('int',), list=('Node',), shape=SH, box=('Box',), log=('Log',), m=I, xss=('arr', I))
node = lambda *ls: {'_': 'Node', 'next': node(*ls[1:]) if ls[1:] else None, 'l': [ls[0]]}
def worlds():
    for sh in ({'_': 'Circle', 'r': [1]}, {'_': 'Square', 'side': [2]}):
        yield lambda sh=sh: dict(xs=[1, 2], ys=[4], n=2, list=node(1, 2, 3), shape=dict(sh), log={'_': 'Log', 'l': [1]}, m=[5, 6], xss=[[1], [2]],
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
# list patterns: every name has a place of its own
'two changes at once': ('if (borrow [mut a, mut b] = xss) { a.push(1); b.push(2); a.push(3); }\nprint(xss);', 1),
'swap through two changes': ('if (borrow [mut a, mut b] = xss) { own t = a.take_all(); a.push(b.length()); b.push(t.length()); }', 1),
'n changes, first and last': ('match (xss) { borrow [mut a, .., mut z] => { a.push(1); z.push(2); }, _ => { print(xss); } }', 1),
'look at the rest, change the first': ('match (xss) { borrow [mut a, ..rest] => { a.push(rest.length()); print(rest); }, _ => {} }', 1),
'change the rest': ('match (xss) { borrow [mut a, ..rest] => { rest.push([1]); }, _ => {} }', 0),
'the list while one is changed': ('if (borrow [mut a, mut b] = xss) { xss.push([1]); a.push(1); }', 0),
'the list while one is looked at': ('if (borrow [a, b] = xss) { print(xss, a); }', 1),
'an element by index while one is changed': ('if (borrow [mut a, mut b] = xss) { drop a; print(xss[0]); }', 0),
'the list after': ('if (borrow [mut a, mut b] = xss) { a.push(1); }\nxss.push([1]);', 1),
'change through a look': ('borrow l = xss;\nif (borrow [mut a, b] = l) { a.push(1); }', 0),
'positions of a list of borrows, for change': ('borrow l = [xs, ys];\nif (borrow [mut a, b] = l) { a.push(1); }', 0),
'positions of a list of borrows': ('borrow l = [xs, ys];\nif (borrow [a, b] = l) { print(a, b, xs); }', 1),
'give one of them to a function that takes two': ('function both(mut p: int[], mut q: int[]) -> void { p.push(q.length()); q.push(1); }\nif (borrow [mut a, mut b] = xss) { both(mut a, mut b); }', 1),
'one to each task': ('if (borrow [mut a, mut b] = xss) { scope { spawn |mut a| { a.push(1); }; spawn |mut b| { b.push(2); }; } }\nprint(xss);', 1),
'pop the first': ('match (xss) { own [first, ..rest] => { first.push(1); rest.push(own first); print(rest); }, _ => {} }', 1),
'pop, list used after': ('match (xss) { own [first, ..rest] => { print(first); }, _ => {} }\nprint(xss);', 0),
'pop, list used where it did not match': ('match (xss) { own [first, ..rest] => { print(first); }, _ => { print(xss); } }', 1),
'pop out of a borrow': ('borrow mut l = xss;\nmatch (l) { own [first, ..rest] => { print(first); }, _ => {} }', 0),
'pop out of a list of borrows': ('borrow l = [xs, ys];\nmatch (l) { own [a, b] => { print(a); }, _ => {} }', 0),
'keep one past the block': ('borrow k = { own t = [[1], [2]]; borrow [a, b] = t; a };\nprint(k);', 0),
'lend two positions': ('function ends(mut l: int[][]) -> int[] lends mut { mut l } { if (borrow [mut a, ..] = l) { lend a } lend l[0] }\nborrow mut k = ends(mut xss);\nk.push(1);', 1),
# spreads: the same as writing every piece out
'spread numbers': ('own a = [0, ...xs, 3];\nxs.push(1);\nprint(a);', 1),
'spread objects': ('own a = [...xss, [9]];\na[0].push(1);', 1),
'spread objects, used after': ('own a = [...xss];\nprint(xss);', 0),
'spread a clone': ('own a = [...xss.clone()];\na[0].push(1);\nprint(xss);', 1),
'spread out of a borrow': ('borrow l = xss;\nown a = [...l];', 0),
'spread out of a field': ('own a = [...list.l];\nprint(list);', 1),
'spread under borrow': ('borrow a = [...xss, xs];\nprint(a, xss, xs);', 1),
'spread under borrow, source changed': ('borrow a = [...xss];\nxss.push([1]);\nprint(a);', 0),
'spread under borrow mut': ('borrow mut a = [...xss];', 0),
'spread something twice': ('own a = [...xss, ...xss];', 0),
'spread a map': ('own m2 = { "a": [1], "b": [2] };\nown a = { ...m2, "b": [3] };\na["b"].push(1);\nprint(a);', 1),
'spread a map, used after': ('own m2 = { "a": [1] };\nown a = { ...m2, "b": [3] };\nprint(m2);', 0),
'spread an object': ('own a = Node { ...list, next: null };\na.l.push(1);', 1),
'spread an object, used after': ('own a = Node { ...list, next: null };\nprint(list);', 0),
'spread an object, only its numbers': ('own w = Writer { list: [1], at: 3 };\nown a = Writer { ...w, list: [] };\nw.list.push(1);\nprint(a, w);', 1),
'spread something with a drop': ('own a = Log { ...log };', 0),
'spread something with a drop, nothing left': ('own a = Log { ...log, l: [] };\nprint(log);', 1),
'take everything out of a map': ('own m2 = { "a": [1] };\nown a = m2.take_all();\na["a"].push(1);\nm2["b"] = [2];\nprint(a, m2);', 1),
'assign writes into the list': ('borrow mut p = list;\np = Node { next: null, l: [7] };\ndrop p;\nprint(list);', 1),
# a class with a `drop` owns all its parts
'drop: borrow a named value': ('borrow t = Tape { l: xs, n: 0 };', 0),
'drop: the same for change': ('borrow mut t = Tape { l: mut xs, n: 0 };', 0),
'drop: borrow an int for change': ('borrow mut t = Tape { l: [1], n: mut n };', 0),
'drop: an int that copies': ('borrow t = Tape { l: [1], n: n };\nn += 1;\nprint(t);', 1),
'drop: something lent by a function': ('borrow t = Tape { l: smallest(xs, ys), n: 0 };', 0),
'drop: something a function made and lent': ('borrow t = Tape { l: fresh(), n: 0 };', 0),
'drop: borrow inside a list inside': ('class T { mut l: int[][] implements baml.Drop { function drop(last self) -> void throws never { self.l = []; } } }\nborrow t = T { l: [[1], xs] };', 0),
'drop: a closure that borrows': ('class T { f: () -> void implements baml.Drop { function drop(last self) -> void throws never { print(1); } } }\nborrow t = T { f: () -> { print(xs); } };', 0),
'drop: a named closure': ('class T { f: () -> void implements baml.Drop { function drop(last self) -> void throws never { print(1); } } }\nborrow f = () -> { print(xs); };\nborrow t = T { f: f };', 0),
'drop: spread of a borrow': ('own t = made();\nborrow u = Tape { ...t };', 0),
'drop: spread, only numbers left': ('own t = made();\nborrow u = Tape { ...t, l: [1] };\nprint(t);', 1),
'drop: one that only looks': ('class T { l: int[] implements baml.Drop { function drop(last self) -> void throws never { print(self.l); } } }\nborrow t = T { l: xs };', 0),
'drop: in a generic function': ('class T<K> { mut l: K implements baml.Drop { function drop(last self) -> void throws never { print(self.l); } } }\nfunction f<K>(x: K) -> void { borrow t = T { l: x }; }', 0),
'drop: lend one made of borrows': ('function f(a: int[]) -> Tape lends { a } { lend Tape { l: a, n: 0 } }', 0),
'drop: all parts new': ('borrow t = Tape { l: [1], n: 0 };\nprint(t);', 1),
'drop: a part given to it': ('borrow t = Tape { l: own xs, n: 0 };\nprint(t);', 1),
'drop: a view that owns one': ('borrow p = Pack { t: made(), v: xs };\nprint(p, xs);', 1),
'drop: a view that borrows one': ('own t = made();\nborrow p = Pack { t: t, v: xs };\nprint(p, t);', 1),
'drop: cleanup through defer and lend': ('function f(mut a: int[]) -> Cursor2 lends mut { mut a } { borrow mut c = Cursor2 { l: mut a }; defer { c.l.push(0); } lend c }\nclass Cursor2 { mut l: int[] }\nborrow mut c = f(mut xs);\nc.l.push(5);\ndrop c;\nprint(xs);', 1),
'drop: writes to a shared Mutex': ('class T { id: int log: Mutex<int[]> implements baml.Drop { function drop(last self) -> void throws never { borrow mut l = self.log.lock(); l.push(self.id); } } }\nown log = Mutex.new([0]);\n{ own a = T { id: 1, log: log.clone() };\nborrow b = T { id: 2, log: log.clone() }; }\nprint(log.lock());', 1),
'drop: built by name, from owned values': ('function instantiate(own fields: map<string, int[]>) -> Tape { Tape { l: fields.remove(0), n: 0 } }\nown f = { "l": own xs };\nown t = instantiate(own f);\nprint(t);', 1),
'drop: built by name, from a map of borrows': ('function instantiate(own fields: map<string, int[]>) -> Tape { Tape { l: fields.remove(0), n: 0 } }\nborrow f = { "l": xs };\nown t = instantiate(own f);', 0),
'drop: built by name, map only looked at': ('function instantiate(fields: map<string, int[]>) -> Tape { Tape { l: fields["l"], n: 0 } }', 0),
# a value only a borrow keeps alive ends with that name
'part of a new value leaves the block': ('borrow k = { borrow y = made(); y.l };', 0),
'part of a new value leaves by another name': ('borrow k = { borrow y = made(); borrow f = y.l; f };', 0),
'view of a new value leaves the block': ('borrow k = { borrow y = [1]; [y] };', 0),
'the new value itself leaves the block': ('borrow k = { borrow y = made(); y };\nprint(k);', 1),
'the borrowed part of a view leaves the block': ('borrow k = { borrow y = Cursor3 { l: xs }; y.l };\nclass Cursor3 { l: int[] }\nprint(k, xs);', 1),
}
DROPS = '''borrow A = Tape { l: xs, n: 0 };|borrow A = Tape { l: [1], n: 0 };|borrow mut A = Tape { l: mut zs, n: 0 };|borrow mut A = Tape { l: [1], n: mut k };|own A = Tape { l: [1], n: k };|borrow A = Tape { l: smallest(xs, zs), n: 0 };|borrow A = Tape { l: fresh(), n: 0 };
borrow A = Pack { t: Tape { l: [1], n: 0 }, v: xs };|borrow A = Pack { t: Tape { l: xs, n: 0 }, v: [2] };|borrow A = Pack { t: tape, v: xs };|borrow A = tape;|borrow mut A = tape;|borrow A = B.l;|borrow A = B.t;|borrow A = B.t.l;|borrow A = B;|borrow A = Tape { ...tape };|borrow A = Tape { ...tape, l: [2] };|borrow A = made();|own A = made();|borrow A = made().l;
borrow A = held(xs);|borrow A = { BODY own t = [1]; borrow y = Tape { l: [1], n: 0 }; y };|borrow A = { borrow y = Tape { l: [1], n: 0 }; BODY y.l };|borrow A = { borrow y = Tape { l: [1], n: 0 }; borrow f = y.l; BODY f };|borrow A = { borrow y = Pack { t: made(), v: xs }; y.v };|borrow A = [made()];|borrow A = B[0];
tape = made();|tape.l = [3];|drop tape;|drop A;|tape.drop();|A.drop();|A.t.drop();|made().drop();|print(A);|print(tape);|print(xs);|zs.push(1);|k += 1;|A.l.push(1);|A = made();|keep(own tape);|keep(own A);|if (coin()) { BODY }|{ BODY }|while (coin()) { BODY }|match (B) { own c: Tape => { BODY print(c); }, _ => {} }
own A = () -> |own tape| { print(tape); };|A();|scope { spawn { print(tape); }; BODY }|scope { spawn |own tape| { print(tape); }; BODY }|defer { print(tape); }|own A = [tape];|own A = B.remove(0);|own Pack { v } = Pack { t: made(), v: [1] };|return;'''
A = '''borrow A = shape;|borrow mut A = shape;|own A = shape;|borrow A = box.o;|print(A);|A.r.push(1);|A.r = [];|shape = Circle { r: [1] };|shape = Square { side: [] };|print(shape);|eat(own shape);
box.o = null;|print(box);|drop A;|borrow mut A = view(mut box);|borrow mut A = shut(mut box);|defer { print(shape); }|defer { box.o = null; }|own Circle { r } = A;|print(r);
break;|continue;|if (coin()) { break; }|if (coin()) { eat(own shape); break; }|if (coin()) { eat(own shape); continue; }|if (coin()) { eat(own shape); return; }|return;
match (shape) { own c: Circle => { print(c); }, _ => { BODY } }|match (shape) { borrow mut c: Circle => { BODY c.r.push(1); }, _ => {} }|match (shape) { borrow Circle { mut r } => { BODY r.push(1); }, _ => { BODY } }|match (box.o) { borrow mut c: Circle => { BODY print(c); }, _ => {} }|match (view(mut box)) { borrow mut c: Circle => { BODY c.r.push(1); }, _ => {} }
while (coin()) { BODY }|for (borrow mut x in xss) { BODY print(x); }|for (own x in xss) { BODY print(x); }|scope { spawn { print(shape); }; BODY }|scope { spawn |mut box| { box.o = null; }; BODY }
for (borrow p = list; p != null; borrow p = p.next) { BODY print(p); }|for (borrow mut p = list; p != null; borrow mut p = p.next) { BODY p.l.push(1); }|for (borrow mut p = list; p.next != null; borrow mut p = p.child()) { BODY p.l.push(1); }
borrow A = p.l;|borrow mut A = p.next;|p.next = null;|list.next = null;|print(list);|own A = list;|A.next = null;|own A = p.l.clone();|own A = p.l.take_all();|A.l.push(1);|xss.push([1]);
match (xss) { borrow [mut x, mut y] => { BODY x.push(1); y.push(1); }, _ => {} }|match (xss) { borrow [mut x, ..rest] => { BODY print(rest); x.push(1); }, _ => {} }|match (xss) { own [x, ..rest] => { BODY print(rest); }, _ => { BODY } }|own A = [...xss];|borrow A = [...xss];|own A = [xs, ...xss];|own A = xss.take_all();|own A = Node { ...list, l: [1] };|own A = Box { ...box, o: null };|print(xss);|x.push(2);|borrow mut A = x;|own A = x;'''
def alphabet(A):
    out, cur, d = [], '', 0
    for ch in A.replace('\n', '|').replace('||', '|'):                                            # split on `|` outside braces
        d += (ch == '{') - (ch == '}')
        if ch == '|' and not d: out.append(cur); cur = ''
        else: cur += ch
    out.append(cur); r = []
    for a in out:
        for n in (('a', 'b') if re.search(r'\bA\b', a) else ('',)):
            b = re.sub(r'\bA\b', n, a); r += [re.sub(r'\bB\b', m, b) for m in ('a', 'b')] if re.search(r'\bB\b', b) else [b]
    return list(dict.fromkeys(r))
AL = alphabet(A)
HEAD = 'function go(own shape: Circle | Square, own box: Box, own list: Node, own xss: int[][], xs: int[]) -> void {\n'
CALL = '\n}\ngo(own shape, own box, own list, own xss, [8]);'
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
def drops():
    global AL, HEAD, CALL
    AL = alphabet(DROPS); HEAD = 'function go(own tape: Tape, xs: int[], mut zs: int[], own k: int) -> void {\n'; CALL = '\n}\ngo(Tape { l: [4], n: 1 }, xs, mut ys, 1);\nprint(xs, ys);'
def part(a):
    K, i, m, off = a[:4]; a[4] and drops(); t0 = time.time(); n = acc = 0; bad = []
    for k in range(1, K + 1):
        for j, body in enumerate(tree(k)):
            if j % m != i: continue
            n += 1; s = HEAD + body + CALL
            try:
                if Checker(s, PP, off).check(GT): continue
            except ParseError: continue
            acc += 1; b = goes_wrong(s, 4 if K < 3 else 3)
            if b: bad.append((str(b), body))
    return n, acc, bad
if __name__ == '__main__':
    if sys.argv[1:2] and sys.argv[1] in ('small', 'drops'):
        kind = sys.argv[1] == 'drops'; kind and drops()
        t = time.time(); K = int(sys.argv[2])
        with ProcessPoolExecutor(4) as ex: rs = list(ex.map(part, [(K, i, 16, tuple(sys.argv[3:]), kind) for i in range(16)]))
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
