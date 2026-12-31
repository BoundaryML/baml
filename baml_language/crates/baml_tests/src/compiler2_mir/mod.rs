//! Snapshot tests for `baml_compiler2_mir`.
//!
//! Each test creates a minimal DB, adds a `.baml` file, lowers all functions
//! to MIR, and snapshots the pretty-printed output.

mod escape;

use std::fmt::Write;

use baml_compiler2_ast::BuiltinKind;
use baml_compiler2_hir::item_data::{file_functions, function_data, function_source_map};
use baml_compiler2_hir_ty::package_interface::export_interface;
use baml_compiler2_mir::{
    BcuLookup, BcuResolver, InlineCallee, MirFunction, MirFunctionBody, MirFunctionKind, OptLevel,
    StatementKind, Subject, Terminator, func_id_for_function, lower_package,
    pretty::display_function, verify,
};
use baml_db::{CheckedWorld, LinkedNames, ProjectDatabase, testing::assert_no_diagnostic_errors};

use crate::engine::TestDbExt;

const SNAPSHOT_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/snapshots/compiler2_mir");

fn make_db() -> ProjectDatabase {
    let mut db = ProjectDatabase::new();
    db.workspace(std::path::Path::new("."));
    db
}

/// The rendered MIR of the user function `name`, out of [`render_mir`]'s output.
fn function_mir<'a>(output: &'a str, name: &str) -> &'a str {
    output
        .split(&format!("fn user.{name}("))
        .nth(1)
        .and_then(|tail| tail.split("\nfn ").next())
        .unwrap_or_else(|| panic!("no MIR for `user.{name}`:\n{output}"))
}

/// Whether a line of MIR is a structural type test against a list or map type:
/// an `is_type` (which renders the type, `int[]`) or a `narrow_bind` (which
/// renders the type test, `List(Int)`).
fn is_structural_container_test(line: &str) -> bool {
    (line.contains("is_type(") || line.contains("narrow_bind"))
        && ["[]", "map<", "List(", "Map {"]
            .iter()
            .any(|spelling| line.contains(spelling))
}

/// Lower all functions in a file to MIR and pretty-print them.
fn render_mir(db: &ProjectDatabase, file: baml_base::SourceFile) -> String {
    // Dump in source order (by declaration span) — intrinsic and
    // salsa-enumeration-independent, matching the generated `test_04_5_mir`.
    let root = file.source_root(db);
    let module = lower_package(db, root, OptLevel::One)
        .as_ref()
        .unwrap_or_else(|error| panic!("MIR lowering failed: {error}"));
    let resolver = BcuResolver::new(db, root, module).expect("resolver binds");
    let mut functions = file_functions(db, file).to_vec();
    functions.sort_by_key(|loc| function_source_map(db, *loc).span.start());
    let mut output = String::new();

    for func_loc in functions {
        let Some(func_id) = func_id_for_function(db, root, func_loc) else {
            continue;
        };
        let mir = &module
            .funcs
            .get_local(func_id)
            .expect("local function exists")
            .body;
        writeln!(
            output,
            "{}",
            display_function(&resolver, &InlineCallee::Func(func_id), mir)
        )
        .unwrap();
    }

    output
}

/// The rendered MIR of `source` as the only file of a fresh database, after
/// asserting that `source` has no error diagnostics.
#[track_caller]
fn checked_mir_of(source: &str) -> String {
    let mut db = make_db();
    let file = db.file("test.baml", source);
    assert_no_diagnostic_errors(&db);
    render_mir(&db, file)
}

/// [`checked_mir_of`] of the linked program after the optimizer, which alone
/// replaces calls by the bodies they reach and instances by locals. Verified,
/// as package lowering verifies what it returns.
#[track_caller]
fn optimized_mir_of(source: &str) -> String {
    let mut db = make_db();
    let file = db.file("test.baml", source);
    assert_no_diagnostic_errors(&db);
    let root = file.source_root(&db);
    let program = CheckedWorld::collect(&db, root)
        .expect("the world checks")
        .compile_linked_mir(OptLevel::Two)
        .unwrap_or_else(|error| panic!("the program links: {error}"));
    let names = LinkedNames::new(&db, root, &program).expect("the program's names bind");
    let lookup = names.in_package(names.package_of(root).expect("the program holds its root"));
    let mut functions = file_functions(&db, file).to_vec();
    functions.sort_by_key(|loc| function_source_map(&db, *loc).span.start());
    let mut output = String::new();
    for func_loc in functions {
        let Some(func_id) = names.func_id(func_loc) else {
            continue;
        };
        let callee = InlineCallee::Func(func_id);
        let function = &program.func(func_id).1.body;
        verify(
            &lookup,
            Subject::Function {
                callee: &callee,
                function,
            },
        );
        writeln!(output, "{}", display_function(&lookup, &callee, function)).unwrap();
    }
    output
}

/// [`checked_mir_of`] without the check: error diagnostics in `source` go
/// unnoticed.
#[track_caller]
fn unchecked_mir_of(source: &str) -> String {
    let mut db = make_db();
    let file = db.file("test.baml", source);
    render_mir(&db, file)
}

