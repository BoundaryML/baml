//! Snapshot tests for `baml_compiler2_mir`.
//!
//! Each test creates a minimal DB, adds a `.baml` file, lowers all functions
//! to MIR, and snapshots the pretty-printed output.

mod escape;

use std::fmt::Write;

use baml_compiler2_hir::item_data::{file_functions, function_data, function_source_map};
use baml_compiler2_hir_ty::{callable::ExternalLinkability, package_interface::export_interface};
use baml_compiler2_mir::{
    BcuResolver, InlineCallee, MirFunctionKind, OptLevel, StatementKind, Terminator,
    func_id_for_function, lower_package, pretty::display_function,
};
use baml_db::{ProjectDatabase, testing::assert_no_diagnostic_errors};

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
    let module = lower_package(db, root, OptLevel::Two)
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
    let module = lower_package(&db, root, OptLevel::Two).as_ref().unwrap();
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
    let program = baml_db::CheckedWorld::collect(&db, db.workspace_root().unwrap())
        .expect("the world checks")
        .compile(OptLevel::Two)
        .expect("compile yielding map operations");
    for object in &program.objects {
        let bex_vm_types::Object::Function(function) = object else {
            continue;
        };
        if !["maps", "nested", "generic"].iter().any(|name| {
            function
                .declared_name()
                .is_some_and(|declared| declared == *name)
        }) {
            continue;
        }
        for instruction in &function.bytecode.instructions {
            assert!(
                !matches!(
                    instruction,
                    bex_vm_types::Instruction::LoadMapElement
                        | bex_vm_types::Instruction::StoreMapElement
                        | bex_vm_types::Instruction::AllocMap(1..)
                ),
                "legacy map instruction in {}: {instruction:?}",
                function.name(),
            );
        }
    }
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
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function merge(source: map<string, int>) -> map<string, int> {
  { "a": 0, ...source, "z": 1 }
}
function append(source: int[]) -> int[] {
  [0, ...source, 1]
}
"#,
    );
    assert_no_diagnostic_errors(&db);
    let output = render_mir(&db, file);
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
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Point { x int }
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
    assert_no_diagnostic_errors(&db);
    let output = render_mir(&db, file);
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
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Point { x int }
class Holder { k int }
function methods(k: int, f: float, b: bool, a: string, h: Holder) -> string {
  k.to_string() + f.to_string() + b.to_string() + a.to_string() + h.k.to_string()
}
function literal() -> string { (5).to_string() }
function generic<T>(value: T) -> string { value.to_string() }
function structural(p: Point) -> string { p.to_string() }
function mixed(v: int | string) -> string { v.to_string() }
"#,
    );
    assert_no_diagnostic_errors(&db);
    let output = render_mir(&db, file);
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
        assert!(!mir.contains("as baml.ToString"), "{mir}");
        assert_eq!(
            mir.matches("baml._to_string_default").count(),
            calls,
            "{mir}"
        );
    }
}

#[test]
fn string_plus_chains_join_in_one_step() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Point { x int }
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
    assert_no_diagnostic_errors(&db);
    let output = render_mir(&db, file);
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
    let mut db = make_db();
    let file = db.file(
        "test.baml",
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
    assert_no_diagnostic_errors(&db);
    // Rendering verifies each function: a `next` written into a return place
    // or a named local declared `unknown` is the program's `unknown`.
    let output = render_mir(&db, file);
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
fn a_union_of_recursive_aliases_is_spelled_one_way() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
type A = int | A[]
type B = string | A | B[]
function unfolded(x: B[] | string | int | A[]) -> int { 1 }
function reordered(x: A[] | string | int | B[]) -> int { 1 }
function named(x: B) -> int { 1 }
"#,
    );
    assert_no_diagnostic_errors(&db);
    // `A` folds only once its members are seen, and `B` only once `A` has:
    // the order the aliases appear in does not decide the spelling.
    let output = render_mir(&db, file);
    for name in ["unfolded", "reordered", "named"] {
        let mir = function_mir(&output, name);
        assert!(mir.contains("let _1: user.B // x"), "{name}:\n{mir}");
    }
}

