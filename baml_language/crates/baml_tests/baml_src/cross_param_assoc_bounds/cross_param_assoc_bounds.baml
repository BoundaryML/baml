// End-to-end runtime and reflection tests for cross-parameter associated-type bounds.

interface Session {
    type Action;
    type State;
    function action(self) -> Self.Action throws never;
    function state(self) -> Self.State throws never;
}

interface Writer<A, S> {
    function write(self, state: S, action: A) -> string throws never;
}

interface Iter {
    type Item;
    function item(self) -> Self.Item throws never;
}

interface Reader {
    type Item;
    function read(self) -> Self.Item throws never;
}

interface Sink<T> {
    function accept(self, v: T) -> string throws never;
}

interface Driver {
    type Session extends Session;
    function session(self) -> Self.Session throws never;
}

// 1. Projection in generic interface arguments
function run<S extends Session, W extends Writer<S.Action, S.State>>(
    session: S,
    writer: W,
) -> string throws never {
    assert.equal(reflect.Type.of<S.Action>(), int.type());
    assert.equal(reflect.Type.of<S.State>(), bool.type());
    writer.write(session.state(), session.action())
}

// 2. Projection in associated-type equality pins
function zip_same<A extends Iter, B extends Iter<Item = A.Item>>(a: A, b: B) -> A.Item[]
    throws never
{
    assert.equal(reflect.Type.of<A.Item>(), reflect.Type.of<B.Item>());
    [a.item(), b.item()]
}

// 3. Chained projection through a bounded associated type
function drive<D extends Driver, W extends Writer<D.Session.Action, D.Session.State>>(
    driver: D,
    writer: W,
) -> string throws never {
    assert.equal(reflect.Type.of<D.Session.Action>(), int.type());
    assert.equal(reflect.Type.of<D.Session.State>(), bool.type());
    own s = driver.session();
    writer.write(s.state(), s.action())
}

// 4. Reverse parameter order
function run_rev<W extends Writer<S.Action, S.State>, S extends Session>(
    writer: W,
    session: S,
) -> string throws never {
    assert.equal(reflect.Type.of<S.Action>(), int.type());
    assert.equal(reflect.Type.of<S.State>(), bool.type());
    writer.write(session.state(), session.action())
}

// 5. Disambiguation when a parameter has multiple bounds declaring the same associated type
function pipe<S extends Iter & Reader, W extends Sink<(S as Iter).Item>>(src: S, dst: W) -> string
    throws never
{
    assert.equal(reflect.Type.of<(S as Iter).Item>(), int.type());
    assert.equal(reflect.Type.of<(S as Reader).Item>(), string.type());
    dst.accept(src.item())
}

// 6. Enclosing class scope -> method scope
class Harness<S extends Session> {
    session: S,

    function attach<W extends Writer<S.Action, S.State>>(self, w: W) -> string throws never {
        assert.equal(reflect.Type.of<S.Action>(), int.type());
        assert.equal(reflect.Type.of<S.State>(), bool.type());
        w.write(self.session.state(), self.session.action())
    }
}

// Concrete implementations
class MySession {
    act: int,
    st: bool,

    implements Session {
        type Action = int;
        type State = bool;
        function action(self) -> int throws never {
            self.act
        }
        function state(self) -> bool throws never {
            self.st
        }
    }
}

class MyWriter {
    tag: string,

    implements Writer<int, bool> {
        function write(self, state: bool, action: int) -> string throws never {
            `${self.tag}:${action}:${state}`
        }
    }
}

class MyDriver {
    sess: MySession,

    implements Driver {
        type Session = MySession;
        function session(self) -> MySession throws never {
            MySession { act: self.sess.act, st: self.sess.st }
        }
    }
}

class IntIterA {
    v: int,

    implements Iter {
        type Item = int;
        function item(self) -> int throws never {
            self.v
        }
    }
}

class IntIterB {
    v: int,

    implements Iter {
        type Item = int;
        function item(self) -> int throws never {
            self.v
        }
    }
}

class DualSource {
    n: int,
    s: string,

    implements Iter {
        type Item = int;
        function item(self) -> int throws never {
            self.n
        }
    }

    implements Reader {
        type Item = string;
        function read(self) -> string throws never {
            self.s
        }
    }
}

class IntSink {
    label: string,

    implements Sink<int> {
        function accept(self, v: int) -> string throws never {
            `${self.label}:${v}`
        }
    }
}

test "run with projection in generic interface args (inferred and explicit)" {
    own s = MySession { act: 5, st: true };
    own w = MyWriter { tag: "run" };
    assert.equal(run(s, w), "run:5:true");
    assert.equal(run<MySession, MyWriter>(s, w), "run:5:true");
}

test "zip_same with projection in associated type pin (inferred and explicit)" {
    own a = IntIterA { v: 10 };
    own b = IntIterB { v: 20 };
    assert.equal(zip_same(a, b), [10, 20]);
    assert.equal(zip_same<IntIterA, IntIterB>(a, b), [10, 20]);
}

test "drive with chained projection through bounded associated type (inferred and explicit)" {
    own d = MyDriver {
        sess: MySession { act: 9, st: false },
    };
    own w = MyWriter { tag: "drv" };
    assert.equal(drive(d, w), "drv:9:false");
    assert.equal(drive<MyDriver, MyWriter>(d, w), "drv:9:false");
}

test "run_rev with reverse parameter order (inferred and explicit)" {
    own s = MySession { act: 3, st: true };
    own w = MyWriter { tag: "rev" };
    assert.equal(run_rev(w, s), "rev:3:true");
    assert.equal(run_rev<MyWriter, MySession>(w, s), "rev:3:true");
}

test "pipe with qualified disambiguation (inferred and explicit)" {
    own dual = DualSource { n: 77, s: "hello" };
    own sink = IntSink { label: "sink" };
    assert.equal(pipe(dual, sink), "sink:77");
    assert.equal(pipe<DualSource, IntSink>(dual, sink), "sink:77");
}

test "enclosing class scope to method scope (inferred and explicit)" {
    own h = Harness {
        session: MySession { act: 8, st: true },
    };
    own w = MyWriter { tag: "har" };
    assert.equal(h.attach(w), "har:8:true");
    assert.equal(h.attach<MyWriter>(w), "har:8:true");
}