#[test]
fn map_operations_lower_to_yielding_calls() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function maps(value: int, optional: map<string, int>?) -> int {
  let values = {"first": value, "second": value + 1};
  values["first"] = value + 2;
  values["second"] += values["first"];
  optional?.["first"] = value;
  optional?.["second"] += value;
  values["second"]
}
function nested(values: map<string, map<string, int>>) -> int {
  values["outer"]["inner"] += 1;
  values["outer"]["inner"]
}
function generic<T>(value: T) -> map<string, T> {
  {"value": value}
}
"#,
    );
    assert_no_diagnostic_errors(&db);
    let output = render_mir(&db, file);
    assert!(output.contains("Map.index"), "{output}");
    assert!(output.contains("Map.set"), "{output}");
    let root = file.source_root(&db);
    let module = lower_package(&db, root, OptLevel::One).as_ref().unwrap();
    for &loc in file_functions(&db, file) {
        let func_id = func_id_for_function(&db, root, loc).unwrap();
        let mir = &module.funcs.get_local(func_id).unwrap().body;
        let MirFunctionKind::Bytecode(body) = &mir.kind else {
            panic!("test functions must have bytecode bodies")
        };
        for statement in body.blocks.iter().flat_map(|block| &block.statements) {
            if let StatementKind::Assign {
                value: baml_compiler2_mir::Rvalue::Map(_, _, entries),
                ..
            } = &statement.kind
            {
                assert!(entries.is_empty(), "map entries must use yielding calls");
            }
        }
    }
}

/// However many alternatives an or-pattern has, what follows it is emitted
/// once: the arm of a `match`, its guard, and the arm of a `catch`.
#[test]
fn an_or_pattern_arm_is_emitted_once() {
    let mir = checked_mir_of(
        r#"
function fail() -> int throws int | string { throw 1 }
function matched(p: (int, int)) -> string {
    match (p) {
        (1, let n) | (let n, 1) | (let n, 2) if n > 4321 => "match arm",
        _ => "",
    }
}
function caught() -> string throws never {
    fail().to_string() catch (e) {
        1 | 2 | "a" => "catch arm",
        _ => "",
    }
}
"#,
    );
    let count = |function: &str, what: &str| function_mir(&mir, function).matches(what).count();
    assert_eq!(count("matched", "4321"), 1, "{mir}");
    assert_eq!(count("matched", "match arm"), 1, "{mir}");
    assert_eq!(count("caught", "catch arm"), 1, "{mir}");
}

/// A spread copies its operand from ONE state of it: the operand is read by
/// a single native call that takes the container's lock, never by two reads
/// another task could change it between.
///
/// The interleaving itself cannot be made deterministic in a test (it needs
/// a task switch between two instructions), so this pins the structure that
/// rules it out. A map operand is read by `Map._entries` alone: `keys()`
/// followed by `values()` would let a map that changed between the calls
/// pair a key with another key's value. A list operand is read by `splice`
/// alone, which takes the whole list at once: its length is never read
/// separately from its elements. The only length either lowering reads is
/// that of a list no other task can reach (the literal under construction,
/// the snapshot).
#[test]
fn a_spread_reads_its_operand_in_one_native_call() {
    let output = checked_mir_of(
        r#"
function merge(source: map<string, int>) -> map<string, int> {
  { "a": 0, ...source, "z": 1 }
}
function append(source: int[]) -> int[] {
  [0, ...source, 1]
}
"#,
    );
    // A statement or terminator that names the parameter `source`, local `_1`
    // (and not `_10`, `_11`, ...). Its declaration is not a use.
    let mentions_source = |line: &str| {
        !line.trim_start().starts_with("let ")
            && line.match_indices("_1").any(|(at, _)| {
                !line[at + 2..]
                    .chars()
                    .next()
                    .is_some_and(|next| next.is_ascii_digit())
            })
    };

    let merge = function_mir(&output, "merge");
    assert_eq!(merge.matches("Map._entries").count(), 1, "{merge}");
    for other_read in [
        "Map.keys",
        "Map.values",
        "Map.index",
        "Map.get",
        "Map.has",
        "Map.length",
    ] {
        assert!(!merge.contains(other_read), "{other_read} in:\n{merge}");
    }
    // `source` (`_1`) is an operand of that one call and of nothing else.
    let reads_of_source = merge.lines().filter(|line| mentions_source(line)).count();
    assert_eq!(reads_of_source, 1, "{merge}");

    let append = function_mir(&output, "append");
    assert_eq!(append.matches("Array.splice").count(), 1, "{append}");
    for other_read in ["Array.length", "Array.at", "Array.slice", "Array.concat"] {
        assert!(!append.contains(other_read), "{other_read} in:\n{append}");
    }
    let reads_of_source = append.lines().filter(|line| mentions_source(line)).count();
    assert_eq!(reads_of_source, 1, "{append}");
}

#[test]
fn primitive_template_holes_skip_the_generic_renderer() {
    let output = checked_mir_of(
        r#"
class Point { x: int }
function holes(a: string, k: int, f: float, b: bool, tag: "x" | "y") -> string {
  `${a}/${k}/${f}/${b}/${tag}`
}
function explicit(k: int, a: string) -> string {
  string.from(k) + string.from(a)
}
function generic<T>(value: T) -> string { `${value}` }
function structural(p: Point) -> string { `${p}` }
function mixed(v: int | string) -> string { `${v}` }
"#,
    );
    for name in ["holes", "explicit"] {
        let mir = function_mir(&output, name);
        assert!(!mir.contains("String.from"), "{mir}");
    }
    assert_eq!(
        function_mir(&output, "holes")
            .matches("_to_string_primitive")
            .count(),
        3,
        "{output}"
    );
    assert_eq!(
        function_mir(&output, "explicit")
            .matches("_to_string_primitive")
            .count(),
        1,
        "{output}"
    );
    for name in ["generic", "structural", "mixed"] {
        let mir = function_mir(&output, name);
        assert!(mir.contains("String.from"), "{mir}");
        assert!(!mir.contains("_to_string_primitive"), "{mir}");
    }
}

