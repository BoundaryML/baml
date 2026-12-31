//! Macros in code that is compiled while the program runs. The code has macros of
//! its own, and uses those of this package.

global LOG: string[] = [];

function note(name: string) -> void {
    LOG.push(name);
}

class Entry {
    name: string,
    size: int,
}

/// Only macros use this.
function _shout(text: string) -> string {
    `${text}!`
}

macro function logged(f: ast.Function) -> ast.Item[] {
    own label = _shout(f.name.to_string());
    own body = f.body;
    [
        f.with_body(quote {
            note($label);
            $body
        }),
    ]
}

macro function entry(f: ast.Function, size: int = 2) -> ast.Item[] {
    own name = f.name.to_string();
    own returns = ast.Type.of(quote {
        own _: Entry = null;
    });
    own body = quote {
        own size = $size;
        Entry { name: $name, size }
    };
    [f, ast.Function.new(`${name}_entry`, [], returns, body)]
}

/// Runs `main` of a package with this source, which has this package as `host`.
function run(source: string, packages: map<string, reflect.Package> = {}) -> string throws unknown {
    own package = reflect.Package.compile({ "main.baml": source }, packages = {
        "host": reflect.Package.current(),
        ...packages,
    });
    own main = package.get_function<() -> string throws unknown>("root.main");
    main()
}

/// The errors of the source: the code each is at, and its message.
function errors(source: string) -> string[] throws unknown {
    {
        run(source);
        []
    } catch (e) {
        own error: reflect.errors.CompilationError => error.diagnostics.map((one) -> {
            own span = one.span;
            own at = if (span == null) {
                ""
            } else {
                source.slice(span.start, span.end)
            };
            `${at}: ${one.message}`
        }),
    }
}

test "code with its own macros" {
    own source = `
        macro function between(f: ast.Function, before: string, after: string) -> ast.Item[] {
            own body = f.body;
            [f.with_body(quote { $before + $body + $after })]
        }

        macro function twice(f: ast.Function) -> ast.Item[] {
            own body = f.body;
            [f.with_body(quote { own one = $body; one + one })]
        }

        macro function renames(f: ast.Function) -> ast.Item[] {
            [f.with_body(f.body.map((n) -> {
                if (n.is_call("old")) { n.with_callee("new") } else { n }
            }))]
        }

        function new(text: string) -> string { "new " + text }

        #[renames]
        #[between("<", ">")]
        #[twice]
        function main() -> string {
            own one = old(old("a"));
            one
        }
    `;
    assert.equal(run(source), "<new new a><new new a>");
}

test "what a macro makes can have a macro on it" {
    own source = `
        macro function also_as(f: ast.Function, name: string) -> ast.Item[] {
            [f, f.with_name(name)]
        }

        macro function names_itself(f: ast.Function) -> ast.Item[] {
            own name = f.name.to_string();
            own body = f.body;
            [f.with_body(quote { $name + ":" + $body })]
        }

        #[also_as("second")]
        #[names_itself]
        function first() -> string { "f" }

        function main() -> string { first() + " " + second() }
    `;
    assert.equal(run(source), "first:f second:f");
}

test "macros of a package that the code is given" {
    own source = `
        // What the quotes of the host name is something else here.
        class Entry { other: bool }

        function note(name: string) -> void { baml.sys.panic(name); }

        #[host.logged]
        #[host.entry(size = 3)]
        function add(size: int, note: int) -> int { size + note }

        #[host.inner.traced]
        function sub(a: int, mark: int) -> int { a - mark }

        function main() -> string {
            own made = add_entry();
            \`\${add(1, 2)} \${sub(9, 4)} \${made.name} \${made.size}\`
        }
    `;
    assert.equal(run(source), "3 5 add 3");
    assert.is_true(LOG.includes("add!") && LOG.includes("mark 1"));
}

