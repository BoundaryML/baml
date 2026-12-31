// Code that `reflect.Package.compile` compiles sees other packages, the standard
// library included, without their source. It can take their classes and interfaces
// apart, and use their template tags, like code in the same project.

function shapes() -> reflect.Package throws unknown {
    reflect.Package.compile({ "shapes.baml": `
        class Point { x: int, y: int }
        class Pair<A, B> { first: A, second: B }

        interface Named { name: string }
        class Dog {
            name: string,
            implements Named {}
        }

        interface Switch { on: bool }
        class Lamp {
            lit: bool,
            implements Switch { on as lit }
        }

        enum Color { Red, Green }

        //baml:tagged_string
        function joined(body: (sep: string) -> baml.TaggedString) -> string {
            let made = body("-");
            let out = made.parts[0] ?? "";
            for (let i = 0; i < made.values.length(); i += 1) {
                out += "[" + made.values[i].to_string() + "]" + (made.parts[i + 1] ?? "");
            }
            out
        }

        function plain(body: () -> baml.TaggedString) -> string { "" }
    ` })
}

function run_with_shapes(source: string) -> string throws unknown {
    let package =
        reflect.Package.compile({ "main.baml": source }, packages = { "shapes": shapes() });
    package.get_function<() -> string throws unknown>("root.main")()
}

function errors_with_shapes(source: string) -> string[] throws unknown {
    {
        run_with_shapes(source);
        []
    } catch (e) {
        let error: reflect.errors.CompilationError =>
            error.diagnostics.map((one) -> { one.message }),
    }
}

test "a class of another package can be taken apart" {
    assert.equal(
        run_with_shapes(`
            function name(value: shapes.Point | string) -> string {
                match (value) {
                    shapes.Point { x: 0, y } => "axis " + y.to_string(),
                    shapes.Point { x, y: let up } => (x + up).to_string(),
                    let text: string => text,
                }
            }
            function main() -> string {
                let shapes.Point { x, y } = shapes.Point { x: 1, y: 2 };
                [
                    (x + y).to_string(),
                    name(shapes.Point { x: 0, y: 7 }),
                    name(shapes.Point { x: 3, y: 4 }),
                    name("text"),
                ].join(", ")
            }
        `),
        "3, axis 7, 7, text",
    );
}

test "a generic class of another package can be taken apart" {
    assert.equal(
        run_with_shapes(`
            function main() -> string {
                let pair = shapes.Pair<int, string> { first: 1, second: "b" };
                let shapes.Pair<int, string> { first, second } = pair;
                let value: shapes.Pair<int, int> | shapes.Pair<string, int> =
                    shapes.Pair<string, int> { first: "a", second: 2 };
                let found = match (value) {
                    shapes.Pair<int, int> { first } => "int " + first.to_string(),
                    shapes.Pair<string, int> { first } => "string " + first,
                };
                (first + 1).to_string() + second + " " + found
            }
        `),
        "2b string a",
    );
}

test "an interface of another package can be taken apart" {
    assert.equal(
        run_with_shapes(`
            class Cat {
                label: string,
                implements shapes.Named { name as label }
            }
            function call(value: shapes.Named | int) -> string {
                match (value) {
                    shapes.Named { name } => name,
                    let n: int => n.to_string(),
                }
            }
            function main() -> string {
                call(shapes.Dog { name: "rex" }) + call(Cat { label: "tom" }) + call(1)
            }
        `),
        "rextom1",
    );
}

test "an interface field of another package is read from the class field linked to it" {
    assert.equal(
        run_with_shapes(`
            function state(lamp: shapes.Lamp) -> string {
                match (lamp) {
                    shapes.Switch { on: true } => "on",
                    shapes.Switch { on: false } => "off",
                }
            }
            function main() -> string {
                let lamp = shapes.Lamp { lit: true };
                let switch: shapes.Switch = lamp;
                state(lamp) + " " + state(shapes.Lamp { lit: false }) + " " + switch.on.to_string()
            }
        `),
        "on off true",
    );
    let found = errors_with_shapes(`
        class Fan {
            running: bool,
            implements shapes.Switch { on as running }
        }
        function main() -> string {
            let fan = Fan { on: true };
            let lamp = shapes.Lamp { on: true };
            ""
        }
    `).join(" ");
    assert.is_true(found.includes("use class field `running`"));
    assert.is_true(found.includes("use class field `lit`"));
}

test "a class of the standard library can be taken apart" {
    assert.equal(
        run_with_shapes(`
            function main() -> string {
                let list = [1];
                {
                    list.at(5);
                    let error: unknown = baml.panics.IndexOutOfBounds { index: 5, length: 1 };
                    match (error) {
                        baml.panics.IndexOutOfBounds { index, length } =>
                            index.to_string() + " of " + length.to_string(),
                        _ => "other",
                    }
                }
            }
        `),
        "5 of 1",
    );
}

test "patterns on classes of another package are checked" {
    assert.equal(
        errors_with_shapes(`
            function missing(value: shapes.Point) -> int {
                match (value) { shapes.Point { x: 0 } => 1 }
            }
            function main() -> string { "" }
        `).length(),
        1,
    );
    let found = errors_with_shapes(`
        function wrong(value: shapes.Point) -> int {
            let shapes.Point { z } = value;
            1
        }
        function color(value: shapes.Color) -> int {
            match (value) { shapes.Color { x } => 1, _ => 2 }
        }
        function main() -> string { "" }
    `);
    assert.is_true(found.join(" ").includes("`z`"));
}

test "a template can have a tag of another package" {
    assert.equal(
        run_with_shapes(`
            function main() -> string {
                let name = "x";
                let short = shapes.joined\`a \${name} b\${sep}\`;
                let long = shapes.joined\`\${for (let i in [1, 2])}\${i}\${sep}\${endfor}\`;
                short + " " + long
            }
        `),
        "a [x] b[-] [1][-][2][-]",
    );
    assert.equal(
        errors_with_shapes(`
            function main() -> string { shapes.plain\`a\` }
        `),
        [
            "`plain` is not a tagged-string function — only functions marked `//baml:tagged_string` can be used as a tagged-template tag",
        ],
    );
}

test "a prompt can be made in compiled code" {
    for (let tag in ["prompt", "ai.prompt"]) {
        assert.equal(
            run_with_shapes(`
                function main() -> string {
                    let client = ai.ContextClient {
                        name: "c",
                        provider: "openai",
                        default_role: "user",
                        allowed_roles: ["user"],
                    };
                    let ctx = ai.Context {
                        client: client,
                        tags: {},
                        _output_format: ai.internal.build_output_format(string.type()),
                    };
                    let name = "World";
                    let render = ${tag}\`\${role("system")}Help.\${role("user")}Hi \${name}!\`;
                    render(ctx).text()
                }
            `),
            "[system]\nHelp.\n\n[user]\nHi World!",
        );
    }
}