#[test]
fn a_value_call_of_a_never_returning_function_continues_nowhere() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function boom() -> never throws string { throw "x" }
function through_a_value() -> int throws string {
  let f: () -> int throws string = boom;
  f()
}
"#,
    );
    assert_no_diagnostic_errors(&db);
    // The value's type says `int`; the function called returns `never`.
    // Rendering verifies the direct call made of it, which the inliner then
    // replaces with the body: nothing follows the throw.
    let mir = render_mir(&db, file);
    let mir = function_mir(&mir, "through_a_value");
    assert!(mir.contains("throw const \"x\";"), "{mir}");
    assert!(!mir.contains("return;"), "{mir}");
}

#[test]
fn a_function_taking_never_is_never_entered() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function probe(x: never) -> int { x }
function through_a_lambda(x: never) -> int {
  let f = (y: never) -> int { y };
  f(x)
}
"#,
    );
    assert_no_diagnostic_errors(&db);
    // No call passes a value of `never`, so neither body reads one.
    let mir = render_mir(&db, file);
    for function in ["probe", "through_a_lambda"] {
        let mir = function_mir(&mir, function);
        assert!(mir.contains("unreachable;"), "{mir}");
        assert!(!mir.contains("return;"), "{mir}");
    }
}

#[test]
fn a_bound_method_of_a_field_holds_its_receiver_at_the_receivers_type() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
interface Describe { function tag<U>(self, u: U) -> string throws never }
class Box<T> { value T }
implements Describe for Box<int> {
  function tag<U>(self, u: U) -> string throws never { "tag" }
}
class Holder { box Box<int> }
function bind(holder: Holder) -> (u: string) -> string throws never {
  holder.box.tag
}
"#,
    );
    assert_no_diagnostic_errors(&db);
    let mir = render_mir(&db, file);
    let mir = function_mir(&mir, "bind");
    assert!(!mir.contains("narrow"), "{mir}");
}

#[test]
fn a_replaced_generic_field_bound_to_unknown_is_the_programs_unknown() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Box<T> { value T }
function either(x: unknown, y: unknown, c: bool) -> unknown[] {
  let b = if (c) { Box { value: x } } else { Box { value: y } };
  let out: unknown[] = [];
  out.push(b.value);
  out.push(b.value);
  out
}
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
    assert_no_diagnostic_errors(&db);
    // Rendering verifies each function: the slot that replaces `value` is
    // declared `unknown` because `Box<unknown>` declares it so.
    let output = render_mir(&db, file);
    for name in ["either", "reassigned"] {
        let mir = function_mir(&output, name);
        assert!(mir.contains("// checked unknown"), "{name}:\n{mir}");
    }
}

#[test]
fn structural_defaults_call_native_helpers_directly() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
function roundtrip(value: int) -> bool {
  let decoded = int.from_json(value.to_json());
  value.to_string();
  value == decoded
}
"#,
    );
    assert_no_diagnostic_errors(&db);
    let output = render_mir(&db, file);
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
    let program = baml_db::CheckedWorld::collect(&db, db.workspace_root().unwrap())
        .expect("the world checks")
        .compile(OptLevel::Two)
        .expect("compile direct calls");
    let function = program
        .objects
        .iter()
        .find_map(|object| match object {
            bex_vm_types::Object::Function(function)
                if function
                    .declared_name()
                    .is_some_and(|declared| declared == "roundtrip") =>
            {
                Some(function)
            }
            _ => None,
        })
        .expect("roundtrip compiled");
    assert!(
        function
            .bytecode
            .call_layouts
            .values()
            .all(|layout| layout.0.iter().all(Option::is_none)),
        "known native calls need no named-argument adaptation metadata"
    );
}

#[test]
fn structural_defaults_keep_unresolved_receivers_virtual() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Box<T> {
  value T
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
    assert_no_diagnostic_errors(&db);
    let output = render_mir(&db, file);
    assert_eq!(output.matches("virtual_call").count(), 3, "{output}");
    assert!(!output.contains("_to_string_default"), "{output}");
}

