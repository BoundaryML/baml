//# start(own xs: int[], own ys: int[], own foo: Foo, own cars: Car[], own n: int)
class Car {
  mut name: string
}
class Foo {
  mut items: Car[]
  name: string
  function new(own car: Car) -> Foo { Foo { items: [car], name: "garage" } }
  function car_counts(self) -> int { self.items.length() }
  function register(mut self, index: int, name: string) -> void { self.items[index].name = name; }
  function get(mut self, index: int) -> Car lends mut { mut self.items } { lend self.items[index] }
}
class Zip<T, U> { first: T[] second: U[] mut curr: int }
class Cursor {
  mut items: int[]
  mut at: int
  function step(mut self) -> void { self.items.push(self.at); self.at += 1; }
}
function total(foo: Foo) -> int { foo.car_counts() }
function reset(mut xs: int[]) -> void { xs.push(0); }
function append(mut to: int[], from: int[]) -> void { to.push(from.length()); }
function archive(own xs: int[]) -> void { drop xs; }
function smallest<T>(a: T[], b: T[]) -> T[] lends { a, b } {
  if (a.length() < b.length()) { lend a } else { lend b }
}
function zip<T>(a: T[], b: T[]) -> Zip<T, T> lends mut { a, b } {
  borrow mut z = Zip { first: a, second: b, curr: 0 };
  lend z
}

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
function mlock(h: Mutex<Cursor>) -> Cursor lends mut { h } { defer { print(h); } lend h.lock() }
function eat(own f: Foo) -> int { f.car_counts() }
function print(a: unknown) -> void { }
function print2(a: unknown, b: unknown) -> void { }
function print3(a: unknown, b: unknown, c: unknown) -> void { }
function log(text: string) -> void { }
function coin() -> bool { true }
function wrapped(own xs: int[][]) -> void { drop xs; }
function made_new() -> int[] { [1] }
function archived(own xs: int[]) -> bool { true }
type Future<T> = baml.future.Future<T, never>;
class Mutex<T> {
  function new(own value: T) -> Mutex<T> { Mutex.new<T>(own value) }
  function lock(self) -> T lends mut { self } { lend self.lock() }
  implements baml.Clone { function clone(self) -> Self { self.clone() } }
}
class Sender<T> {
  function send(self, own value: T) -> void { }
}
class Channel<T> {
  function new() -> Channel<T> { Channel<T> { } }
  function sender(self) -> Sender<T> { Sender<T> { } }
  function receive(self) -> Future<T> { self.receive() }
}

//# future in a class, copied
class Box { job: Future<int> }
scope { own j = spawn { 1 }; own b = Box { job: j }; own c = b.clone(); }  // error

//# futures array copied
scope { own js = [spawn { 1 }]; own c = js.clone(); }  // error

//# await in a loop over owned
scope { own js = [spawn { 1 }]; for (own j in js) { print(await j); } }

//# await a borrowed future
scope { own j = spawn { 1 }; borrow b = j; print(await b); }  // error

//# await an element
scope { own js = [spawn { 1 }]; print(await js[0]); }  // error

//# await in while
scope { own j = spawn { 1 }; while (n > 0) { print(await j); n -= 1; } }  // error

//# two tasks await one
scope { own j = spawn { 1 }; spawn |own j| { print(await j); }; spawn |own j| { print(await j); }; }  // error

//# mut closure into class field
class K { run: (int) -> void throws never }
own k = K { run: (q: int) -> |own xs| { xs.push(q); } };  // error

//# once closure into look
function g(f: () -> void throws never) -> void { f(); f(); }
g(() -> |own xs| { archive(own xs); });  // error

//# once closure into once
function g(own f: once () -> void throws never) -> void { f(); }
own k = () -> |own xs| { archive(own xs); };
g(own k);

//# look closure into once
function g(own f: once () -> void throws never) -> void { f(); }
own k = () -> |own xs| { print(xs); };
g(own k);

//# named mut closure into look
function g(f: () -> void throws never) -> void { f(); }
borrow mut k = () -> |mut xs| { xs.push(1); };
g(k);  // error

//# closure in array copied
own fs = [() -> |own xs| { print(xs); }];
own g = fs.clone();  // error

//# list of borrows, in a call
print(total(Foo.new(Car { name: "a" })), roll([xs]));
function roll(a: int[][]) -> int { a.length() }

//# list of borrows, nested
borrow z = [[xs]];
print(z, xs);

//# list of copies
borrow z = [xs.clone()];
print(xs, z);

//# list, own mark
borrow z = [own xs];
print(z);

//# list of borrows, in a view
borrow z = Zip { first: [cars[0]], second: ys, curr: 0 };
print(cars, z);

//# list of borrows
borrow z = [xs, ys];
print(xs, z);
drop z;
xs.push(1);
archive(own ys);

//# list of borrows, source changed
borrow z = [xs, ys];
xs.push(1);  // error
print(z);

//# list of borrows, source given away
borrow z = [xs, ys];
archive(own xs);  // error
print(z);

//# list of borrows, one owned
borrow z = [own xs, ys];
print(z, ys);

//# list of borrows, one owned, used after
borrow z = [own xs, ys];
print(xs);  // error

//# list of borrows, owned
borrow a = xs;
own z = [a];  // error

//# list of borrows, own list takes a name
own z = [xs];
print(xs);  // error

//# list of borrows, copied
borrow z = [xs, ys];
own c = z.clone();
c[0].push(1);
xs.push(1);  // error

//# list of borrows, copied then dropped
borrow z = [xs, ys];
own c = z.clone();
drop z;
xs.push(1);
c[0].push(1);
print(xs, c);

//# list of borrows, element taken
borrow z = [xs];
own a = z[0];  // error

//# list of borrows, element kept
borrow a = { borrow z = [xs, ys]; borrow b = z[0]; b };
print(a);

//# list of borrows, pushed
borrow z = [xs];
z.push([1]);  // error

//# list of borrows, for change
borrow mut z = [xs];  // error

//# list of borrows, mut marks, for change
borrow mut z = [mut xs, mut ys];  // error
own a = z.remove_at(0);

//# list of borrows, mut mark, one twice
borrow z = [mut xs, xs];  // error