#[test]
fn primitive_to_string_calls_skip_the_generic_renderer() {
    let output = optimized_mir_of(
        r#"
class Point { x: int }
class Holder { k: int }
function methods(k: int, f: float, b: bool, a: string, h: Holder) -> string {
  k.to_string() + f.to_string() + b.to_string() + a.to_string() + h.k.to_string()
}
function literal() -> string { (5).to_string() }
function generic<T>(value: T) -> string { value.to_string() }
function structural(p: Point) -> string { p.to_string() }
function mixed(v: int | string) -> string { v.to_string() }
"#,
    );
    for name in ["methods", "literal"] {
        let mir = function_mir(&output, name);
        assert!(!mir.contains("_to_string_default"), "{mir}");
        assert!(!mir.contains("as baml.ToString"), "{mir}");
    }
    assert_eq!(
        function_mir(&output, "methods")
            .matches("_to_string_primitive")
            .count(),
        4,
        "{output}"
    );
    let mir = function_mir(&output, "generic");
    assert!(!mir.contains("_to_string_primitive"), "{mir}");
    assert!(mir.contains("to_string as baml.ToString"), "{mir}");
    // A class has one run-time type, and the orphan rule keeps every impl of
    // `baml.ToString` for it in its own package: the default is decided here.
    // A union of the two renderings is one such decision per member.
    for (name, calls) in [("structural", 1), ("mixed", 2)] {
        let mir = function_mir(&output, name);
        assert!(!mir.contains("_to_string_primitive"), "{mir}");
        assert!(!mir.contains("virtual_call"), "{mir}");
        assert_eq!(
            mir.matches("baml._to_string_default").count(),
            calls,
            "{mir}"
        );
    }
}

#[test]
fn string_plus_chains_join_in_one_step() {
    let output = checked_mir_of(
        r#"
class Point { x: int }
function template(a: string, b: string, k: int) -> string {
  `/v1/items/${a}/tags/${b}?n=${k}`
}
function plus(a: string, b: string, tag: "x" | "y") -> string { a + "/" + b + tag }
function pair(a: string, b: string) -> string { a + b }
function grouped(a: string, b: string, c: string, d: string) -> string { (a + b) + (c + d) }
function folded(a: string) -> string { "x" + "y" + a }
function structural(p: Point) -> string { `<${p}>` }
function ints(a: int, b: int, c: int) -> int { a + b + c }
"#,
    );
    let joins = |name: &str| function_mir(&output, name).matches("concat(").count();
    for (name, count) in [
        ("template", 1),
        ("plus", 1),
        ("grouped", 1),
        ("structural", 1),
        ("pair", 0),
        ("folded", 0),
        ("ints", 0),
    ] {
        assert_eq!(
            joins(name),
            count,
            "{name}:\n{}",
            function_mir(&output, name)
        );
    }
    // Every `+` of the chain is gone; the right operand of `grouped` is not
    // on the chain and stays a two-operand `string_concat`.
    for name in ["template", "plus", "structural"] {
        assert!(
            !function_mir(&output, name).contains("string_concat "),
            "{output}"
        );
    }
    assert_eq!(
        function_mir(&output, "grouped")
            .matches("string_concat ")
            .count(),
        1,
        "{output}"
    );
    // `"x" + "y"` folds to one constant, so `folded` joins two parts.
    assert!(
        function_mir(&output, "folded").contains("string_concat const \"xy\", "),
        "{output}"
    );
}

#[test]
fn a_next_result_goes_straight_into_a_place_the_program_declares_unknown() {
    let output = checked_mir_of(
        r#"
function tail(it: baml.iter.Iterator<Item = unknown>) -> unknown { it.next() }
function returned(it: baml.iter.Iterator<Item = unknown>) -> unknown { return it.next(); }
function bound(it: baml.iter.Iterator<Item = unknown>) -> bool {
  let x = it.next();
  x == null
}
function widened(it: baml.iter.Iterator<Item = int>) -> unknown { it.next() }
"#,
    );
    // Rendering verifies each function: a `next` written into a return place
    // or a named local declared `unknown` is the program's `unknown`.
    for (name, destination) in [("tail", "_0"), ("returned", "_0"), ("bound", "_2")] {
        let mir = function_mir(&output, name);
        assert!(
            mir.contains(&format!("{destination} = virtual_call next as ")),
            "{name}:\n{mir}"
        );
    }
    // An `int` element is held as what `next` returns, then widened.
    let widened = function_mir(&output, "widened");
    assert!(
        widened.contains("let _2: int | baml.iter.Done"),
        "{widened}"
    );
    assert!(widened.contains("_0 = widen copy _2;"), "{widened}");
}

#[test]
fn a_loop_over_a_union_of_collections_throws_what_its_members_throw() {
    let mut db = make_db();
    db.file(
        "test.baml",
        r#"
type Rows = int[] | map<string, int>
function count(xs: int[] | string[]) -> int throws never {
  let n = 0;
  for (let x in xs) { n = n + 1; }
  n
}
function aliased(rows: Rows) -> int throws never {
  let n = 0;
  for (let row in rows) { n = n + 1; }
  n
}
"#,
    );
    // No member's `iter` or `next` throws, so neither loop does.
    assert_no_diagnostic_errors(&db);
}

