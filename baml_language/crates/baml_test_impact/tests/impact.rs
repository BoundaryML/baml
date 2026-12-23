//! Selection between two revisions of a package, end to end: both revisions
//! are compiled in one database (the head replacing the base, as the CLI does)
//! and the selected tests are checked exactly, so the cases pin both
//! soundness (every affected test is selected) and precision (unaffected
//! tests are not).

use std::path::{Path, PathBuf};

use baml_base::SourceRoot;
use baml_db::{CheckedWorld, ProjectDatabase, SourceRootKind, SourceRootSpec};
use baml_test_impact::{Assumptions, ImpactGraph, ImpactSnapshot, Reason, Selection, select};

const ROOT: &str = "/impact/app";

struct World {
    db: ProjectDatabase,
    root: SourceRoot,
}

impl World {
    fn new() -> Self {
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let root = db
            .add_source_root(SourceRootSpec::new(ROOT, SourceRootKind::Workspace))
            .expect("a workspace root");
        Self { db, root }
    }

    fn load(&mut self, files: &[(&str, &str)]) {
        let owned: Vec<(PathBuf, &str)> = files
            .iter()
            .map(|(path, text)| (Path::new(ROOT).join(path), *text))
            .collect();
        self.db
            .set_root_files(
                self.root,
                owned.iter().map(|(path, text)| (path.as_path(), *text)),
            )
            .unwrap();
    }

    fn compiles(&self) -> bool {
        CheckedWorld::collect(&self.db, self.root).is_ok()
    }

    fn errors(&self) -> String {
        match CheckedWorld::collect(&self.db, self.root) {
            Ok(_) => String::new(),
            Err(e) => format!("{:#?}", e.errors()),
        }
    }

    fn graph(&self) -> ImpactGraph {
        ImpactGraph::build(&self.db, self.root)
    }

    fn snapshot(&self) -> ImpactSnapshot {
        self.graph().snapshot()
    }
}

/// The snapshots of two revisions, each checked to compile.
fn snapshots(base: &[(&str, &str)], head: &[(&str, &str)]) -> (ImpactSnapshot, ImpactSnapshot) {
    let mut world = World::new();
    world.load(base);
    assert!(
        world.compiles(),
        "the base must compile:\n{}",
        world.errors()
    );
    let before = world.snapshot();
    world.load(head);
    assert!(
        world.compiles(),
        "the head must compile:\n{}",
        world.errors()
    );
    let after = world.snapshot();
    (before, after)
}

/// The names of the tests a change selects, sorted.
fn selected_files(base: &[(&str, &str)], head: &[(&str, &str)]) -> Vec<String> {
    let (before, after) = snapshots(base, head);
    names(&select(&before, &after, &Assumptions::default()))
}

fn selected(base: &str, head: &str) -> Vec<String> {
    selected_files(&[("main.baml", base)], &[("main.baml", head)])
}

fn names(selection: &Selection) -> Vec<String> {
    match selection {
        Selection::All { reasons } => panic!("expected a narrowed selection, got all: {reasons:?}"),
        Selection::Some(tests) => {
            let mut names: Vec<String> = tests.reasons.keys().map(|key| test_name(key)).collect();
            names.sort();
            names
        }
    }
}

/// `main.baml::test:"a b"` → `a b`.
fn test_name(key: &str) -> String {
    let name = key.split("::test:").nth(1).expect("a test key");
    name.trim_matches('"').to_string()
}

fn reasons(base: &str, head: &str) -> Vec<(String, Reason)> {
    let (before, after) = snapshots(&[("main.baml", base)], &[("main.baml", head)]);
    match select(&before, &after, &Assumptions::default()) {
        Selection::All { reasons } => panic!("expected a narrowed selection: {reasons:?}"),
        Selection::Some(tests) => tests
            .reasons
            .into_iter()
            .map(|(key, reason)| (test_name(&key), reason))
            .collect(),
    }
}

/// `text` with `from` replaced by `to`, which must occur in it.
fn edit(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "`{from}` is not in the program");
    text.replacen(from, to, 1)
}

// ─── Syntax that cannot change behavior ─────────────────────────────────────

const BASIC: &str = r#"
function add(a: int, b: int) -> int {
    a + b
}

function mul(a: int, b: int) -> int {
    a * b
}

test "adds" {
    assert.equal(add(1, 2), 3)
}

test "multiplies" {
    assert.equal(mul(2, 3), 6)
}

test "constant" {
    assert.equal(1, 1)
}
"#;

#[test]
fn unchanged_program_selects_nothing() {
    assert_eq!(selected(BASIC, BASIC), Vec::<String>::new());
}

#[test]
fn comments_and_whitespace_select_nothing() {
    let head = edit(BASIC, "    a + b\n", "    // the sum\n    a   +   b\n\n");
    let head = edit(&head, "test \"adds\"", "/* block */ test \"adds\"");
    let head = format!("// header\n\n\n{head}\n\n");
    assert_eq!(selected(BASIC, &head), Vec::<String>::new());
}

#[test]
fn a_body_change_selects_exactly_its_callers() {
    let head = edit(BASIC, "a + b", "b + a");
    assert_eq!(selected(BASIC, &head), ["adds"]);
}

#[test]
fn a_doc_comment_change_selects_its_users() {
    // Docs are syntax: a class's docs reach LLM prompts.
    let head = edit(BASIC, "function mul(", "/// Multiplies.\nfunction mul(");
    assert_eq!(selected(BASIC, &head), ["multiplies"]);
}

#[test]
fn a_changed_test_body_selects_only_that_test() {
    let head = edit(BASIC, "assert.equal(1, 1)", "assert.equal(2, 2)");
    assert_eq!(selected(BASIC, &head), ["constant"]);
}

#[test]
fn added_and_renamed_tests_are_selected() {
    let head = edit(BASIC, "test \"constant\"", "test \"renamed\"");
    let head = format!("{head}\ntest \"new\" {{\n    assert.equal(add(0, 0), 0)\n}}\n");
    let reasons = reasons(BASIC, &head);
    assert_eq!(
        reasons,
        [
            ("new".to_string(), Reason::Added),
            ("renamed".to_string(), Reason::Added)
        ]
    );
}

#[test]
fn reordering_declarations_selects_nothing() {
    let head = r#"
test "constant" {
    assert.equal(1, 1)
}

function mul(a: int, b: int) -> int {
    a * b
}

test "multiplies" {
    assert.equal(mul(2, 3), 6)
}

test "adds" {
    assert.equal(add(1, 2), 3)
}

function add(a: int, b: int) -> int {
    a + b
}
"#;
    assert_eq!(selected(BASIC, head), Vec::<String>::new());
}

#[test]
fn a_deleted_test_selects_nothing_else() {
    let head = edit(
        BASIC,
        "test \"constant\" {\n    assert.equal(1, 1)\n}\n",
        "",
    );
    assert_eq!(selected(BASIC, &head), Vec::<String>::new());
}

// ─── Reachability ────────────────────────────────────────────────────────────

const CHAIN: &str = r#"
function leaf() -> int {
    1
}

function middle() -> int {
    leaf() + 1
}

function top() -> int {
    middle() + 1
}

function other() -> int {
    7
}

test "through the chain" {
    assert.equal(top(), 3)
}

test "beside it" {
    assert.equal(other(), 7)
}
"#;

#[test]
fn a_change_deep_in_the_call_graph_selects_the_test() {
    let head = edit(CHAIN, "    1\n", "    2\n");
    assert_eq!(selected(CHAIN, &head), ["through the chain"]);
}

#[test]
fn mutual_recursion_is_followed() {
    let base = r#"
function even(n: int) -> bool {
    if (n == 0) { true } else { odd(n - 1) }
}

function odd(n: int) -> bool {
    if (n == 0) { false } else { even(n - 1) }
}

test "even" {
    assert.is_true(even(4))
}

test "unrelated" {
    assert.equal(1, 1)
}
"#;
    let head = edit(base, "{ false }", "{ false || false }");
    assert_eq!(selected(base, &head), ["even"]);
}

#[test]
fn a_change_in_another_file_selects_its_callers() {
    let lib = "function helper() -> int {\n    1\n}\n";
    let main = r#"
test "uses the helper" {
    assert.equal(helper(), 1)
}

test "does not" {
    assert.equal(1, 1)
}
"#;
    let head_lib = "function helper() -> int {\n    0 + 1\n}\n";
    assert_eq!(
        selected_files(
            &[("lib.baml", lib), ("main.baml", main)],
            &[("lib.baml", head_lib), ("main.baml", main)],
        ),
        ["uses the helper"]
    );
}

#[test]
fn a_lambda_body_and_a_spawned_task_are_part_of_their_test() {
    let base = r#"
function work() -> int {
    1
}

function later() -> int {
    2
}

test "spawns" {
    let task = spawn { work() };
    assert.equal(await task, 1)
}

test "maps" {
    assert.equal([1].map((x) -> int { x + later() }), [3])
}

test "neither" {
    assert.equal(1, 1)
}
"#;
    let head = edit(base, "    1\n}", "    0 + 1\n}");
    assert_eq!(selected(base, &head), ["spawns"]);
    let head = edit(base, "    2\n}", "    1 + 1\n}");
    assert_eq!(selected(base, &head), ["maps"]);
}

// ─── Types ───────────────────────────────────────────────────────────────────

const TYPES: &str = r#"
class Point {
    x: int,
    y: int,
}

enum Color {
    Red,
    Green,
}

type Pair = int[];

function origin() -> Point {
    Point { x: 0, y: 0 }
}

function first() -> Color {
    Color.Red
}

function pair() -> Pair {
    [1, 2]
}

test "point" {
    assert.equal(origin().x, 0)
}

test "color" {
    assert.is_true(first() == first())
}

test "pair" {
    assert.equal(pair().length(), 2)
}
"#;

#[test]
fn a_class_change_selects_tests_that_only_see_its_values() {
    let head = edit(TYPES, "    y: int,\n", "    y: int,\n    z: int?,\n");
    assert_eq!(selected(TYPES, &head), ["point"]);
}

#[test]
fn an_enum_change_selects_its_users() {
    let head = edit(TYPES, "    Green,\n", "    Green,\n    Blue,\n");
    assert_eq!(selected(TYPES, &head), ["color"]);
}

#[test]
fn a_type_alias_change_selects_its_users() {
    let head = edit(TYPES, "type Pair = int[];", "type Pair = (int | string)[];");
    assert_eq!(selected(TYPES, &head), ["pair"]);
}

#[test]
fn a_field_type_change_reaches_through_a_value_that_never_names_the_class() {
    // The test reaches `Inner` only through `outer().inner`'s type.
    let base = r#"
class Inner {
    n: int,
}

class Outer {
    inner: Inner,
}

function outer() -> Outer {
    Outer { inner: Inner { n: 1 } }
}

test "reads through" {
    assert.equal(outer().inner.n, 1)
}

test "unrelated" {
    assert.equal(1, 1)
}
"#;
    let head = edit(base, "    n: int,\n", "    n: int,\n    m: int?,\n");
    assert_eq!(selected(base, &head), ["reads through"]);
}

// ─── Interfaces and implementations ──────────────────────────────────────────

const DISPATCH: &str = r#"
interface Shape {
    function area(self) -> int throws never

    function describe(self) -> string throws never {
        "shape"
    }
}

class Square {
    side: int,
}

class Circle {
    r: int,
}

implements Shape for Square {
    function area(self) -> int throws never {
        self.side * self.side
    }
}

implements Shape for Circle {
    function area(self) -> int throws never {
        3 * self.r * self.r
    }
}

function make() -> Shape {
    Square { side: 2 }
}

function measure(s: Shape) -> int {
    s.area()
}

test "dispatches" {
    assert.equal(measure(make()), 4)
}

test "describes" {
    assert.equal(make().describe(), "shape")
}

test "unrelated" {
    assert.equal(1, 1)
}
"#;

#[test]
fn an_implementation_change_selects_virtual_callers() {
    let head = edit(
        DISPATCH,
        "self.side * self.side",
        "self.side * self.side + 0",
    );
    assert_eq!(selected(DISPATCH, &head), ["describes", "dispatches"]);
}

#[test]
fn an_implementation_change_of_another_class_also_selects_virtual_callers() {
    // `measure` dispatches on any `Shape`: which implementation runs is a
    // runtime fact, so every implementation is reachable.
    let head = edit(DISPATCH, "3 * self.r * self.r", "3 * self.r * self.r + 0");
    assert_eq!(selected(DISPATCH, &head), ["describes", "dispatches"]);
}

#[test]
fn an_interface_default_method_change_selects_its_callers() {
    let head = edit(DISPATCH, "\"shape\"", "\"a shape\"");
    assert_eq!(selected(DISPATCH, &head), ["describes", "dispatches"]);
}

#[test]
fn deleting_an_override_selects_its_callers() {
    let base = edit(
        DISPATCH,
        "        3 * self.r * self.r\n    }\n}",
        "        3 * self.r * self.r\n    }\n\n    function describe(self) -> string throws never {\n        \"circle\"\n    }\n}",
    );
    let head = DISPATCH;
    assert_eq!(selected(&base, head), ["describes", "dispatches"]);
}