//# list of borrows, mut mark, source read
borrow z = [mut xs];
print(xs);  // error
print(z);

//# list for change, fresh and own
borrow mut z = [own xs, [1], ys.clone()];
z.push([2]);
z[0].push(3);
print(z);

//# list for change, nested borrow
borrow mut z = [[xs]];  // error

//# list for change, object of borrows
borrow mut z = [Cursor { items: mut xs, at: 0 }];  // error

//# list for change, in a view
class T { mut l: int[][] }
borrow mut t = T { l: [xs] };  // error
own a = t.l.remove_at(0);

//# list of borrows, in an own object
borrow a = xs;
class T { l: int[][] }
own t = T { l: [a] };  // error

//# loop over a list of borrows
for (borrow p in [xs, ys]) { print(p, xs); }
xs.push(1);

//# loop over a list of borrows, source changed
for (borrow p in [xs, ys]) { xs.push(1); }  // error

//# loop that takes a list of borrows
borrow a = xs;
for (own p in [a]) { print(p); }  // error

//# list of borrows, printed
print([xs, ys]);
print(xs);
xs.push(1);

//# list of borrows, from a call
borrow z = [smallest(xs, ys)];  // error
print(xs, z);

//# list of borrows, from a named call
borrow s = smallest(xs, ys);
borrow z = [s];
print(xs, z);

//# list of borrows, from a call, source changed
borrow z = [smallest(xs, ys)];  // error
xs.push(1);  // error
print(z);

//# list of borrows, lent
function f(a: int[], b: int[]) -> int[][] lends { a, b } { lend [a, b] }
borrow z = f(xs, ys);
print(xs, z);

//# list of borrows, lent, not listed
function f(a: int[], b: int[]) -> int[][] lends { a } { lend [a, b] }  // error

//# list of borrows, returned
function f(a: int[], b: int[]) -> int[][] { [a, b] }  // error

//# list of borrows, leaves its block
borrow z = { own t = [1]; borrow y = [t]; y };  // error

//# list of borrows, whole of the inner block
borrow z = { own t = [1]; [t] };
print(z);

//# list of borrows, sent off
global_spawn { print([xs]); };  // error

//# list of borrows, pushed into an owned list
own w = [[1]];
borrow z = [xs];
w.push(z[0]);  // error

//# array of ints
borrow z = [n, n];

//# global with a lock inside
global K = [Mutex.new(1)];

//# global array changed
global K = [1];
K.push(1);  // error

//# global mut captured
global K = [1];
scope { spawn |mut K| { K.push(1); }; }  // error

//# global owned capture
global K = [1];
global_spawn |own K| { print(K); };  // error

//# global copied into an owned value
global K = [1];
own a = K.clone();
a.push(1);

//# global passed as mut
global K = [1];
reset(mut K);  // error

//# global in a function
function f() -> void { global K = [1]; }  // error

//# lends without mut, changed
function f(mut p: int[]) -> int[] lends { mut p } { lend p }
borrow mut a = f(mut xs);  // error

//# lends without mut, other look
function f(mut p: int[]) -> int[] lends { mut p } { lend p }
borrow a = f(mut xs);
print(xs);  // error
print(a);

//# lends mut of a look
function f(p: int[]) -> int[] lends mut { p } { lend p }  // error

//# lends mut { mut }, result from the look
function f(p: int[], mut q: int[]) -> int[] lends mut { p, mut q } { lend p }  // error

//# piece of an unnamed value
borrow a = Foo.new(Car { name: "x" }).items;  // error

//# piece of an unnamed lock
own q = Mutex.new(Foo { items: [], name: "x" });
borrow a = q.lock().items;  // error

//# lock of an unnamed mutex
borrow a = Mutex.new([1]).lock();  // error

//# piece inside one call
print(zip(xs, ys).first);

//# number from an unnamed value
own a = zip(xs, ys).curr;
print(a, zip(xs, ys).curr);
xs.push(a);

//# lend a piece of an unnamed loan
function f(a: int[], b: int[]) -> int[] lends { a, b } { lend zip(a, b).first }  // error

//# defer drops
own t = [1];
defer { drop t; }
defer { print(t); }

//# defer drops, needed earlier
own t = [1];
defer { print(t); }
defer { drop t; }  // error

//# defer pins a moved name
own t = [1];
defer { print(t); }
if (n > 1) { archive(own t); }  // error

//# fill a dead name
own t = [1];
archive(own t);
t = [2];  // error

//# hide a dead name
own t = [1];
archive(own t);
own t = [2];
print(t);

//# hide a live name with a defer
own t = [1];
defer { print(t); }
own t = [2];
archive(own t);

//# background task spawns bare
global_spawn { spawn { print(1); }; };  // error

//# background from a closure
own f = () -> { global_spawn { print(1); }; };
f();

//# background needs own closure
borrow f = () -> { print(xs); };
global_spawn |own f| { f(); };  // error

//# drop called as a method
class L { mut l: int[]
 implements baml.Drop { function drop(last self) -> void throws never { print(self.l); } } }
own t = L { l: [1] };
t.drop();

//# used after calling its drop
class L { mut l: int[]
 implements baml.Drop { function drop(last self) -> void throws never { print(self.l); } } }
own t = L { l: [1] };
t.drop();
print(t.l);  // error

//# drop called twice
class L { mut l: int[]
 implements baml.Drop { function drop(last self) -> void throws never { print(self.l); } } }
own t = L { l: [1] };
t.drop();
t.drop();  // error

//# drop called on a borrow
class L { mut l: int[]
 implements baml.Drop { function drop(last self) -> void throws never { print(self.l); } } }
own t = L { l: [1] };
borrow b = t;
b.drop();  // error

//# drop called on a mut borrow
class L { mut l: int[]
 implements baml.Drop { function drop(last self) -> void throws never { print(self.l); } } }
own t = L { l: [1] };
borrow mut b = t;
b.drop();  // error

//# drop called on a look parameter
class L { mut l: int[]
 implements baml.Drop { function drop(last self) -> void throws never { print(self.l); } } }
function f(t: L) -> void { t.drop(); }  // error

//# drop called on an own parameter
class L { mut l: int[]
 implements baml.Drop { function drop(last self) -> void throws never { print(self.l); } } }