#[test]
fn a_value_call_of_a_never_returning_function_continues_nowhere() {
    let mir = optimized_mir_of(
        r#"
function boom() -> never throws string { throw "x" }
function through_a_value() -> int throws string {
  let f: () -> int throws string = boom;
  f()
}
"#,
    );
    // The value's type says `int`; the function called returns `never`.
    // Rendering verifies the direct call made of it, which the inliner then
    // replaces with the body: nothing follows the throw.
    let mir = function_mir(&mir, "through_a_value");
    assert!(mir.contains("throw const \"x\";"), "{mir}");
    assert!(!mir.contains("return;"), "{mir}");
}

#[test]
fn a_function_taking_never_is_never_entered() {
    let mir = checked_mir_of(
        r#"
function probe(x: never) -> int { x }
function through_a_lambda(x: never) -> int {
  let f = (y: never) -> int { y };
  f(x)
}
"#,
    );
    // No call passes a value of `never`, so neither body reads one.
    for function in ["probe", "through_a_lambda"] {
        let mir = function_mir(&mir, function);
        assert!(mir.contains("unreachable;"), "{mir}");
        assert!(!mir.contains("return;"), "{mir}");
    }
}

#[test]
fn a_bound_method_of_a_field_holds_its_receiver_at_the_receivers_type() {
    let mir = checked_mir_of(
        r#"
interface Describe { function tag<U>(self, u: U) -> string throws never }
class Box<T> { value: T }
implements Describe for Box<int> {
  function tag<U>(self, u: U) -> string throws never { "tag" }
}
class Holder { box: Box<int> }
function bind(holder: Holder) -> (u: string) -> string throws never {
  holder.box.tag
}
"#,
    );
    let mir = function_mir(&mir, "bind");
    assert!(!mir.contains("narrow"), "{mir}");
}

/// The slot that replaces `value` is declared `unknown` because `Box<unknown>`
/// declares it so. Rendering verifies that the function records this.
#[test]
fn a_replaced_generic_field_bound_to_unknown_is_the_programs_unknown() {
    let output = optimized_mir_of(
        r#"
class Box<T> { value: T }
function reassigned(x: unknown, y: unknown, c: bool) -> unknown[] {
  let b: Box<unknown> = Box { value: x };
  if (c) { b = Box { value: y }; }
  let out: unknown[] = [];
  out.push(b.value);
  out.push(b.value);
  out
}
"#,
    );
    let mir = function_mir(&output, "reassigned");
    assert!(mir.contains("// checked unknown"), "{mir}");
}

/// The same where only the constructions state `Box`'s argument.
#[test]
fn a_replaced_generic_field_only_constructed_is_the_programs_unknown() {
    let output = optimized_mir_of(
        r#"
class Box<T> { value: T }
function either(x: unknown, y: unknown, c: bool) -> unknown[] {
  let b = if (c) { Box { value: x } } else { Box { value: y } };
  let out: unknown[] = [];
  out.push(b.value);
  out.push(b.value);
  out
}
"#,
    );
    let mir = function_mir(&output, "either");
    assert!(mir.contains("// checked unknown"), "{mir}");
}

/// A list spread passes an `int[]` to be copied into an `(int | null)[]`. No
/// test shows it to be one, so inlining the call narrows nothing.
#[test]
fn an_inlined_spread_does_not_narrow_its_operand() {
    let output = optimized_mir_of(
        r#"
function spread(xs: int[]) -> (int | null)[] {
  let out: (int | null)[] = [...xs, null];
  out
}
"#,
    );
    let mir = function_mir(&output, "spread");
    assert!(mir.contains("array_splice"), "{mir}");
    assert!(!mir.contains("= narrow "), "{mir}");
}

/// A function inlined at `unknown | Count` declares its locals `unknown`,
/// which is what that union is.
#[test]
fn a_type_argument_that_admits_unknown_is_inlined_as_unknown() {
    let output = optimized_mir_of(
        r#"
class Count { n: int }
function same<T>(x: T, again: bool) -> T {
  let kept = x;
  if (again) { kept = x; }
  kept
}
function main(x: Count, again: bool) -> unknown {
  same<unknown | Count>(x, again)
}
"#,
    );
    let mir = function_mir(&output, "main");
    assert!(mir.contains("[inlined user.same]"), "{mir}");
    assert!(!mir.contains("unknown |"), "{mir}");
    assert!(!mir.contains("| unknown"), "{mir}");
}

