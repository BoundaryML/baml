//# start(own xs: int[], own ys: int[], own n: int, own list: Node, own shape: Circle | Square, own box: Box, own log: Log, own m: int[], own xss: int[][])
class Node { mut next: Node? mut l: int[]
  implements baml.Clone {}
  function child(mut self) -> Node? lends mut { mut self.next } { lend self.next } }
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
function print(a: unknown) -> void { }
function print2(a: unknown, b: unknown) -> void { }
function print3(a: unknown, b: unknown, c: unknown) -> void { }
function log(text: string) -> void { }
function coin() -> bool { true }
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

//# clone a list
own a = xs.clone();
a.push(1);
print(xs);

//# clone a class that says so
own a = list.clone();
a.l.push(1);
print(list);

//# clone a class that does not
own a = shape.clone();  // error

//# clone a list of a class that does not
own a = [Circle { r: [1] }];
own b = a.clone();  // error

//# clone something with a drop
own a = log.clone();  // error

//# clone a list of things with a drop
own a = [log];
own b = a.clone();  // error

//# filled-in clone over a field that cannot
class B { l: Log implements baml.Clone {} }  // error
print(1);

//# filled-in clone over a drop
class B { l: int[] implements baml.Clone {} implements baml.Drop { function drop(last self) -> void throws never { print(self.l); } } }  // error
print(1);

//# clone written by hand over a drop
class B { l: int[] implements baml.Clone { function clone(self) -> B { B { l: self.l.clone() } } } implements baml.Drop { function drop(last self) -> void throws never { print(self.l); } } }
own a = B { l: [1] };
own b = a.clone();
print(a, b);

//# generic without a bound
function twice<T>(x: T) -> T { x.clone() }  // error

//# generic with a bound
function twice<T extends baml.Clone>(x: T) -> T { x.clone() }

//# generic, checked while running
function twice<T>(x: T) -> int { match (x) { borrow c: baml.Clone => { own d = c.clone(); return 1; }, _ => { return 0; } } }
print(twice(xs), twice(log));

//# generic gives away twice
function f<T>(own x: T) -> int { own a = x; own b = x; 1 }  // error

//# lock handle, given away
own q = Mutex.new([1]);
own r = q;
print(q);  // error

//# lock handle, cloned
own q = Mutex.new([1]);
own r = q.clone();
print(q, r);

//# unknown
function f(x: unknown) -> int { own a = x.clone(); 1 }  // error

//# look at each case
match (shape) { borrow c: Circle => { print(c.r); }, borrow s: Square => { print(s.side); } }
print(shape);

//# change a case
match (shape) { borrow mut c: Circle => { c.r.push(1); }, _ => {} }
print(shape);

//# change the whole while a case is borrowed
match (shape) { borrow c: Circle => { shape = Square { side: [1] }; print(c.r); }, _ => {} }  // error

//# change the whole while a part is borrowed
match (shape) { borrow Circle { mut r } => { shape = Square { side: [1] }; r.push(1); }, _ => {} }  // error

//# change the whole after
match (shape) { borrow c: Circle => { print(c.r); }, _ => {} }
shape = Square { side: [1] };

//# change the whole where nothing is borrowed
match (shape) { _ => { shape = Square { side: [1] }; } }

//# own one case
match (shape) { own c: Circle => { archive([1]); print(c); }, _ => { print(1); } }

//# own one case, used after
match (shape) { own c: Circle => { print(c); }, _ => { print(1); } }
print(shape);  // error

//# own one case, used in another
match (shape) { own c: Circle => { print(c); }, _ => { print(shape); } }

//# own every case
match (shape) { own c: Circle => { print(c); }, own s: Square => { eat(own s); } }

//# own a case of a field
match (box.s) { own c: Circle => { print(c); }, _ => {} }  // error

//# own a case of a borrow
borrow b = shape;
match (b) { own c: Circle => { print(c); }, _ => {} }  // error

