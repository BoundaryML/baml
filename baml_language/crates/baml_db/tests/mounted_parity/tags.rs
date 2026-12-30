//! Tagged templates, `@` tags, trace hooks and static method values of a
//! package served from its interface.

use std::path::Path;

use baml_base::SourceFile;
use baml_compiler2_hir_ty::{
    package_interface::export_interface, throw_facts::export_file_throw_facts,
};
use baml_db::{ProjectDatabase, testing::TestDbExt};

use super::{ROOT, accepts, assert_same, compile, shapes};

/// Each item of one consumer is refused alike in every shape, with one error
/// that has the item's code and says its words; an item with no code has no
/// error. One consumer holds them all
/// because a shape costs a whole database.
#[track_caller]
fn refuses(library: &str, cases: &[(&str, &str, &str)]) {
    let items: Vec<&str> = cases.iter().map(|(item, ..)| *item).collect();
    let consumer = items.join("\n");
    let report = assert_same(library, &consumer).source;
    let wanted = cases.iter().filter(|(_, code, _)| !code.is_empty()).count();
    assert_eq!(report.errors.len(), wanted, "{:#?}", report.diagnostics);
    let start = |index: usize| -> usize { items[..index].iter().map(|item| item.len() + 1).sum() };
    for (index, (item, code, words)) in cases.iter().enumerate() {
        let span = start(index)..start(index + 1);
        let said: Vec<&String> = report
            .diagnostics
            .iter()
            .filter(|text| text.starts_with("Error"))
            .filter(|text| {
                let at = text
                    .rsplit("Some(")
                    .next()
                    .and_then(|at| at.split("..").next());
                at.and_then(|at| at.parse().ok())
                    .is_some_and(|at: usize| span.contains(&at))
            })
            .collect();
        if code.is_empty() {
            assert!(said.is_empty(), "{said:#?}\n{item}");
            continue;
        }
        assert!(
            matches!(said[..], [text] if text.contains(&format!("[{code}]")) && text.contains(words)),
            "wanted one {code} saying {words:?}, got {said:#?}\n{item}"
        );
    }
}

const TAGS: &str = r#"
//baml:tagged_string
function plain(body: () -> baml.TaggedString throws never) -> int throws never { body(); 1 }
//baml:tagged_string
function greet(body: (name: string, times: int) -> baml.TaggedString) -> string {
    let t = body("P", 2);
    match (t.values[0]) { let s: string => s, _ => "?" }
}
//baml:tagged_string
function closed(body: (name: string) -> baml.TaggedString throws never) -> string throws never {
    body("P").parts[0]
}
class Ctx { user: string function shout(self) -> string throws never { self.user + "!" } }
//baml:tagged_string
function render(body: (ctx: Ctx) -> baml.TaggedString throws never) -> (string) -> string throws never throws never {
    let t = body(Ctx { user: "u" });
    (suffix: string) -> string throws never { t.parts[0] + suffix }
}
//baml:tagged_string
function wrong_type(body: int) -> string { "x" }
//baml:tagged_string
function wrong_name(render: (int) -> baml.TaggedString) -> string { "x" }
//baml:tagged_string
function wrong_return(body: () -> string) -> string { "x" }
function unmarked(body: () -> baml.TaggedString) -> string { "x" }
"#;

#[test]
fn a_tagged_template_uses_a_tag_of_another_package() {
    accepts(
        TAGS,
        r#"
function none() -> int throws never { app.plain`hi` }
function param() -> string { app.greet`${name}` }
function both(x: int) -> string { app.greet`${name} ${times + x} end` }
function declared() -> string throws never { app.closed`a ${name}` }
function method() -> string throws never { app.render`${ctx.shout()} ${ctx.user}`("s") }
function blocks(xs: int[]) -> string {
    app.greet`${for (let x in xs)}${x} ${name}${endfor}${if (xs.length() > 1)}many${endif}`
}
function captured() -> string {
    let prefix = "p";
    app.greet`${prefix} ${[1, 2].map((n: int) -> string throws never { prefix + name })}`
}
function nested() -> string { app.greet`${app.closed`in ${name}`} ${times}` }
"#,
    );
    // The template has the tag's own return type. A name the tag supplies is
    // typed, and visible only in the template.
    let first = "the first parameter of tagged-string function";
    refuses(
        TAGS,
        &[
            (
                "function a() -> string { app.plain`hi` }",
                "E0001",
                "mismatched types",
            ),
            (
                "function b() -> string { app.greet`${nme}` }",
                "E0003",
                "nme",
            ),
            (
                "function c() -> string { app.greet`${times.length()}` }",
                "E0007",
                "length",
            ),
            (
                "function d() -> string { app.greet`${name}`; name }",
                "E0003",
                "name",
            ),
            (
                "function e() -> string { app.wrong_type`hi` }",
                "E0001",
                first,
            ),
            (
                "function g() -> string { app.wrong_name`hi` }",
                "E0001",
                first,
            ),
            (
                "function h() -> string { app.wrong_return`hi` }",
                "E0001",
                first,
            ),
            (
                "function i() -> string { app.unmarked`hi` }",
                "E0001",
                "is not a tagged-string function",
            ),
        ],
    );
}

