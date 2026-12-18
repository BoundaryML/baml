// Whether a type that mentions a type parameter implements an interface
// depends on the bounds in scope: `Box<T>` is a `Scored` only where `T` is.

interface Scored {
    function score(self) -> int throws never;
}

interface Ranked requires Scored {}

interface Wraps {
    type Inner extends Scored;
    function inner(self) -> Self.Inner throws never;
}

class ScoreBox<T> {
    v: T,
}

implement<T extends Scored> Scored for ScoreBox<T> {
    function score(self) -> int throws never { self.v.score() + 1 }
}

class Points {
    n: int,
    implements Scored { function score(self) -> int throws never { self.n } }
    implements Ranked {}
    implements Wraps {
        type Inner = Points;
        function inner(self) -> Points throws never { self }
    }
}

function score_of<S extends Scored>(s: S) -> int throws never {
    s.score()
}

function score_nested<T extends Scored>(x: ScoreBox<ScoreBox<T>>) -> int throws never {
    score_of(x)
}

function as_scored<T extends Ranked>(x: ScoreBox<T>) -> Scored throws never {
    x
}

function score_inner<T extends Wraps>(x: T) -> int throws never {
    score_of(ScoreBox<T.Inner> { v: x.inner() })
}

test "a bound in scope proves a block's bound at any depth" {
    let nested = ScoreBox<ScoreBox<Points>> { v: ScoreBox<Points> { v: Points { n: 4 } } };
    assert.equal(score_nested(nested), 6);
}

test "a bound in scope proves what its interface requires" {
    assert.equal(as_scored(ScoreBox<Points> { v: Points { n: 4 } }).score(), 5);
}

test "an associated type's declared bound proves a block's bound" {
    assert.equal(score_inner(Points { n: 4 }), 5);
}

test "a block's bound that no bound in scope proves is an error" {
    for (
        let declaration in [
            "function f<T>(x: Box<T>) -> Show throws never { x }",
            "function f<T>(x: Box<Box<T>>) -> Show throws never { x }",
            "function f<T>(x: Box<T>) -> Show | int throws never { x }",
            "function f<T>(x: Box<T>) -> int throws never { needs_show(x) }",
            "function f<T>(x: Box<Box<T>>) -> int throws never { needs_show(x) }",
            "function f<T extends Other>(x: Box<T>) -> int throws never { x.show() }",
            "function f<T>(x: Box<Box<T>>) -> int throws never { x.show() }",
            "function f<T>(x: NeedsShow<Box<T>>) -> int throws never { 1 }",
            "function f<T extends Holds>(x: Box<T.Held>) -> int throws never { needs_show(x) }",
            "class Own<T> { b: Box<T>, function s(self) -> Show throws never { self.b } }",
            "class Own<T> { v: T, implements HoldsShow { type Held = Box<T>; } }",
            "class Own<T> { v: T, implements HoldsShow { type Held = Box<Box<T>>; } }",
            "implement<T> Loud for Box<T> {}",
            "implement<T> Loud for Box<Box<T>> {}",
        ]
    ) {
        let diags = root.compiler.CompileDiagnostics({ "main.baml": `
            interface Show { function show(self) -> int throws never; }
            interface Other {}
            interface Loud requires Show {}
            interface Holds { type Held; }
            interface HoldsShow { type Held extends Show; }
            class Box<T> { v: T }
            class NeedsShow<T extends Show> { v: T }
            implement<T extends Show> Show for Box<T> {
                function show(self) -> int throws never { self.v.show() }
            }
            function needs_show<S extends Show>(s: S) -> int throws never { s.show() }
            ${declaration}
        ` });
        assert.equal(diags.length(), 1);
    }
}

test "a block's bound on an associated type needs that type to be known" {
    let sources = (bound: string) -> string {
        `
            interface Source { type Item; }
            interface Sums {}
            class Reader<S> { s: S }
            implement<S extends Source<Item = int>> Sums for Reader<S> {}
            function f<S extends ${bound}>(x: Reader<S>) -> Sums throws never { x }
        `
    };
    assert.equal(
        root.compiler.CompileDiagnostics({ "main.baml": sources("Source<Item = int>") }).length(),
        0,
    );
    assert.equal(root.compiler.CompileDiagnostics({ "main.baml": sources("Source") }).length(), 1);
}