function f(own t: L) -> void { t.drop(); }
f(L { l: [1] });

//# drop called while lent
class L { mut l: int[]
 implements baml.Drop { function drop(last self) -> void throws never { print(self.l); } } }
own t = L { l: [1] };
borrow b = t.l;
t.drop();  // error
print(b);

//# drop called while a defer needs it
class L { mut l: int[]
 implements baml.Drop { function drop(last self) -> void throws never { print(self.l); } } }
own t = L { l: [1] };
defer { print(t.l); }
t.drop();  // error

//# drop called on a part
class L { mut l: int[]
 implements baml.Drop { function drop(last self) -> void throws never { print(self.l); } } }
class W { mut inner: L }
own w = W { inner: L { l: [1] } };
w.inner.drop();  // error

//# drop called on one path
class L { mut l: int[]
 implements baml.Drop { function drop(last self) -> void throws never { print(self.l); } } }
own t = L { l: [1] };
if (xs.length() > 1) { t.drop(); }

//# drop called inside itself
class L { mut l: int[]
 implements baml.Drop { function drop(last self) -> void throws never { self.drop(); } } }  // error

//# drop looks at self
class L { mut l: int[]
 implements baml.Drop { function drop(last self) -> void throws never { print(self.l); } } }
own t = L { l: [1] };
drop t;

//# drop changes self
class L { mut l: int[]
 implements baml.Drop { function drop(last self) -> void throws never { self.l.push(1); self.l = []; } } }
own t = L { l: [1] };
drop t;

//# drop gives self away
class L { mut l: int[]
 implements baml.Drop { function drop(last self) -> void throws never { own k = self; print(k.l); } } }  // error
own t = L { l: [1] };
drop t;

//# drop drops self
class L { mut l: int[]
 implements baml.Drop { function drop(last self) -> void throws never { drop self; } } }  // error
own t = L { l: [1] };
drop t;

//# drop gives self away on one path
class L { mut l: int[]
 implements baml.Drop { function drop(last self) -> void throws never { if (self.l.length() > 1) { own k = self; } } } }  // error
own t = L { l: [1] };
drop t;

//# drop hands self to a background task
class L { mut l: int[]
 implements baml.Drop { function drop(last self) -> void throws never { global_spawn |own self| { print(self.l); }; } } }  // error
own t = L { l: [1] };
drop t;

//# drop gives self away in a defer
class L { mut l: int[]
 implements baml.Drop { function drop(last self) -> void throws never { defer { own k = self; } } } }  // error
own t = L { l: [1] };
drop t;

//# drop takes a field by naming it
class L { mut l: int[]
 implements baml.Drop { function drop(last self) -> void throws never { own k = self.l; } } }  // error
own t = L { l: [1] };
drop t;

//# drop copies a field
class L { mut l: int[]
 implements baml.Drop { function drop(last self) -> void throws never { own k = self.l.clone(); archive(own k); } } }
own t = L { l: [1] };
drop t;

//# drop takes mut self
class L { mut l: int[]
 implements baml.Drop { function drop(mut self) -> void throws never { print(self.l); } } }  // error
own t = L { l: [1] };
drop t;

//# drop takes own self
class L { mut l: int[]
 implements baml.Drop { function drop(own self) -> void throws never { print(self.l); } } }  // error
own t = L { l: [1] };
drop t;

//# last outside a drop
class L { l: int[]
 function done(last self) -> void { print(self.l); } }  // error
print(1);

//# after a drop, other functions may give self away
class L { l: int[]
 implements baml.Drop { function drop(last self) -> void throws never { print(self.l); } }
 function done(own self) -> void { own k = self; } }
print(1);

//# drop of an object made of borrows
class V { mut l: int[]
 implements baml.Drop { function drop(last self) -> void throws never { self.l.push(1); } } }
borrow mut v = V { l: mut xs };  // error
print(v.l);

//# borrow a loan out of a scope
borrow a = { borrow z = zip(xs, ys); z };  // error

//# class pattern mut from look
class C2 { mut a: int[] mut b: int[] }
function get(c: C2) -> C2 lends { c } { lend c }
own c = C2 { a: [1], b: [2] };
borrow C2 { mut a, b } = get(c);  // error
a.push(3);

//# class pattern look from look
class C2 { mut a: int[] mut b: int[] }
function get(c: C2) -> C2 lends { c } { lend c }
own c = C2 { a: [1], b: [2] };
borrow C2 { a, b } = get(c);  // error
print(a, b, c);

//# class pattern of literal, mut from look
class C2 { mut a: int[] mut b: int[] }
function get(c: C2) -> C2 lends { c } { lend c }
borrow C2 { mut a, b } = C2 { a: xs, b: ys };  // error
a.push(3);

//# class pattern keeps the lock
class C2 { mut a: int[] mut b: int[] }
function get(c: C2) -> C2 lends { c } { lend c }
function g2(mut c: C2) -> C2 lends { mut c } { defer { c.a.push(1); } lend c }
own c = C2 { a: [1], b: [2] };
borrow C2 { a } = g2(mut c);  // error
print(c.a);
print(a);

//# list pattern keeps the lock
function g2(mut c: int[][]) -> int[][] lends { mut c } { defer { c[0].push(1); } lend c }
own c = [[1]];
if (borrow [a] = g2(mut c)) { print(c); print(a); }  // error

//# list pattern keeps the lock, borrow
function g2(mut c: int[][]) -> int[][] lends { mut c } { defer { c[0].push(1); } lend c }
own c = [[1]];
borrow [a] = g2(mut c);  // error
print(c);
print(a);

//# look-only result as mut
function mk() -> int[] lends { } { own q = [1]; lend q }
reset(mut mk());  // error

//# look-only result as mut receiver
function mk() -> int[] lends { } { own q = [1]; lend q }
mk().push(1);  // error

//# assign part of look-only
function mk() -> Cursor lends { } { own q = Cursor { items: [1], at: 0 }; lend q }
mk().at = 3;  // error

//# frozen part of unnamed as mut
reset(mut zip(xs, ys).first);  // error

//# frozen part of unnamed, method
zip(xs, ys).first.push(1);  // error

//# frozen part of unnamed, assign
zip(xs, ys).first = [1];  // error