#[test]
fn a_tag_leaves_the_parameters_after_its_body_to_their_defaults() {
    let library = r#"
class E { m: string }
//baml:tagged_string
function count(body: (name: string) -> baml.TaggedString throws never, n: int = 3) -> string throws never {
    body("P").parts[0]
}
//baml:tagged_string
function call(body: (name: string) -> baml.TaggedString throws never, cb: (() -> int)? = null) -> string throws never {
    body("P").parts[0]
}
//baml:tagged_string
function many(body: () -> baml.TaggedString, cb: (() -> int)? = null, n: int = 3, s: string = "s") -> int {
    body(); n
}
//baml:tagged_string
function raises(body: () -> baml.TaggedString throws E, cb: (() -> int)? = null) -> int { body(); 1 }
//baml:tagged_string
function takes(body: (f: () -> int throws never) -> baml.TaggedString, cb: (() -> int)? = null) -> string {
    body(() -> int throws never { 1 }).parts[0]
}
//baml:tagged_string
function needs(body: (name: string) -> baml.TaggedString throws never, n: int) -> string throws never { "x" }
//baml:tagged_string
function needs_cb(body: () -> baml.TaggedString, cb: () -> int, n: int = 1) -> int { body(); cb() }
"#;
    // The same tags declared by the consumer itself take the same road.
    let own = library.replace("function ", "function own_");
    let uses = |prefix: &str, function: &str| {
        format!(
            r#"
function {function}a() -> string {{ {prefix}count`x ${{name}}` }}
function {function}b() -> string {{ {prefix}call`x ${{name}}` }}
function {function}c() -> int {{ {prefix}many`x ${{1}}` }}
function {function}d() -> int {{ {prefix}raises`x` }}
function {function}e() -> string {{ {prefix}takes`x ${{f()}}` }}
"#
        )
    };
    accepts(
        library,
        &format!("{own}{}{}", uses("app.", "m"), uses("own_", "o")),
    );
    refuses(
        library,
        &[
            (&own, "", ""),
            (
                "function a() -> string { app.needs`x ${name}` }",
                "E0001",
                "parameter `n` has no default",
            ),
            (
                "function b() -> int { app.needs_cb`x` }",
                "E0001",
                "parameter `cb` has no default",
            ),
            (
                "function c() -> string { own_needs`x` }",
                "E0001",
                "parameter `n` has no default",
            ),
        ],
    );
}

#[test]
fn the_standard_prompt_tags_work() {
    let library = "class Unused { x: int }";
    accepts(
        library,
        r#"
function a(raw: string) -> (ai.Context) -> ai.Prompt throws ai.errors.PromptRenderError {
    prompt`Hi ${raw}`
}
function b(raw: string) -> (ai.Context) -> ai.Prompt throws ai.errors.PromptRenderError {
    ai.prompt`${role("user")} Hi ${raw} ${ctx.output_format()}`
}
"#,
    );
    refuses(
        library,
        &[(
            "function a() -> int { ai.prompt`Hi ${nothing}`; 1 }",
            "E0003",
            "nothing",
        )],
    );
}