test "a block for every type with a built-in interface overlaps one for int" {
    let source = `
        interface I {}
        implement<T extends baml.ToString> I for T {}
        implement I for int {}
    `;
    assert.equal(root.compiler.CompileDiagnostics({ "main.baml": source }).length(), 1);
    root.compiler.AssertHasMessage({ "main.baml": source }, "overlapping interface implementations");
}

test "a block for a type that can implement nothing gets one error" {
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
        enum Side { Left, Right }
        interface Show {}
        interface Loud requires Show {}
        implement Loud for Side.Left {}
    ` });
    assert.equal(diags.length(), 1);
}

interface PictureTag {}

implement PictureTag for int {}

class TaggedPicture<T extends PictureTag> {
    tag: T?,
    _url: string?,
    _bytes: uint8array?,
    _base64: string?,
    _mime_type: string?,
    _name: string?,
    implements baml.media.Media {}
}

function DescribeTagged_spec(picture: TaggedPicture<int>) -> ai.FunctionSpec<string> {
    ai.FunctionSpec<string> {
        spec_name: "DescribeTagged",
        target_function: DescribeTagged,
        args: { "picture": picture },
        default_client: openai.ResponsesClient.new(model = "gpt-4o-mini"),
        toolbox: ai.tools.Toolbox.new([]),
        prompt_template: root.spec_support.prompt_template`
        ${role("user")}
        Describe ${picture}
    `,
    }
}

function DescribeTagged(picture: TaggedPicture<int>, client: ai.Client? = null, on_event: ((ai.events.Event) -> void)? = null) -> string {
    DescribeTagged_spec(picture = picture).call(client = client, on_event = on_event)
}

test "a class with a bounded parameter is media when it implements Media" {
    let spec = DescribeTagged_spec(
        TaggedPicture<int> {
            tag: null,
            _url: null,
            _bytes: "hi".to_utf8(),
            _base64: null,
            _mime_type: "image/png",
            _name: null,
        },
    );
    let request = openai.ChatClient.new(api_key = "k").render(ai.ModelTurnInput {
        prompt: spec.prompt_template,
        journal: ai.Journal { log: [] },
        toolbox: spec.tools(),
        output_type: spec.output_type(),
    });
    assert.is_true((request.body ?? "").includes("data:image/png;base64,aGk="));
}

function error_codes(declarations: string) -> string[] {
    root.compiler
        .CompileDiagnostics({ "main.baml": declarations })
        .map((diag) -> string { diag.code })
}

test "an operator on a type needs the bounds of its block to hold" {
    let errors = (signature: string, body: string) -> string[] {
        error_codes(`
            class Box<T> { v: T }
            implement<T extends baml.ops.Negate<Output = T>> baml.ops.Negate for Box<T> {
                type Output = Box<T>;
                function neg(self) -> Box<T> throws never { Box { v: -self.v } }
            }
            implement<T extends baml.ops.Compare> baml.ops.Compare for Box<T> {
                function cmp(self, other: Box<T>) -> baml.ops.Ordering throws never {
                    self.v.cmp(other.v)
                }
            }
            function ordered<C extends baml.ops.Compare>(a: C) -> int throws never { 1 }
            function f<${signature}>(x: Box<T>) -> unknown throws never { ${body} }
        `)
    };
    assert.equal(errors("T extends baml.ops.Negate<Output = T>", "-x"), []);
    assert.equal(errors("T", "-x"), ["E0004"]);
    assert.equal(errors("T extends baml.ops.Compare", "ordered((x, 1))"), []);
    assert.equal(errors("T", "ordered((x, 1))"), ["E0001"]);
}

interface HasSigned {
    type Inner extends baml.ops.Negate<Output = Self.Inner>;
    function inner(self) -> Self.Inner throws never;
}

implement HasSigned for int {
    type Inner = int;
    function inner(self) -> int throws never { self }
}

class Signed<T> {
    v: T
}

implement<T extends baml.ops.Negate<Output = T>> baml.ops.Negate for Signed<T> {
    type Output = Signed<T>;
    function neg(self) -> Signed<T> throws never { Signed { v: -self.v } }
}

function negate_inner<W extends HasSigned>(w: W) -> W.Inner throws never {
    let signed = Signed<W.Inner> { v: w.inner() };
    (-signed).v
}

test "a block's bound may be met by an associated type's bound that mentions Self" {
    assert.equal(negate_inner(4), -4);
}

test "a tuple compares only if its members do" {
    // `a < b` is refused for each of these types of `a` and `b` as well. Two
    // values of type `Compare` can hold an `int` and a `string`.
    for (let member in ["baml.ops.Compare", "1 | 2", "int | string"]) {
        let signature = `function f(a: ${member}, b: ${member}) -> bool throws never`;
        assert.equal(error_codes(`${signature} { (a, 1) < (b, 1) }`), ["E0004"]);
        assert.equal(error_codes(`${signature} { a < b }`), ["E0004"]);
    }
    let a: (1, string) = (1, "x");
    let b: (1, string) = (1, "y");
    assert.is_true(a < b);
}

test "the types in a block's header meet the bounds of what they are given to" {
    let errors = (declaration: string) -> string[] {
        error_codes(`
            interface Made { function make() -> Self throws never }
            implement Made for int { function make() -> int throws never { 7 } }
            interface Conv<T extends Made> {
                function conv(self) -> T throws never { T.make() }
            }
            class Holder<T extends Made> { v: T }
            interface Marked {}
            ${declaration}
        `)
    };
    for (
        let declaration in [
            "implement Conv<int> for int {}",
            "implement<U extends Made> Conv<U> for U[] {}",
            "interface More<T extends Made> requires Conv<T> {}",
            "implement<U extends Made> Marked for Holder<U> {}",
        ]
    ) {
        assert.equal(errors(declaration), []);
    }
    for (
        let declaration in [
            "implement Conv<string> for int {}",
            "implement Conv<3> for int {}",
            "class W { implements Conv<string> {} }",
            "implement<U> Conv<U> for U[] {}",
            "implement<U> Marked for Holder<U> {}",
        ]
    ) {
        assert.equal(errors(declaration), ["E0001"]);
    }
    // The bound that cannot be read is the only mistake.
    assert.equal(errors("implement<U extends Missing> Marked for Holder<U> {}"), ["E0002"]);
}

test "an associated type's bound may mention the type that binds it" {
    let errors = (block: string) -> string[] {
        error_codes(`
            interface Takes<T> {}
            class TakesInt {}
            implement Takes<int> for TakesInt {}
            interface Holds { type Held extends Takes<Self>; }
            ${block}
        `)
    };
    assert.equal(errors("implement Holds for int { type Held = TakesInt; }"), []);
    assert.equal(errors("implement Holds for string { type Held = TakesInt; }"), ["E0001"]);
}

test "an interface's bound on Self has to hold when the interface is a type" {
    // A value of this type can come from a class built at run time, which no
    // block was checked for.
    assert.equal(
        error_codes(`
            interface Takes<T> { function take(self) -> int throws never; }
            class Bogus {}
            interface Uses<B extends Takes<Self>> {
                function use_it(self, b: B) -> int throws never { b.take() }
            }
            function f(x: Uses<Bogus>) -> int throws never { 1 }
        `),
        ["E0001"],
    );
}

interface Takes<T> {}

interface Pairs<T extends Takes<Self.Out>> {
    type Out;
    function out(self) -> Self.Out throws never;
}

class TakesInt {}

implement Takes<int> for TakesInt {}

implement Pairs<TakesInt> for string {
    type Out = int;
    function out(self) -> int throws never { self.length() }
}

function out_of<P extends Pairs<TakesInt>>(p: P) -> P.Out throws never {
    p.out()
}

function add_made<O, T extends baml.ops.Add<O>>(a: T, b: O) -> T.Output throws never {
    a + b
}

test "a bound takes the bounds of its interface as met" {
    // Whatever implements `Pairs<TakesInt>` or `Add<O>` met them in its block.
    assert.equal(out_of("abc"), 3);
    assert.equal(add_made(1, 2), 3);
    assert.equal(
        error_codes(`
            interface Takes<T> {}
            class TakesInt {}
            implement Takes<int> for TakesInt {}
            interface Pairs<T extends Takes<Self.Out>> { type Out; }
            implement Pairs<TakesInt> for int { type Out = string; }
        `),
        ["E0001"],
    );
}

test "a bound answers for what it requires with its own associated types" {
    // `CSelf<Item = int>` requires `P<Item = Self.Item>`, which for a type
    // under that bound is `P<Item = int>`. The standard library's `Iterator`
    // and `Iterable` have this shape.
    let package = reflect.Package.compile(
        {
            "main.baml": `
                interface P { type Item; function get(self) -> Self.Item throws never; }
                interface CSelf requires P<Item = Self.Item> { type Item; }
                interface COther requires P<Item = Self.Y> { type Y; }
                class Leaf { n: int }
                implement P for Leaf { type Item = int; function get(self) -> int throws never { self.n } }
                implement CSelf for Leaf { type Item = int; }
                implement COther for Leaf { type Y = int; }
                class Box<T> { v: T }
                implement<T extends P<Item = int>> P for Box<T> {
                    type Item = int;
                    function get(self) -> int throws never { self.v.get() + 100 }
                }
                function need<T extends P<Item = int>>(x: T) -> int throws never { x.get() }
                function f<T extends CSelf<Item = int>>(b: Box<T>, t: T) -> int throws never { b.get() + need(t) }
                function g<T extends COther<Y = int>>(b: Box<T>, t: T) -> int throws never { b.get() + need(t) }
                function main() -> int throws never {
                    f(Box { v: Leaf { n: 1 } }, Leaf { n: 2 }) + g(Box { v: Leaf { n: 3 } }, Leaf { n: 4 })
                }
            `,
        },
    );
    let main = package.get_function<() -> int>("root.main");
    assert.equal(main(), 210);

    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface P { type Item; function get(self) -> Self.Item throws never; }
        interface CSelf requires P<Item = Self.Item> { type Item; }
        function need<T extends P<Item = int>>(x: T) -> int throws never { x.get() }
        function other<T extends CSelf<Item = string>>(t: T) -> int throws never { need(t) }
        function unstated<T extends CSelf>(t: T) -> int throws never { need(t) }
    ` });
    assert.equal(diags.map((diag) -> string { diag.code }), ["E0001", "E0001"]);
}