//# mut part of unnamed
zip(xs, ys).curr += 1;
wrap(mut xs).items.push(1);

//# once returned as a look
function mk(own xs: int[]) -> () -> void throws never { () -> |own xs| { archive(own xs); } }  // error
own f = mk([1]);
f();
f();

//# once returned as a look, with return
function mk(own xs: int[]) -> () -> void throws never { return () -> |own xs| { archive(own xs); }; }  // error

//# expr arg kind
function mk(own xs: int[]) -> once () -> void throws never { () -> |own xs| { archive(own xs); } }
function twice(f: () -> void throws never) -> void { f(); f(); }
twice(mk([1]));  // error

//# view field kind
class K { mut run: () -> void throws never }
borrow k = K { run: () -> |own xs| { archive(own xs); } };  // error

//# view field kind, named
class K { mut run: () -> void throws never }
own f = () -> |own xs| { archive(own xs); };
borrow k = K { run: f };  // error

//# view field kind, call
class K { mut run: () -> void throws never }
function mk(own xs: int[]) -> once () -> void throws never { () -> |own xs| { archive(own xs); } }
borrow k = K { run: mk([1]) };  // error

//# lend kind
function mk(mut p: int[]) -> () -> void throws never lends { mut p } { borrow mut f = () -> |mut p| { p.push(1); }; lend f }  // error

//# lend kind, in place
function mk(mut p: int[]) -> () -> void throws never lends { mut p } { lend () -> |mut p| { p.push(1); } }  // error

//# lend mut exact
function mk() -> once () -> void throws never lends mut { } { own f = () -> { print(1); }; defer { f(); f(); } lend f }  // error

//# lend union exact
class A2 { x: int[] }
class B2 { y: int[] }
function g(mut a: A2) -> A2 | B2 lends mut { mut a } { lend a }  // error

//# lend union look
class A2 { x: int[] }
class B2 { y: int[] }
function g(a: A2) -> A2 | B2 lends { a } { lend a }

//# view mut union exact
class A2 { x: int[] }
class B2 { y: int[] }
class H2 { mut u: A2 | B2 }
own a = A2 { x: [1] };
borrow mut h = H2 { u: mut a };  // error
h.u = B2 { y: [1] };
drop h;
print(a.x);

//# closure param kind
borrow g = (f: () -> void throws never) -> { f(); f(); };
g(() -> |own xs| { archive(own xs); });  // error

//# mixed list kind
own fs = [() -> |own xs| { archive(own xs); }, () -> { print(1); }];
borrow f = fs[0];
f();  // error
f();  // error

//# list decl kind
own fs: (() -> void throws never)[] = [() -> |own xs| { archive(own xs); }];  // error
borrow f = fs[0];
f();
f();

//# list param kind
function g(fs: (() -> void throws never)[]) -> void { borrow f = fs[0]; f(); f(); }
g([() -> |own xs| { archive(own xs); }]);  // error

//# push kind
own fs = [() -> { print(1); }];
fs.push(() -> |own xs| { archive(own xs); });  // error
borrow f = fs[0];
f();
f();

//# mut list exact
function g(mut fs: (once () -> void throws never)[], own ys: int[]) -> void { fs.push(() -> |own ys| { archive(own ys); }); }
own fs = [() -> { print(1); }];
g(mut fs, own ys);  // error

//# generic kind
function pick<T>(own a: T, own b: T) -> T { b }
own f = pick(() -> { print(1); }, () -> |own xs| { archive(own xs); });  // error

//# for_each once
xs.for_each((q) -> |own ys| { archive(own ys); });  // error

//# assign to a part of a loan, kind
class K { mut run: () -> void throws never }
function k2(mut k: K) -> K lends mut { mut k } { lend k }
own k = K { run: () -> { print(1); } };
k2(mut k).run = () -> |own xs| { archive(own xs); };  // error
k.run();  // error

//# mutex exact
function g(m: Mutex<once () -> void throws never>, own ys: int[]) -> void { borrow mut f = m.lock(); f = () -> |own ys| { archive(own ys); }; }
own m2: Mutex<() -> void throws never> = Mutex.new(() -> { print(1); });
g(m2, own ys);  // error

//# index of temp gives
function index(own q: int[]) -> int { 0 }
print(xs.clone()[index(own ys)]);
print(ys);  // error

//# index of temp gives, fine
function index(own q: int[]) -> int { 0 }
print(xs.clone()[index(own ys)]);

//# index gives its base
function index(own q: int[]) -> int { 0 }
print(smallest(xs, ys)[index(own ys)]);  // error

//# index of place once
function index(own q: int[]) -> int { 0 }
print(xs[index(own ys)]);

//# index receiver once
function index(own q: int[]) -> int { 0 }
own c = [[1]];
c[index(own ys)].push(1);

//# index mut arg once
function index(own q: int[]) -> int { 0 }
own c = [[1]];
reset(mut c[index(own ys)]);

//# index own copy arg once
function two(own k: int) -> void { print(k); }
function index(own q: int[]) -> int { 0 }
two(own xs[index(own ys)]);

//# index match once
function index(own q: int[]) -> int { 0 }
own c = [[1]];
match (c[index(own ys)]) { borrow [a, b] => { print(a); }, _ => {} }

//# index in loop
function index(own q: int[]) -> int { 0 }
own c = [[1]];
for (borrow q in c[index(own ys)]) { print(q); }

//# index in loop cond
function index(own q: int[]) -> int { 0 }
while (xs[index(own ys)] > 0) { print(1); }  // error

//# index pattern
function index(own q: int[]) -> int { 0 }
class C2 { mut a: int[] mut b: int[] }
function get(c: C2) -> C2 lends { c } { lend c }
own c = [C2 { a: [1], b: [2] }];
borrow C2 { a, b } = c[index(own ys)];
print(a, b);

//# index borrow
function index(own q: int[]) -> int { 0 }
own c = [[1]];
borrow a = c[index(own ys)];
print(a);

//# index assign
function index(own q: int[]) -> int { 0 }
own c = [[1]];
c[index(own ys)] = [2];

//# index lend
function index(own q: int[]) -> int { 0 }
function f(p: int[][], own q: int[]) -> int[] lends { p } { lend p[index(own q)] }
own c = [[1]];
print(f(c, own ys));