test "macros of a package that was compiled the same way" {
    own middle = reflect.Package.compile(
        { "main.baml": `
            function star(text: string) -> string { "*" + text + "*" }

            macro function starred(f: ast.Function) -> ast.Item[] {
                own body = f.body;
                [f.with_body(quote { base.note("star"); star($body) })]
            }

            #[base.logged]
            #[starred]
            function own() -> string { "own" }
        ` },
        packages = { "base": reflect.Package.current() },
    );
    own source = `
        #[middle.starred]
        function main() -> string { middle.own() }
    `;
    assert.equal(run(source, packages = { "middle": middle }), "**own**");
    assert.equal(
        LOG.filter((name) -> { name == "star" || name == "own!" }),
        ["star", "star", "own!"],
    );
}

test "errors are where the macro is used" {
    own own = `
        macro function no(f: ast.Function) -> ast.Item[] { throw "no" }

        #[no]
        function a() -> int { 1 }

        #[host.missing]
        function c() -> int { 1 }

        #[host.entry("big")]
        function d() -> int { 1 }

        #[host.entry(]
        function e() -> int { 1 }

        function main() -> string { "" }
    `;
    assert.equal(errors(own), [
        "#[no]: `no` failed: no",
        "#[host.missing]: there is no macro `host.missing`",
        "#[host.entry(\"big\")]: `host.entry` failed: defaulted parameter `size` must be passed by name; mismatched types: expected `int`, found `\"big\"`",
        "#[host.entry(]: this macro has a syntax error: expected ')', found ']'",
        "#[host.entry(]: this macro has a syntax error: expected expression, found ']'",
    ]);
}

test "an error in the code of a macro is where the macro is used" {
    own own = `
        macro function broken(f: ast.Function) -> ast.Item[] {
            [f.with_body(quote { missing() })]
        }

        #[broken]
        function b() -> int { 1 }
    `;
    assert.equal(errors(own), [
        "#[broken]: unresolved name: `missing` in the code that this macro made",
    ]);
}

test "macros keep nothing for the next ones" {
    own source = `
        global SEEN: string[] = [];
        macro function counts(f: ast.Function) -> ast.Item[] {
            SEEN.push("x");
            own seen = SEEN.length();
            own body = f.body;
            [f.with_body(quote { $body + $seen.to_string() })]
        }
        #[counts]
        #[counts]
        function main() -> string { "" }
    `;
    assert.equal(run(source), "11");
}

test "a compiled package gives its macros, but not as functions" {
    // It can have any name, also that of a parameter of the program that runs macros.
    own item = reflect.Package.compile({ "main.baml": `
        macro function same(f: ast.Function) -> ast.Item[] { [f] }
        #[same]
        function one() -> int { 1 }
    ` });
    assert.equal(item.functions().keys().collect(), ["root.one"]);
    own source = `
        #[item.same]
        function main() -> string { "ok" }
    `;
    assert.equal(run(source, packages = { "item": item }), "ok");
}

test "a macro that fails in an odd way stops only itself" {
    own found = errors(`
        class Odd {
            n: int,
            implements baml.ToString {
                function to_string(self) -> string throws never { baml.sys.panic("no text") }
            }
        }
        macro function odd(f: ast.Function) -> ast.Item[] { throw Odd { n: 1 } }
        macro function cancels(f: ast.Function) -> ast.Item[] {
            own task = spawn { baml.sys.sleep(baml.time.Duration.from_seconds(5)); 1 };
            task.cancel();
            own _ = await task;
            [f]
        }
        macro function same(f: ast.Function) -> ast.Item[] { [f] }
        #[same]
        function a() -> int { 1 }
        #[odd]
        function b() -> int { 1 }
        #[cancels]
        function c() -> int { 1 }
    `);
    assert.equal(found.length(), 2);
}

test "many are compiled at once" {
    own source = (n: int) -> string throws never { `
        macro function plus(f: ast.Function, n: int) -> ast.Item[] {
            own body = f.body;
            [f.with_body(quote { $n + $body })]
        }
        #[plus(${n})]
        function add() -> int { 1 }
        function main() -> string { add().to_string() }
    ` };
    own first = spawn { run(source(1)) };
    own second = spawn { run(source(2)) };
    assert.equal(await first, "2");
    assert.equal(await second, "3");
}