test "a loop over a bounded associated type yields what the bound says" {
    let package = reflect.Package.compile(
        {
            "main.baml": `
                interface Source {
                    type Items extends baml.iter.Iterable<Item = int, Error = never>;
                    function items(self) -> Self.Items throws never;
                }
                implement Source for int {
                    type Items = int[];
                    function items(self) -> int[] throws never { [self, self + 1] }
                }
                function total<S extends Source>(source: S) -> int throws never {
                    let sum = 0;
                    for (let item in source.items()) { sum += item; }
                    sum
                }
                function main() -> int throws never { total(3) }
            `,
        },
    );
    let main = package.get_function<() -> int>("root.main");
    assert.equal(main(), 7);

    // The body is checked against the element type, and a member with no
    // bound is still not something to loop over.
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface Source {
            type Items extends baml.iter.Iterable<Item = int, Error = never>;
            type Other;
            function items(self) -> Self.Items throws never;
            function other(self) -> Self.Other throws never;
        }
        function wrong<S extends Source>(source: S) -> null throws never {
            for (let item in source.items()) { let text: string = item; }
        }
        function unbounded<S extends Source>(source: S) -> null throws never {
            for (let item in source.other()) {}
        }
    ` });
    assert.equal(diags.length(), 2);
}

test "an associated type that a bound fixes meets a bound as that type" {
    let package = reflect.Package.compile(
        {
            "main.baml": `
                interface Marker { function mark(self) -> string throws never; }
                implement Marker for int { function mark(self) -> string throws never { "int" } }
                interface Source { type Item; function item(self) -> Self.Item throws never; }
                class Ints { n: int }
                implement Source for Ints { type Item = int; function item(self) -> int throws never { self.n } }
                function marked<U extends Marker>(value: U) -> string throws never { value.mark() }
                function read<T extends Source<Item = int>>(source: T) -> string throws never {
                    marked<T.Item>(source.item())
                }
                function main() -> string throws never { read(Ints { n: 1 }) }
            `,
        },
    );
    let main = package.get_function<() -> string>("root.main");
    assert.equal(main(), "int");

    // Left open by the bound, it meets none.
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface Marker {}
        implement Marker for int {}
        interface Source { type Item; }
        function marked<U extends Marker>(value: U) -> int throws never { 1 }
        function read<T extends Source>(value: T.Item) -> int throws never { marked<T.Item>(value) }
    ` });
    assert.equal(diags.map((diag) -> string { diag.code }), ["E0001"]);
}

