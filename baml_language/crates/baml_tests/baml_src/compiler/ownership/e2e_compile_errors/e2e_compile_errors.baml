// Compile-error ownership tests migrated from `ownership_e2e.rs`.

test "array filled requires baml.Clone" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            class Ticket {
                id: int,
            }
            function bad() -> void throws never {
                own t = Ticket { id: 1 };
                own _xs = baml.Array.filled(3, t);
            }
        ` },
        "does not implement",
    )
}

test "borrow mut rejects union widening" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            function bad() -> void throws never {
                own x: int = 1;
                borrow mut y: int | string = x;
                y = "oops";
            }
        ` },
        "exact type",
    )
}

test "borrow mut rejects shared to mut function widening" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            function bad() -> void throws never {
                own show: (int) -> void throws never = (n: int) -> { own _ = n; };
                borrow mut step: mut (int) -> void throws never = show;
                step(1);
            }
        ` },
        "exact type",
    )
}

test "match borrow mut rejects unknown arm widening" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            function bad() -> void throws never {
                own n: int = 1;
                match (borrow mut n) {
                    borrow mut u: unknown => { u = "oops"; }
                }
            }
        ` },
        "exact type",
    )
}

test "dynamic shared function call requires throws clause" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            function bad(f: reflect.SharedFunction) -> void throws never {
                f();
            }
        ` },
        "declared throws is `never`",
    )
}

test "dynamic shared function with throws never still requires InvalidArgumentError" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            function bad_never(f: reflect.SharedFunction<Throws = never>) -> void throws never {
                f();
            }
        ` },
        "InvalidArgumentError",
    )
}

test "pre-spread overwrite on Drop class is rejected" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            class Log {
                lines: int[],
                implements baml.Drop {
                    function drop(last self) -> void throws never {}
                }
            }
            function bad() -> void throws never {
                own log = Log { lines: [1] };
                own _c = Log { lines: [], ...log };
            }
        ` },
        "cannot be taken apart",
    )
}

test "global_spawn rejects non-Modifier argument" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            function bad() -> void throws never {
                global_spawn with 123 { own _ = "hi"; };
            }
        ` },
        "Modifier",
    )
}

test "map values iterator requires Clone on value type" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            class Ticket { id: int }
            function bad(m: map<string, Ticket>) -> void throws never {
                own _it = m.values();
            }
        ` },
        "has no member `values`",
    )
}

test "map entries iterator requires Clone on value type" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            class Ticket { id: int }
            function bad(m: map<string, Ticket>) -> void throws never {
                own _it = m.entries();
            }
        ` },
        "has no member `entries`",
    )
}

test "map keys iterator requires Clone on key type" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            class Ticket { id: int }
            function bad(m: map<Ticket, int>) -> void throws never {
                own _it = m.keys();
            }
        ` },
        "has no member `keys`",
    )
}

test "reflect Tuple instantiate requires own array argument" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            class Ticket { id: int }
            function bad(xs: unknown[]) -> (Ticket, int) throws reflect.errors.InvalidArgument {
                reflect.Tuple.instantiate<(Ticket, int)>(xs)
            }
        ` },
        "own",
    )
}

test "generic clone rejects tuple containing non-Clone class" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            class Ticket { id: int }
            function clone_generic<T extends baml.Clone>(x: T) -> T throws never {
                x.clone()
            }
            function bad() -> (Ticket, int) throws never {
                own p = (Ticket { id: 1 }, 2);
                clone_generic(p)
            }
        ` },
        "Clone",
    )
}

test "auto-derive Clone rejects class with tuple containing non-Clone class" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            class Ticket { id: int }
            class BadBox {
                p: (Ticket, int),
                implements baml.Clone {}
            }
        ` },
        "Clone",
    )
}

test "strict trust_me_bro rejects unsound generic element copy" {
    root.compiler.AssertHasMessage(
        {
            "main.baml": "//baml:trust_me_bro\nfunction bad_elem_copy<T>(arr: T[], idx: int) -> T throws never {\n    `\n        bb0: {\n            _0 = copy _1[_2];\n            return;\n        }\n    `\n}\n",
        },
        "copy",
    )
}

