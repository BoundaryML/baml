// Destructuring patterns and tagged templates in code compiled at run time,
// where every other package - the standard library included - is served from
// its exported interface and has no source.

function rpt_run(source: string, packages: map<string, reflect.Package> = {}) -> string {
    let compiled = reflect.Package.compile({ "main.baml": source }, packages = packages);
    compiled.get_function<() -> string>("root.main")()
}

function rpt_diagnostics(source: string, packages: map<string, reflect.Package> = {}) -> string[] {
    let _ = reflect.Package.compile({ "main.baml": source }, packages = packages) catch (e) {
        reflect.errors.CompilationError => {
            return e.diagnostics.map((d) -> { d.code + " " + d.message });
        },
    };
    []
}

function rpt_library() -> reflect.Package {
    reflect.Package.compile({ "lib.baml": `
        class Point { x: int, y: int }
        class Circle { center: Point, radius: int }
        class Box<T> { value: T }

        interface Named { name: string }
        class User {
            name: string
            implements Named {}
        }
        function user(name: string) -> Named throws never { User { name: name } }

        class Scope { greeting: string }

        function join(t: baml.TaggedString) -> string throws never {
            let out = t.parts[0];
            for (let i = 0; i < t.values.length(); i += 1) {
                out = out + "<" + t.values[i].to_string() + ">" + t.parts[i + 1];
            }
            out
        }

        //baml:tagged_string
        function plain(body: () -> baml.TaggedString) -> string {
            join(body())
        }

        //baml:tagged_string
        function scoped(body: (scope: Scope, shout: (s: string) -> string throws never) -> baml.TaggedString throws never) -> string throws never {
            join(body(Scope { greeting: "hey" }, (s: string) -> string { s + "!" }))
        }

        //baml:tagged_string
        inline function inlined(body: () -> baml.TaggedString) -> string {
            join(body())
        }

        function unmarked(body: () -> baml.TaggedString) -> string {
            join(body())
        }
    ` })
}

// ─── class patterns ───────────────────────────────────────────────────────────

test "a standard library class destructures" {
    assert.equal(
        rpt_run(`
            function main() -> string {
                match (baml.panics.IndexOutOfBounds { index: 3, length: 1 }) {
                    baml.panics.IndexOutOfBounds { index, length } => index.to_string() + "/" + length.to_string(),
                }
            }
        `),
        "3/1",
    )
}

test "a caught standard library panic destructures" {
    assert.equal(
        rpt_run(`
            function main() -> string {
                let xs = [1];
                let i = 3;
                let v = xs[i] catch (e) {
                    baml.panics.IndexOutOfBounds { index, length } => index * 10 + length,
                };
                v.to_string()
            }
        `),
        "31",
    )
}

test "a mounted package's class destructures, nested and refutable" {
    assert.equal(
        rpt_run(
            `
                function name(s: app.Circle | app.Point) -> string {
                    match (s) {
                        app.Circle { center: app.Point { x: 0, y }, radius } => "axis " + (y + radius).to_string(),
                        app.Circle { radius } => "circle " + radius.to_string(),
                        app.Point { y, x } => "point " + (x * 10 + y).to_string(),
                    }
                }
                function main() -> string {
                    name(app.Circle { center: app.Point { x: 0, y: 2 }, radius: 3 })
                        + ", " + name(app.Circle { center: app.Point { x: 1, y: 2 }, radius: 3 })
                        + ", " + name(app.Point { x: 4, y: 5 })
                }
            `,
            packages = { "app": rpt_library() },
        ),
        "axis 5, circle 3, point 45",
    )
}

test "a mounted package's class destructures in let and is" {
    assert.equal(
        rpt_run(
            `
                function main() -> string {
                    let app.Point { x, y } = app.Point { x: 1, y: 2 };
                    let p: app.Point | int = app.Point { x: x, y: y };
                    if (p is app.Point { x: 1 }) { "one" } else { "other" }
                }
            `,
            packages = { "app": rpt_library() },
        ),
        "one",
    )
}

test "a mounted package's generic class destructures at its arguments" {
    assert.equal(
        rpt_run(
            `
                function show(b: app.Box<int> | app.Box<string>) -> string {
                    match (b) {
                        app.Box<int> { value } => "int " + (value + 1).to_string(),
                        app.Box<string> { value } => "string " + value,
                    }
                }
                function main() -> string {
                    show(app.Box<int> { value: 1 }) + ", " + show(app.Box<string> { value: "s" })
                }
            `,
            packages = { "app": rpt_library() },
        ),
        "int 2, string s",
    )
}

test "a mounted package's interface destructures" {
    assert.equal(
        rpt_run(
            `
                function main() -> string {
                    match (app.user("ada")) {
                        app.Named { name } => name,
                    }
                }
            `,
            packages = { "app": rpt_library() },
        ),
        "ada",
    )
}