/// The function that the linker makes of each one written in Rust, for its use
/// as a value, declares the types of the Rust function's signature, and does
/// not go on after a call that cannot return.
#[test]
fn a_rust_function_used_as_a_value_keeps_its_types() {
    let mut db = make_db();
    let file = db.file("test.baml", "function main() -> int { 1 }");
    let root = file.source_root(&db);
    let program = CheckedWorld::collect(&db, root)
        .expect("the world checks")
        .compile_linked_mir(OptLevel::One)
        .unwrap_or_else(|error| panic!("the program links: {error}"));
    let names = LinkedNames::new(&db, root, &program).expect("the program's names bind");
    let as_value = |name: &str| {
        program
            .packages
            .iter()
            .find_map(|package| {
                let lookup = names.in_package(package.idx);
                package
                    .func_range
                    .clone()
                    .map(baml_compiler2_mir::FuncId::new)
                    .find(|&id| lookup.func_display_name(id) == name)
                    .map(|id| {
                        let function = &program.func(id).1.body;
                        let [value] = &function.lambdas[..] else {
                            panic!("{name} has one function for its use as a value")
                        };
                        let callee = InlineCallee::Func(id).child(0, value);
                        display_function(&lookup, &callee, value)
                    })
            })
            .unwrap_or_else(|| panic!("no function is named {name}"))
    };
    let mir = as_value("reflect.Tuple.get_element");
    assert!(mir.contains("let _2: int // index // param"), "{mir}");
    let mir = as_value("reflect.Class.has_tag");
    assert!(mir.contains("let _0: bool // _0 // return"), "{mir}");
    assert!(mir.contains("let _2: reflect.Type\n"), "{mir}");
    let mir = as_value("baml.http.Server._serve");
    assert!(mir.contains("let _0: never // _0 // return"), "{mir}");
    assert!(mir.contains("unreachable;"), "{mir}");
}

#[test]
fn structural_defaults_call_native_helpers_directly() {
    let output = optimized_mir_of(
        r#"
function roundtrip(value: int) -> bool {
  let decoded = int.from_json(value.to_json());
  value.to_string();
  value == decoded
}
"#,
    );
    // An `int` renders through the primitive formatter rather than the
    // structural renderer (no package can override how it renders).
    for native in [
        "_to_json_default",
        "_from_json_structural_default",
        "_to_string_primitive",
    ] {
        assert!(output.contains(native), "missing {native}:\n{output}");
    }
    assert!(!output.contains("virtual_call"), "{output}");
    assert!(!output.contains("make_virtual_function"), "{output}");
    assert!(!output.contains("equals_equals"), "{output}");
}

#[test]
fn structural_defaults_keep_unresolved_receivers_virtual() {
    let output = checked_mir_of(
        r#"
class Box<T> {
  value: T
}
function generic<T>(value: T) -> string {
  value.to_string()
}
function generic_class<T>(value: Box<T>) -> string {
  value.to_string()
}
function erased(value: unknown) -> string {
  value.to_string()
}
"#,
    );
    assert_eq!(output.matches("virtual_call").count(), 3, "{output}");
    assert!(!output.contains("_to_string_default"), "{output}");
}

#[test]
fn structural_defaults_are_direct_for_nominal_receivers() {
    let output = optimized_mir_of(
        r#"
class Record { value: int }
enum Choice { A B }
function roundtrip(value: Record) -> bool {
  let decoded = Record.from_json(value.to_json());
  value.to_string();
  value.hash(baml.hash.DefaultHasher.new());
  value == decoded
}
function enum_value(value: Choice) -> string { value.to_string() }
function enum_variant(value: Choice.A) -> string { value.to_string() }
function list(value: Record[]) -> string { value.to_string() }
function map_value(value: map<string, Record>) -> string { value.to_string() }
function map_key(value: map<Record, int>) -> string { value.to_string() }
"#,
    );
    // The orphan rule keeps every impl of a structural interface for these
    // types in the package that declares them, so no later load adds one.
    assert!(!output.contains("virtual_call"), "{output}");
    assert!(!output.contains("make_virtual_function"), "{output}");
    for native in [
        "_to_json_default",
        "_from_json_structural_default",
        "_to_string_default",
        "_hash_structural_default",
    ] {
        assert!(output.contains(native), "missing {native}:\n{output}");
    }
    assert_eq!(output.matches("_to_string_default").count(), 6, "{output}");
}

/// A consumer of a mounted package `dependency` with `native` as its source,
/// whose functions the mounted interface marks as builtins of `kind`.
fn consumer_of_builtins(
    native: &str,
    kind: BuiltinKind,
    consumer: &str,
) -> (ProjectDatabase, baml_base::SourceFile) {
    let mut dependency = make_db();
    dependency.dependency("dependency");
    dependency.file("<builtin>/dependency/native.baml", native);
    assert_no_diagnostic_errors(&dependency);
    let mut interface = export_interface(&dependency, dependency.dependency_named("dependency"));
    // Model a hostile/corrupt mounted blob: only the marker says builtin.
    for exported in interface
        .rows
        .functions
        .values_mut()
        .flat_map(|namespace| namespace.values_mut())
    {
        exported.builtin_kind = Some(kind);
    }
    let mut db = make_db();
    db.mount(
        "dependency",
        baml_artifact::encode(baml_artifact::ArtifactKind::PackageInterface, &interface).unwrap(),
    );
    let file = db.file("test.baml", consumer);
    (db, file)
}

/// Asserts that every error of the consumer refuses a call of a mounted
/// builtin, that the calls refused are `expected`, and that no code is made.
fn assert_calls_refused(db: &ProjectDatabase, file: baml_base::SourceFile, expected: &[&str]) {
    let refused: Vec<String> = baml_db::collect_diagnostics(db)
        .iter()
        .filter(|diagnostic| diagnostic.severity == baml_compiler_diagnostics::Severity::Error)
        .map(|diagnostic| {
            assert_eq!(diagnostic.code(), "E0158", "{}", diagnostic.message);
            let callee = diagnostic.message.split('`').nth(1);
            callee.expect("the message names the callee").to_owned()
        })
        .collect();
    assert_eq!(refused, expected);
    assert!(lower_package(db, file.source_root(db), OptLevel::Two).is_err());
}