//# index view
function index(own q: int[]) -> int { 0 }
own c = [[1]];
borrow z = [c[index(own ys)]];
print(z);

//# index in closure
function index(own q: int[]) -> int { 0 }
own f = () -> |own ys, own xs| { print(xs[index(own ys)]); };
f();

//# receiver value once
function id2(own q: int[]) -> int[] { q }
print(id2(own xs).length());

//# receiver value once, own self
function mk(own q: int[]) -> L { L { l: q } }
class L { mut l: int[]
 implements baml.Drop { function drop(last self) -> void throws never { print(self.l); } } }
mk(own xs).drop();

//# clone of temp gives
function id2(own q: int[]) -> int[] { q }
own a = id2(own xs).clone();
print(xs);  // error

//# read then give in one call
print(xs, eat2(own xs));  // error
function eat2(own q: int[]) -> int { 1 }

//# view then give in one call
print([xs], eat2(own xs));  // error
function eat2(own q: int[]) -> int { 1 }

//# view then give, closure
borrow f = (a: int[][], b: int) -> { print(a); };
f([xs], eat2(own xs));  // error
function eat2(own q: int[]) -> int { 1 }

//# read then give, closure
borrow f = (a: int[], b: int) -> { print(a); };
f(xs, eat2(own xs));  // error
function eat2(own q: int[]) -> int { 1 }

//# read then change in one call
function bump(mut q: int[]) -> int { q.push(1); 1 }
print(xs, bump(mut xs));

//# local name
borrow f = () -> { own xs = [2]; print(xs); };
xs.push(3);
f();

//# local name later
borrow f = () -> { print(xs); own xs = [2]; print(xs); };
xs.push(3);  // error
f();

//# local loop name
borrow f = () -> { for (borrow xs in [[1]]) { print(xs); } };
xs.push(3);
f();

//# arg ends
borrow f = (x: int[][]) -> { print(x); };
f([xs]);
xs.push(1);

//# arg loan
borrow f = (x: int[]) -> { print(x); };
f(made());
f(smallest(xs, ys));
xs.push(1);

//# try read
drop xs;
{ print(xs); } catch_all (_) { _ => { } }  // error

//# try give
{ archive(own xs); throw "a"; } catch_all (_) { _ => { print(xs); } }  // error

//# try ok
{ own t = [1]; borrow b = t; throw "a"; } catch_all (_) { _ => { print(xs); } }
xs.push(1);

//# try fn
function f(mut a: int[]) -> void { borrow mut b = a; b.push(1); throw "x"; }
{ f(mut xs); } catch_all (_) { _ => { xs.push(1); } }
print(xs);

//# global
global K = [1];
print(K);
function f() -> int[] lends { } { lend K }
borrow a = f();
print(a, K);

//# part of new value by pattern
borrow k = { borrow [a] = [[1]]; a };  // error
print(k);

//# part of new value by class pattern
class C2 { mut a: int[] mut b: int[] }
function get(c: C2) -> C2 lends { c } { lend c }
borrow k = { borrow C2 { a } = C2 { a: [1], b: [2] }; a };  // error
print(k);

//# part of a lend by class pattern
class C2 { mut a: int[] mut b: int[] }
function get(c: C2) -> C2 lends { c } { lend c }
borrow k = { borrow C2 { a } = get(C2 { a: [1], b: [2] }); a };  // error
print(k);

//# print, look then give
print(xs, own xs);  // error

//# closure, look then give
borrow f = (x: int[], y: int[]) -> { print(x, y); };
f(xs, own xs);  // error

//# print, list then change
function grow2(mut a: int[]) -> int { a.push(3); 1 }
print([xs], grow2(mut xs));  // error

//# print, lent then change
function grow2(mut a: int[]) -> int { a.push(3); 1 }
print(tail(xs, ys), grow2(mut xs));  // error

//# closure, list then change
function grow2(mut a: int[]) -> int { a.push(3); 1 }
borrow f = (x: int[][], y: int) -> { print(x); };
f([xs], grow2(mut xs));  // error

//# closure, lent then change
function grow2(mut a: int[]) -> int { a.push(3); 1 }
borrow f = (x: int[], y: int) -> { print(x); };
f(tail(xs, ys), grow2(mut xs));  // error

//# closure, change then look
function grow2(mut a: int[]) -> int { a.push(3); 1 }
borrow f = (x: int[], y: int) -> { print(x); };
f(xs, grow2(mut xs));
xs.push(1);

//# a local name hides a function
function go() -> void { print(1); }
own go = () -> |own xs| { archive(own xs); };
go();
go();  // error

//# class pattern of a lock
borrow Cursor { mut items } = Mutex.new(Cursor { items: [1], at: 0 }).lock();  // error

//# class pattern of a named mutex lock
own q = Mutex.new(Cursor { items: [1], at: 0 });
borrow Cursor { mut items } = q.lock();  // error
items.push(1);

//# match on lock
own q = Mutex.new(Cursor { items: [1], at: 0 });
match (q.lock()) { borrow Cursor { mut items } => { items.push(1); } }

//# lock named then pattern
own q = Mutex.new(Cursor { items: [1], at: 0 });
borrow mut c = q.lock();
borrow Cursor { mut items } = c;
items.push(1);

//# returned closure of a closure
own mk = () -> |own xs| { () -> |own xs| { archive(own xs); } };
own g: once () -> void throws never = mk();
g();

//# closure result kind
function g(own f: () -> (() -> void throws never) throws never) -> void { own h = f(); h(); h(); }
g(() -> |own xs| { () -> |own xs| { archive(own xs); } });  // error

//# task error is caught
{ scope { spawn |mut xs| { xs.push(1); throw "a"; }; } } catch_all (_) { _ => { xs.push(2); } }
print(xs);

//# task error at await
{ scope { own j = spawn { throw "a"; }; await j; xs.push(1); } } catch_all (_) { _ => { xs.push(2); } }

//# throw in the middle of a call
function boom() -> int { throw "a"; }
function two(a: int[][], b: int) -> void { print(a); }
{ own t = [1]; two([t, xs], boom()); } catch_all (_) { _ => { xs.push(1); } }
print(xs);