#[test]
fn a_static_method_value_checks_its_bounds() {
    let library = r#"
interface Named { name: string }
class Yes { name: string implements Named {} }
class No { v: int }
class C {
    v: int
    function make<T extends Named>(t: T) -> T throws never { t }
    function read(self) -> int throws never { self.v }
}
class Box<K extends Named> {
    k: K
    function of(k: K) -> Box<K> throws never { Box<K> { k: k } }
    function pair<U extends Named>(k: K, u: U) -> U throws never { u }
}
type YesBox = Box<Yes>;
"#;
    accepts(
        library,
        r#"
function value() -> app.Yes throws never {
    let f: (app.Yes) -> app.Yes throws never = app.C.make;
    f(app.Yes { name: "a" })
}
function call() -> app.Yes throws never { app.C.make(app.Yes { name: "a" }) }
function owner() -> app.Box<app.Yes> throws never {
    let f: (app.Yes) -> app.Box<app.Yes> throws never = app.Box.of;
    f(app.Yes { name: "a" })
}
function pinned() -> app.Yes throws never {
    let f: (app.Yes, app.Yes) -> app.Yes throws never = app.YesBox.pair;
    f(app.Yes { name: "a" }, app.Yes { name: "b" })
}
function unbound() -> int throws never {
    let f: (app.C) -> int throws never = app.C.read;
    f(app.C { v: 1 }) + app.C.read(app.C { v: 2 })
}
function written() -> app.Yes throws never { app.C.make<app.Yes>(app.Yes { name: "a" }) }
"#,
    );
    let bound = "does not implement interface `app.Named`";
    refuses(
        library,
        &[
            (
                "function a() -> int { let f: (app.No) -> app.No throws never = app.C.make; 1 }",
                "E0001",
                bound,
            ),
            (
                "function b() -> int { let f: (app.Yes, app.No) -> app.No throws never = app.YesBox.pair; 1 }",
                "E0001",
                bound,
            ),
            (
                "function c() -> app.No { app.C.make(app.No { v: 1 }) }",
                "E0001",
                bound,
            ),
            (
                "function d(y: app.Yes) -> app.Yes { app.C.make<app.Yes, app.Yes>(y) }",
                "E0005",
                "expects 1 type argument(s), got 2",
            ),
        ],
    );
}

#[test]
fn a_trace_hook_answers_for_its_default_arguments() {
    let library = r#"
class Oops { why: string }
function boom() -> int throws Oops { throw Oops { why: "" } }
function fine() -> int throws never { 1 }
function throwing(n: int = boom()) -> trace.Options? throws never { null }
function quiet(n: int = fine()) -> trace.Options? throws never { null }
function caught(n: int = boom() catch (e) { _ => 0 }) -> trace.Options? throws never { null }
function body_throws() -> trace.Options? throws Oops { throw Oops { why: "" } }
function takes(x: int, settings: trace.Settings, n: int = boom()) -> trace.Options? throws never { null }
class H { function hook(n: int = boom()) -> trace.Options? throws never { null } }
"#;
    accepts(
        library,
        r#"
/// baml:$trace=app.quiet
function a(x: int) -> int throws never { x }
/// baml:$trace=app.caught
function b(x: int) -> int throws never { x }
"#,
    );
    let default = "omitted default expressions may throw `app.Oops`";
    refuses(
        library,
        &[
            (
                "/// baml:$trace=app.throwing\nfunction a(x: int) -> int { x }",
                "E0105",
                default,
            ),
            (
                "/// baml:$trace=app.takes\nfunction b(x: int) -> int { x }",
                "E0105",
                default,
            ),
            (
                "/// baml:$trace=app.H.hook\nfunction c(x: int) -> int { x }",
                "E0105",
                default,
            ),
            (
                "/// baml:$trace=app.body_throws\nfunction d(x: int) -> int { x }",
                "E0105",
                "The hook may throw `app.Oops`",
            ),
        ],
    );
}

#[test]
fn a_json_fallback_union_judges_every_class() {
    let library = r#"
class Rest { type: "UNKNOWN", @baml.json.Fallback raw: map<string, json> }
class NoTag { name: string }
class Tagged { type: "a", v: int }
class Same { type: "a", w: int }
class Renamed { @baml.json.Rename(key = "type") kind: "b", v: int }
class Skipped { @sap.Skip type: "c", v: int }
class Marked { kind: "n" }
"#;
    let local = r#"
class LocalRest { type: "UNKNOWN", @baml.json.Fallback raw: map<string, json> }
class LocalNoTag { name: string }
class LocalTagged { type: "l", v: int }
"#;
    accepts(
        library,
        &format!(
            r#"{local}
type A = app.Rest | app.Tagged
type B = LocalRest | app.Tagged | app.Renamed
class H {{ value: app.Rest | LocalTagged | null, many: (LocalRest | app.Renamed)[] }}
type NoFallback = app.NoTag | app.Tagged | app.Same
"#
        ),
    );
    refuses(
        library,
        &[
            (local, "", ""),
            (
                "type A = app.Rest | app.NoTag",
                "E0186",
                "`app.NoTag` has no literal field",
            ),
            (
                "type B = LocalRest | app.NoTag",
                "E0186",
                "`app.NoTag` has no literal field",
            ),
            (
                "type C = app.Rest | LocalNoTag",
                "E0186",
                "`LocalNoTag` has no literal field",
            ),
            (
                "type D = app.Rest | app.Marked",
                "E0186",
                "`app.Marked` has no literal field",
            ),
            (
                "type E = app.Rest | app.Skipped",
                "E0186",
                "`app.Skipped` has no literal field",
            ),
            (
                "type F = app.Rest | app.Tagged | app.Same",
                "E0186",
                "app.Same",
            ),
            ("type G = app.Rest | LocalRest", "E0186", "LocalRest"),
            (
                "type H = app.Rest | map<string, int>",
                "E0186",
                "map<string, int>",
            ),
            (
                "class I { value: app.Rest | app.NoTag }",
                "E0186",
                "`app.NoTag` has no literal field",
            ),
        ],
    );
}