const TO_STRING: &str = r#"
class Money {
    cents: int,

    implements baml.ToString {
        function to_string(self) -> string {
            "$" + (self.cents / 100).to_string()
        }
    }
}

class Plain {
    n: int,
}

function price() -> Money {
    Money { cents: 500 }
}

function plain() -> Plain {
    Plain { n: 1 }
}

test "renders" {
    assert.equal(`${price()}`, "$5")
}

test "plain" {
    assert.equal(plain().n, 1)
}
"#;

#[test]
fn an_implicitly_called_implementation_selects_tests_holding_the_type() {
    // String interpolation calls `to_string` without naming it.
    let head = edit(TO_STRING, "\"$\" +", "\"USD \" +");
    assert_eq!(selected(TO_STRING, &head), ["renders"]);
}

#[test]
fn adding_an_implementation_selects_tests_holding_the_type() {
    let head = format!(
        "{TO_STRING}\nimplements baml.ToString for Plain {{\n    function to_string(self) -> string {{\n        \"plain\"\n    }}\n}}\n"
    );
    assert_eq!(selected(TO_STRING, &head), ["plain"]);
}

// ─── Globals ─────────────────────────────────────────────────────────────────

const GLOBALS: &str = r#"
const LIMIT = 3;

function limit() -> int {
    LIMIT
}

function with_default(n: int = LIMIT) -> int {
    n
}

const ADD_LIMIT = (x: int) -> int {
    x + LIMIT
};

test "through a function" {
    assert.equal(limit(), 3)
}

test "through a default" {
    assert.equal(with_default(), 3)
}

test "through a lambda value" {
    assert.equal(ADD_LIMIT(1), 4)
}

test "unrelated" {
    assert.equal(1, 1)
}
"#;

#[test]
fn an_immutable_global_change_selects_every_reader() {
    let head = edit(GLOBALS, "const LIMIT = 3;", "const LIMIT = 4;");
    assert_eq!(
        selected(GLOBALS, &head),
        [
            "through a default",
            "through a function",
            "through a lambda value"
        ]
    );
}

const SHARED: &str = r#"
const LOG: string[] = [];

function record(entry: string) -> int {
    LOG.push(entry);
    LOG.length()
}

function count() -> int {
    LOG.length()
}

function pure() -> int {
    1
}

test "writes" {
    assert.is_true(record("a") > 0)
}

test "reads" {
    assert.is_true(count() >= 0)
}

test "pure" {
    assert.equal(pure(), 1)
}
"#;

#[test]
fn a_closure_in_a_global_shares_what_it_captured() {
    // `NEXT` is a function, but the list it captured lives as long as the
    // global, so every test that calls it shares that list.
    let base = r#"
function make_counter() -> () -> int throws never {
    let calls: int[] = [];
    () -> int {
        calls.push(1);
        calls.length()
    }
}

const NEXT = make_counter();

test "first" {
    assert.is_true(NEXT() > 0)
}

test "second" {
    assert.is_true(NEXT() > 0)
}

test "alone" {
    assert.equal(1, 1)
}
"#;
    let head = edit(
        base,
        "assert.is_true(NEXT() > 0)\n}\n\ntest \"second\"",
        "NEXT();\n    assert.is_true(NEXT() > 0)\n}\n\ntest \"second\"",
    );
    assert_eq!(selected(base, &head), ["first", "second"]);
}

const ENVIRONMENT: &str = r#"
function base_url() -> string {
    baml.env.get("API_URL") ?? "http://localhost"
}

function key_name() -> string {
    let r = env.API_KEY;
    r.name
}

const SEEN: string[] = [];

test "reads a variable" {
    assert.is_true(base_url().length() > 0)
}

test "names a variable" {
    assert.equal(key_name(), "API_KEY")
}

test "records the url" {
    SEEN.push(base_url());
    assert.is_true(SEEN.length() > 0)
}

test "counts what was seen" {
    assert.is_true(SEEN.length() >= 0)
}

test "plain" {
    assert.equal(1, 1)
}
"#;

#[test]
fn tests_that_read_the_environment_run_with_no_change() {
    // A variable's value can change between runs with no source change. A
    // test that shares a mutable global with such a test runs too, since
    // what it reads may differ. A test that only names a variable
    // (`env.API_KEY.name`, a late-bound reference) reads nothing.
    let reasons = reasons(ENVIRONMENT, ENVIRONMENT);
    let names: Vec<&str> = reasons.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        [
            "counts what was seen",
            "reads a variable",
            "records the url"
        ]
    );
    for (name, reason) in &reasons {
        if name == "counts what was seen" {
            assert!(matches!(reason, Reason::SharedState { .. }), "{reason:?}");
        } else {
            assert!(
                matches!(reason, Reason::HasEffects { .. }),
                "{name}: {reason:?}"
            );
        }
    }
}

#[test]
fn an_edit_elsewhere_still_runs_the_environment_readers() {
    let head = edit(ENVIRONMENT, "assert.equal(1, 1)", "assert.equal(2, 2)");
    assert_eq!(
        selected(ENVIRONMENT, &head),
        [
            "counts what was seen",
            "plain",
            "reads a variable",
            "records the url"
        ]
    );
}

#[test]
fn a_writer_change_selects_every_test_sharing_the_global() {
    // Tests run concurrently in one engine: what the writer pushes, the
    // reader sees.
    let head = edit(
        SHARED,
        "LOG.push(entry);",
        "LOG.push(entry);\n    LOG.push(entry);",
    );
    let reasons = reasons(SHARED, &head);
    let names: Vec<&str> = reasons.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["reads", "writes"]);
    assert!(matches!(reasons[0].1, Reason::SharedState { .. }));
}

#[test]
fn deleting_a_writer_selects_its_readers() {
    let head = edit(
        SHARED,
        "test \"writes\" {\n    assert.is_true(record(\"a\") > 0)\n}\n",
        "",
    );
    assert_eq!(selected(SHARED, &head), ["reads"]);
}

#[test]
fn a_mutable_global_initializer_change_selects_its_readers() {
    let head = edit(
        SHARED,
        "const LOG: string[] = [];",
        "const LOG: string[] = [\"seed\"];",
    );
    assert_eq!(selected(SHARED, &head), ["reads", "writes"]);
}

#[test]
fn initialization_order_change_selects_tests_sharing_initialized_state() {
    // `FIRST` and `SECOND` are independent, so `$init` runs them in source
    // order; swapping them changes what `LOG` holds.
    let base = r#"
const LOG: string[] = [];

function push(entry: string) -> int {
    LOG.push(entry);
    0
}

const FIRST = push("first");
const SECOND = push("second");

function head() -> string {
    LOG[0]
}

test "sees the order" {
    assert.equal(head(), "first")
}

test "unrelated" {
    assert.equal(1, 1)
}
"#;
    let head = edit(
        base,
        "const FIRST = push(\"first\");\nconst SECOND = push(\"second\");",
        "const SECOND = push(\"second\");\nconst FIRST = push(\"first\");",
    );
    assert_eq!(selected(base, &head), ["sees the order"]);
}

#[test]
fn a_new_global_initializer_that_writes_selects_the_readers() {
    let base = SHARED;
    let head = format!("{SHARED}\nconst EARLY = record(\"early\");\n");
    assert_eq!(selected(base, &head), ["reads", "writes"]);
}

#[test]
fn clients_couple_the_tests_that_use_them() {
    // A client is a mutable object (a round-robin client keeps a counter), so
    // every test reaching it shares state with every other.
    let base = r#"
const Model = openai.ResponsesClient.new(
    model = "gpt-4o-mini",
    api_key = "test-key",
    base_url = "http://localhost:1234",
);

function first() -> ai.Client {
    Model
}

function second() -> ai.Client {
    Model
}

test "first" {
    assert.not_null(first())
}

test "second" {
    assert.not_null(second())
}

test "unrelated" {
    assert.equal(1, 1)
}
"#;
    let head = edit(
        base,
        "    Model\n}\n\nfunction second",
        "    let m = Model;\n    m\n}\n\nfunction second",
    );
    assert_eq!(selected(base, &head), ["first", "second"]);
}

// ─── Reflection ──────────────────────────────────────────────────────────────

const REFLECTION: &str = r#"
const RETRIES = 3;

function helper() -> int {
    1
}

function unrelated_helper() -> int {
    2
}

function count_globals() -> int {
    reflect.Package.current().globals().length()
}

test "reflects" {
    assert.is_true(count_globals() > 0)
}

test "plain" {
    assert.equal(helper(), 1)
}
"#;

#[test]
fn a_test_reaching_the_current_package_depends_on_every_declaration() {
    let head = edit(REFLECTION, "    2\n", "    3\n");
    assert_eq!(selected(REFLECTION, &head), ["reflects"]);
}

#[test]
fn a_test_reaching_the_host_root_package_is_selected_without_a_source_edit() {
    let source = REFLECTION.replace("Package.current()", "Package.root()");
    assert_eq!(selected(&source, &source), ["reflects"]);
}

#[test]
fn a_test_reaching_the_current_package_sees_new_declarations() {
    let head = format!("{REFLECTION}\nconst ADDED = 1;\n");
    assert_eq!(selected(REFLECTION, &head), ["reflects"]);
}

#[test]
fn a_test_reaching_the_current_package_shares_every_mutable_global() {
    // Through `get_global` it can read any global, so it couples with every
    // writer.
    let base = format!(
        "{REFLECTION}\nconst LOG: string[] = [];\n\nfunction log(x: string) -> int {{\n    LOG.push(x);\n    0\n}}\n\ntest \"logs\" {{\n    assert.equal(log(\"a\"), 0)\n}}\n"
    );
    let head = edit(&base, "LOG.push(x);", "LOG.push(x + x);");
    assert_eq!(selected(&base, &head), ["logs", "reflects"]);
}

#[test]
fn compiling_literal_source_does_not_depend_on_the_package() {
    // Without `current()`, a compiled package cannot see this one.
    let base = r#"
function other() -> int {
    1
}

function compiled() -> reflect.Package {
    reflect.Package.compile({ "a.baml": "function f() -> int { 1 }" })
}

test "compiles" {
    assert.not_null(compiled())
}

test "plain" {
    assert.equal(other(), 1)
}
"#;
    let head = edit(
        base,
        "    1\n}\n\nfunction compiled",
        "    2\n}\n\nfunction compiled",
    );
    // `compiles` runs anyway: compiled code is not analyzed, so it counts as
    // reading environment variables.
    assert_eq!(selected(base, &head), ["compiles", "plain"]);
    let head = edit(base, "{ 1 }", "{ 2 }");
    assert_eq!(selected(base, &head), ["compiles"]);
}

#[test]
fn compiling_against_the_current_package_depends_on_every_declaration() {
    let base = r#"
function other() -> int {
    1
}

function compiled() -> reflect.Package {
    reflect.Package.compile(
        { "a.baml": "function f() -> int { 1 }" },
        packages = { "app": reflect.Package.current() },
    )
}

test "compiles" {
    assert.not_null(compiled())
}

test "plain" {
    assert.equal(1, 1)
}
"#;
    let head = edit(
        base,
        "    1\n}\n\nfunction compiled",
        "    2\n}\n\nfunction compiled",
    );
    assert_eq!(selected(base, &head), ["compiles"]);
}

// ─── Source positions ────────────────────────────────────────────────────────

const POSITIONS: &str = r#"
function fails() -> int throws string {
    throw "no"
}

function line_of_failure() -> int {
    fails() catch (e, ctx) {
        _ => {
            return ctx.stack_trace.frames[0].line;
        }
    }
}

function value() -> int {
    fails() catch (e) {
        _ => {
            return 1;
        }
    }
}

test "reads a line" {
    assert.is_true(line_of_failure() > 0)
}

test "ignores lines" {
    assert.equal(value(), 1)
}
"#;

#[test]
fn moving_code_selects_tests_that_read_source_positions() {
    let head = edit(POSITIONS, "function fails()", "\n\nfunction fails()");
    assert_eq!(selected(POSITIONS, &head), ["reads a line"]);
}

#[test]
fn a_comment_inside_a_reached_function_selects_tests_that_read_source_positions() {
    let head = edit(
        POSITIONS,
        "    throw \"no\"",
        "    // why\n    throw \"no\"",
    );
    assert_eq!(selected(POSITIONS, &head), ["reads a line"]);
}

// ─── Test declarations ───────────────────────────────────────────────────────

const TESTSETS: &str = r#"
function cases() -> string[] {
    ["a", "b"]
}

function check(x: string) -> bool {
    x.length() == 1
}

function title(x: string) -> string {
    "case " + x
}

function sequential() -> testing.TestSetRunner {
    testing.Sequential()
}

testset "generated" {
    for (let c in cases()) {
        test title(c) {
            assert.is_true(check(c))
        }
    }
}

testset "with setup" {
    let base = "x";

    testset "nested" {
        test "inner" {
            assert.equal(base, "x")
        }
    }
}

testset "run in order" with sequential() {
    test "one" {
        assert.equal(1, 1)
    }
}

