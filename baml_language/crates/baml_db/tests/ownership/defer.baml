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

//# own value
function f() -> int[] lends { } { own t = [1]; lend t }
borrow x = f();
print(x);

//# own value, mut
function f() -> int[] lends mut { } { own t = [1]; defer { log("bye"); print(t); } lend t }
borrow mut x = f();
x.push(2);
log("use");

//# own param
function f(own c: Car) -> Car lends { } { lend c }
borrow x = f(Car { name: "a" });
print(x);

//# one or the other
function f(a: int[]) -> int[] lends { a } { if (a.length() > 9) { lend a } else { own t = [1]; lend t } }
borrow x = f(xs);
print(x);

//# cannot keep it
function f() -> int[] lends { } { own t = [1]; lend t }
own x = f();  // error

//# order
function f() -> int[] lends { } { defer { log("a"); } own t = [1]; defer { log("b"); } lend t }
borrow x = f();
log("use");
drop x;
log("after");

//# block end
function f() -> int[] lends { } { own t = [1]; defer { log("bye"); } lend t }
{ borrow x = f(); log("use"); }
log("after");

//# unnamed
function f() -> int[] lends { } { own t = [1]; defer { log("bye"); } lend t }
print(f());
log("after");

//# unnamed, passed on
function f() -> int[] lends { } { own t = [1]; defer { log("bye"); } lend t }
borrow y = smallest(f(), ys);  // error
log("use");
print(y);

//# passed through
function f() -> int[] lends { } { own t = [1]; defer { log("in"); } lend t }
function g() -> int[] lends { } { defer { log("out"); } borrow x = f(); lend x }
borrow y = g();
log("use");
print(y);

//# open
function open(mut f: Foo) -> Car[] lends mut { mut f } { f.items.push(Car { name: "door" }); defer { log("shut"); f.items.remove_at(0); } lend f.items }
borrow mut c = open(mut foo);
log("use");
c.remove_at(0);
drop c;
print(foo);

//# open, peek
function open(mut f: Foo) -> Car[] lends mut { mut f } { f.items.push(Car { name: "door" }); defer { log("shut"); f.items.remove_at(0); } lend f.items }
borrow mut c = open(mut foo);
print(foo.name);  // error
print(c);

//# defer not in clause
function f(mut f: Foo) -> Car[] lends { f.items } { defer { f.items = []; } lend f.items }  // error
borrow x = f(mut foo);
borrow y = foo.items;
drop x;
print(y);

//# defer reads, not in clause
function f(a: int[], b: int[]) -> int[] lends { a } { defer { print(b); } lend a }  // error
borrow x = f(xs, ys);
drop ys;
print(x);

//# defer through a name
function f(a: int[], b: int[]) -> int[] lends { a } { borrow q = b; defer { print(q); } lend a }  // error
borrow x = f(xs, ys);
drop ys;
print(x);

//# other lend still held
function open(mut f: Foo) -> Car[] lends mut { mut f } { f.items.push(Car { name: "door" }); defer { log("shut"); f.items.remove_at(0); } lend f.items }
function g(mut f: Foo, a: int[]) -> int[] lends { a } { borrow mut c = open(mut f); lend a }  // error
borrow x = g(mut foo, xs);
print(foo);
print(x);

//# other lend dropped
function open(mut f: Foo) -> Car[] lends mut { mut f } { f.items.push(Car { name: "door" }); defer { log("shut"); f.items.remove_at(0); } lend f.items }
function g(mut f: Foo, a: int[]) -> int[] lends { a } { borrow mut c = open(mut f); drop c; lend a }
borrow x = g(mut foo, xs);
print(foo);
print(x);

//# defer after give
defer { print(xs); }
archive(own xs);  // error

//# defer under a borrow
borrow x = xs;
defer { xs.push(1); }  // error

//# borrow after a defer
defer { xs.push(1); }
borrow x = xs;
print(x);

//# block value then defer
borrow x = { defer { foo.items = []; } borrow y = foo.items; y };  // error
print(x);

//# defer gives own value away
function f() -> int[] lends { } { own t = [1]; defer { archive(own t); } lend t }
borrow x = f();
print(x);

//# defer, two gives
function f() -> int[] lends { } { own t = [1]; defer { print(t); } defer { archive(own t); } lend t }  // error
borrow x = f();

//# lend in a defer
function f(a: int[]) -> int[] lends { a } { defer { lend a } lend a }  // error

//# spawn in a defer
scope { defer { spawn { print(xs); }; } }  // error

//# lock
function f(m: Mutex<Foo>) -> Foo lends mut { m } { lend m.lock() }
own q = Mutex.new(Foo { items: [], name: "a" });
borrow mut g = f(q);
borrow mut c = g.items;
c.push(Car { name: "k" });

//# lock piece
function f(m: Mutex<Foo>) -> Car[] lends mut { m } { borrow mut g = m.lock(); lend g.items }
own q = Mutex.new(Foo { items: [], name: "a" });
borrow mut c = f(q);
c.push(Car { name: "k" });
drop c;
borrow mut d = f(q);
d.push(Car { name: "k" });

//# view over own part
function f(a: int[]) -> Zip<int, int> lends { a } { own t = [1]; borrow z = Zip { first: a, second: t, curr: 0 }; lend z }
borrow z = f(xs);
print(z);

//# view over a lock
function f(m: Mutex<int[]>) -> Cursor lends mut { m } { borrow mut g = m.lock(); borrow mut c = Cursor { items: mut g, at: 0 }; lend c }
own q = Mutex.new([1]);
borrow mut c = f(q);
c.step();
drop c;
borrow d = q.lock();
print(d);

//# loaned in a loop
function f() -> int[] lends { } { own t = [1]; defer { log("bye"); } lend t }
for (borrow i in f()) { log("use"); }
log("after");

//# loop variable
function f(a: Car[], b: Car[]) -> Car lends { b } { for (borrow x in a) { lend x } lend b[0] }  // error
borrow y = f(cars, foo.items);
cars.push(Car { name: "z" });
print(y);

//# early lend in a loop
function f(a: Car[]) -> Car lends { a } { defer { log("bye"); } for (borrow x in a) { defer { log("step"); } lend x } lend a[0] }
borrow y = f(cars);
log("use");
print(y);

//# defer moved early
own t = [1];
{ defer { print(t); } }
archive(own t);