test "a mounted class pattern reports what a source one does" {
    let app = rpt_library();
    let unknown_field = rpt_diagnostics(
        `
            function main(p: app.Point) -> int { match (p) { app.Point { z } => 1 } }
        `,
        packages = { "app": app },
    );
    assert.equal(unknown_field.length(), 1);
    assert.is_true(unknown_field[0].starts_with("E0007"));

    let refutable = rpt_diagnostics(
        `
            function main(p: app.Point) -> int { match (p) { app.Point { x: 1 } => 1 } }
        `,
        packages = { "app": app },
    );
    assert.equal(refutable.length(), 1);
    assert.is_true(refutable[0].starts_with("E0062"));

    let missing = rpt_diagnostics(
        `
            function main(p: app.Point) -> int { match (p) { app.Missing { x } => 1, _ => 2 } }
        `,
        packages = { "app": app },
    );
    assert.is_true(missing[0].starts_with("E0002"));
}

// ─── tagged templates ─────────────────────────────────────────────────────────

test "the standard library prompt tag renders" {
    let source = `
        function render(n: string) -> string {
            let cc = ai.ContextClient { name: "c", provider: "openai", default_role: "user", allowed_roles: ["user"] };
            let ctx = ai.Context { client: cc, tags: {}, _output_format: ai.internal.build_output_format(string.type()) };
            let bare = prompt\`\${role("system")}Be brief.\${role("user")}Hi \${n}\`;
            let qualified = ai.prompt\`Hi \${n}\`;
            bare(ctx).text() + "|" + qualified(ctx).text()
        }
        function main() -> string { render("Ada") }
    `;
    assert.equal(
        rpt_run(source),
        "[system]\nBe brief.\n\n[user]\nHi Ada|Hi Ada",
    )
}

test "a mounted package's tag captures, scopes its parameters and runs blocks" {
    let source = `
        function main() -> string {
            let n = 7;
            let xs = [1, 2];
            app.plain\`a \${n} b\`
                + ", " + app.scoped\`\${scope.greeting} \${shout("x")}\`
                + ", " + app.plain\`\${for (let x in xs)}[\${x}]\${endfor}\`
        }
    `;
    assert.equal(
        rpt_run(source, packages = { "app": rpt_library() }),
        "a <7> b, <hey> <x!>, [<1>][<2>]",
    )
}

test "a mounted package's inline tag expands" {
    assert.equal(
        rpt_run(
            `function main() -> string { app.inlined\`v \${1}\` }`,
            packages = { "app": rpt_library() },
        ),
        "v <1>",
    )
}

test "a mounted function without the marker is still no tag" {
    let found = rpt_diagnostics(
        `function main() -> string { app.unmarked\`x\` }`,
        packages = { "app": rpt_library() },
    );
    assert.equal(found.length(), 1);
    assert.is_true(found[0].includes("is not a tagged-string function"));
}

// ─── only the packages passed in, and the standard library ────────────────────

// A class and a tag of this project, which compiled code is not handed.
class RptHostClass {
    x: int,
}

//baml:tagged_string
function rpt_host_tag(body: () -> baml.TaggedString) -> string {
    body().parts[0]
}

test "patterns and tags reach no package that was not passed in" {
    // The host has compiled the library, and even passes it, but as `app`.
    let packages = { "app": rpt_library() };
    assert.equal(rpt_host_tag`host`, "host");
    assert.equal(RptHostClass { x: 1 }.x, 1);

    for (
        let head in [
            "other.Point",
            "RptHostClass",
            "root.runtime_package_patterns_and_tags.RptHostClass",
        ]
    ) {
        let found = rpt_diagnostics(
            `function main(p: unknown) -> int { match (p) { ${head} { x } => 1, _ => 2 } }`,
            packages = packages,
        );
        assert.is_true(
            found.some((d) -> { d.starts_with("E0002") && d.includes(head) }),
        );
    }
    for (
        let tag in [
            "other.plain",
            "rpt_host_tag",
            "root.runtime_package_patterns_and_tags.rpt_host_tag",
        ]
    ) {
        let found = rpt_diagnostics(
            `function main() -> string { ${tag}\`x\` }`,
            packages = packages,
        );
        assert.is_true(found.length() > 0);
    }

    // With nothing passed in, `app` is not there either.
    assert.is_true(
        rpt_diagnostics(
            `function main(p: unknown) -> int { match (p) { app.Point { x } => 1, _ => 2 } }`,
        )
        .length()
            > 0,
    );
    assert.is_true(
        rpt_diagnostics(`function main() -> string { app.plain\`x\` }`).length() > 0,
    );
}