/// The rendered MIR of `main` and the functions in it, which call `calls`
/// functions and hold no operation only the compiler's own builtins become.
fn main_without_compiler_owned_lowering(
    db: &ProjectDatabase,
    file: baml_base::SourceFile,
    calls: usize,
) -> String {
    fn bodies<'m>(func: &'m MirFunction, out: &mut Vec<&'m MirFunctionBody>) {
        let MirFunctionKind::Bytecode(body) = &func.kind else {
            panic!("must lower to bytecode")
        };
        out.push(body);
        for lambda in &func.lambdas {
            bodies(lambda, out);
        }
    }
    assert_no_diagnostic_errors(db);
    let main_loc = *file_functions(db, file)
        .iter()
        .find(|&&loc| function_data(db, loc).name.as_str() == "main")
        .expect("main function");
    let root = file.source_root(db);
    let module = lower_package(db, root, OptLevel::Two)
        .as_ref()
        .unwrap_or_else(|error| panic!("MIR lowering failed: {error}"));
    let resolver = BcuResolver::new(db, root, module).expect("resolver binds");
    let main_id = func_id_for_function(db, root, main_loc).expect("main has FuncId");
    let mir = &module.funcs.get_local(main_id).unwrap().body;
    let rendered = display_function(&resolver, &InlineCallee::Func(main_id), mir).to_string();
    let mut all = Vec::new();
    bodies(mir, &mut all);
    let blocks = || all.iter().flat_map(|body| &body.blocks);
    assert_eq!(
        blocks()
            .filter(|block| matches!(block.terminator, Some(Terminator::Call { .. })))
            .count(),
        calls,
        "a mounted builtin did not lower as an ordinary call: {rendered}"
    );
    assert!(
        !blocks().any(
            |block| matches!(block.terminator, Some(Terminator::Spawn { .. }))
                || (block.statements.iter())
                    .any(|statement| matches!(statement.kind, StatementKind::Intrinsic { .. }))
        ),
        "a mounted marker selected compiler-owned lowering: {rendered}"
    );
    rendered
}

#[test]
fn mounted_spawn_kind_is_trusted_only_for_precompiled_packages() {
    let native = "function untrusted_spawn(n: int) -> int throws never { n }";
    let (db, file) = consumer_of_builtins(
        native,
        BuiltinKind::Spawn,
        "function main() -> int { dependency.untrusted_spawn(1) }",
    );
    assert_calls_refused(&db, file, &["dependency.untrusted_spawn"]);

    // As a value the function is linked by its own address.
    let (db, file) = consumer_of_builtins(
        native,
        BuiltinKind::Spawn,
        r#"
function main() -> int {
  let start = dependency.untrusted_spawn
  start(1)
}
"#,
    );
    let rendered = main_without_compiler_owned_lowering(&db, file, 1);
    assert!(
        rendered.contains("dependency.untrusted_spawn"),
        "{rendered}"
    );
}

#[test]
fn mounted_intrinsic_kinds_are_trusted_only_for_precompiled_packages() {
    let native = r#"
builtin function forged_log(data: unknown) -> void

builtin function forged_type_of<T>() -> reflect.Type
"#;
    let (db, file) = consumer_of_builtins(
        native,
        BuiltinKind::Intrinsic,
        r#"
function main() -> reflect.Type {
  dependency.forged_log("not compiler-owned")
  dependency.forged_type_of<string>()
}
"#,
    );
    assert_calls_refused(
        &db,
        file,
        &["dependency.forged_log", "dependency.forged_type_of"],
    );

    // As values the functions are linked by the rows' addresses in the
    // mounted package; the markers select no compiler-owned symbol.
    let (db, file) = consumer_of_builtins(
        native,
        BuiltinKind::Intrinsic,
        r#"
function main() -> reflect.Type {
  let write = dependency.forged_log
  let type_of = dependency.forged_type_of<string>
  write("not compiler-owned")
  type_of()
}
"#,
    );
    let rendered = main_without_compiler_owned_lowering(&db, file, 2);
    assert!(
        rendered.contains("dependency.forged_log")
            && rendered.contains("dependency.forged_type_of"),
        "{rendered}"
    );
    assert!(
        !rendered.contains("log.info") && !rendered.contains("reflect.Type.of"),
        "{rendered}"
    );
}

#[test]
fn narrowed_union_field_access_recovers_shared_interface_view() {
    let output = checked_mir_of(
        r#"
interface HasValue { value: string }
class Ok { value: string implements HasValue {} }
class Warn { value: string implements HasValue {} }
class Err { message: string }

function f(result: Ok | Warn | Err) -> string {
    if let value: Ok | Warn = result {
        value.value
    } else {
        result.message
    }
}
"#,
    );
    // Canonical rendering spells every package, the unnamed root under its
    // stand-in label.
    assert!(output.contains(".value#0 as user.HasValue"), "{output}");
}

macro_rules! mir_snapshot {
    ($name:expr, $output:expr) => {
        assert_compiler2_snapshot!(SNAPSHOT_PATH, $name, $output);
    };
}

#[test]
fn optional_default_prologue_and_source_omission() {
    let output = unchecked_mir_of(
        r#"
        function add(base: int, amount: int = base + 2) -> int {
          base + amount
        }

        function main() -> int {
          add(5)
        }
        "#,
    );
    mir_snapshot!("optional_default_prologue_and_source_omission", output);
}