#[test]
fn structural_defaults_are_direct_for_nominal_receivers() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
class Record { value int }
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
    assert_no_diagnostic_errors(&db);
    let output = render_mir(&db, file);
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

#[test]
fn mounted_spawn_kind_is_trusted_only_for_precompiled_packages() {
    let mut dependency = make_db();
    dependency.dependency("dependency");
    dependency.file(
        "<builtin>/dependency/native.baml",
        r#"
function untrusted_spawn<T, E>(plan: baml.spawn.Plan<T, E>) -> baml.future.Future<T, E> throws never {
  $spawn
}
"#,
    );
    assert_no_diagnostic_errors(&dependency);
    let mut interface = export_interface(&dependency, dependency.dependency_named("dependency"));
    let exported = interface
        .rows
        .functions
        .values_mut()
        .flat_map(|namespace| namespace.values_mut())
        .find(|function| function.name.as_str() == "untrusted_spawn")
        .expect("exported spawn builtin");
    // Model a hostile/corrupt mounted blob that widens its own linkability.
    // The builtin marker must still not grant compiler-owned lowering trust.
    exported.linkability = ExternalLinkability::Linkable;

    let mut db = make_db();
    db.mount(
        "dependency",
        baml_artifact::encode(baml_artifact::ArtifactKind::PackageInterface, &interface).unwrap(),
    );
    let file = db.file(
        "test.baml",
        r#"
function main<T, E>(plan: baml.spawn.Plan<T, E>) -> baml.future.Future<T, E> throws never {
  dependency.untrusted_spawn(plan)
}
"#,
    );
    assert_no_diagnostic_errors(&db);
    let main_loc = *file_functions(&db, file)
        .iter()
        .find(|&&loc| function_data(&db, loc).name.as_str() == "main")
        .expect("main function");
    let root = file.source_root(&db);
    let module = lower_package(&db, root, OptLevel::Two)
        .as_ref()
        .unwrap_or_else(|error| panic!("MIR lowering failed: {error}"));
    let resolver = BcuResolver::new(&db, root, module).expect("resolver binds");
    let main_id = func_id_for_function(&db, root, main_loc).expect("main has FuncId");
    let main_callee = InlineCallee::Func(main_id);
    let mir = &module.funcs.get_local(main_id).unwrap().body;
    let MirFunctionKind::Bytecode(body) = &mir.kind else {
        panic!("main must lower to bytecode")
    };
    assert!(
        body.blocks
            .iter()
            .any(|block| matches!(block.terminator, Some(Terminator::Call { .. }))),
        "untrusted mounted builtin did not lower as an ordinary call: {}",
        display_function(&resolver, &main_callee, mir)
    );
    assert!(
        !body
            .blocks
            .iter()
            .any(|block| matches!(block.terminator, Some(Terminator::Spawn { .. }))),
        "untrusted mounted spawn marker selected compiler-owned lowering: {}",
        display_function(&resolver, &main_callee, mir)
    );
}