test "plain" {
    assert.equal(2, 2)
}
"#;

#[test]
fn a_testset_generator_change_selects_the_testset() {
    let head = edit(TESTSETS, "[\"a\", \"b\"]", "[\"a\", \"b\", \"c\"]");
    assert_eq!(selected(TESTSETS, &head), ["title(c)"]);
}

#[test]
fn a_test_name_expression_change_selects_the_testset() {
    let head = edit(TESTSETS, "\"case \" + x", "\"case: \" + x");
    assert_eq!(selected(TESTSETS, &head), ["title(c)"]);
}

#[test]
fn a_nested_test_change_selects_its_top_level_testset() {
    let head = edit(
        TESTSETS,
        "assert.equal(base, \"x\")",
        "assert.equal(base + \"\", \"x\")",
    );
    assert_eq!(selected(TESTSETS, &head), ["inner"]);
}

#[test]
fn a_runner_change_selects_the_testset() {
    let head = edit(
        TESTSETS,
        "    testing.Sequential()\n",
        "    let r = testing.Sequential();\n    r\n",
    );
    assert_eq!(selected(TESTSETS, &head), ["one"]);
}

#[test]
fn duplicate_test_names_are_told_apart() {
    let base = r#"
test "same" {
    assert.equal(1, 1)
}

test "same" {
    assert.equal(2, 2)
}
"#;
    let head = edit(base, "assert.equal(2, 2)", "assert.equal(3, 3)");
    let (before, after) = snapshots(&[("main.baml", base)], &[("main.baml", &head)]);
    let Selection::Some(tests) = select(&before, &after, &Assumptions::default()) else {
        panic!("expected a narrowed selection");
    };
    assert_eq!(tests.sites, ["main#1"]);
    assert_eq!(tests.total, 2);
}

// ─── Failing closed ──────────────────────────────────────────────────────────

#[test]
fn a_syntax_error_selects_everything() {
    let mut world = World::new();
    world.load(&[("main.baml", BASIC)]);
    let before = world.snapshot();
    world.load(&[("main.baml", &edit(BASIC, "a + b", "a + "))]);
    let after = world.snapshot();
    assert!(matches!(
        select(&before, &after, &Assumptions::default()),
        Selection::All { .. }
    ));
}

#[test]
fn a_different_toolchain_selects_everything() {
    let (before, mut after) = snapshots(&[("main.baml", BASIC)], &[("main.baml", BASIC)]);
    after.toolchain.push_str("-other");
    assert!(matches!(
        select(&before, &after, &Assumptions::default()),
        Selection::All { .. }
    ));
}

// ─── Snapshots ───────────────────────────────────────────────────────────────

#[test]
fn snapshots_are_deterministic_and_round_trip() {
    let mut a = World::new();
    a.load(&[("b.baml", CHAIN), ("a.baml", BASIC)]);
    let mut b = World::new();
    b.load(&[("a.baml", BASIC), ("b.baml", CHAIN)]);
    let snapshot = a.snapshot();
    assert_eq!(snapshot, b.snapshot());
    assert_eq!(snapshot, a.snapshot());
    let json = serde_json::to_string(&snapshot).expect("serializes");
    let back: ImpactSnapshot = serde_json::from_str(&json).expect("deserializes");
    assert_eq!(back, snapshot);
}

#[test]
fn the_closure_of_a_test_names_what_it_reaches() {
    let mut world = World::new();
    world.load(&[("main.baml", CHAIN)]);
    let graph = world.graph();
    let closure = graph
        .closure("main.baml::test:\"through the chain\"")
        .unwrap_or_else(|| panic!("no such root among {:?}", graph.keys()));
    for key in [
        "main.baml::function:leaf",
        "main.baml::function:middle",
        "main.baml::function:top",
    ] {
        assert!(closure.iter().any(|k| k == key), "{key} not in {closure:?}");
    }
    assert!(!closure.iter().any(|k| k == "main.baml::function:other"));
}

// ─── State outside the engine ────────────────────────────────────────────────

const FILES: &str = r#"
function save(text: string) -> int throws baml.errors.Io {
    baml.fs.write("/tmp/baml-impact-shared.txt", text)
}

function load() -> string throws baml.errors.Io | baml.errors.ParseError {
    baml.fs.read("/tmp/baml-impact-shared.txt")
}

function exists() -> bool throws baml.errors.Io {
    baml.fs.exists("/tmp/baml-impact-shared.txt")
}

test "saves" {
    assert.is_true(save("a") >= 0)
}

test "loads" {
    assert.not_null(load())
}

test "checks" {
    assert.is_true(exists() || true)
}

test "pure" {
    assert.equal(1, 1)
}
"#;

#[test]
fn tests_sharing_files_are_coupled() {
    // Files are shared by every test of a run, like a mutable global.
    let head = edit(FILES, "save(\"a\")", "save(\"b\")");
    assert_eq!(selected(FILES, &head), ["checks", "loads", "saves"]);
}

/// `FILES`, plus a test that only lists files through `glob` and one that
/// only writes files through `archive.extract`.
fn files_with_glob_and_archive() -> String {
    format!(
        "{FILES}{}",
        r#"
function list() -> string[] throws baml.errors.Io | baml.errors.ParseError {
    baml.glob.new("/tmp/baml-impact-*.txt").scan("/tmp")
}

function unpack(data: uint8array) -> void throws baml.errors.Io {
    baml.archive.extract(data, "zip", "/tmp/baml-impact-unpacked")
}

test "lists" {
    assert.is_true(list().length() >= 0)
}

test "unpacks" {
    unpack("not a zip".to_utf8())
}
"#
    )
}

#[test]
fn a_change_to_a_file_writer_selects_every_file_reader() {
    // `list` reads files through `glob`, so a change to what `save` writes
    // can change what it sees. `unpack` writes files, which also counts as a
    // read: a write can fail on what is already there.
    let base = files_with_glob_and_archive();
    let head = edit(&base, "save(\"a\")", "save(\"b\")");
    assert_eq!(
        selected(&base, &head),
        ["checks", "lists", "loads", "saves", "unpacks"]
    );
}

#[test]
fn a_change_to_a_file_reader_selects_every_test_that_touches_files() {
    // The writers run beside a changed reader, as they would in a full run,
    // because they can change what it reads. Every other reader runs too: a
    // test can read the project's own `.baml` files, so any source edit
    // reruns the tests that read files.
    let base = files_with_glob_and_archive();
    let head = edit(
        &base,
        "assert.not_null(load())",
        "assert.not_null(load() + \"\")",
    );
    assert_eq!(
        selected(&base, &head),
        ["checks", "lists", "loads", "saves", "unpacks"]
    );
}

#[test]
fn a_reader_that_becomes_a_writer_selects_the_readers() {
    // The base side says `checks` only reads; the head side says it writes.
    // The head edge is enough to reach `loads`.
    let head = edit(
        FILES,
        "assert.is_true(exists() || true)",
        "assert.is_true(exists() || save(\"c\") >= 0)",
    );
    assert_eq!(selected(FILES, &head), ["checks", "loads", "saves"]);
}

#[test]
fn a_writer_that_stops_writing_still_selects_the_readers() {
    // Only the base side has the edge from `save` to the files.
    let head = edit(
        FILES,
        "baml.fs.write(\"/tmp/baml-impact-shared.txt\", text)",
        "text.length()",
    );
    assert_eq!(selected(FILES, &head), ["checks", "loads", "saves"]);
}

#[test]
fn a_file_writer_reached_as_a_value_is_a_writer() {
    let base = format!(
        "{FILES}{}",
        r#"
function write_with(f: (string, string) -> int throws baml.errors.Io) -> int throws baml.errors.Io {
    f("/tmp/baml-impact-shared.txt", "v")
}

test "writes through a value" {
    assert.is_true(write_with(baml.fs.write) >= 0)
}
"#
    );
    let head = edit(&base, "\"v\")", "\"w\")");
    assert_eq!(
        selected(&base, &head),
        ["checks", "loads", "saves", "writes through a value"]
    );
}

#[test]
fn a_chain_through_a_global_and_a_file_selects_the_end() {
    // `stage` changes what `relay` reads from LAST; `relay` writes a file
    // that `tail` reads. `tail` reaches neither `stage` nor LAST.
    let base = r#"
const LAST: string[] = [];

function stage(x: string) -> int {
    LAST.push(x);
    0
}

function relay() -> int throws baml.errors.Io {
    baml.fs.write("/tmp/baml-impact-chain.txt", LAST.join(","))
}

function tail() -> string throws baml.errors.Io | baml.errors.ParseError {
    baml.fs.read("/tmp/baml-impact-chain.txt")
}

test "stages" {
    assert.equal(stage("a"), 0)
}

test "relays" {
    assert.is_true(relay() >= 0)
}

test "tails" {
    assert.not_null(tail())
}

test "pure" {
    assert.equal(1, 1)
}
"#;
    let head = edit(base, "LAST.push(x);", "LAST.push(x + x);");
    assert_eq!(selected(base, &head), ["relays", "stages", "tails"]);
}

#[test]
fn an_environment_reader_that_writes_files_runs_the_file_readers() {
    // With no change at all, `configures` runs because it reads a variable,
    // and what it writes can differ, so the file readers run with it.
    let base = format!(
        "{FILES}{}",
        r#"
function configure() -> int throws baml.errors.Io | baml.errors.ParseError {
    baml.fs.write("/tmp/baml-impact-shared.txt", baml.env.get("MODE") ?? "")
}

test "configures" {
    assert.is_true(configure() >= 0)
}
"#
    );
    assert_eq!(
        selected(&base, &base),
        ["checks", "configures", "loads", "saves"]
    );
}

#[test]
fn compiled_code_counts_as_a_file_writer() {
    // The write is inside a string, which the analysis does not compile.
    let base = format!(
        "{FILES}{}",
        r#"
test "compiles a writer" {
    assert.not_null(reflect.Package.compile({ "a.baml": "function f() -> int { baml.fs.write(\"/tmp/baml-impact-shared.txt\", \"x\") }" }))
}
"#
    );
    // It also counts as reading environment variables, so it runs on every
    // edit, and every file reader runs with it.
    let head = edit(
        &base,
        "assert.not_null(load())",
        "assert.not_null(load() + \"\")",
    );
    assert_eq!(
        selected(&base, &head),
        ["checks", "compiles a writer", "loads", "saves"]
    );
}

#[test]
fn compiling_for_diagnostics_only_runs_nothing() {
    // `_compile` compiles without running the package's initialization, so
    // the test neither reads the environment nor writes files.
    let base = format!(
        "{FILES}{}",
        r#"
function diagnostics() -> int {
    let artifact = reflect.Package._compile({ "a.baml": "function f() -> int { baml.fs.write(\"/tmp/x\", \"x\") }" }, {}) catch (e) {
        reflect.errors.CompilationError => { return e.diagnostics.length(); },
    };
    0
}

test "reports diagnostics" {
    assert.equal(diagnostics(), 0)
}
"#
    );
    assert_eq!(selected(&base, &base), Vec::<String>::new());
    let head = edit(&base, "save(\"a\")", "save(\"b\")");
    assert_eq!(selected(&base, &head), ["checks", "loads", "saves"]);
}

#[test]
fn a_current_package_test_counts_as_a_file_writer() {
    // Through reflection it can call `scribble`, which nothing calls by name.
    let base = r#"
function scribble() -> int throws baml.errors.Io {
    baml.fs.write("/tmp/baml-impact-shared.txt", "x")
}

function unrelated() -> int {
    1
}

function functions() -> int {
    reflect.Package.current().functions().length()
}

test "reflects" {
    assert.is_true(functions() > 0)
}

test "reads" {
    assert.is_true(baml.fs.exists("/tmp/baml-impact-shared.txt") || true)
}

test "plain" {
    assert.equal(unrelated(), 1)
}
"#;
    let head = edit(base, "    1\n}", "    2\n}");
    assert_eq!(selected(base, &head), ["plain", "reads", "reflects"]);
}

#[test]
fn printing_and_sleeping_do_not_couple_tests() {
    let base = r#"
function shout(x: string) -> string {
    baml.io.println(x);
    baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
    x
}

test "shouts" {
    assert.equal(shout("a"), "a")
}

test "also shouts" {
    assert.equal(shout("b") + "", "b")
}
"#;
    let head = edit(base, "shout(\"b\") + \"\"", "shout(\"b\")");
    assert_eq!(selected(base, &head), ["also shouts"]);
}

// ─── Namespaces and names outside code ───────────────────────────────────────

#[test]
fn a_bare_name_reaches_only_its_own_namespace() {
    // `helper` in `a` names `a.helper`, never `b.helper`; the root reaches
    // `b.helper` only as `root.b.helper`.
    let a =
        "function helper() -> int {\n    1\n}\n\ntest \"a\" {\n    assert.equal(helper(), 1)\n}\n";
    let b = "function helper() -> int {\n    2\n}\n";
    let main = "test \"qualified\" {\n    assert.equal(root.b.helper(), 2)\n}\n";
    let b_head = "function helper() -> int {\n    1 + 1\n}\n";
    assert_eq!(
        selected_files(
            &[("a/a.baml", a), ("b/b.baml", b), ("main.baml", main)],
            &[("a/a.baml", a), ("b/b.baml", b_head), ("main.baml", main)],
        ),
        ["qualified"]
    );
}