//# own the parts of a case
match (shape) { own Circle { r } => { archive(own r); }, _ => {} }

//# own a case somebody looks at
borrow b = shape;
match (shape) { own c: Circle => { print(c); }, _ => {} }  // error
print(b);

//# match on a lent value
match (view(mut box)) { borrow mut c: Circle => { c.r.push(1); }, _ => {} }
print(box);

//# match on a lent value, source used
match (view(mut box)) { borrow c: Circle => { box.s = Square { side: [] }; print(c); }, _ => {} }  // error

//# match on a lent value, another field used
match (view(mut box)) { borrow c: Circle => { box.o = null; print(c); }, _ => {} }

//# match on a new value
match (Circle { r: [1] }) { own c: Circle => { print(c); } }

//# frozen part of a case
match (shape) { borrow mut s: Square => { s.side.push(1); }, _ => {} }  // error

//# if with a pattern
if (borrow c: Circle = shape) { print(c.r); } else { shape = Circle { r: [] }; }

//# if with own, used after
if (own c: Circle = shape) { print(c); }
print(shape);  // error

//# optional set to null while borrowed
if (borrow c: Circle = box.o) { box.o = null; print(c); }  // error

//# optional set to null after
if (borrow c: Circle = box.o) { print(c); }
box.o = null;

//# optional taken out of a field
own o = box.o;  // error
box.o = null;

//# map from new values
own a = { "k": [1], "j": [2] };
a["k"].push(3);
a["new"] = [4];
print(a);

//# map: change while an entry is borrowed
own a = { "k": [1] };
borrow e = a["k"];
a["j"] = [2];  // error
print(e);

//# map of borrows, only looked at
borrow a = { "k": xs, "j": ys };
print(a["k"], xs);

//# map of borrows, for change
borrow mut a = { "k": xs };  // error

//# map: take an entry by naming it
own a = { "k": [1] };
own e = a["k"];  // error

//# give away, then break
while (coin()) { archive(own xs); break; }

//# give away, then break, used after
while (coin()) { archive(own xs); break; }
print(xs);  // error

//# give away, then continue
while (coin()) { archive(own xs); continue; }  // error

//# give away on a path that breaks
while (coin()) { if (coin()) { archive(own xs); break; } print(xs); }

//# give away on a path that goes on
while (coin()) { if (coin()) { archive(own xs); } print(xs); }  // error

//# break past a defer that uses it
while (coin()) { defer { print(xs); } archive(own xs); break; }  // error

//# break past a defer outside the loop
own t = [1];
defer { print(t); }
while (coin()) { archive(own t); break; }  // error

//# break under a borrow
while (coin()) { borrow mut a = xs; a.push(1); if (coin()) { break; } }
xs.push(1);

//# break out of a scope
while (coin()) { scope { spawn { print(xs); }; break; } }
xs.push(1);

//# break out of a scope, defer changes it
while (coin()) { scope { defer { xs.push(1); } spawn { print(xs); }; break; } }  // error

//# return early
function f(own a: int[], b: int) -> int { if (b > 1) { archive(own a); return 1; } a.length() }
print(f(own xs, 2));

//# return a value a defer needs
function f(own a: int[]) -> int[] { defer { print(a); } if (coin()) { return a; } return [1]; }  // error

//# return the value itself
function f(own a: int[]) -> int[] { if (coin()) { return a; } return [1]; }
own k = f(own xs);
k.push(1);

//# return a borrow
function f(a: int[]) -> int[] { if (coin()) { return a; } return [1]; }  // error

//# return from a loop over owned
function f(own a: int[][]) -> int[] { for (own x in a) { if (coin()) { return x; } } [1] }
print(f([[1], [2]]));

//# return from a match
function f(own s: Circle | Square) -> int[] { match (s) { own Circle { r } => { return r; }, _ => { return [1]; } } }
print(f(own shape));

//# return from a scope
function f(a: int[]) -> int { scope { spawn { print(a); }; if (coin()) { return 1; } } 2 }
print(f(xs));
xs.push(1);

