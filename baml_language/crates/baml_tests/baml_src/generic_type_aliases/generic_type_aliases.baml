// End-to-end runtime and reflection tests for generic type aliases.

class Response {
    id: int,
}

class Event {
    kind: string,
}

type Message<T> = Response | T;

function ty_of<T>() -> reflect.Type throws never {
    reflect.Type.of<Message<T>>()
}

function describe_message(m: Message<Event>) -> string throws never {
    match (m) {
        borrow r: Response => `response:${r.id}`,
        borrow e: Event => `event:${e.kind}`,
    }
}

type ComparableList<T extends baml.ops.Compare> = T[];

interface SimpleIter {
    type Item;
    function next(self) -> Self.Item? throws never;
}

class IntIter {
    value: int,

    implements SimpleIter {
        type Item = int;
        function next(self) -> int? throws never {
            self.value
        }
    }
}

type ElementPair<I extends SimpleIter> = (I.Item, I.Item);

// Class-mediated recursion: alias expands in 1 step; cycle goes through nominal `Add`.
class Lit<T> {
    value: T,
}

class Add<T> {
    left: Expr<T>,
    right: Expr<T>,
}

type Expr<T> = Lit<T> | Add<T>;

function eval_expr(e: Expr<int>) -> int throws never {
    match (e) {
        borrow lit: Lit<int> => lit.value,
        borrow add: Add<int> => eval_expr(add.left) + eval_expr(add.right),
    }
}

test "generic type alias has transparent identity via reflection" {
    assert.equal(
        reflect.Type.of<Message<Event>>(),
        reflect.Type.of<Response | Event>(),
    );
    assert.equal(ty_of<Event>(), reflect.Type.of<Response | Event>());
    assert.equal(ty_of<int>(), reflect.Type.of<Response | int>());
}

test "bounded generic type alias preserves transparent identity and value interchange" {
    assert.equal(
        reflect.Type.of<ComparableList<int>>(),
        reflect.Type.of<int[]>(),
    );
    own xs: ComparableList<int> = [3, 1, 2];
    own plain: int[] = xs;
    own ys: ComparableList<int> = plain;
    assert.equal(ys.length(), 3);
    assert.equal(ys[0], 3);
}

test "generic type alias with associated type projection" {
    own p: ElementPair<IntIter> = (1, 2);
    assert.equal(p.0, 1);
    assert.equal(p.1, 2);
    assert.equal(
        reflect.Type.of<ElementPair<IntIter>>(),
        reflect.Type.of<(int, int)>(),
    );
}

test "generic union alias json round-trip and direct matching without wrappers" {
    own r: Message<Event> = Response { id: 42 };
    own e: Message<Event> = Event { kind: "click" };
    assert.equal(describe_message(r), "response:42");
    assert.equal(describe_message(e), "event:click");

    own raw_r = baml.json.stringify(r);
    own raw_e = baml.json.stringify(e);
    own decoded_r = baml.json.decode<Message<Event>>(raw_r);
    own decoded_e = baml.json.decode<Message<Event>>(raw_e);
    assert.equal(describe_message(decoded_r), "response:42");
    assert.equal(describe_message(decoded_e), "event:click");
}

test "class-mediated recursive generic type alias" {
    own tree: Expr<int> = Add {
        left: Lit { value: 10 },
        right: Add {
            left: Lit { value: 20 },
            right: Lit { value: 12 },
        },
    };
    assert.equal(eval_expr(tree), 42);
    assert.equal(
        reflect.Type.of<Expr<int>>(),
        reflect.Type.of<Lit<int> | Add<int>>(),
    );
}