test "a block's bound may read an associated type that a bound in scope fixes" {
    let errors = (bounds: string) -> string[] {
        error_codes(`
            interface Source { type Item; }
            interface Has<U> {}
            class Box<T> { value: T }
            implement<T extends Source & Has<T.Item>> baml.ops.Add<Box<T>> for Box<T> {
                type Output = Box<T>;
                function add(self, rhs: Box<T>) -> Box<T> throws never { self }
            }
            function f<S extends ${bounds}>(a: Box<S>, b: Box<S>) -> Box<S> throws never { a + b }
        `)
    };
    assert.equal(errors("Source<Item = int> & Has<int>"), []);
    assert.equal(errors("Source<Item = string> & Has<int>"), ["E0004"]);
    // Left open, `S.Item` is not known to be `int`.
    assert.equal(errors("Source & Has<int>"), ["E0004"]);
}

test "a header's bound may read what a block for one of its parameters binds" {
    let errors = (out: string) -> string[] {
        error_codes(`
            interface Takes<T> {}
            class TakesInt { n: int }
            implement Takes<int> for TakesInt {}
            interface Pairs<U extends Takes<Self.Out>> { type Out; }
            implement<T> Pairs<TakesInt> for T { type Out = ${out}; }
        `)
    };
    assert.equal(errors("int"), []);
    assert.equal(errors("string"), ["E0001"]);
}