//# lend early, give away otherwise
function f(own t: int[], a: int[]) -> int[] lends { a } { if (coin()) { archive(own t); lend a } lend t }
borrow k = f([1], xs);
print(k, xs);

//# break in a closure
while (coin()) { borrow f = () -> { break; }; f(); }  // error

//# break in a defer
while (coin()) { defer { break; } }  // error

//# take apart
own Circle { r } = Circle { r: [1] };
r.push(1);
archive(own r);

//# take apart, used after
own Node { l } = list;
print(list);  // error

//# take apart a borrow
borrow b = list;
own Node { l } = b;  // error

//# take apart something with a drop
own Log { l } = log;  // error

//# look at the parts of something with a drop
borrow Log { l } = log;
print(l);

//# chain that uses itself up
own t = Text { l: [] }.add(1).add(2);
print(t);

//# used up by its own method
own t = Text { l: [] };
own u = t.add(1);
print(t);  // error

//# walk by assigning
borrow p = list;
while (p.next != null) { p = p.next; }  // error

//# walk by assigning, for change
borrow mut p = list;
while (p.next != null) { p = p.next; }  // error

//# walk by recursion
function last_one(n: Node) -> int { if (n.next == null) { n.l.length() } else { match (n.next) { null => 0, borrow m: Node => last_one(m) } } }
print(last_one(list));

//# walk with for, source changed
for (borrow p = list; p != null; borrow p = p.next) { list.l.push(1); }  // error

//# walk with for, source cut off
for (borrow p = list; p != null; borrow p = p.next) { list.next = null; print(p); }  // error

//# walk with for, change through a look
for (borrow p = list; p != null; borrow p = p.next) { p.l.push(1); }  // error

//# walk with for, look at what is cut
for (borrow mut p = list; p != null; borrow mut p = p.next) { borrow q = p.next; p.next = null; print(q); }  // error

//# walk with for, source given away
for (borrow p = list; p != null; borrow p = p.next) { own k = list; }  // error

//# walk with for, onto something in the body
for (borrow p = list; coin(); borrow p = t) { own t = list.clone(); }  // error

//# walk with for, onto a second list
own b = list.clone();
for (borrow p = list; coin(); borrow p = b) { b.l.push(1); }  // error

//# walk with for, keep one past the end
borrow k = { for (borrow p = list; p != null; borrow p = p.next) { print(p); } p };  // error

//# take everything out through a view
borrow mut w = Writer { list: mut xs, at: 0 };
own a = w.list.take_all();
drop w;
xs.push(1);
a.push(2);
print(xs, a);

//# take everything out while borrowed
borrow b = xs;
own a = xs.take_all();  // error
print(b);

//# take everything out of a list of borrows
borrow z = [xs];
own a = z.take_all();  // error

//# write your own replace
function replace<T>(mut slot: T, own new: T) -> T { own old = slot; slot = new; old }  // error

//# two changes at once
if (borrow [mut a, mut b] = xss) { a.push(1); b.push(2); a.push(3); }
print(xss);

//# swap through two changes
if (borrow [mut a, mut b] = xss) { own t = a.take_all(); a.push(b.length()); b.push(t.length()); }

//# n changes, first and last
match (xss) { borrow [mut a, .., mut z] => { a.push(1); z.push(2); }, _ => { print(xss); } }

//# borrow the rest
match (xss) { borrow [a, ..rest] => { print(rest); }, _ => {} }  // error

//# borrow the rest of a list of numbers
if (borrow [a, ..rest] = xs) { print(rest); }  // error

//# the list while one is changed
if (borrow [mut a, mut b] = xss) { xss.push([1]); a.push(1); }  // error

//# the list while one is looked at
if (borrow [a, b] = xss) { print(xss, a); }

//# an element by index while one is changed
if (borrow [mut a, mut b] = xss) { drop a; print(xss[0]); }  // error