//# throw while a loan waits
function boom() -> int { throw "a"; }
{ own t = [1]; print(tail(xs, t), boom()); } catch_all (_) { _ => { xs.push(1); } }
xs.push(1);

//# throw out of a loop
{ for (borrow mut c in cars) { c.name = "b"; throw "a"; } } catch_all (_) { _ => { cars.push(Car { name: "c" }); } }
print(cars);

//# given away before a throw in a loop
{ while (n > 0) { archive(own xs); throw "a"; } } catch_all (_) { _ => { print(xs); } }  // error

//# global closure called
global F = () -> { print(1); };
F();
F();

//# global in a task
global K = [1];
scope { spawn { print(K); }; print(K); }
global_spawn { print(K); };

//# global dropped
global K = [1];
drop K;  // error

//# global given
global K = [1];
own a = K;  // error

//# global changed under a borrow
global K = [1];
function r() -> void { borrow mut t = K; t = []; }  // error
borrow a = K;
r();
print(a);

//# index of a lent list
function index(own q: int[]) -> int { 0 }
borrow a = xs;
print(tail(xs, ys)[0], a);

//# spread index
function index(own q: int[]) -> int { 0 }
own c = [[1]];
own a = [...c[index(own ys)]];

//# view of fresh temp into mut arg
reset(mut { borrow y = xs; y });  // error

//# named closure for_each
own show = (q: int) -> { print(q); };
xs.for_each((q) -> { show(q); });
xs.for_each(mut show);  // error

//# named mut closure for_each
borrow mut show = (q: int) -> |mut ys| { ys.push(q); };
xs.for_each(show);  // error

//# loan of narrower closure
function mk(own k: int[]) -> (once () -> void throws never) lends { } { own f = () -> { print(1); }; lend f }
borrow f = mk([1]);

//# one-time closures for a list of looks or an int
function use(fs: (() -> void throws never)[] | int) -> void { match (fs) { borrow a: (() -> void throws never)[] => { borrow f = a[0]; f(); f(); }, _ => {} } }
use([() -> |own xs| { archive(own xs); }]);  // error

//# looks for a list of looks or an int
function use(fs: (() -> void throws never)[] | int) -> void { match (fs) { borrow a: (() -> void throws never)[] => { borrow f = a[0]; f(); f(); }, _ => { drop xs; } } }  // error
use([() -> { print(1); }]);
print(xs);

//# the same, matched and called
function use(fs: (() -> void throws never)[] | int) -> void { match (fs) { borrow a: (() -> void throws never)[] => { borrow f = a[0]; f(); f(); }, _ => { print(1); } } }
use([() -> { print(1); }]);
print(xs);

//# a union with another closure, for change
function swap(mut f: (once () -> void throws never) | int, own ys: int[]) -> void { f = () -> |own ys| { archive(own ys); }; }
own f: (() -> void throws never) | int = () -> { print(1); };
swap(mut f, own xs);  // error

//# the same union, for change
function swap(mut f: (() -> void throws never) | int) -> void { f = () -> { print(2); }; }
own f: (() -> void throws never) | int = () -> { print(1); };
swap(mut f);

//# a list for change as something else
function s(mut a: unknown) -> void { a = 1; }
s(mut xs);  // error
print(xs[0]);

//# bool for change
function t(mut b: bool) -> void { b = false; }
own d = true;
t(mut d);
print(d);

//# list of functions, one takes less
own fs = [(g: once () -> void throws never) -> { print(1); }, (g: () -> void throws never) -> { g(); g(); }];
borrow f = fs[1];
f(() -> |own xs| { archive(own xs); });  // error

//# list of functions, what both take
own fs = [(g: once () -> void throws never) -> { print(1); }, (g: () -> void throws never) -> { g(); g(); }];
borrow f = fs[1];
f(() -> { print(1); });

//# either of two where one is asked for
class A2 { mut p: int[] }
class B2 { p: int[] }
function f(own a: A2) -> void { a.p.push(1); }
own u: A2 | B2 = B2 { p: [1] };
f(own u);  // error

//# anything where a function is asked for
function calls(f: () -> void throws never) -> void { f(); f(); }
function f<T>(x: T) -> void { calls(x); }  // error
f(() -> |own xs| { archive(own xs); });

//# type parameter in a union
function calls(f: () -> void throws never) -> void { f(); f(); }
function pick<T>(own x: T | int) -> T { match (x) { own a: int => { throw "a"; }, own b => { return b; } } }
own g = pick(() -> |own xs| { archive(own xs); });
calls(g);  // error

//# type parameter as first parameter
function mk<T>(x: T, own f: (T, int) -> void throws never) -> (T, int) -> void throws never { f }
own f = mk(() -> { print(1); }, (g: () -> void throws never, n: int) -> { g(); g(); });
f(() -> |own xs| { archive(own xs); }, 1);  // error

//# the same, called with a look
function mk<T>(x: T, own f: (T, int) -> void throws never) -> (T, int) -> void throws never { f }
own f = mk(() -> { print(1); }, (g: () -> void throws never, n: int) -> { g(); g(); });
f(() -> { print(2); }, 1);

//# class with a function over its type
class H<T> { f: (T) -> void throws never }
function u(h: H<once () -> void throws never>) -> void { own xs = [1]; borrow g = h.f; g(() -> |own xs| { archive(own xs); }); }
own h = H { f: (g: () -> void throws never) -> { g(); g(); } };
u(h);  // error

//# list of two kinds of Mutex
own m1: Mutex<() -> void throws never> = Mutex.new(() -> { print(1); });
own h = m1.clone();
own l = [own m1, Mutex.new(() -> |own ys| { archive(own ys); })];  // error

//# one-time closure through a channel
own c: Channel<() -> void throws never> = Channel.new();
own t = c.sender();
t.send(() -> |own xs| { archive(own xs); });  // error

//# method on anything
function f<T>(x: T) -> void { x.push(1); }  // error
f(xs);

//# case that is wider, for change
class A2 { mut p: int[] }
class B2 { p: int[] }
own a = A2 { p: [1] };
match (a) { borrow mut c: A2 | B2 => { c = B2 { p: [1] }; }, _ => {} }  // error
a.p.push(1);