#[test]
fn a_trace_hook_named_in_a_comment_is_reached() {
    let base = r#"
function choose(value: int, settings: trace.Settings) -> trace.Options throws never {
    trace.context(metadata = { "selected": true })
}

/// baml:$trace=choose
function target(value: int) -> int throws never {
    value
}

test "traced" {
    assert.equal(target(1), 1)
}

test "other" {
    assert.equal(1, 1)
}
"#;
    let head = edit(base, "\"selected\": true", "\"selected\": false");
    assert_eq!(selected(base, &head), ["traced"]);
}

#[test]
fn a_trace_hook_default_that_reads_the_environment_selects_its_target() {
    let source = r#"
function choose(settings: trace.Settings, mode: string = (baml.env.get("MODE") ?? "test") catch (e) { _ => "test" }) -> trace.Options throws never {
    trace.context(metadata = { "mode": mode })
}

/// baml:$trace=choose
function target() -> int { 1 }

test "traced" { assert.equal(target(), 1) }
test "other" { assert.equal(1, 1) }
"#;
    assert_eq!(selected(source, source), ["traced"]);
}

// ─── Deep indirection and aliasing ───────────────────────────────────────────
//
// Function references and mutable values that pass through many hops,
// aliases, fields, closures, tasks and globals before they are used. Each
// test names as little as possible of what it ends up running.

const INDIRECTION: &str = r#"
// Function values: picked by a branch, then passed down three hops and
// renamed twice before the call.
function leaf_a(x: int) -> int {
    x + 1
}

function leaf_b(x: int) -> int {
    x * 2
}

function pick(n: int) -> (int) -> int throws never {
    if (n == 0) { leaf_a } else { leaf_b }
}

function hop1(f: (int) -> int throws never, x: int) -> int {
    hop2(f, x)
}

function hop2(f: (int) -> int throws never, x: int) -> int {
    hop3(f, x)
}

function hop3(f: (int) -> int throws never, x: int) -> int {
    let g = f;
    let h = g;
    h(x)
}

test "picks deep" {
    assert.equal(hop1(pick(1), 2), 4)
}

test "passes directly" {
    assert.equal(hop1(leaf_a, 1), 2)
}

// A function value stored in a class field, boxed, and unboxed elsewhere.
function leaf_c(x: int) -> int {
    x - 3
}

class Handler {
    name: string,
    run: (int) -> int throws never,
}

class Crate {
    handler: Handler,
}

function registry() -> Crate {
    Crate { handler: Handler { name: "c", run: leaf_c } }
}

function unpack(c: Crate) -> Handler {
    c.handler
}

test "runs a stored handler" {
    let crate = registry();
    let alias = crate;
    let handler = unpack(alias);
    let run = handler.run;
    assert.equal(hop1(run, 4), 1)
}

// Closures over closures: the leaf is captured two levels down.
function leaf_d(x: int) -> int {
    x + 10
}

function compose(f: (int) -> int throws never, g: (int) -> int throws never) -> (int) -> int throws never {
    (x) -> int { f(g(x)) }
}

function pipeline() -> (int) -> int throws never {
    compose(compose(leaf_a, leaf_d), leaf_a)
}

test "composes" {
    let p = pipeline();
    let q = p;
    assert.equal(hop1(q, 0), 12)
}

// An interface value wrapped in a holder, unwrapped, then called.
interface Op {
    function apply(self, x: int) -> int throws never
}

class Doubler {
    k: int,
}

implements Op for Doubler {
    function apply(self, x: int) -> int throws never {
        x * self.k
    }
}

class Holder {
    op: Op,
}

function make_op() -> Op {
    Doubler { k: 2 }
}

function wrap(o: Op) -> Holder {
    Holder { op: o }
}

function unwrap(h: Holder) -> Op {
    h.op
}

test "dispatches through holders" {
    let o = unwrap(wrap(make_op()));
    assert.equal(o.apply(3), 6)
}

// A function value handed to a spawned task.
function run_later(f: (int) -> int throws never) -> int {
    let task = spawn { f(1) };
    await task
}

test "spawns a reference" {
    assert.equal(run_later(pick(0)), 2)
}

// A global that holds a function from another namespace.
const DEFAULT_OP = root.util.scale;

test "uses a global function" {
    assert.equal(hop1(DEFAULT_OP, 1), 3)
}

// One mutable value, reached through a chain of aliases.
class Store {
    items: string[],
}

const STORE = Store { items: [] };

function store() -> Store {
    STORE
}

function alias_one() -> Store {
    store()
}

function alias_two() -> Store {
    let s = alias_one();
    s
}

function items_of(s: Store) -> string[] {
    s.items
}

function push_deep(xs: string[], v: string) -> int {
    let ys = xs;
    ys.push(v);
    ys.length()
}

test "writes through aliases" {
    assert.is_true(push_deep(items_of(alias_two()), "a") > 0)
}

function size() -> int {
    STORE.items.length()
}

test "reads the store" {
    assert.is_true(size() >= 0)
}

// A second global whose initializer aliases the first.
class View {
    store: Store,
}

const VIEW = View { store: STORE };

function view_size() -> int {
    VIEW.store.items.length()
}

test "reads a view" {
    assert.is_true(view_size() >= 0)
}

// At run time, one test files the store's list on a shelf; another test
// writes to whatever is on the shelf and never names the store.
const SHELF: string[][] = [];

function publish(xs: string[]) -> int {
    SHELF.push(xs);
    SHELF.length()
}

test "publishes the store" {
    assert.is_true(publish(STORE.items) > 0)
}

function scribble() -> int {
    let n = SHELF.length();
    for (let xs in SHELF) {
        xs.push("x");
    }
    n
}

test "scribbles on the shelf" {
    assert.is_true(scribble() >= 0)
}

test "unrelated" {
    assert.equal(1, 1)
}
"#;

const INDIRECTION_UTIL: &str = r#"
function scale(x: int) -> int {
    x * 3
}
"#;

/// The tests an edit to the main file of [`INDIRECTION`] selects.
fn indirection(from: &str, to: &str) -> Vec<String> {
    indirection_files(&edit(INDIRECTION, from, to), INDIRECTION_UTIL)
}

fn indirection_files(main: &str, util: &str) -> Vec<String> {
    selected_files(
        &[
            ("main.baml", INDIRECTION),
            ("util/util.baml", INDIRECTION_UTIL),
        ],
        &[("main.baml", main), ("util/util.baml", util)],
    )
}

const STORE_TESTS: [&str; 5] = [
    "publishes the store",
    "reads a view",
    "reads the store",
    "scribbles on the shelf",
    "writes through aliases",
];

#[test]
fn a_leaf_picked_by_a_branch_and_passed_down_is_reached() {
    assert_eq!(
        indirection("    x * 2\n", "    x * 2 + 0\n"),
        ["picks deep", "spawns a reference"]
    );
}

#[test]
fn a_leaf_reached_three_ways_selects_all_three() {
    // Passed directly, picked by a branch, and captured inside `compose`.
    assert_eq!(
        indirection("    x + 1\n", "    x + 1 + 0\n"),
        [
            "composes",
            "passes directly",
            "picks deep",
            "spawns a reference"
        ]
    );
}

#[test]
fn the_hop_that_calls_an_alias_selects_every_test_that_passes_a_function_down() {
    assert_eq!(
        indirection("    let h = g;\n", "    let h = g;\n    let unused = h;\n"),
        [
            "composes",
            "passes directly",
            "picks deep",
            "runs a stored handler",
            "uses a global function"
        ]
    );
}

#[test]
fn a_function_stored_in_a_boxed_field_is_reached() {
    assert_eq!(
        indirection("    x - 3\n", "    x - 4\n"),
        ["runs a stored handler"]
    );
}

#[test]
fn a_function_captured_two_closures_down_is_reached() {
    assert_eq!(indirection("    x + 10\n", "    x + 11\n"), ["composes"]);
}

#[test]
fn an_implementation_behind_a_wrapped_interface_value_is_reached() {
    assert_eq!(
        indirection("        x * self.k\n", "        x * self.k * 1\n"),
        ["dispatches through holders"]
    );
}

#[test]
fn a_function_in_another_namespace_held_by_a_global_is_reached() {
    assert_eq!(
        indirection_files(INDIRECTION, &edit(INDIRECTION_UTIL, "x * 3", "x * 4")),
        ["uses a global function"]
    );
}

#[test]
fn a_write_through_a_chain_of_aliases_selects_every_reader_of_the_value() {
    assert_eq!(
        indirection("    ys.push(v);\n", "    ys.push(v + v);\n"),
        STORE_TESTS
    );
}

#[test]
fn a_write_through_a_runtime_alias_in_another_global_selects_the_original_readers() {
    // `scribble` never names STORE. It writes the store's list only because
    // "publishes the store" put that list on SHELF at run time. The readers
    // of STORE run because "publishes the store" reads SHELF and writes STORE.
    assert_eq!(
        indirection("        xs.push(\"x\");\n", "        xs.push(\"y\");\n"),
        STORE_TESTS
    );
}

#[test]
fn an_unrelated_edit_selects_none_of_the_indirection_tests() {
    assert_eq!(
        indirection("    assert.equal(1, 1)\n", "    assert.equal(2, 2)\n"),
        ["unrelated"]
    );
}

// Regressions: each case below is a change that a red-team pass found the
// selection skipped, although the test's result changed when run.

#[test]
fn a_stdlib_wrapper_over_file_io_is_a_file_writer() {
    // `baml.csv.write` is BAML code over `baml.fs`; the effect comes from the
    // builtin at the bottom of its body.
    let base = r#"
class Row {
    v: string,
}

test "writes with csv" {
    baml.csv.write("shared.csv", [Row { v: "a" }]);
    assert.is_true(true)
}

test "reads the file" {
    assert.equal(baml.fs.read("shared.csv"), "v\na\n")
}

test "plain" {
    assert.equal(1, 1)
}
"#;
    let head = edit(base, "Row { v: \"a\" }", "Row { v: \"b\" }");
    assert_eq!(selected(base, &head), ["reads the file", "writes with csv"]);
}

#[test]
fn iterating_calls_the_iterators_next_without_a_call_expression() {
    // A `for` loop calls `iter` and `next` implicitly; the file write in
    // `next` must still count for the test that loops.
    let base = r#"
class Writer {
    pos: int,

    implements baml.iter.Iterable {
        type Item = int
        type Error = never

        function iter(self) -> baml.iter.Iterator<Item = int, Error = never> throws never {
            self
        }
    }

    implements baml.iter.Iterator {
        type Item = int
        type Error = never

        function next(self) -> int | baml.iter.Done throws never {
            baml.fs.write("shared.txt", "x") catch (e) { _ => null };
            if (self.pos >= 1) {
                return baml.iter.Done {  };
            }
            self.pos += 1;
            return self.pos;
        }
    }
}

test "iterates" {
    for (let x in Writer { pos: 0 }) { }
    assert.equal(2, 2)
}

test "reads the file" {
    assert.equal(baml.fs.read("shared.txt") catch (e) { _ => "" }, "x")
}

test "plain" {
    assert.equal(1, 1)
}
"#;
    let head = edit(base, "assert.equal(2, 2)", "assert.equal(3, 3)");
    assert_eq!(selected(base, &head), ["iterates", "reads the file"]);
}

#[test]
fn tests_that_read_the_clock_randomness_or_the_task_table_always_run() {
    // Each reads state outside the source that can differ between runs: the
    // clock, the random source, and the engine's table of live tasks.
    let program = r#"
test "reads the clock" {
    let t = baml.time.Instant.now();
    assert.is_true(true)
}

test "draws a number" {
    assert.is_true(int.random(0, 10) < 10)
}

test "inspects tasks" {
    assert.is_true(baml.future._task_report(0).length() >= 0)
}

test "draws through the interface" {
    let rng: baml.random.Rng = baml.random.SystemRandom.get();
    assert.is_true(rng.random_int() != 0 || true)
}

test "plain" {
    assert.equal(1, 1)
}
"#;
    assert_eq!(
        selected(program, program),
        [
            "draws a number",
            "draws through the interface",
            "inspects tasks",
            "reads the clock"
        ]
    );
}

const ORDERED_TESTSETS: &str = r#"
const LOG: string[] = [];

testset "second" {
    LOG.push("second");
    test "t2" {
        assert.is_true(true)
    }
}

testset "first" {
    LOG.push("first");
    test "t1" {
        assert.is_true(true)
    }
}

test "order" {
    assert.equal(LOG[0], "first")
}

test "pure" {
    assert.equal(1, 1)
}
"#;

#[test]
fn reordering_testsets_that_write_shared_state_selects_its_readers() {
    // Testset bodies run in file order, so swapping two that push to `LOG`
    // changes what `order` reads.
    let first = "testset \"first\" {\n    LOG.push(\"first\");\n    test \"t1\" {\n        assert.is_true(true)\n    }\n}\n\n";
    let head = edit(ORDERED_TESTSETS, first, "");
    let head = edit(
        &head,
        "testset \"second\"",
        &format!("{first}testset \"second\""),
    );
    assert_eq!(selected(ORDERED_TESTSETS, &head), ["order", "t1", "t2"]);
}