//# the list after
if (borrow [mut a, mut b] = xss) { a.push(1); }
xss.push([1]);

//# change through a look
borrow l = xss;
if (borrow [mut a, b] = l) { a.push(1); }  // error

//# positions of a list of borrows, for change
borrow l = [xs, ys];
if (borrow [mut a, b] = l) { a.push(1); }  // error

//# positions of a list of borrows
borrow l = [xs, ys];
if (borrow [a, b] = l) { print(a, b, xs); }

//# give one of them to a function that takes two
function both(mut p: int[], mut q: int[]) -> void { p.push(q.length()); q.push(1); }
if (borrow [mut a, mut b] = xss) { both(mut a, mut b); }

//# one to each task
if (borrow [mut a, mut b] = xss) { scope { spawn |mut a| { a.push(1); }; spawn |mut b| { b.push(2); }; } }
print(xss);

//# pop the first
match (xss) { own [first, ..rest] => { first.push(1); rest.push(own first); print(rest); }, _ => {} }

//# pop, list used after
match (xss) { own [first, ..rest] => { print(first); }, _ => {} }
print(xss);  // error

//# pop, list used where it did not match
match (xss) { own [first, ..rest] => { print(first); }, _ => { print(xss); } }

//# pop out of a borrow
borrow mut l = xss;
match (l) { own [first, ..rest] => { print(first); }, _ => {} }  // error

//# pop out of a list of borrows
borrow l = [xs, ys];
match (l) { own [a, b] => { print(a); }, _ => {} }  // error

//# keep one past the block
borrow k = { own t = [[1], [2]]; borrow [a, b] = t; a };  // error
print(k);

//# lend two positions
function ends(mut l: int[][]) -> int[] lends mut { mut l } { if (borrow [mut a, ..] = l) { lend a } lend l[0] }
borrow mut k = ends(mut xss);
k.push(1);

//# spread numbers
own a = [0, ...xs, 3];
xs.push(1);
print(a);

//# spread objects
own a = [...xss, [9]];
a[0].push(1);

//# spread objects, used after
own a = [...xss];
print(xss);  // error

//# spread a clone
own a = [...xss.clone()];
a[0].push(1);
print(xss);

//# spread out of a borrow
borrow l = xss;
own a = [...l];  // error

//# spread out of a field
own a = [...list.l];
print(list);

//# spread under borrow
borrow a = [...xss, xs];
print(a, xss, xs);

//# spread under borrow, source changed
borrow a = [...xss];
xss.push([1]);  // error
print(a);

//# spread under borrow mut
borrow mut a = [...xss];  // error

//# spread something twice
own a = [...xss, ...xss];  // error

//# spread a map
own m2 = { "a": [1], "b": [2] };
own a = { ...m2, "b": [3] };
a["b"].push(1);
print(a);

//# spread a map, used after
own m2 = { "a": [1] };
own a = { ...m2, "b": [3] };
print(m2);  // error

//# spread an object
own a = Node { ...list, next: null };
a.l.push(1);

//# spread an object, used after
own a = Node { ...list, next: null };
print(list);  // error

//# spread an object, only its numbers
own w = Writer { list: [1], at: 3 };
own a = Writer { ...w, list: [] };
w.list.push(1);
print(a, w);

//# spread something with a drop
own a = Log { ...log };  // error

//# spread something with a drop, nothing left
own a = Log { ...log, l: [] };
print(log);

//# take everything out of a map
own m2 = { "a": [1] };
own a = m2.take_all();
a["a"].push(1);
m2["b"] = [2];
print(a, m2);

//# assign writes into the list
borrow mut p = list;
p = Node { next: null, l: [7] };
drop p;
print(list);

//# drop: borrow a named value
borrow t = Tape { l: xs, n: 0 };  // error

//# drop: the same for change
borrow mut t = Tape { l: mut xs, n: 0 };  // error

//# drop: borrow an int for change
borrow mut t = Tape { l: [1], n: mut n };  // error