//# case that is wider, to look
class A2 { mut p: int[] }
class B2 { p: int[] }
own a = A2 { p: [1] };
match (a) { borrow c: A2 | B2 => { print(c); } }
a.p.push(1);

//# function that is wider, for change
own f = () -> { print(1); };
match (f) { borrow mut c: once () -> void throws never => { c = () -> |own xs| { archive(own xs); }; }, _ => {} }  // error
f(); f();

//# type arguments left out of a pattern
own z = Zip { first: [() -> |own xs| { archive(own xs); }], second: [1], curr: 0 };
own Zip { first } = z;  // error

//# match on a full type, taken
own f: AnyFunction = () -> { print(1); };
match (f) { borrow g: () -> void throws never => { g(); archive(own xs); }, _ => {} }
print(xs);  // error

//# match on a full type, not taken
own f: AnyFunction = () -> |own xs| { archive(own xs); };
match (f) { borrow g: () -> void throws never => { g(); g(); }, _ => { archive(own ys); } }
print(ys);  // error

//# match on a full type, runs clean
own f: AnyFunction = () -> |own xs| { archive(own xs); };
match (f) { borrow g: () -> void throws never => { g(); g(); }, own g: once () -> void throws never => { g(); } }

//# match on a full type, parameters differ
own f: AnyFunction = (q: int) -> { print(q); };
match (f) { borrow g: (string) -> void throws never => { print(1); }, _ => {} }

//# match on a list of something else
function f(own u: unknown) -> void { match (u) { own a: string[] => { print(1); }, _ => { throw "a"; } } }
{ f([1]); archive(own xs); } catch_all (_) { _ => { print(1); } }
print(xs);  // error

//# match on a list, taken
function f(own u: unknown) -> void { match (u) { own a: string[] => { print(1); }, _ => { throw "a"; } } }
{ f(["b"]); archive(own xs); } catch_all (_) { _ => { print(1); } }
print(xs);  // error

//# defer fails under a borrow
function boom() -> int { throw "a"; }
own a = [1];
{ borrow b = a; defer { boom(); } } catch_all (_) { _ => { a.push(2); } }
print(a);

//# defer fails during an error
function boom() -> int { throw "a"; }
{ { borrow mut b = xs; defer { boom(); } throw "z"; } catch_all (_) { _ => { xs.push(1); boom(); } } } catch_all (_) { _ => { xs.push(2); } }
print(xs);

//# defer fails after a return
function boom() -> int { throw "a"; }
function f(own a: int[]) -> int[] { defer { boom(); } return a; }
{ own q = f([1]); print(q); } catch_all (_) { _ => { drop xs; } }
print(xs);  // error

//# defer fails after a break
function boom() -> int { throw "a"; }
{ while (true) { defer { boom(); } break; } } catch_all (_) { _ => { drop xs; } }
print(xs);  // error

//# waiting cleanup fails, then the next one
function boom() -> int { throw "a"; }
function f(a: int[]) -> int[] lends { a } { defer { boom(); } lend a }
{ print(f(xs), f(ys)); } catch_all (_) { _ => { xs.push(1); ys.push(1); } }
print(xs, ys);

//# index fails in a drop
class V { l: int[] implements baml.Drop { function drop(last self) -> void throws never { print(self.l[5]); } } }
{ borrow b = xs; own v = V { l: [1] }; } catch_all (_) { _ => { xs.push(1); drop ys; } }
print(ys);  // error

//# task fails, scope left by return
function f(own a: int[]) -> int[] { scope { spawn { throw "t"; }; return a; } }
{ own q = f([1]); print(q); } catch_all (_) { _ => { drop xs; } }
print(xs);  // error

//# task fails, scope left by break
{ while (true) { scope { spawn { throw "t"; }; break; } } } catch_all (_) { _ => { drop xs; } }
print(xs);  // error

//# task fails, scope left by continue
{ while (true) { scope { spawn { throw "t"; }; continue; } } } catch_all (_) { _ => { drop xs; } }
print(xs);  // error

//# task fails, scope left by lend
function f(a: int[]) -> int[] lends { a } { scope { spawn { throw "t"; }; if (true) { lend a } } lend a }
{ borrow b = f(xs); print(b); } catch_all (_) { _ => { xs.push(1); drop ys; } }
print(ys);  // error

//# the same, runs clean
function f(a: int[]) -> int[] lends { a } { scope { spawn { throw "t"; }; if (true) { lend a } } lend a }
{ borrow b = f(xs); print(b); } catch_all (_) { _ => { xs.push(1); } }
print(xs);

//# bad index is caught
{ print(xs[9]); } catch_all (_) { _ => { drop xs; } }
print(xs);  // error

//# second lock is caught
own q = Mutex.new(1);
{ borrow a = q.lock(); borrow b = q.lock(); } catch_all (_) { _ => { drop xs; } }
print(xs);  // error

//# refused call is caught
own f: SharedFunction = archive;
{ f(xs); } catch_all (_) { _ => { drop xs; } }
print(xs);  // error

//# strings are added
own s = "a" + "b";
s += "c";
if (s == "abc") { drop xs; }
print(xs);  // error

//# argument, then a later one fails
global M = Mutex.new(0);
class A { id: int
 implements baml.Drop { function drop(last self) -> void throws never { borrow mut m = M.lock(); m += 1; } } }
function use(own a: A, n: int) -> void { }
{ use(A { id: 1 }, [1][9]); } catch_all (_) { _ => { } }
own ran = 0;
{ borrow m = M.lock(); ran = m; }
if (ran == 1) { drop xs; }
print(xs);  // error

//# two arguments, then a later one fails
global M = Mutex.new(0);
class A { id: int
 implements baml.Drop { function drop(last self) -> void throws never { borrow mut m = M.lock(); m += 1; } } }
function use(own a: A, n: int) -> void { }
function use2(own a: A, own b: A, n: int) -> void { }
{ use2(A { id: 1 }, A { id: 2 }, [1][9]); } catch_all (_) { _ => { } }
own ran = 0;
{ borrow m = M.lock(); ran = m; }
if (ran == 2) { drop xs; }
print(xs);  // error