#[test]
fn a_panic_location_reached_through_the_stdlib_is_position_sensitive() {
    // `all_settled` turns a panic into a value whose text names the line.
    let base = r#"function boom() -> int {
    [][0]
}

test "settled" {
    let rs = await baml.future.all_settled([spawn { boom() }]);
    assert.is_true(`${rs}`.includes("line 2"))
}

test "plain" {
    assert.equal(1, 1)
}
"#;
    let head = format!("\n{base}");
    assert_eq!(selected(base, &head), ["settled"]);
}

#[test]
fn adding_a_class_before_another_selects_tests_hashing_the_other() {
    // A value's structural hash includes its class's index in the package.
    let base = r#"class P { x int }

test "hash" {
    let s = baml.hash.DefaultHasher.new();
    P { x: 1 }.hash(s);
    assert.equal(s.finish(), 1)
}

test "plain" {
    assert.equal(1, 1)
}
"#;
    let head = format!("class Z {{ y int }}\n\n{base}");
    assert_eq!(selected(base, &head), ["hash"]);
}

#[test]
fn swapping_two_classes_selects_tests_listing_the_package() {
    // `current().classes()` lists classes in declaration order.
    let base = r#"class Alpha { a int }

class Beta { b int }

test "order" {
    let names = reflect.Package.current().classes().keys().collect();
    assert.equal(names[0], "root.Alpha")
}

test "plain" {
    assert.equal(1, 1)
}
"#;
    let head = edit(
        base,
        "class Alpha { a int }\n\nclass Beta { b int }",
        "class Beta { b int }\n\nclass Alpha { a int }",
    );
    assert_eq!(selected(base, &head), ["order"]);
}

#[test]
fn a_test_that_reads_files_reruns_on_any_source_edit() {
    // It can read the project's own `.baml` files.
    let base = r#"function answer() -> int {
    1
}

test "reads source" {
    let src = baml.fs.read("baml_src/main.baml");
    assert.is_true(src.includes("    1\n"))
}

test "plain" {
    assert.equal(1, 1)
}
"#;
    let head = edit(base, "    1\n}", "    2\n}");
    assert_eq!(selected(base, &head), ["reads source"]);
    // A comment edit changes no code the test reaches, so the reason says
    // why it runs.
    let head = format!("// a note\n{base}");
    assert_eq!(
        reasons(base, &head),
        [(
            "reads source".to_string(),
            Reason::HasEffects {
                effects: vec!["FsRead".to_string()],
                unannotated_rust: vec![],
            }
        )]
    );
}

#[test]
fn a_keyword_namespace_segment_is_part_of_the_path() {
    // `root.class.Al` names `Al` in `class/`, though `class` is a keyword.
    let main = r#"class C {
  v: root.class.Al,
}

test "decode" {
  let r = baml.json.decode<C>("{\"v\": \"a\"}") catch (e) { _ => null };
  assert.is_true(r != null)
}

test "plain" {
  assert.equal(1, 1)
}
"#;
    assert_eq!(
        selected_files(
            &[("main.baml", main), ("class/c.baml", "type Al = int;\n")],
            &[("main.baml", main), ("class/c.baml", "type Al = string;\n")],
        ),
        ["decode"]
    );
}

const MINUS: &str = r#"function f(a: int) -> int {
    a
    - 1
}

test "minus" {
    assert.equal(f(5), 4)
}

test "plain" {
    assert.equal(1, 1)
}
"#;

#[test]
fn whitespace_after_a_line_opening_minus_changes_the_parse() {
    // `- 1` on its own line subtracts; `-1` is a new statement.
    let head = edit(MINUS, "    - 1\n", "    -1\n");
    assert_eq!(selected(MINUS, &head), ["minus"]);
    let base = head;
    let head = edit(&base, "    -1\n", "    -/* c */1\n");
    assert_eq!(selected(&base, &head), ["minus"]);
}

#[test]
fn a_block_comment_spanning_lines_counts_as_a_line_break() {
    let base = edit(MINUS, "    a\n    - 1\n", "    a /* c */ -1\n");
    let head = edit(&base, "/* c */", "/* c\n    */");
    assert_eq!(selected(&base, &head), ["minus"]);
}

#[test]
fn reindenting_a_function_selects_nothing() {
    let head = edit(MINUS, "    a\n    - 1\n", "        a\n        - 1\n");
    assert_eq!(selected(MINUS, &head), Vec::<String>::new());
}

// ─── Cross-package & Rust impact ────────────────────────────────────────────

fn multi_package_world(
    dep_files: &[(&str, &str)],
    app_files: &[(&str, &str)],
) -> (ProjectDatabase, SourceRoot, SourceRoot) {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let dep = db
        .add_source_root(
            SourceRootSpec::new("/impact/dep", SourceRootKind::Workspace)
                .named(baml_base::Name::new("dep")),
        )
        .expect("dep root");
    let app = db
        .add_source_root(
            SourceRootSpec::new("/impact/app", SourceRootKind::Workspace)
                .named(baml_base::Name::new("app")),
        )
        .expect("app root");
    assert!(
        db.replace_dependencies(vec![(
            app,
            vec![baml_base::Dependency {
                name: baml_base::Name::new("dep"),
                root: dep,
            }],
        )])
        .is_empty()
    );
    let load = |db: &mut ProjectDatabase, root: SourceRoot, base: &str, files: &[(&str, &str)]| {
        let owned: Vec<(PathBuf, &str)> = files
            .iter()
            .map(|(p, t)| (Path::new(base).join(p), *t))
            .collect();
        db.set_root_files(root, owned.iter().map(|(p, t)| (p.as_path(), *t)))
            .unwrap();
    };
    load(&mut db, dep, "/impact/dep", dep_files);
    load(&mut db, app, "/impact/app", app_files);
    if let Err(e) = CheckedWorld::collect(&db, app) {
        panic!("multi-package world must compile:\n{:#?}", e.errors());
    }
    (db, app, dep)
}

#[test]
fn cross_package_prunes_unrelated_tests_and_tracks_dep_edits() {
    let dep_base = r#"
function alpha(x: int) -> int { x + 1 }
function beta(x: int) -> int { x * 2 }
test "dep own test" { assert.equal(alpha(1), 2) }
"#;
    let app_code = r#"
test "uses alpha" { assert.equal(dep.alpha(2), 3) }
test "uses beta" { assert.equal(dep.beta(2), 4) }
test "pure local" { assert.equal(1 + 1, 2) }
"#;
    let (mut db, app, dep) =
        multi_package_world(&[("lib.baml", dep_base)], &[("main.baml", app_code)]);
    let base_snap = ImpactGraph::build(&db, app).snapshot();
    assert!(
        base_snap.incomplete.is_empty(),
        "source dependency should not mark incomplete: {:?}",
        base_snap.incomplete
    );

    // No change -> 0 tests selected (no longer Selection::All!).
    assert_eq!(
        names(&select(&base_snap, &base_snap, &Assumptions::default())),
        Vec::<String>::new()
    );

    // Edit only `dep.alpha` -> only "uses alpha" runs!
    let dep_edit_alpha = edit(dep_base, "x + 1", "x + 10");
    db.set_root_files(
        dep,
        [(Path::new("/impact/dep/lib.baml"), dep_edit_alpha.as_str())],
    )
    .unwrap();
    let head_snap = ImpactGraph::build(&db, app).snapshot();
    assert_eq!(
        names(&select(&base_snap, &head_snap, &Assumptions::default())),
        ["uses alpha"]
    );

    // Edit only the dependency's own `test` block -> 0 app tests selected!
    let dep_edit_test = edit(
        dep_base,
        "assert.equal(alpha(1), 2)",
        "assert.equal(alpha(2), 3)",
    );
    db.set_root_files(
        dep,
        [(Path::new("/impact/dep/lib.baml"), dep_edit_test.as_str())],
    )
    .unwrap();
    let head_test_snap = ImpactGraph::build(&db, app).snapshot();
    assert_eq!(
        names(&select(
            &base_snap,
            &head_test_snap,
            &Assumptions::default()
        )),
        Vec::<String>::new()
    );
}

#[test]
fn cross_package_dep_test_before_declaration_does_not_taint_following_fn() {
    // Dependency `test` placed BEFORE `function beta` (between `alpha` and `beta`):
    // editing only the dependency test must NOT fold into `beta`'s prefix fingerprint.
    let dep_base = r#"
function alpha(x: int) -> int { x + 1 }

test "dep own test" { assert.equal(alpha(1), 2) }

function beta(x: int) -> int { x * 2 }
"#;
    let app_code = r#"
test "uses alpha" { assert.equal(dep.alpha(2), 3) }
test "uses beta" { assert.equal(dep.beta(2), 4) }
test "pure local" { assert.equal(1 + 1, 2) }
"#;
    let (mut db, app, dep) =
        multi_package_world(&[("lib.baml", dep_base)], &[("main.baml", app_code)]);
    let base_snap = ImpactGraph::build(&db, app).snapshot();

    let dep_edit_test = edit(
        dep_base,
        "assert.equal(alpha(1), 2)",
        "assert.equal(alpha(99), 100)",
    );
    db.set_root_files(
        dep,
        [(Path::new("/impact/dep/lib.baml"), dep_edit_test.as_str())],
    )
    .unwrap();
    let head_snap = ImpactGraph::build(&db, app).snapshot();
    assert_eq!(
        names(&select(&base_snap, &head_snap, &Assumptions::default())),
        Vec::<String>::new(),
        "editing a dependency test placed before `beta` must not select callers of `beta`"
    );
}

#[test]
fn cross_package_mutable_global_couples_app_tests() {
    let dep_base = r#"
class Box {
    value: int,
}
const shared: Box = Box { value: 1 };
function bump() -> int {
    shared.value = shared.value + 1;
    shared.value
}
function peek() -> int { shared.value }
"#;
    let app_code = r#"
function helper() -> int { 1 }
test "writer" { assert.is_true(dep.bump() > helper()) }
test "reader" { assert.is_true(dep.peek() >= 1) }
test "pure" { assert.equal(1, 1) }
"#;
    let (mut db, app, _) =
        multi_package_world(&[("lib.baml", dep_base)], &[("main.baml", app_code)]);
    let base_snap = ImpactGraph::build(&db, app).snapshot();
    let app_edit = edit(
        app_code,
        "function helper() -> int { 1 }",
        "function helper() -> int { 2 }",
    );
    db.set_root_files(
        app,
        [(Path::new("/impact/app/main.baml"), app_edit.as_str())],
    )
    .unwrap();
    let head_snap = ImpactGraph::build(&db, app).snapshot();
    // Editing helper changes "writer", which shares dep's mutable global `shared` with "reader".
    assert_eq!(
        names(&select(&base_snap, &head_snap, &Assumptions::default())),
        ["reader", "writer"]
    );
}

#[test]
fn rust_impact_tier1_and_tier2_prune_pure_and_untouched_rust_tests() {
    use std::collections::BTreeSet;

    use baml_test_impact::{PackageRustImpact, RustImpact};

    let code = r#"
//baml:effects none
rust function fast_hash(s: string) -> string

//baml:effects none
//rust:async
rust function async_parse(s: string) -> int

rust class Counter {
    //baml:effects none
    rust function create() -> Counter
    //baml:effects none
    rust function inc(self) -> int
}

test "pure baml" { assert.equal(1 + 2, 3) }
test "uses hash" { assert.equal(fast_hash("a"), "a") }
test "uses async parse" { assert.equal(async_parse("1"), 1) }
test "uses counter" {
    let c = Counter.create();
    assert.equal(c.inc(), 1)
}
"#;
    let mut world = World::new();
    world.load(&[("main.baml", code)]);
    assert!(world.compiles(), "{}", world.errors());
    let base_snap = ImpactGraph::build(&world.db, world.root).snapshot();

    // Clean Rust + no BAML changes -> 0 tests selected (including //rust:async + //baml:effects none!).
    assert_eq!(
        names(&select(&base_snap, &base_snap, &Assumptions::default())),
        Vec::<String>::new()
    );

    // Tier 1 (DirtyAll): selects all Rust-calling tests, prunes "pure baml".
    let mut tier1 = RustImpact::default();
    tier1
        .packages
        .insert(world.root, PackageRustImpact::DirtyAll);
    let tier1_snap = ImpactGraph::build_with_rust(&world.db, world.root, &tier1).snapshot();
    assert_eq!(
        names(&select(&base_snap, &tier1_snap, &Assumptions::default())),
        ["uses async parse", "uses counter", "uses hash"]
    );

    // Tier 2 (DirtyItems: only root.fast_hash): selects ONLY "uses hash"!
    let mut tier2_hash = RustImpact::default();
    tier2_hash.packages.insert(
        world.root,
        PackageRustImpact::DirtyItems(BTreeSet::from(["root.fast_hash".to_string()])),
    );
    let tier2_hash_snap =
        ImpactGraph::build_with_rust(&world.db, world.root, &tier2_hash).snapshot();
    assert_eq!(
        names(&select(
            &base_snap,
            &tier2_hash_snap,
            &Assumptions::default()
        )),
        ["uses hash"]
    );

    // Tier 2 (DirtyItems: only root.Counter.inc): selects ONLY "uses counter"!
    let mut tier2_counter = RustImpact::default();
    tier2_counter.packages.insert(
        world.root,
        PackageRustImpact::DirtyItems(BTreeSet::from(["root.Counter.inc".to_string()])),
    );
    let tier2_counter_snap =
        ImpactGraph::build_with_rust(&world.db, world.root, &tier2_counter).snapshot();
    assert_eq!(
        names(&select(
            &base_snap,
            &tier2_counter_snap,
            &Assumptions::default()
        )),
        ["uses counter"]
    );
}

