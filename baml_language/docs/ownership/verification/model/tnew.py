"""Corner cases of the newer rules: await, copies, unnamed values, const and immortal, defer. (program, accepted?)"""
import sys
from fuzz import *
P={
'future in a class, copied':('class Box { job: Future<int> }\nscope { own j = spawn { 1 }; own b = Box { job: j }; own c = b.copy(); }',0),
'futures array copied':('scope { own js = [spawn { 1 }]; own c = js.copy(); }',0),
'await in a loop over owned':('scope { own js = [spawn { 1 }]; for (own j in js) { print(await j); } }',1),
'await a borrowed future':('scope { own j = spawn { 1 }; borrow b = j; print(await b); }',0),
'await an element':('scope { own js = [spawn { 1 }]; print(await js[0]); }',0),
'await in while':('scope { own j = spawn { 1 }; while (n > 0) { print(await j); n -= 1; } }',0),
'two tasks await one':('scope { own j = spawn { 1 }; spawn |own j| { print(await j); }; spawn |own j| { print(await j); }; }',0),
'mut closure into class field':('class K { run: (int) -> void }\nown k = K { run: (q: int) -> |own xs| { xs.push(q); } };',0),
'once closure into look':('function g(f: () -> void) -> void { f(); f(); }\ng(() -> |own xs| { archive(own xs); });',0),
'once closure into once':('function g(own f: once () -> void) -> void { f(); }\nown k = () -> |own xs| { archive(own xs); };\ng(own k);',1),
'look closure into once':('function g(own f: once () -> void) -> void { f(); }\nown k = () -> |own xs| { print(xs); };\ng(own k);',1),
'named mut closure into look':('function g(f: () -> void) -> void { f(); }\nborrow mut k = () -> |mut xs| { xs.push(1); };\ng(k);',0),
'closure in array copied':('own fs = [() -> |own xs| { print(xs); }];\nown g = fs.copy();',0),
'array owns, in a call':('print(total(Foo.new(Car { name: "a" })), roll([xs]));\nfunction roll(a: int[][]) -> int { a.length() }',0),
'array owns, nested':('borrow z = [[xs]];',0),
'array owns, copy':('borrow z = [xs.copy()];\nprint(xs, z);',1),
'array owns, own mark':('borrow z = [own xs];\nprint(z);',1),
'array owns, view':('borrow z = Zip { first: [cars[0]], second: ys, curr: 0 };',0),
'array of ints':('borrow z = [n, n];',1),
'const with a lock inside':('const K = [Mutex.new(1)];',0),
'const array changed':('const K = [1];\nK.push(1);',0),
'const mut captured':('const K = [1];\nscope { spawn |mut K| { K.push(1); }; }',0),
'const owned capture':('const K = [1];\nprocess_spawn |own K| { print(K); };',0),
'const copied into an owned value':('const K = [1];\nown a = K.copy();\na.push(1);',1),
'immortal passed as mut':('immortal K = [1];\nreset(mut K);',0),
'immortal in a function':('function f() -> void { immortal K = [1]; }',0),
'lends without mut, changed':('function f(mut p: int[]) -> int[] lends { mut p } { lend p }\nborrow mut a = f(mut xs);',0),
'lends without mut, other look':('function f(mut p: int[]) -> int[] lends { mut p } { lend p }\nborrow a = f(mut xs);\nprint(xs);\nprint(a);',0),
'lends mut of a look':('function f(p: int[]) -> int[] lends mut { p } { lend p }',0),
'lends mut { mut }, result from the look':('function f(p: int[], mut q: int[]) -> int[] lends mut { p, mut q } { lend p }',0),
'piece of an unnamed value':('borrow a = Foo.new(Car { name: "x" }).items;',0),
'piece of an unnamed lock':('own q = Mutex.new(Foo { items: [], name: "x" });\nborrow a = q.lock().items;',0),
'lock of an unnamed mutex':('borrow a = Mutex.new([1]).lock();',0),
'piece inside one call':('print(zip(xs, ys).first);',1),
'number from an unnamed value':('own a = zip(xs, ys).curr;\nprint(a, zip(xs, ys).curr);\nxs.push(a);',1),
'lend a piece of an unnamed loan':('function f(a: int[], b: int[]) -> int[] lends { a, b } { lend zip(a, b).first }',0),
'defer drops':('own t = [1];\ndefer { drop t; }\ndefer { print(t); }',1),
'defer drops, needed earlier':('own t = [1];\ndefer { print(t); }\ndefer { drop t; }',0),
'defer pins a moved name':('own t = [1];\ndefer { print(t); }\nif (n > 1) { archive(own t); }',0),
'fill a dead name':('own t = [1];\narchive(own t);\nt = [2];',0),
'hide a dead name':('own t = [1];\narchive(own t);\nown t = [2];\nprint(t);',1),
'hide a live name with a defer':('own t = [1];\ndefer { print(t); }\nown t = [2];\narchive(own t);',1),
'background task spawns bare':('process_spawn { spawn { print(1); }; };',0),
'background from a closure':('own f = () -> { process_spawn { print(1); }; };\nf();',1),
'background needs own closure':('borrow f = () -> { print(xs); };\nprocess_spawn |own f| { f(); };',0),
'borrow a loan out of a scope':('borrow a = { borrow z = zip(xs, ys); z };',0),
}
bad_=0
for k,(s,w) in P.items():
    try: e=Checker(s,PP).check(GT)
    except Exception as x: e=[('CRASH',repr(x))]
    g=(not e)==bool(w) and not (e and e[0][0]=='CRASH'); bad_+=not g
    print('ok  ' if g else 'FAIL',k,e[:2] if not g or not w else '')
print(f'{len(P)} programs, {bad_} wrong'); sys.exit(bool(bad_))