#[test]
fn optional_named_gap_and_explicit_null() {
    let output = unchecked_mir_of(
        r#"
        function score(query: string, max_results: int = 10, filter: string? = null) -> int {
          if filter == null {
            max_results
          } else {
            max_results + 1
          }
        }

        function is_null(value: int? = 7) -> bool {
          value == null
        }

        function omitted_middle() -> int {
          score("cats", filter = "recent")
        }

        function explicit_null() -> bool {
          is_null(value = null)
        }
        "#,
    );
    mir_snapshot!("optional_named_gap_and_explicit_null", output);
}

#[test]
fn optional_named_reordered_args_evaluate_in_source_order() {
    let output = unchecked_mir_of(
        r#"
        function text(value: string) -> string {
          value
        }

        function number(value: int) -> int {
          value
        }

        function score(query: string, max_results: int = 10, filter: string = "none") -> int {
          max_results
        }

        function main() -> int {
          score(filter = text("first"), query = text("second"), max_results = number(3))
        }
        "#,
    );
    mir_snapshot!(
        "optional_named_reordered_args_evaluate_in_source_order",
        output
    );
}

#[test]
fn optional_dropping_function_value() {
    let output = unchecked_mir_of(
        r#"
        function combine(x: int, a: int = 10, b: int = 100) -> int {
          x + a + b
        }

        function main() -> int {
          let f: (x: int, b?: int) -> int throws never = combine;
          f(1, b = 5)
        }
        "#,
    );
    mir_snapshot!("optional_dropping_function_value", output);
}

#[test]
fn generic_class_destructure_field_projection_uses_instantiated_type() {
    let output = unchecked_mir_of(
        r#"
        class Box<T> {
            value: T
        }

        function f(boxed: Box<int>) -> int {
            let Box<int> { value } = boxed;
            return value;
        }
        "#,
    );
    // The destructured field's local carries the field type at the
    // instantiation the pattern names, `int`, not the declaration's `T`.
    let f_body = function_mir(&output, "f");
    assert!(
        f_body
            .lines()
            .any(|line| line.trim_start().starts_with("let _") && line.contains(": int // value")),
        "generic class destructure did not type the projected field's local `int`:\n{output}"
    );
}

/// `json[]` and `map<string, json>` are a `json` scrutinee's only list and map
/// members, so arms of exactly those types test only the runtime tag, also
/// when they bind the value (a narrowing arm tests a snapshot of the
/// scrutinee).
#[test]
fn json_container_arms_test_only_the_runtime_tag() {
    let output = unchecked_mir_of(
        r#"
        function size(value: json) -> int {
            match (value) {
                let object: map<string, json> => object.length(),
                let items: json[] => items.length(),
                _ => 0,
            }
        }
        "#,
    );
    let body = function_mir(&output, "size");
    assert!(
        body.contains(", MAP);") && body.contains(", LIST);"),
        "the json container arms do not test the runtime tag:\n{body}"
    );
    assert!(
        !body.lines().any(is_structural_container_test),
        "a json container arm kept its structural test:\n{body}"
    );
}

/// An element-specific arm stays element-precise on a `json` scrutinee: its
/// list member is `json[]`, so the `LIST` tag alone cannot prove `int[]`.
#[test]
fn element_specific_list_arms_stay_structural() {
    // An `unknown` scrutinee may hold a list of any element type, so only an
    // element-precise test tells an `int[]` from a `string[]`.
    let output = unchecked_mir_of(
        r#"
        function ints(value: unknown) -> int {
            match (value) {
                let xs: int[] => xs.length(),
                _ => 0,
            }
        }
        "#,
    );
    let body = function_mir(&output, "ints");
    assert!(
        body.lines().any(|line| is_structural_container_test(line)
            && (line.contains("int[]") || line.contains("List(Int)"))),
        "the `int[]` arm lost its structural test:\n{body}"
    );
    assert!(
        !body.contains(", LIST);"),
        "the `int[]` arm tests only the LIST tag:\n{body}"
    );
}

#[test]
fn match_or_mixed_array_class_binding_uses_branch_local_rest_type() {
    let output = unchecked_mir_of(
        r#"
        class NumberBag {
            field: int[]
        }

        function f(v: NumberBag | int[][]) -> int {
            match (v) {
                NumberBag { field } | [[..let field]: int[], .._] => field[0],
                _ => 0
            }
        }
        "#,
    );
    mir_snapshot!(
        "match_or_mixed_array_class_binding_uses_branch_local_rest_type",
        output
    );
}

#[test]
fn source_param_interface_dispatch_respects_shadowed_local_binding() {
    let output = optimized_mir_of(
        r#"
        class Shadow {
            function iter(self) -> string {
                "shadow"
            }
        }

        function f(source: baml.iter.Iterable<Item = int, Error = never>) -> string {
            let source = Shadow {};
            source.iter()
        }
        "#,
    );
    let f_body = output
        .split("fn user.f(")
        .nth(1)
        .and_then(|tail| tail.split("\nfn ").next())
        .unwrap_or(&output);
    // The method is small enough that its call is replaced by its body.
    assert!(
        f_body.contains("[inlined user.Shadow.iter]"),
        "shadowed source parameter should dispatch to the local class method:\n{output}"
    );
    assert!(
        !f_body.contains("call copy"),
        "shadowed source parameter should not lower through interface dispatch:\n{output}"
    );
}

// ─── Phase 4: reflect.Type.of concrete types ─────────────────────────────────