#[test]
fn unannotated_rust_function_is_recorded_on_reason() {
    let dep_code = r#"
rust function dep_mystery(x: int) -> int
"#;
    let app_code = r#"
rust function local_mystery(x: int) -> int

//baml:effects none
rust function local_pure(x: int) -> int

test "calls local" { assert.equal(local_mystery(1), 1) }
test "calls dep" { assert.equal(dep.dep_mystery(1), 1) }
test "calls pure" { assert.equal(local_pure(1), 1) }
"#;
    let (db, app, _) = multi_package_world(&[("lib.baml", dep_code)], &[("main.baml", app_code)]);
    let snap = ImpactGraph::build(&db, app).snapshot();
    let Selection::Some(sel) = select(&snap, &snap, &Assumptions::default()) else {
        panic!("expected narrowed selection");
    };
    let by_name: std::collections::BTreeMap<String, Reason> = sel
        .reasons
        .into_iter()
        .map(|(k, v)| (test_name(&k), v))
        .collect();
    assert!(!by_name.contains_key("calls pure"));
    match &by_name["calls local"] {
        Reason::HasEffects {
            unannotated_rust, ..
        } => assert_eq!(unannotated_rust, &["root.local_mystery"]),
        other => panic!("unexpected reason: {other:?}"),
    }
    match &by_name["calls dep"] {
        Reason::HasEffects {
            unannotated_rust, ..
        } => assert_eq!(unannotated_rust, &["dep.dep_mystery"]),
        other => panic!("unexpected reason: {other:?}"),
    }
}

#[test]
fn workspace_impact_graph_matches_single_package_and_isolates_siblings() {
    use baml_test_impact::{RustImpact, WorkspaceImpactGraph};

    let shared_code = r#"
function double(x: int) -> int { x * 2 }
function triple(x: int) -> int { x * 3 }
"#;
    let app_a_code = r#"
test "a_double" { assert.equal(shared.double(2), 4) }
test "a_local" { assert.equal(1 + 1, 2) }
"#;
    let app_b_code = r#"
test "b_triple" { assert.equal(shared.triple(2), 6) }
test "b_local" { assert.equal(2 + 2, 4) }
"#;
    let app_c_code = r#"
const C_STATE: int[] = [1];
function mutate_c() -> int {
    C_STATE.push(2);
    C_STATE.length()
}
test "c_mutates" { assert.is_true(mutate_c() > 0) }
"#;

    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let shared = db
        .add_source_root(
            SourceRootSpec::new("/ws/packages/shared", SourceRootKind::Dependency)
                .named(baml_base::Name::new("shared")),
        )
        .unwrap();
    let app_a = db
        .add_source_root(SourceRootSpec::new("/ws/apps/a", SourceRootKind::Workspace))
        .unwrap();
    let app_b = db
        .add_source_root(SourceRootSpec::new("/ws/apps/b", SourceRootKind::Workspace))
        .unwrap();
    let app_c = db
        .add_source_root(SourceRootSpec::new("/ws/apps/c", SourceRootKind::Workspace))
        .unwrap();
    db.add_dependency(
        app_a,
        baml_db::Dependency {
            name: baml_base::Name::new("shared"),
            root: shared,
        },
    )
    .unwrap();
    db.add_dependency(
        app_b,
        baml_db::Dependency {
            name: baml_base::Name::new("shared"),
            root: shared,
        },
    )
    .unwrap();
    db.set_root_files(
        shared,
        [(Path::new("/ws/packages/shared/lib.baml"), shared_code)],
    )
    .unwrap();
    db.set_root_files(app_a, [(Path::new("/ws/apps/a/main.baml"), app_a_code)])
        .unwrap();
    db.set_root_files(app_b, [(Path::new("/ws/apps/b/main.baml"), app_b_code)])
        .unwrap();
    db.set_root_files(app_c, [(Path::new("/ws/apps/c/main.baml"), app_c_code)])
        .unwrap();

    let ws_graph = WorkspaceImpactGraph::build(&db, &[app_a, app_b, app_c], &RustImpact::default());
    for root in [app_a, app_b, app_c] {
        let single = ImpactGraph::build(&db, root).snapshot();
        let projected = ws_graph.snapshot_for(root);
        assert_eq!(projected, single, "snapshot mismatch for workspace root");
    }

    // Editing sibling `app_c` must not affect `app_a` or `app_b`.
    let base_a = ws_graph.snapshot_for(app_a);
    let base_b = ws_graph.snapshot_for(app_b);
    let app_c_edited = edit(app_c_code, "C_STATE.push(2);", "C_STATE.push(3);");
    db.set_root_files(
        app_c,
        [(Path::new("/ws/apps/c/main.baml"), app_c_edited.as_str())],
    )
    .unwrap();
    let ws_after = WorkspaceImpactGraph::build(&db, &[app_a, app_b, app_c], &RustImpact::default());
    assert_eq!(
        names(&select(
            &base_a,
            &ws_after.snapshot_for(app_a),
            &Assumptions::default()
        )),
        Vec::<String>::new()
    );
    assert_eq!(
        names(&select(
            &base_b,
            &ws_after.snapshot_for(app_b),
            &Assumptions::default()
        )),
        Vec::<String>::new()
    );
    assert_eq!(
        names(&select(
            &ws_graph.snapshot_for(app_c),
            &ws_after.snapshot_for(app_c),
            &Assumptions::default()
        )),
        ["c_mutates"]
    );
}

#[test]
fn nested_testset_three_levels_prunes_siblings_and_handles_dynamic_loops() {
    use baml_test_impact::RunFilter;

    let base = r#"
function f1() -> int { 1 }
function f2() -> int { 2 }
function f3() -> int { 3 }
function flag() -> bool { true }

testset "outer" {
    testset "mid_a" {
        test "a1" { assert.equal(f1(), 1) }
        test "a2" { assert.equal(f2(), 2) }
    }
    testset "mid_b" {
        test "b1" { assert.equal(f3(), 3) }
        for (let x in [10, 20]) {
            test "dyn" { assert.is_true(x > 0) }
        }
    }
}
"#;
    // 1. Editing f1 selects ONLY a1; outer -> [mid_a], mid_a -> [a1], mid_b is Skip.
    let head = edit(
        base,
        "function f1() -> int { 1 }",
        "function f1() -> int { 1 + 0 }",
    );
    let (before, after) = snapshots(&[("main.baml", base)], &[("main.baml", &head)]);
    let Selection::Some(sel) = select(&before, &after, &Assumptions::default()) else {
        panic!("expected narrowed selection");
    };
    assert_eq!(names(&Selection::Some(sel.clone())), ["a1"]);
    assert_eq!(sel.sites.len(), 1, "only top-level `outer` site retained");
    assert_eq!(
        sel.nested_only.len(),
        2,
        "outer and mid_a should both have Only filters: {:?}",
        sel.nested_only
    );
    assert!(
        sel.site_filters.values().any(|f| *f == RunFilter::Skip),
        "mid_b must be skipped: {:?}",
        sel.site_filters
    );

    // 2. Adding a new test inside mid_a selects ONLY the added test, not a1/a2.
    let head_add = edit(
        base,
        "test \"a2\" { assert.equal(f2(), 2) }",
        "test \"a2\" { assert.equal(f2(), 2) }\n        test \"a3\" { assert.equal(3, 3) }",
    );
    assert_eq!(selected(base, &head_add), ["a3"]);

    // 3. Editing the loop bound in mid_b marks mid_b dirty (All), selecting b1 + dyn, NOT a1/a2.
    let head_loop = edit(base, "[10, 20]", "[10, 20, 30]");
    assert_eq!(selected(base, &head_loop), ["b1", "dyn"]);

    // 4. Wrapping a1 in an `if (flag())` edits `mid_a`'s collector -> selects mid_a's
    //    children (`a1`, `a2`), while still pruning `mid_b` (`b1`, `dyn`).
    let head_cf = edit(
        base,
        "test \"a1\" { assert.equal(f1(), 1) }",
        "if (flag()) { test \"a1\" { assert.equal(f1(), 1) } }",
    );
    assert_eq!(selected(base, &head_cf), ["a1", "a2"]);
}

#[test]
fn typed_ast_reads_vs_writes_on_mutable_globals() {
    let base = r#"
const CFG: int[] = [1, 2];

function read_first() -> int { CFG[0] }
function read_second() -> int { CFG[1] }
function write_cfg() -> int {
    CFG.push(3);
    CFG.length()
}

test "reader_1" { assert.equal(read_first(), 1) }
test "reader_2" { assert.equal(read_second(), 2) }
test "writer" { assert.is_true(write_cfg() > 0) }
test "pure" { assert.equal(1, 1) }
"#;
    // Editing reader_1 selects reader_1 + writer (RequiredWriter), pruning reader_2 and pure!
    let edit_r1 = edit(
        base,
        "function read_first() -> int { CFG[0] }",
        "function read_first() -> int { CFG[0] + 0 }",
    );
    let sel_r1 = reasons(base, &edit_r1);
    let names_r1: Vec<&str> = sel_r1.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names_r1, ["reader_1", "writer"]);
    assert!(matches!(sel_r1[1].1, Reason::RequiredWriter { .. }));

    // Editing writer selects writer + reader_1 + reader_2 (forward W->R), pruning pure!
    let edit_w = edit(base, "CFG.push(3);", "CFG.push(4);");
    assert_eq!(selected(base, &edit_w), ["reader_1", "reader_2", "writer"]);

    // Read-only mutable global (no writer anywhere): editing reader_1 prunes reader_2!
    let ro_base = r#"
const TABLE: int[] = [10, 20];
test "r1" { assert.equal(TABLE[0], 10) }
test "r2" { assert.equal(TABLE[1], 20) }
"#;
    let ro_edit = edit(ro_base, "TABLE[0], 10", "TABLE[0] + 0, 10");
    assert_eq!(selected(ro_base, &ro_edit), ["r1"]);
}

#[test]
fn captured_local_and_local_lambda_writes_couple_siblings_precisely() {
    let base = r#"
testset "box" {
    let count = 0;
    let bump = () -> { count += 1 };

    test "w" {
        bump();
        assert.is_true(true)
    }
    test "r" {
        assert.is_true(count >= 0)
    }
    test "indep" {
        assert.equal(1, 1)
    }
}
"#;
    // Editing `w` couples `r` (shares captured local `count`), prunes `indep`.
    let edit_w = edit(base, "assert.is_true(true)", "assert.is_true(1 == 1)");
    assert_eq!(selected(base, &edit_w), ["r", "w"]);

    // Editing `r` requires `w` (RequiredWriter for `count`), prunes `indep`.
    let edit_r = edit(base, "count >= 0", "count >= -1");
    assert_eq!(selected(base, &edit_r), ["r", "w"]);

    // Editing `indep` selects ONLY `indep`.
    let edit_indep = edit(base, "assert.equal(1, 1)", "assert.equal(2, 2)");
    assert_eq!(selected(base, &edit_indep), ["indep"]);
}

#[test]
fn global_writing_clean_testset_collector_drops_clean_children() {
    use baml_test_impact::RunFilter;

    let base = r#"
const LOG: string[] = [];

testset "setup" {
    LOG.push("init");
    test "clean_child" { assert.equal(1, 1) }
}

test "reader" { assert.equal(LOG.length(), 1) }
"#;
    let head = edit(base, "LOG.length(), 1", "LOG.length() + 0, 1");
    let (before, after) = snapshots(&[("main.baml", base)], &[("main.baml", &head)]);
    let Selection::Some(sel) = select(&before, &after, &Assumptions::default()) else {
        panic!("expected narrowed selection");
    };
    // `clean_child` must NOT be selected, while `setup` collector runs with Only({}).
    assert!(
        !sel.reasons.keys().any(|k| k.contains("clean_child")),
        "clean_child should be dropped: {:?}",
        sel.reasons
    );
    assert!(
        sel.reasons.keys().any(|k| k.contains("reader")),
        "reader must be selected: {:?}",
        sel.reasons
    );
    assert!(
        sel.site_filters
            .values()
            .any(|f| matches!(f, RunFilter::Only(set) if set.is_empty())),
        "clean global-writing collector should get RunFilter::Only({{}}): {:?}",
        sel.site_filters
    );
}