//# field, then a later one fails
global M = Mutex.new(0);
class A { id: int
 implements baml.Drop { function drop(last self) -> void throws never { borrow mut m = M.lock(); m += 1; } } }
function use(own a: A, n: int) -> void { }
class W { a: A n: int }
{ own w = W { a: A { id: 1 }, n: [1][9] }; } catch_all (_) { _ => { } }
own ran = 0;
{ borrow m = M.lock(); ran = m; }
if (ran == 1) { drop xs; }
print(xs);  // error

//# element, then a later one fails
global M = Mutex.new(0);
class A { id: int
 implements baml.Drop { function drop(last self) -> void throws never { borrow mut m = M.lock(); m += 1; } } }
function use(own a: A, n: int) -> void { }
{ own l = [A { id: 1 }, A { id: [1][9] }]; } catch_all (_) { _ => { } }
own ran = 0;
{ borrow m = M.lock(); ran = m; }
if (ran == 1) { drop xs; }
print(xs);  // error

//# argument, nothing fails
global M = Mutex.new(0);
class A { id: int
 implements baml.Drop { function drop(last self) -> void throws never { borrow mut m = M.lock(); m += 1; } } }
function use(own a: A, n: int) -> void { }
use(A { id: 1 }, 2);
own ran = 0;
{ borrow m = M.lock(); ran = m; }
if (ran == 1) { drop xs; }
print(xs);  // error

//# closure keeps it in a list
own f: AnyFunction = () -> |own xs| { own a = [xs]; };
match (f) { borrow g: () -> void throws never => { g(); g(); }, _ => {} }

//# closure keeps it in an object
class W { l: int[] }
own f: AnyFunction = () -> |own xs| { own a = W { l: xs }; };
match (f) { borrow g: () -> void throws never => { g(); g(); }, _ => {} }

//# closure hides it with its own
own f: AnyFunction = () -> |own xs| { own xs = [2]; own a = [xs]; };
match (f) { borrow g: () -> void throws never => { g(); g(); drop ys; }, _ => {} }
print(ys);  // error

//# closure hides it in a block only
own f: AnyFunction = () -> |own xs| { { own xs = [2]; print(xs); } own a = [xs]; };
match (f) { borrow g: () -> void throws never => { g(); g(); }, _ => { drop ys; } }
print(ys);  // error

//# closure gives it to an inner one
own f: AnyFunction = () -> |own xs| { own g = () -> |own xs| { print(xs); }; };
match (f) { borrow g: () -> void throws never => { g(); g(); }, _ => { drop ys; } }
print(ys);  // error

//# closure matches on it
own f: AnyFunction = () -> |own xs| { match (xs) { own a => { print(a); } } };
match (f) { borrow g: () -> void throws never => { g(); g(); }, _ => { drop ys; } }
print(ys);  // error

//# type arguments left out of a pattern, two fit
class H<T> { f: T }
own u: H<() -> void throws never> | H<once () -> void throws never> = H { f: () -> |own xs| { drop xs; } };
match (u) { own H { f } => { f(); f(); } }  // error

//# the same, called once
class H<T> { f: T }
own u: H<() -> void throws never> | H<once () -> void throws never> = H { f: () -> |own xs| { drop xs; } };
match (u) {
  own H<() -> void throws never> { f } => { f(); },
  own H<once () -> void throws never> { f } => { f(); }
}

//# element removed by a later argument
own k = [[1], [2]];
print(k[0], k.remove_at(0));

//# guard gives away what its arm owns
match (xs) { own a if archived(own a) => { print(a); }, own b => { print(b); } }  // error

//# guard replaces what its arm owns
match (xs) { own a if { a = [2]; coin() } => { print(a); }, own b => { print(b); } }  // error

//# guard looks at what its arm owns
match (xs) { own a if a.length() > 1 => { drop a; }, own b => { drop b; } }
print(ys);

//# closure gives it to a call inside a literal
own f = () -> |own xs| { wrapped([xs]); };
f();
f();  // error

//# closure gives it to a call inside an if
own f = () -> |own xs| { archive(if (coin()) { xs } else { [1] }); };
f();
f();  // error

//# closure only looks at it inside a literal
own f = () -> |own xs| { print(xs.length()); };
f();
f();

//# nothing is named
own _ = made_new();
own _ = xs;
print(xs);

//# a lent number is a loan
own z = Zip { first: [1], second: [2], curr: 0 };
borrow n = cur(mut z);
z.curr = 5; // error
print(n);

//# a lent number, copied
own z = Zip { first: [1], second: [2], curr: 0 };
own n = cur(mut z);
z.curr = 5;
print(n);

//# a lent number, its loan dropped
own z = Zip { first: [1], second: [2], curr: 0 };
borrow mut n = cur(mut z);
n = 3;
drop n;
z.curr = 5;

//# a lent number, only to look
function seen(a: Zip<int, int>) -> int lends { a } { lend a.curr }
own z = Zip { first: [1], second: [2], curr: 0 };
borrow mut n = seen(z); // error

//# a copied loan is over right away
own z = Zip { first: [1], second: [2], curr: 0 };
z.curr = cur(mut z) + 1;
if (cur(mut z) == 1) { z.curr = 2; }
print(z.curr);

//# a block's last expression keeps nothing of the block
own n = { own z = Zip { first: [1], second: [2], curr: 0 }; cur(mut z) + 1 };
print(n);

//# what may be nowhere isn't lent for change
class Opt { mut at: int? mut items: int[] }
function bump(mut n: int?) -> void { n = 9; }
class Holds { mut n: int? }
function of(mut o: Opt?) -> void {
  bump(mut o?.at); // error
  borrow mut h = Holds { n: mut o?.at }; // error
  drop h;
  borrow mut n = o?.at;
  n = 3;
  drop n;
  borrow items = o?.items;
  print(items);
}

//# a number in a result without a name
class Opt { mut at: int }
function whole(mut o: Opt) -> Opt lends mut { mut o } { lend o }
function look(o: Opt) -> Opt lends { o } { lend o }
function bump(mut n: int) -> void { n = 9; }
own o = Opt { at: 1 };
bump(mut whole(mut o).at);
whole(mut o).at = 3;
own n = look(o).at;
bump(mut look(o).at); // error
borrow mut m = whole(mut o).at; // error