test "aliasing SlotRef mut param across reassignment is rejected" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            class Ticket {
                id: int,
            }
            function use_ticket(t: Ticket) -> int throws never {
                t.id
            }
            function bad(mut t: Ticket) -> int throws never {
                borrow r = t;
                t = Ticket { id: 2 };
                use_ticket(r)
            }
        ` },
        "is lent to",
    )
}

test "calling baml.internal.clone_handle from user code is rejected" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            function bad() -> int throws never {
                baml.internal.clone_handle(1)
            }
        ` },
        "",
    )
}

test "calling baml._has_pending_drops from user code is rejected" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            function bad() -> bool throws never {
                baml._has_pending_drops()
            }
        ` },
        "",
    )
}

test "mutating receiver while bound method borrows it is rejected" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            class Box {
                mut n: int,
                function peek(self) -> int throws never { self.n }
                function inc(mut self) -> int throws never { self.n += 1; self.n }
            }
            function bad_mutate_receiver_while_bound_borrows() -> int throws never {
                own b = Box { n: 1 };
                borrow f = b.peek;
                b.n = 2;
                f()
            }
        ` },
        "",
    )
}

test "mut bound method while receiver is borrowed is rejected" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            class Box {
                mut n: int,
                function inc(mut self) -> int throws never { self.n += 1; self.n }
            }
            function use_box(b: Box) -> int throws never { b.n }
            function bad_mut_bound_while_receiver_borrowed() -> int throws never {
                own b = Box { n: 1 };
                borrow r = b;
                borrow mut f = b.inc;
                own _ = f();
                use_box(r)
            }
        ` },
        "",
    )
}

test "virtual field store while interface receiver is borrowed is rejected" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            interface Counter {
                mut count: int,
            }
            function use_counter(c: Counter) -> int throws never { c.count }
            function bad_virtual_store_while_borrowed(mut c: Counter) -> int throws never {
                borrow r = c;
                c.count = 9;
                use_counter(r)
            }
        ` },
        "",
    )
}

test "calling once closure twice is rejected" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            class Ticket {
                id: int,
            }
            function consume(own t: Ticket) -> int throws never { t.id }
            function bad_call_once_twice() -> int throws never {
                own t = Ticket { id: 1 };
                own f = () -> int throws never |own t| { consume(own t) };
                own a = f();
                own b = f();
                a + b
            }
        ` },
        "",
    )
}

test "escaping non-escaping once parameter is rejected" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            function bad_escape_once(cb: once () -> void throws never) -> once () -> void throws never {
                return () -> |own cb| { cb(); };
            }
        ` },
        "",
    )
}

test "look closure calling captured mut closure is rejected" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            function bad_look_calls_mut_closure() -> int throws never {
                own n = 0;
                borrow mut step = () -> int throws never |mut n| {
                    n += 1;
                    n
                };
                borrow reader = () -> int throws never |step| {
                    step()
                };
                reader()
            }
        ` },
        "",
    )
}

test "match borrow mut arm without borrow mut scrutinee is rejected" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            class Box {
                mut n: int,
            }
            function bad(mut arr: Box[]) -> int throws never {
                match (arr[0]) {
                    borrow mut x: Box => {
                        x.n = 2;
                        x.n
                    },
                }
            }
        ` },
        "match scrutinee is only a look",
    )
}

test "spawn capturing re-borrowed value whose origin dies before scope ends is rejected" {
    root.compiler.AssertHasMessage(
        { "main.baml": `
            class Ticket {
                id: int,
            }
            function use_ticket(t: Ticket) -> int throws never { t.id }
            function bad() -> void throws never {
                own x = Ticket { id: 1 };
                borrow r = x;
                scope {
                    spawn { own _ = use_ticket(r); };
                    drop x;
                };
            }
        ` },
        "",
    )
}