#[test]
fn split_external_domains_decouple_fs_from_lock() {
    let base = r#"
//baml:effects FsWrite
rust function write_file(p: string) -> int

//baml:effects FsRead
rust function read_file(p: string) -> int

//baml:effects Lock
rust function take_lock(k: string) -> int

test "fs_writer" { assert.equal(write_file("a"), 1) }
test "fs_reader" { assert.equal(read_file("a"), 1) }
test "lock_user" { assert.equal(take_lock("k"), 1) }
"#;
    // Editing fs_writer selects fs_writer + fs_reader ($external-fs), pruning lock_user ($external-lock)!
    let head = edit(base, "write_file(\"a\")", "write_file(\"b\")");
    assert_eq!(selected(base, &head), ["fs_reader", "fs_writer"]);
}

#[test]
fn custom_runner_testset_retains_all_children_when_dirty_and_skips_when_clean() {
    use baml_test_impact::RunFilter;

    let base = r#"
testset "ordered" with testing.Sequential() {
    test "t1" { assert.equal(1, 1) }
    test "t2" { assert.equal(2, 2) }
}
test "other" { assert.equal(3, 3) }
"#;
    // Editing `other` skips `ordered`, `t1`, and `t2`.
    let edit_other = edit(base, "equal(3, 3)", "equal(4, 4)");
    assert_eq!(selected(base, &edit_other), ["other"]);

    // Editing `t1` inside custom-runner `ordered` selects BOTH `t1` and `t2` (RunFilter::All).
    let edit_t1 = edit(base, "equal(1, 1)", "equal(10, 10)");
    let (before, after) = snapshots(&[("main.baml", base)], &[("main.baml", &edit_t1)]);
    let Selection::Some(sel) = select(&before, &after, &Assumptions::default()) else {
        panic!("expected narrowed selection");
    };
    assert_eq!(names(&Selection::Some(sel.clone())), ["t1", "t2"]);
    assert!(
        sel.site_filters.values().any(|f| *f == RunFilter::All),
        "custom-runner container must get RunFilter::All: {:?}",
        sel.site_filters
    );

    // Deleting `t1` inside custom-runner `ordered` still selects `t2`.
    let del_t1 = edit(base, "    test \"t1\" { assert.equal(1, 1) }\n", "");
    assert_eq!(selected(base, &del_t1), ["t2"]);
}

#[test]
fn nested_custom_runner_propagates_dirty_deletion_and_backward_writers() {
    use baml_test_impact::RunFilter;

    // Bug 1a & 1b: Outer custom runner wraps ordinary inner testset.
    let base = r#"
testset "outer" with testing.Sequential() {
    testset "inner" {
        test "t1" { assert.equal(1, 1) }
        test "t2" { assert.equal(2, 2) }
    }
}
"#;
    // Editing `t1` must mark BOTH `outer` and `inner` RunFilter::All and select `t2`.
    let edit_t1 = edit(base, "equal(1, 1)", "equal(10, 10)");
    let (before, after) = snapshots(&[("main.baml", base)], &[("main.baml", &edit_t1)]);
    let Selection::Some(sel) = select(&before, &after, &Assumptions::default()) else {
        panic!("expected narrowed selection");
    };
    assert_eq!(names(&Selection::Some(sel.clone())), ["t1", "t2"]);
    assert!(
        sel.nested_only.is_empty(),
        "ordinary inner testset under custom runner must NOT be filtered to Only: {:?}",
        sel.nested_only
    );
    assert!(
        sel.site_filters.values().all(|f| *f == RunFilter::All),
        "both outer and inner must get RunFilter::All: {:?}",
        sel.site_filters
    );

    // Deleting `t1` must still select `t2`!
    let del_t1 = edit(base, "        test \"t1\" { assert.equal(1, 1) }\n", "");
    assert_eq!(selected(base, &del_t1), ["t2"]);

    // Bug 1c: Clean custom-runner testset pulled in by a backward writer for `G`
    // also executes sibling `r_H`, so `w_H` must be pulled in as a backward writer!
    let bug1c = r#"
const G: int[] = [];
const H: int[] = [];

test "w_H" { H.push(1); }

testset "outer" with testing.Sequential() {
    testset "inner" {
        test "w_G" { G.push(1); }
        test "r_H" { assert.equal(H.length(), 1) }
    }
}

test "r_G" { assert.equal(G.length(), 1) }
"#;
    let edit_rg = edit(bug1c, "G.length(), 1", "G.length() + 0, 1");
    assert_eq!(selected(bug1c, &edit_rg), ["r_G", "r_H", "w_G", "w_H"]);
}

#[test]
fn captured_local_dotted_path_and_transitive_helper_mutation() {
    // Dotted path `xs.push(...)` / `xs.length()` AND transitive helper `push_one(xs)`.
    let base = r#"
function push_one(arr: int[]) -> void {
    arr.push(1);
}

testset "cap_methods" {
    let xs: int[] = [];
    test "direct_push" { xs.push(1); }
    test "reader" { assert.equal(xs.length(), 1) }
    test "unrelated" { assert.equal(1, 1) }
}

testset "cap_helper" {
    let ys: int[] = [];
    test "helper_push" { push_one(ys); }
    test "helper_reader" { assert.equal(ys.length(), 1) }
}
"#;
    // Editing `direct_push` selects `reader` (not `unrelated`).
    let edit_direct = edit(base, "xs.push(1);", "xs.push(2);");
    assert_eq!(selected(base, &edit_direct), ["direct_push", "reader"]);

    // Editing `push_one` selects BOTH `helper_push` AND `helper_reader`!
    let edit_helper = edit(base, "arr.push(1);", "arr.push(99);");
    assert_eq!(
        selected(base, &edit_helper),
        ["helper_push", "helper_reader"]
    );

    // Editing `helper_reader` pulls in `helper_push` via backward closure!
    let edit_hreader = edit(base, "ys.length(), 1", "ys.length() + 0, 1");
    assert_eq!(
        selected(base, &edit_hreader),
        ["helper_push", "helper_reader"]
    );
}

#[test]
fn captured_local_aliases_for_loop_and_collector_lambda_methods() {
    let base = r#"
testset "aliases" {
    let xs: int[] = [0];
    let ys = xs;
    test "write_alias" { ys[0] = 1; }
    test "read_orig" { assert.equal(xs[0], 1) }
}

testset "for_loop" {
    for (let zs in [[0]]) {
        test "loop_write" { zs[0] = 1; }
        test "loop_read" { assert.equal(zs[0], 1) }
    }
}

testset "lambda_method" {
    let items: int[] = [];
    let add = () -> void { items.push(1); };
    test "call_add" { add(); }
    test "check_items" { assert.equal(items.length(), 1) }
}
"#;
    let edit_alias = edit(base, "ys[0] = 1;", "ys[0] = 2;");
    assert_eq!(selected(base, &edit_alias), ["read_orig", "write_alias"]);

    let edit_loop = edit(base, "zs[0] = 1;", "zs[0] = 2;");
    assert_eq!(selected(base, &edit_loop), ["loop_read", "loop_write"]);

    let edit_lambda = edit(base, "add();", "add(); add();");
    assert_eq!(selected(base, &edit_lambda), ["call_add", "check_items"]);
}

#[test]
fn phase_ordering_for_escaping_collector_and_dynamic_test_name() {
    // Bug 3a: imperative/escaping testset registers a Phase-2 test reading `G`,
    // written by a Phase-2 test `writer`.
    let esc_base = r#"
const G: int[] = [];

testset "imperative" {
    let reg = testing.registry();
    reg.collector.register_test("dyn", () -> void { assert.equal(G.length(), 1) }, null);
}

test "writer" { G.push(1); }
"#;
    let edit_writer = edit(esc_base, "G.push(1);", "G.push(2);");
    let (before, after) = snapshots(&[("main.baml", esc_base)], &[("main.baml", &edit_writer)]);
    let Selection::Some(sel) = select(&before, &after, &Assumptions::default()) else {
        panic!("expected narrowed selection");
    };
    assert!(
        sel.reasons.keys().any(|k| k.contains("imperative")),
        "editing Phase-2 writer must taint escaping Phase-1/2 testset: {:?}",
        sel.reasons
    );
    assert!(
        sel.reasons.keys().any(|k| k.contains("writer")),
        "writer must be selected: {:?}",
        sel.reasons
    );

    // Bug 3c: dynamic test name expression mutates `G` during Phase 1 registration,
    // observed by collector `outer`'s Phase 1 setup!
    let dyn_name_base = r#"
const G: int[] = [];
function mk_name() -> string { G.push(1); "t1" }

testset "outer" {
    test mk_name() { assert.equal(1, 1) }
    let n = G.length();
    test "check" { assert.equal(n, 1) }
}
"#;
    let edit_mk = edit(dyn_name_base, "G.push(1);", "G.push(2);");
    let sel = selected(dyn_name_base, &edit_mk);
    assert!(
        sel.iter().any(|s| s.contains("check")),
        "editing Phase-1 dynamic test name expression must taint enclosing testset and its children: {sel:?}"
    );

    // Compound string expression `"a" + mk_name() + "b"` starts and ends with `"`
    // yet executes `mk_name()` during Phase 1 registration!
    let compound_name_base =
        dyn_name_base.replace("test mk_name()", "test (\"a\" + mk_name() + \"b\")");
    let edit_compound = edit(&compound_name_base, "G.push(1);", "G.push(2);");
    let sel_compound = selected(&compound_name_base, &edit_compound);
    assert!(
        sel_compound.iter().any(|s| s.contains("check")),
        "compound Phase-1 test name expression must taint enclosing testset: {sel_compound:?}"
    );
}

#[test]
fn nested_testset_alias_and_dotted_helper_field_assignment_couple_readers() {
    // Nested testset aliases an outer captured array (`let b = a; b[0] = 1`).
    let alias_base = r#"
testset "outer" {
    let a: int[] = [0];
    testset "inner" {
        let b = a;
        test "nested_writer" { b[0] = 1; }
    }
    test "outer_reader" { assert.equal(a[0], 1) }
}
"#;
    let edit_nested_w = edit(alias_base, "b[0] = 1;", "b[0] = 2;");
    assert_eq!(
        selected(alias_base, &edit_nested_w),
        ["nested_writer", "outer_reader"]
    );

    // Helper function mutates a class field via dotted `Expr::Path` (`b.value = 1`).
    let dotted_base = r#"
class Box {
    value: int,
}

const BOX: Box = Box { value: 0 };

function set_box(b: Box) -> void {
    b.value = 1;
}

test "writer" { set_box(BOX); }
test "reader" { assert.equal(BOX.value, 1) }
test "pure" { assert.equal(1, 1) }
"#;
    let edit_dotted = edit(dotted_base, "b.value = 1;", "b.value = 2;");
    assert_eq!(selected(dotted_base, &edit_dotted), ["reader", "writer"]);
}

#[test]
fn reordered_nested_siblings_are_detected() {
    let base = r#"
const G: int[] = [];

testset "outer" {
    testset "first" {
        G.push(1);
        test "a1" { assert.equal(1, 1) }
    }
    testset "second" {
        let n = G.length();
        test "b1" { assert.equal(n, 1) }
    }
}
"#;
    let swapped = r#"
const G: int[] = [];

testset "outer" {
    testset "second" {
        let n = G.length();
        test "b1" { assert.equal(n, 1) }
    }
    testset "first" {
        G.push(1);
        test "a1" { assert.equal(1, 1) }
    }
}
"#;
    assert_eq!(selected(base, swapped), ["a1", "b1"]);
}

#[test]
fn reordered_wrapper_containers_with_stateful_descendants_are_detected() {
    let base = r#"
const G: int[] = [];

testset "A" {
    testset "setup" {
        G.push(1);
        test "a" { assert.is_true(true) }
    }
}
testset "B" {
    testset "check" {
        let n = G.length();
        test "b" { assert.equal(n, 1) }
    }
}
testset "Pure1" {
    test "p1" { assert.equal(1, 1) }
}
testset "Pure2" {
    test "p2" { assert.equal(2, 2) }
}
"#;
    let swapped_stateful = r#"
const G: int[] = [];

testset "B" {
    testset "check" {
        let n = G.length();
        test "b" { assert.equal(n, 1) }
    }
}
testset "A" {
    testset "setup" {
        G.push(1);
        test "a" { assert.is_true(true) }
    }
}
testset "Pure1" {
    test "p1" { assert.equal(1, 1) }
}
testset "Pure2" {
    test "p2" { assert.equal(2, 2) }
}
"#;
    assert_eq!(selected(base, swapped_stateful), ["a", "b"]);

    // Swapping pure wrapper containers with no stateful descendants still prunes.
    let pure_base = r#"
testset "Pure1" {
    testset "inner1" {
        test "p1" { assert.equal(1, 1) }
    }
}
testset "Pure2" {
    testset "inner2" {
        test "p2" { assert.equal(2, 2) }
    }
}
"#;
    let pure_swapped = r#"
testset "Pure2" {
    testset "inner2" {
        test "p2" { assert.equal(2, 2) }
    }
}
testset "Pure1" {
    testset "inner1" {
        test "p1" { assert.equal(1, 1) }
    }
}
"#;
    assert_eq!(selected(pure_base, pure_swapped), Vec::<String>::new());
}