test "mounted package generic type alias re-exports and forwarding" {
    own dep = reflect.Package.compile({ "dep.baml": `
        class Box<T> {
            value: T,

            function new(own value: T) -> Box<T> throws never {
                Box { value: value }
            }
        }

        interface Writer<A, S> {
            function write(self, action: A, state: S) -> string throws never;
        }

        interface Iterator {
            type Item;
            function next(self) -> Self.Item? throws never;
        }
    ` });
    assert.equal(dep.diagnostics().length(), 0);

    own consumer = reflect.Package.compile(
        { "main.baml": `
            type Box<T> = dep.Box<T>;
            type MyWriter<A, S> = dep.Writer<A, S>;
            type Iter = dep.Iterator;

            class LogWriter {
                prefix: string,

                implements MyWriter<int, bool> {
                    function write(self, action: int, state: bool) -> string throws never {
                        \`\${self.prefix}:\${action}:\${state}\`
                    }
                }
            }

            class OneIter {
                v: int,

                implements dep.Iterator {
                    type Item = int;
                    function next(self) -> int? throws never {
                        self.v
                    }
                }
            }

            function write_with<W extends MyWriter<int, bool>>(w: W, a: int, s: bool) -> string throws never {
                w.write(a, s)
            }

            function run_all() -> string throws never {
                own b1 = Box<int>.new(1);
                own b2 = Box.new(2);
                own b3 = Box<int> { value: 3 };
                own b4 = Box { value: 4 };

                assert.equal(reflect.Type.of<Box<int>>(), reflect.Type.of<dep.Box<int>>());
                assert.equal(reflect.Type.of<MyWriter<int, bool>>(), reflect.Type.of<dep.Writer<int, bool>>());
                assert.equal(reflect.Type.of<Iter<Item = int>>(), reflect.Type.of<dep.Iterator<Item = int>>());

                own w = LogWriter { prefix: "log" };
                own out = write_with(w, 7, true);
                own it: Iter<Item = int> = OneIter { v: 9 };
                own first = it.next();
                own first_n = match (first) {
                    borrow n: int => n,
                    null => 0,
                };
                \`\${b1.value},\${b2.value},\${b3.value},\${b4.value}|\${out}|\${first_n}\`
            }
        ` },
        packages = { "dep": dep },
    );
    assert.equal(consumer.diagnostics().length(), 0);
    own run_all = consumer.get_function<() -> string>("root.run_all");
    assert.equal(run_all(), "1,2,3,4|log:7:true|9");
}

class LocalBox<T> {
    value: T,

    function new(own value: T) -> LocalBox<T> throws never {
        LocalBox { value: value }
    }
}

interface LocalWriter<A, S> {
    function write(self, action: A, state: S) -> string throws never;
}

type BoxAlias<T> = LocalBox<T>;

type WriterAlias<A, S> = LocalWriter<A, S>;

type IterAlias = SimpleIter;

class LocalLogWriter {
    prefix: string,

    implements WriterAlias<int, bool> {
        function write(self, action: int, state: bool) -> string throws never {
            `${self.prefix}:${action}:${state}`
        }
    }
}

function write_via_alias<W extends WriterAlias<int, bool>>(w: W, a: int, s: bool) -> string
    throws never
{
    w.write(a, s)
}

test "same-package class and interface generic alias forwarding" {
    own b1 = BoxAlias<int>.new(1);
    own b2 = BoxAlias.new(2);
    own b3 = BoxAlias<int> { value: 3 };
    own b4 = BoxAlias { value: 4 };
    assert.equal(b1.value + b2.value + b3.value + b4.value, 10);
    assert.equal(
        reflect.Type.of<BoxAlias<int>>(),
        reflect.Type.of<LocalBox<int>>(),
    );
    assert.equal(
        reflect.Type.of<WriterAlias<int, bool>>(),
        reflect.Type.of<LocalWriter<int, bool>>(),
    );
    assert.equal(
        reflect.Type.of<IterAlias<Item = int>>(),
        reflect.Type.of<SimpleIter<Item = int>>(),
    );

    own w = LocalLogWriter { prefix: "local" };
    assert.equal(write_via_alias(w, 7, true), "local:7:true");

    own it: IterAlias<Item = int> = IntIter { value: 99 };
    own got = match (it.next()) {
        borrow n: int => n,
        null => 0,
    };
    assert.equal(got, 99);
}