//# drop: an int that copies
borrow t = Tape { l: [1], n: n };
n += 1;
print(t);

//# drop: something lent by a function
borrow t = Tape { l: smallest(xs, ys), n: 0 };  // error

//# drop: something a function made and lent
borrow t = Tape { l: fresh(), n: 0 };  // error

//# drop: borrow inside a list inside
class T { mut l: int[][] implements baml.Drop { function drop(last self) -> void throws never { self.l = []; } } }
borrow t = T { l: [[1], xs] };  // error

//# drop: a closure that borrows
class T { f: () -> void throws never implements baml.Drop { function drop(last self) -> void throws never { print(1); } } }
borrow t = T { f: () -> { print(xs); } };  // error

//# drop: a named closure
class T { f: () -> void throws never implements baml.Drop { function drop(last self) -> void throws never { print(1); } } }
borrow f = () -> { print(xs); };
borrow t = T { f: f };  // error

//# drop: spread of a borrow
own t = made();
borrow u = Tape { ...t };  // error

//# drop: spread, only numbers left
own t = made();
borrow u = Tape { ...t, l: [1] };
print(t);

//# drop: one that only looks
class T { l: int[] implements baml.Drop { function drop(last self) -> void throws never { print(self.l); } } }
borrow t = T { l: xs };  // error

//# drop: in a generic function
class T<K> { mut l: K implements baml.Drop { function drop(last self) -> void throws never { print(self.l); } } }
function f<K>(x: K) -> void { borrow t = T { l: x }; }  // error

//# drop: lend one made of borrows
function f(a: int[]) -> Tape lends { a } { lend Tape { l: a, n: 0 } }  // error

//# drop: all parts new
borrow t = Tape { l: [1], n: 0 };
print(t);

//# drop: a part given to it
borrow t = Tape { l: own xs, n: 0 };
print(t);

//# drop: a view that owns one
borrow p = Pack { t: made(), v: xs };
print(p, xs);

//# drop: a view that borrows one
own t = made();
borrow p = Pack { t: t, v: xs };
print(p, t);

//# drop: cleanup through defer and lend
function f(mut a: int[]) -> Cursor2 lends mut { mut a } { borrow mut c = Cursor2 { l: mut a }; defer { c.l.push(0); } lend c }
class Cursor2 { mut l: int[] }
borrow mut c = f(mut xs);
c.l.push(5);
drop c;
print(xs);

//# drop: writes to a shared Mutex
class T { id: int log: Mutex<int[]> implements baml.Drop { function drop(last self) -> void throws never { borrow mut l = self.log.lock(); l.push(self.id); } } }
own log = Mutex.new([0]);
{ own a = T { id: 1, log: log.clone() };
borrow b = T { id: 2, log: log.clone() }; }
print(log.lock());

//# drop: built by name, from owned values
function instantiate(own fields: map<string, int[]>) -> Tape { Tape { l: (fields.delete("l") ?? []), n: 0 } }
own f = { "l": own xs };
own t = instantiate(own f);
print(t);

//# drop: built by name, from a map of borrows
function instantiate(own fields: map<string, int[]>) -> Tape { Tape { l: (fields.delete("l") ?? []), n: 0 } }
borrow f = { "l": xs };
own t = instantiate(own f);  // error

//# drop: built by name, map only looked at
function instantiate(fields: map<string, int[]>) -> Tape { Tape { l: fields["l"], n: 0 } }  // error

//# part of a new value leaves the block
borrow k = { borrow y = made(); y.l };  // error

//# part of a new value leaves by another name
borrow k = { borrow y = made(); borrow f = y.l; f };  // error

//# view of a new value leaves the block
borrow k = { borrow y = [1]; [y] };
print(k[0]);

//# the new value itself leaves the block
borrow k = { borrow y = made(); y };
print(k);

//# the borrowed part of a view leaves the block
borrow k = { borrow y = Cursor3 { l: xs }; y.l };
class Cursor3 { l: int[] }
print(k, xs);