/// `reflect.Type.of<int[]>()` — concrete array type.
#[test]
fn reflect_type_of_array() {
    let output = unchecked_mir_of(
        r#"
        function f() -> reflect.Type {
            reflect.Type.of<int[]>()
        }
        "#,
    );
    mir_snapshot!("reflect_type_of_array", output);
}

// ─── Phase 5: reflect.Type.of with generic type params ───────────────────────

/// `reflect.Type.of<T[]>()` — composite array wrapping a type-var.
/// Should lower to `_N = load_type(Array(TypeArgRef(0)))`.
#[test]
fn reflect_type_of_array_of_typevar() {
    let output = unchecked_mir_of(
        r#"
        function f<T>() -> reflect.Type {
            reflect.Type.of<T[]>()
        }
        "#,
    );
    mir_snapshot!("reflect_type_of_array_of_typevar", output);
}

/// A scoped runtime type is consumed from hir_ty's durable plan: bind the
/// lexical slot once from the operand, then read the slot for the `let x: T`
/// downcast, the generic call's type argument, and `is T`.
#[test]
fn runtime_type_plan_operations_are_explicit() {
    let output = checked_mir_of(
        r#"
function accept<T>(value: T) -> T { value }

function f(t: reflect.Type, value: unknown) -> bool {
    let type T = t;
    match (value) {
        let x: T => accept<T>(x) is T,
        _ => false,
    }
}
"#,
    );
    mir_snapshot!("runtime_type_plan_operations_are_explicit", output);
}

/// A `let type` binding stores its operand in the binding's slot, and every
/// later mention of the name reads that slot, including nested under a
/// constructor (`Bound?`). Each `extends` bound is then checked against the
/// type now in the slot, in written order, by `satisfies_bound`: the bound
/// travels as an interface constraint (only the associated types it pins),
/// never as a type. A miss of any bound branches into the `else` block, which
/// a bounded binding must have.
#[test]
fn bounded_type_binding_checks_its_bounds_after_binding_the_slot() {
    let output = checked_mir_of(
        r#"
interface Named { name: string }
interface Tagged { tag: string }

function erase<T>() -> string { "ok" }

function checked(t: reflect.Type) -> bool {
    let type Bound extends Named & Tagged = t else { return false };
    let annotated: Bound? = null;
    erase<Bound>() == "ok" && annotated == null
}

function guarded(t: reflect.Type) -> bool {
    let type Bound extends Named = t else { return false };
    erase<Bound>() == "ok"
}
"#,
    );
    mir_snapshot!(
        "bounded_type_binding_checks_its_bounds_after_binding_the_slot",
        output
    );
}

/// A source-less callable keeps its symbolic package target all the way into
/// MIR while runtime generic operands still come exclusively from the solved
/// call plan.
#[test]
fn mounted_loc_free_runtime_call_target_is_explicit() {
    let mut library = make_db();
    library.dependency("app");
    library.file(
        "<builtin>/app/lib.baml",
        "function accept<T>(value: T) -> T { value }",
    );
    baml_db::testing::assert_no_diagnostic_errors(&library);
    let interface = baml_compiler2_hir_ty::package_interface::export_interface(
        &library,
        library.dependency_named("app"),
    );
    let blob = baml_artifact::encode(baml_artifact::ArtifactKind::PackageInterface, &interface)
        .expect("serialize mounted interface");

    let mut db = make_db();
    db.mount("app", blob);
    let file = db.file(
        "test.baml",
        r#"
function f(t: reflect.Type, value: unknown) -> unknown {
    let type T = t;
    match (value) {
        let x: T => app.accept<T>(x),
        _ => null,
    }
}
"#,
    );
    baml_db::testing::assert_no_diagnostic_errors(&db);
    mir_snapshot!(
        "mounted_loc_free_runtime_call_target_is_explicit",
        render_mir(&db, file)
    );
}

// ============================================================================
// Array rest-pattern bindings (B-531)
// ============================================================================

/// `[let a, ..let r, let z]` projects the middle as
/// `baml.Array.slice(xs, prefix_len, len - suffix_len)` behind a `len >= 2`
/// guard.
#[test]
fn array_rest_binding_with_suffix_slices_middle() {
    let output = unchecked_mir_of(
        r#"
        function f(xs: int[]) -> int {
            match (xs) {
                [let a, ..let r, let z] => r.length() + a + z,
                _ => 0
            }
        }
        "#,
    );
    mir_snapshot!("array_rest_binding_with_suffix_slices_middle", output);
}

/// With no suffix the slice end is the array length directly; no subtraction.
#[test]
fn array_rest_binding_no_suffix_slices_to_len() {
    let output = unchecked_mir_of(
        r#"
        function f(xs: int[]) -> int {
            match (xs) {
                [let a, ..let r] => r.length() + a,
                _ => 0
            }
        }
        "#,
    );
    mir_snapshot!("array_rest_binding_no_suffix_slices_to_len", output);
}

/// `.._` binds nothing, so it must lower exactly like bare `..`: no
/// `baml.Array.slice` call, no copied middle. This is a requirement on the
/// ungated implementation, not a snapshot of current behavior.
#[test]
fn array_rest_wildcard_skips_slice_projection() {
    let output = unchecked_mir_of(
        r#"
        function f(xs: int[]) -> int {
            match (xs) {
                [let a, .._] => a,
                _ => 0
            }
        }
        "#,
    );
    assert!(
        !output.contains("baml.Array.slice"),
        "wildcard rest must not pay for a slice copy:\n{output}"
    );
}
