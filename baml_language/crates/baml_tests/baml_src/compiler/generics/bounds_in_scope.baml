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

test "a requires binding may use a class whose bound is another requires target" {
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface Ranked { function rank(self) -> int throws never; }
        interface Container { type Item; }
        class Sorted<T extends Ranked> { v: T, implements Container { type Item = T; } }
        interface Sortable requires Ranked, Container<Item = (Sorted<Self> as Container).Item> {}
    ` });
    assert.equal(diags.length(), 0);
}

test "a requires target that asks for itself is an error" {
    let diags = root.compiler.CompileDiagnostics({ "main.baml": `
        interface Ranked<T> {}
        interface Container { type Item; }
        class Sorted<T extends Ranked<T>> { v: T, implements Container { type Item = T; } }
        interface Sortable requires Ranked<(Sorted<Self> as Container).Item> {}
    ` });
    assert.equal(diags.length(), 1);
    assert.is_true(
        diags[0].message.includes("interface `Sortable` cannot require `Ranked` as it is written here"),
    );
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

function DescribeTagged(picture: TaggedPicture<int>) -> string {
    client: "openai/gpt-4o-mini"
    prompt: `Describe ${picture}`
}

test "a class with a bounded parameter is media when it implements Media" {
    let spec = DescribeTagged@spec(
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