#[test]
fn mounted_intrinsic_kinds_are_trusted_only_for_precompiled_packages() {
    let mut dependency = make_db();
    dependency.dependency("dependency");
    dependency.file(
        "<builtin>/dependency/native.baml",
        r#"
builtin function forged_log(data: unknown) -> void

builtin function forged_type_of<T>() -> reflect.Type
"#,
    );
    assert_no_diagnostic_errors(&dependency);
    let mut interface = export_interface(&dependency, dependency.dependency_named("dependency"));
    // Model a hostile/corrupt mounted blob that widens its own linkability.
    // (A row that also claimed a lang address — `log.info`, `reflect.Type.of`
    // — cannot mount at all: import refuses a target other than the row's
    // own key; see `hir_ty_package_interface`.)
    let mut configured = 0;
    for exported in interface
        .rows
        .functions
        .values_mut()
        .flat_map(|namespace| namespace.values_mut())
    {
        if !matches!(exported.name.as_str(), "forged_log" | "forged_type_of") {
            continue;
        }
        exported.linkability = ExternalLinkability::Linkable;
        configured += 1;
    }
    assert_eq!(
        configured, 2,
        "both forged intrinsic exports were configured"
    );

    let mut db = make_db();
    db.mount(
        "dependency",
        baml_artifact::encode(baml_artifact::ArtifactKind::PackageInterface, &interface).unwrap(),
    );
    let file = db.file(
        "test.baml",
        r#"
function main() -> reflect.Type {
  dependency.forged_log("not compiler-owned")
  dependency.forged_type_of<string>()
}
"#,
    );
    assert_no_diagnostic_errors(&db);
    let main_loc = *file_functions(&db, file)
        .iter()
        .find(|&&loc| function_data(&db, loc).name.as_str() == "main")
        .expect("main function");
    let root = file.source_root(&db);
    let module = lower_package(&db, root, OptLevel::Two)
        .as_ref()
        .unwrap_or_else(|error| panic!("MIR lowering failed: {error}"));
    let resolver = BcuResolver::new(&db, root, module).expect("resolver binds");
    let main_id = func_id_for_function(&db, root, main_loc).expect("main has FuncId");
    let main_callee = InlineCallee::Func(main_id);
    let mir = &module.funcs.get_local(main_id).unwrap().body;
    let MirFunctionKind::Bytecode(body) = &mir.kind else {
        panic!("main must lower to bytecode")
    };
    let call_count = body
        .blocks
        .iter()
        .filter(|block| matches!(block.terminator, Some(Terminator::Call { .. })))
        .count();
    assert_eq!(
        call_count,
        2,
        "forged intrinsics did not lower as ordinary calls: {}",
        display_function(&resolver, &main_callee, mir)
    );
    assert!(
        !body
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .any(|statement| { matches!(&statement.kind, StatementKind::Intrinsic { .. }) }),
        "forged intrinsic metadata selected compiler-owned lowering: {}",
        display_function(&resolver, &main_callee, mir)
    );
    // The consumer links against the rows' addresses in the mounted package;
    // the intrinsic markers select no compiler-owned symbol.
    let rendered = display_function(&resolver, &main_callee, mir);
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
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
interface HasValue { value string }
class Ok { value string implements HasValue {} }
class Warn { value string implements HasValue {} }
class Err { message string }

function f(result: Ok | Warn | Err) -> string {
    if let value: Ok | Warn = result {
        value.value
    } else {
        result.message
    }
}
"#,
    );
    assert_no_diagnostic_errors(&db);
    let output = render_mir(&db, file);
    // Canonical rendering spells every package, the unnamed root under its
    // stand-in label.
    assert!(output.contains(".value#0 as user.HasValue"), "{output}");
}

macro_rules! mir_snapshot {
    ($name:expr, $output:expr) => {
        assert_compiler2_snapshot!(SNAPSHOT_PATH, $name, $output);
    };
}

/// The link-key `where` suffix is the rendered constraint set of the impl —
/// the third leg of `ImplCoherenceKey`. Pins: bounds render at frame indices
/// and canonically SORTED (the written `B & A` order must not fork the key),
/// an unbounded impl gets no suffix (its key stays exactly its display
/// spelling), and an interface default body — interface-owned, no constraint
/// set — gets none either.
#[test]
fn interface_body_link_bounds_suffix_is_sorted_and_scoped_to_bounded_impls() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r"
interface SfxA { function a(self) -> int throws never }
interface SfxB { function b(self) -> int throws never }
interface SfxConv {
    function conv(self) -> int throws never
    function dflt(self) -> int throws never { return 0 }
}
class SfxBox<T> { inner T }
implements<T extends SfxB & SfxA> SfxConv for SfxBox<T> {
    function conv(self) -> int throws never { return 1 }
}
implements SfxConv for int {
    function conv(self) -> int throws never { return 2 }
}
",
    );
    let suffixes: Vec<(String, Option<String>)> = file_functions(&db, file)
        .iter()
        .filter(|&&loc| {
            baml_compiler2_mir::function_is_interface_body(&db, loc)
                && !baml_compiler2_hir::item_data::is_required_interface_method(&db, loc)
        })
        .map(|&loc| {
            (
                function_data(&db, loc).name.to_string(),
                baml_compiler2_mir::interface_body_link_bounds_suffix(&db, loc),
            )
        })
        .collect();
    assert_eq!(
        suffixes,
        vec![
            // The interface's own default body: no impl owner, no suffix.
            ("dflt".to_string(), None),
            // The bounded impl: written `SfxB & SfxA`, rendered sorted.
            (
                "conv".to_string(),
                Some(" where #0: user.SfxA + user.SfxB".to_string()),
            ),
            // The unbounded impl: key = display spelling.
            ("conv".to_string(), None),
        ],
    );
}