test "what a bound requires is read with the associated types the bounds in scope fix" {
    let errors = (item: string) -> string[] {
        error_codes(`
            interface Source { type Item; }
            interface Has<U> {}
            interface Child<A extends Source> requires Has<A.Item> {}
            class Box<A, T> { value: T }
            implement<A extends Source, T extends Has<A.Item>> baml.ops.Add<Box<A, T>> for Box<A, T> {
                type Output = Box<A, T>;
                function add(self, rhs: Box<A, T>) -> Box<A, T> throws never { self }
            }
            function f<U extends Source<Item = int>, S extends ${item}>(
                a: Box<U, S>, b: Box<U, S>
            ) -> Box<U, S> throws never { a + b }
        `)
    };
    assert.equal(errors("Child<U>"), []);
    assert.equal(errors("Has<int>"), []);
    assert.equal(errors("Has<string>"), ["E0004"]);
}

test "an interface as a type argument meets no bound of a class" {
    let errors = (argument: string) -> string[] {
        error_codes(`
            class Ordered<T extends baml.ops.Compare> { v: T }
            function f(x: Ordered<${argument}>) -> int throws never { 1 }
        `)
    };
    assert.equal(errors("int"), []);
    assert.equal(errors("baml.ops.Compare"), ["E0001"]);
}