#[test]
fn optional_chaining_mutation_on_nullable_global_container() {
    let base = r#"
const G: int[]? = [];

test "writer" { G?.push(1); }
test "reader" { assert.equal(G?.length(), 1) }
test "pure" { assert.equal(1, 1) }
"#;
    let edit_w = edit(base, "G?.push(1);", "G?.push(2);");
    assert_eq!(selected(base, &edit_w), ["reader", "writer"]);
}

#[test]
fn potentially_failing_init_catches_div_assign_loops_and_operator_impl() {
    for (label, code) in [
        (
            "div-assign",
            "const X: int = { let a = 1; a /= 0; a };\ntest \"t\" { assert.equal(1, 1) }\n",
        ),
        (
            "shl-assign",
            "const X: int = { let a = 1; a <<= -1; a };\ntest \"t\" { assert.equal(1, 1) }\n",
        ),
        (
            "shr-assign",
            "const X: int = { let a = 1; a >>= -1; a };\ntest \"t\" { assert.equal(1, 1) }\n",
        ),
        (
            "binary-shl",
            "const X: int = 1 << -1;\ntest \"t\" { assert.equal(1, 1) }\n",
        ),
        (
            "expr-throw",
            "const G: int = { let b: bool = false; match (b) { true => throw \"x\", false => 1 } };\ntest \"t\" { assert.equal(1, 1) }\n",
        ),
        (
            "while-loop",
            "const X: int = { let a = 0; while (a < 1) { a += 1; } a };\ntest \"t\" { assert.equal(1, 1) }\n",
        ),
        (
            "nested-reserved-separator-test",
            "testset \"outer\" {\n    test \"bad::name\" { assert.equal(1, 1) }\n}\n",
        ),
        (
            "nested-reserved-separator-testset",
            "testset \"outer\" {\n    testset \"bad::inner\" {\n        test \"ok\" { assert.equal(1, 1) }\n    }\n}\n",
        ),
    ] {
        let mut world = World::new();
        world.load(&[("main.baml", code)]);
        assert!(world.compiles(), "{label}: {}", world.errors());
        let g = ImpactGraph::build(&world.db, world.root);
        assert!(
            g.static_facts().has_potentially_failing_init,
            "{label} must mark has_potentially_failing_init = true"
        );
        assert!(
            g.static_facts().has_impure_discovery,
            "{label} must mark has_impure_discovery = true"
        );
    }
}

#[test]
fn impure_discovery_distinguishes_leaf_test_bodies_from_testset_collectors() {
    let mut world = World::new();
    world.load(&[(
        "main.baml",
        r#"
testset "pure container" {
    test "impure leaf" {
        let _ = baml.fs.read("nonexistent.txt");
    }
}
test "top impure leaf" {
    let _ = baml.fs.read("nonexistent.txt");
}
"#,
    )]);
    assert!(world.compiles(), "{}", world.errors());
    let g = ImpactGraph::build(&world.db, world.root);
    assert!(
        !g.static_facts().has_impure_discovery,
        "impure leaf test bodies alone must NOT mark has_impure_discovery = true"
    );

    let mut impure_collector = World::new();
    impure_collector.load(&[(
        "main.baml",
        r#"
testset "impure collector" {
    let _ = baml.fs.read("nonexistent.txt");
    test "pure leaf" { assert.equal(1, 1); }
}
"#,
    )]);
    assert!(impure_collector.compiles(), "{}", impure_collector.errors());
    let g2 = ImpactGraph::build(&impure_collector.db, impure_collector.root);
    assert!(
        g2.static_facts().has_impure_discovery,
        "impure testset collector must mark has_impure_discovery = true"
    );
}

#[test]
fn captured_alias_of_mutable_global_couples_with_top_level_readers_and_writers() {
    let base = r#"
const G: int[] = [0];

testset "setup" {
    let a = G;
    test "writer" { a[0] = 1; }
    test "aliased_reader" { assert.equal(a[0], 1) }
}

test "top_reader" { assert.equal(G[0], 1) }
test "top_writer" { G[0] = 10; }
test "pure" { assert.equal(1, 1) }
"#;
    // Editing the nested writer through alias `a` must select `top_reader`,
    // `aliased_reader`, and `top_writer` (required writer), leaving `pure` clean.
    let edit_nested = edit(base, "a[0] = 1;", "a[0] = 2;");
    assert_eq!(
        selected(base, &edit_nested),
        ["aliased_reader", "top_reader", "top_writer", "writer"]
    );

    // Editing `top_writer` must select `aliased_reader` (and `top_reader`, `writer`),
    // leaving `pure` clean.
    let edit_top = edit(base, "G[0] = 10;", "G[0] = 20;");
    assert_eq!(
        selected(base, &edit_top),
        ["aliased_reader", "top_reader", "top_writer", "writer"]
    );
}

#[test]
fn nested_callable_alias_inherits_outer_collector_lambda_writes() {
    let base = r#"
testset "outer" {
    let count = 0;
    let bump = () -> { count += 1; };
    testset "inner" {
        let f = bump;
        test "caller" { f(); }
    }
    test "reader" { assert.equal(count, 1) }
    test "pure" { assert.equal(1, 1) }
}
"#;
    let edited = edit(base, "f();", "f(); f();");
    assert_eq!(selected(base, &edited), ["caller", "reader"]);
}

#[test]
fn potentially_failing_registration_blocks_discovery_short_circuit() {
    for (label, code, expected) in [
        (
            "plain literal test",
            "test \"ok\" { assert.equal(1, 1) }\n",
            false,
        ),
        (
            "reserved double-colon in test name",
            "test \"bad::name\" { assert.equal(1, 1) }\n",
            true,
        ),
        (
            "hex-escaped reserved double-colon in test name",
            "test \"bad\\x3a\\x3aname\" { assert.equal(1, 1) }\n",
            true,
        ),
        (
            "unicode-escaped reserved double-colon in test name",
            "test \"bad\\u003a\\u{3a}name\" { assert.equal(1, 1) }\n",
            true,
        ),
        (
            "non-separator unicode escape in test name",
            "test \"caf\\u00e9\" { assert.equal(1, 1) }\n",
            false,
        ),
        (
            "reserved double-colon in testset name",
            "testset \"bad::suite\" { test \"ok\" { assert.equal(1, 1) } }\n",
            true,
        ),
        (
            "dynamic test name expression",
            "function mk() -> string { \"a::b\" }\ntest mk() { assert.equal(1, 1) }\n",
            true,
        ),
    ] {
        let mut world = World::new();
        world.load(&[("main.baml", code)]);
        assert!(world.compiles(), "{label}: {}", world.errors());
        let g = ImpactGraph::build(&world.db, world.root);
        assert_eq!(
            g.static_facts().has_potentially_failing_init,
            expected,
            "{label}"
        );
    }
}

#[test]
fn workspace_projection_recomputes_positional_fingerprint_for_projected_dep_label() {
    use baml_test_impact::{Assumptions, WorkspaceImpactGraph, select};

    let mut db = baml_db::ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let lib_dir = PathBuf::from("/ws/lib");
    let app_dir = PathBuf::from("/ws/app");
    let lib_root = db
        .add_source_root(baml_db::SourceRootSpec::new(
            &lib_dir,
            baml_db::SourceRootKind::Workspace,
        ))
        .unwrap();
    let app_root = db
        .add_source_root(baml_db::SourceRootSpec::new(
            &app_dir,
            baml_db::SourceRootKind::Workspace,
        ))
        .unwrap();
    db.add_dependency(
        app_root,
        baml_db::Dependency {
            name: baml_db::Name::new("lib"),
            root: lib_root,
        },
    )
    .unwrap();
    db.add_or_update_file_in(
        lib_root,
        &lib_dir.join("baml_src/lib.baml"),
        "function boom() -> int {\n    [][0]\n}\n",
    )
    .unwrap();
    db.add_or_update_file_in(
        app_root,
        &app_dir.join("baml_src/main.baml"),
        r#"
test "settled" {
    let rs = await baml.future.all_settled([spawn { lib.boom() }]);
    assert.is_true(`${rs}`.includes("line 2"))
}

test "unrelated" {
    assert.equal(1, 1)
}
"#,
    )
    .unwrap();

    assert!(
        CheckedWorld::collect(&db, app_root).is_ok(),
        "fixture must compile cleanly with stdlib installed"
    );

    // Baseline built with only `[app_root]` (so `lib_root` is analyzed only as a
    // dependency with `dep_label = Some("lib")`), while head is built with both
    // `[app_root, lib_root]` (so `lib_root` starts as a target with
    // `dep_label = None` and is later projected as `Some("lib")` for `app_root`).
    let no_rust = baml_test_impact::RustImpact::default();
    let base_snap = WorkspaceImpactGraph::build(&db, &[app_root], &no_rust).snapshot_for(app_root);
    let head_snap =
        WorkspaceImpactGraph::build(&db, &[app_root, lib_root], &no_rust).snapshot_for(app_root);

    let sel = select(&base_snap, &head_snap, &Assumptions::default());
    match sel {
        baml_test_impact::Selection::Some(s) => assert!(
            s.sites.is_empty(),
            "unchanged position-sensitive app test must not be selected due to dep-label mismatch: {s:?}"
        ),
        baml_test_impact::Selection::All { reasons } => {
            panic!("unexpected Selection::All: {reasons:?}")
        }
    }

    // Confirm positional fingerprints are genuinely active on `settled`: shifting
    // `lib.boom()` down by one blank line must select `settled` (and not `unrelated`).
    db.add_or_update_file_in(
        lib_root,
        &lib_dir.join("baml_src/lib.baml"),
        "\nfunction boom() -> int {\n    [][0]\n}\n",
    )
    .unwrap();
    let shifted_snap =
        WorkspaceImpactGraph::build(&db, &[app_root, lib_root], &no_rust).snapshot_for(app_root);
    assert_eq!(
        names(&select(&base_snap, &shifted_snap, &Assumptions::default())),
        ["settled"]
    );
}

#[test]
fn publishing_mutable_global_alias_into_another_container_preserves_reader_dependency() {
    let base = r#"
const ITEMS: int[] = [];
const BOXES: map<string, int[]> = {};
const OTHER: int[] = [42];

test "publish" { BOXES["shared"] = ITEMS; }
test "writer" { BOXES["shared"].push(1); }
test "reader" { assert.equal(ITEMS.length(), 1) }
test "unrelated_reader" { assert.equal(OTHER.length(), 1) }
test "pure" { assert.equal(1, 1) }
"#;
    // Changing `writer` mutates `ITEMS` through the alias published into `BOXES`,
    // so `publish` and `reader` must both run while `unrelated_reader` and `pure`
    // stay pruned.
    let edited = edit(
        base,
        "BOXES[\"shared\"].push(1);",
        "BOXES[\"shared\"].push(1); BOXES[\"shared\"].push(2);",
    );
    assert_eq!(selected(base, &edited), ["publish", "reader", "writer"]);

    // Non-escaping read-only tests of `OTHER` stay read-only even when edited.
    let edit_other = edit(
        base,
        "assert.equal(OTHER.length(), 1)",
        "assert.equal(OTHER.length(), 2)",
    );
    assert_eq!(selected(base, &edit_other), ["unrelated_reader"]);
}

#[test]
fn publishing_captured_alias_of_ancestor_global_into_container_preserves_reader_dependency() {
    let base = r#"
const ITEMS: int[] = [];
const BOXES: map<string, int[]> = {};

testset "s" {
    let a = ITEMS;
    test "publish" { BOXES["k"] = a; }
}
test "writer" { BOXES["k"].push(1); }
test "reader" { assert.equal(ITEMS.length(), 1) }
test "pure" { assert.equal(1, 1) }
"#;
    let edited = edit(
        base,
        "BOXES[\"k\"].push(1);",
        "BOXES[\"k\"].push(1); BOXES[\"k\"].push(2);",
    );
    assert_eq!(selected(base, &edited), ["publish", "reader", "writer"]);
}

#[test]
fn nested_testset_lambda_writing_outer_binding_couples_writer_and_reader() {
    let base_scalar = r#"
testset "outer" {
    let count = 0;
    testset "inner" {
        let bump = () -> { count += 1; };
        test "writer" { bump(); }
        test "reader" { assert.equal(count, 1) }
        test "pure" { assert.equal(1, 1) }
    }
}
"#;
    let edited_scalar = edit(base_scalar, "bump();", "bump(); bump();");
    assert_eq!(selected(base_scalar, &edited_scalar), ["reader", "writer"]);

    let base_mut = r#"
testset "outer" {
    let xs: int[] = [];
    testset "inner" {
        let add = () -> { xs.push(1); };
        test "writer" { add(); }
        test "reader" { assert.equal(xs.length(), 1) }
        test "pure" { assert.equal(1, 1) }
    }
}
"#;
    let edited_mut = edit(base_mut, "add();", "add(); add();");
    assert_eq!(selected(base_mut, &edited_mut), ["reader", "writer"]);
}