#[test]
fn optional_default_prologue_and_source_omission() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
        function add(base: int, amount: int = base + 2) -> int {
          base + amount
        }

        function main() -> int {
          add(5)
        }
        "#,
    );
    mir_snapshot!(
        "optional_default_prologue_and_source_omission",
        render_mir(&db, file)
    );
}

#[test]
fn optional_named_gap_and_explicit_null() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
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
    mir_snapshot!(
        "optional_named_gap_and_explicit_null",
        render_mir(&db, file)
    );
}

#[test]
fn optional_named_reordered_args_evaluate_in_source_order() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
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
        render_mir(&db, file)
    );
}

#[test]
fn optional_dropping_function_value() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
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
    mir_snapshot!("optional_dropping_function_value", render_mir(&db, file));
}

#[test]
fn generic_class_destructure_field_projection_uses_instantiated_type() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
        class Box<T> {
            value T
        }

        function f(boxed: Box<int>) -> int {
            let Box<int> { value } = boxed;
            return value;
        }
        "#,
    );
    let output = render_mir(&db, file);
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
    let mut db = make_db();
    let file = db.file(
        "test.baml",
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
    let output = render_mir(&db, file);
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
    let mut db = make_db();
    // An `unknown` scrutinee may hold a list of any element type, so only an
    // element-precise test tells an `int[]` from a `string[]`.
    let file = db.file(
        "test.baml",
        r#"
        function ints(value: unknown) -> int {
            match (value) {
                let xs: int[] => xs.length(),
                _ => 0,
            }
        }
        "#,
    );
    let output = render_mir(&db, file);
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
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
        class NumberBag {
            field int[]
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
        render_mir(&db, file)
    );
}

#[test]
fn source_param_interface_dispatch_respects_shadowed_local_binding() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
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
    let output = render_mir(&db, file);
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
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
        function f() -> reflect.Type {
            reflect.Type.of<int[]>()
        }
        "#,
    );
    mir_snapshot!("reflect_type_of_array", render_mir(&db, file));
}

// ─── Phase 5: reflect.Type.of with generic type params ───────────────────────

/// `reflect.Type.of<T[]>()` — composite array wrapping a type-var.
/// Should lower to `_N = load_type(Array(TypeArgRef(0)))`.
#[test]
fn reflect_type_of_array_of_typevar() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
        function f<T>() -> reflect.Type {
            reflect.Type.of<T[]>()
        }
        "#,
    );
    mir_snapshot!("reflect_type_of_array_of_typevar", render_mir(&db, file));
}

/// A scoped runtime type is consumed from hir_ty's durable plan: bind the
/// lexical slot once from the operand, then read the slot for the `let x: T`
/// downcast, the generic call's type argument, and `is T`.
#[test]
fn runtime_type_plan_operations_are_explicit() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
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
    baml_db::testing::assert_no_diagnostic_errors(&db);
    mir_snapshot!(
        "runtime_type_plan_operations_are_explicit",
        render_mir(&db, file)
    );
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
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
interface Named { name string }
interface Tagged { tag string }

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
    baml_db::testing::assert_no_diagnostic_errors(&db);
    mir_snapshot!(
        "bounded_type_binding_checks_its_bounds_after_binding_the_slot",
        render_mir(&db, file)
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
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
        function f(xs: int[]) -> int {
            match (xs) {
                [let a, ..let r, let z] => r.length() + a + z,
                _ => 0
            }
        }
        "#,
    );
    mir_snapshot!(
        "array_rest_binding_with_suffix_slices_middle",
        render_mir(&db, file)
    );
}