#[test]
fn an_unknown_throw_names_the_parameter_it_comes_from() {
    let library = r#"
function apply(f: () -> int throws unknown) -> int { f() }
function maybe(f: (() -> int throws unknown)?) -> int { if (f == null) { 0 } else { f() } }
function unused(f: () -> int throws unknown, g: () -> int throws unknown) -> int { g() }
function either(f: () -> int throws unknown, g: () -> int throws unknown) -> int { f() + g() }
function elsewhere(f: () -> int throws unknown, e: unknown) -> int { throw e }
class T { v: int function apply(self, f: () -> int throws unknown) -> int { f() } }
"#;
    let generic = "declare a specific error type where `unknown` comes from";
    let apply = "parameter `f` of `apply` is declared `throws unknown`";
    refuses(
        library,
        &[
            (
                "function a(f: () -> int throws never) -> int throws never { app.apply(f) }",
                "E0096",
                apply,
            ),
            (
                "function b(f: () -> int throws never) -> int throws never { app.T { v: 1 }.apply(f) }",
                "E0096",
                apply,
            ),
            (
                "function c(f: () -> int throws never) -> int throws never { app.T.apply(app.T { v: 1 }, f) }",
                "E0096",
                apply,
            ),
            (
                "function d(f: () -> int throws never) -> int throws never { app.unused(f, f) }",
                "E0096",
                "parameter `g` of `unused` is declared `throws unknown`",
            ),
            (
                "function e(f: () -> int throws never) -> int throws never { app.maybe(f) }",
                "E0096",
                "",
            ),
            (
                "function g(f: () -> int throws never) -> int throws never { app.either(f, f) }",
                "E0096",
                generic,
            ),
            (
                "function h(f: () -> int throws never) -> int throws never { app.elsewhere(f, 1) }",
                "E0096",
                generic,
            ),
        ],
    );
}

/// A constant's value is not part of a package's interface, so a served
/// package's constant is refused as a tag argument rather than read as an
/// unknown one. The literal and a constant of the package itself still work.
#[test]
fn a_tag_argument_is_never_an_unread_constant() {
    let library = "const NAME = \"n\"";
    let consumer = "class A { @sap.Alias(name = app.NAME) x: int }";
    let shapes = shapes(library, consumer);
    assert!(shapes.source.errors.is_empty());
    for report in [&shapes.mounted, &shapes.runtime] {
        assert_eq!(report.errors, ["E0037"]);
        let said = &report.diagnostics[0];
        assert!(
            said.contains("`app.NAME` cannot be used in a tag argument"),
            "{said}"
        );
    }
    assert!(compile(library, consumer).is_err());
    accepts(
        library,
        "const MINE = \"n\"\nclass A { @sap.Alias(name = MINE) x: int, @sap.Alias(name = \"l\") y: int }\nfunction f() -> string throws never { app.NAME }",
    );
}

#[test]
fn a_thrown_type_of_another_package_is_named_in_the_throw_facts() {
    fn facts(mut db: ProjectDatabase) -> String {
        let file: SourceFile = db.file(
            "main.baml",
            r#"
class Mine { m: string }
function a() -> int { throw app.E1 { m: "x" } }
function b() -> int { throw app.Code.A }
function c() -> int { throw app.deep.Inner { v: 1 } }
function d() -> int { throw Mine { m: "x" } }
"#,
        );
        format!("{:#?}", export_file_throw_facts(&db, file))
    }
    let library = "class E1 { m: string }\nenum Code { A }";
    let deep = "class Inner { v: int }";
    let mut source = ProjectDatabase::new();
    source.workspace(Path::new(ROOT));
    let app = source.dependency("app");
    source.file("<builtin>/app/lib.baml", library);
    source.file("<builtin>/app/deep/inner.baml", deep);
    let interface = baml_artifact::encode(
        baml_artifact::ArtifactKind::PackageInterface,
        &export_interface(&source, app),
    )
    .expect("an interface serializes");
    let mut mounted = ProjectDatabase::new();
    mounted.workspace(Path::new(ROOT));
    mounted.mount("app", interface);

    let expected = facts(source);
    for name in ["E1", "Code", "Inner", "Mine"] {
        assert!(expected.contains(name), "no {name} in {expected}");
    }
    assert!(!expected.contains("Unknown"), "{expected}");
    assert_eq!(expected, facts(mounted));
}