/// With no suffix the slice end is the array length directly; no subtraction.
#[test]
fn array_rest_binding_no_suffix_slices_to_len() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
        function f(xs: int[]) -> int {
            match (xs) {
                [let a, ..let r] => r.length() + a,
                _ => 0
            }
        }
        "#,
    );
    mir_snapshot!(
        "array_rest_binding_no_suffix_slices_to_len",
        render_mir(&db, file)
    );
}

/// `.._` binds nothing, so it must lower exactly like bare `..`: no
/// `baml.Array.slice` call, no copied middle. This is a requirement on the
/// ungated implementation, not a snapshot of current behavior.
#[test]
fn array_rest_wildcard_skips_slice_projection() {
    let mut db = make_db();
    let file = db.file(
        "test.baml",
        r#"
        function f(xs: int[]) -> int {
            match (xs) {
                [let a, .._] => a,
                _ => 0
            }
        }
        "#,
    );
    let output = render_mir(&db, file);
    assert!(
        !output.contains("baml.Array.slice"),
        "wildcard rest must not pay for a slice copy:\n{output}"
    );
}

/// The O2 bytecode of the user function declared as `name`.
fn o2_instructions(db: &ProjectDatabase, name: &str) -> Vec<bex_vm_types::Instruction> {
    let program = baml_db::CheckedWorld::collect(db, db.workspace_root().unwrap())
        .expect("the world checks")
        .compile(OptLevel::Two)
        .expect("the program compiles");
    program
        .objects
        .iter()
        .find_map(|object| match object {
            bex_vm_types::Object::Function(function)
                if function
                    .declared_name()
                    .is_some_and(|declared| declared == name) =>
            {
                Some(function.bytecode.instructions.clone())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no function `{name}` in the program"))
}

#[test]
fn counting_loop_tests_at_the_bottom() {
    use bex_vm_types::Instruction;
    let mut db = make_db();
    db.file(
        "test.baml",
        r#"
function rotation_probe(n: int) -> int {
  let total = 0;
  for (let i = 0; i < n; i += 1) { total += i; }
  total
}
"#,
    );
    assert_no_diagnostic_errors(&db);
    let instructions = o2_instructions(&db, "rotation_probe");
    // One test guards entry and one closes the loop; no iteration pays for an
    // unconditional jump back to a test at the top.
    let conditional = instructions
        .iter()
        .filter(|instruction| {
            matches!(
                instruction,
                Instruction::PopJumpIfTrue(_)
                    | Instruction::PopJumpIfFalse(_)
                    | Instruction::JumpIfLocalsCmp { .. }
                    | Instruction::JumpIfLocalConstCmp { .. }
            )
        })
        .count();
    assert_eq!(conditional, 2, "{instructions:?}");
    assert!(
        !instructions
            .iter()
            .any(|instruction| matches!(instruction, Instruction::Jump(_))),
        "{instructions:?}"
    );
}

#[test]
fn repeated_test_operand_is_computed_once() {
    use bex_vm_types::Instruction;
    let mut db = make_db();
    db.file(
        "test.baml",
        r#"
function reuse_probe(x: int) -> int {
  if x % 5 == 0 { 1 }
  else if x % 5 == 1 { 2 }
  else if x % 5 == 2 { 3 }
  else { 4 }
}
"#,
    );
    assert_no_diagnostic_errors(&db);
    let instructions = o2_instructions(&db, "reuse_probe");
    let remainders = instructions
        .iter()
        .filter(|instruction| matches!(instruction, Instruction::ModInt))
        .count();
    assert_eq!(remainders, 1, "{instructions:?}");
    // Every arm returns where it would have jumped to a shared return.
    assert!(
        !instructions
            .iter()
            .any(|instruction| matches!(instruction, Instruction::Jump(_))),
        "{instructions:?}"
    );
}
