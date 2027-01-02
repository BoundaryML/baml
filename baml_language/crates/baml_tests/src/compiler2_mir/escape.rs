//! Which objects a linked program keeps on one thread
//! ([`baml_mir_linker::escape`]), over programs compiled from source.
//!
//! Each test compiles and links a program and checks, per named local of one
//! function, whether no other thread can reach what it holds. A wrong `true`
//! is a data race once the backend drops the synchronization, so most cases
//! pin down a way an object leaves.

use baml_bcu::{
    FuncId, FuncKey,
    mir::{Local, MirFunction, MirFunctionKind, Place},
};
use baml_db::{CheckedWorld, OptLevel, ProjectDatabase, testing::assert_no_diagnostic_errors};
use baml_mir_linker::{
    LinkedMirProgram,
    escape::{EscapeFacts, ParamFlow, ProgramEscape, Shared},
};

use super::make_db;
use crate::engine::TestDbExt;

#[test]
fn audit_unrelated_iter_method_can_spawn_with_receiver() {
    assert_locality(
        r#"
interface Launchable {
    function iter(self) -> int throws never;
}
implements Launchable for int[] {
    function iter(self) -> int {
        scope {
            own child = spawn { self.length() };
            await child
        }
    }
}
function main() -> int {
    own xs = [1];
    own result = Launchable.iter(xs);
    xs.push(2);
    result
}
"#,
        "main",
        &[("xs", false)],
    );
}

#[test]
fn reassigned_iterator_parameter_calls_escape() {
    let source = r#"
function consume(mut it: baml.iter.Iterator<Item = int, Error = never>) -> int {
    own before = it.next();
    own xs = [1];
    it = xs.iter();
    own after = it.next();
    0
}
"#;
    // The incoming `mut` iterator is passed as a `SlotRef` whose contained
    // iterator may run user code and retain its receiver (`Shared::Contents`
    // on the `SlotRef` shares the caller's iterator). Its single body
    // assignment must not make either next call an array step.
    assert_locality(source, "consume", &[("it", false), ("xs", false)]);
    assert_eq!(
        param_flows(source, "consume")[0].leaks,
        Shared::Contents,
        "`it` must escape through the opaque iterator calls"
    );
}

/// A linked program and what each of its functions does with its arguments.
///
/// Most tests link at `OptLevel::One`: at `Two` a call to a small function is
/// replaced by its body, and an instance that stays in its function by locals,
/// which leaves no call and no object to classify.
struct Program {
    linked: LinkedMirProgram,
    escape: ProgramEscape,
}

impl Program {
    #[track_caller]
    fn of(db: &ProjectDatabase, file: baml_base::SourceFile) -> Self {
        Self::at(OptLevel::One, db, file)
    }

    #[track_caller]
    fn at(opt: OptLevel, db: &ProjectDatabase, file: baml_base::SourceFile) -> Self {
        assert_no_diagnostic_errors(db);
        let linked = CheckedWorld::collect(db, file.source_root(db))
            .expect("the world checks")
            .compile_linked_mir(opt)
            .unwrap_or_else(|error| panic!("the program links: {error}"));
        let escape = ProgramEscape::analyze(&linked);
        Self { linked, escape }
    }

    #[track_caller]
    fn of_source(source: &str) -> Self {
        let mut db = make_db();
        let file = db.file("test.baml", source);
        Self::of(&db, file)
    }

    /// The program as a release build optimizes it.
    #[track_caller]
    fn optimized(source: &str) -> Self {
        let mut db = make_db();
        let file = db.file("test.baml", source);
        Self::at(OptLevel::Two, &db, file)
    }

    /// The root package's top-level `function`.
    #[track_caller]
    fn function(&self, function: &str) -> (FuncId, &MirFunction) {
        self.linked
            .funcs
            .iter()
            .enumerate()
            .find_map(|(index, (package, func))| {
                let named = *package == self.linked.root_package
                    && matches!(&func.key, FuncKey::Free(name) if name.name().as_str() == function);
                named.then(|| (FuncId::new(u32::try_from(index).unwrap()), &func.body))
            })
            .unwrap_or_else(|| panic!("no function `{function}`"))
    }

    /// The facts of `function`, and each named local, in declaration order. A
    /// shadowed name is its first declaration.
    #[track_caller]
    fn facts(&self, function: &str) -> (EscapeFacts, Vec<(String, Local)>) {
        let (_, mir) = self.function(function);
        let MirFunctionKind::Bytecode(body) = &mir.kind else {
            panic!("`{function}` must lower to bytecode")
        };
        let facts = self.escape.facts(&self.linked.type_defs, body, mir.arity);
        let mut seen = std::collections::HashSet::new();
        let locals = body
            .locals
            .iter()
            .enumerate()
            .filter_map(|(index, decl)| {
                let name = decl.name.as_ref()?.to_string();
                seen.insert(name.clone()).then_some((name, Local(index)))
            })
            .collect();
        (facts, locals)
    }

    /// `(local name, thread-local)` for each named local of `function`.
    #[track_caller]
    fn classify(&self, function: &str) -> Vec<(String, bool)> {
        let (facts, locals) = self.facts(function);
        locals
            .into_iter()
            .map(|(name, local)| {
                let is_local = facts.object_is_thread_local(&Place::Local(local));
                (name, is_local)
            })
            .collect()
    }
}

/// What `function` does with each of its arguments, as its callers see it.
#[track_caller]
fn param_flows(source: &str, function: &str) -> Vec<ParamFlow> {
    let program = Program::of_source(source);
    let (id, _) = program.function(function);
    program
        .escape
        .summary(id)
        .unwrap_or_else(|| panic!("`{function}` has a summary"))
        .params
        .to_vec()
}

#[track_caller]
fn assert_locality(source: &str, function: &str, expected: &[(&str, bool)]) {
    assert_program_locality(&Program::of_source(source), function, expected);
}

/// [`assert_locality`], and the same of the program optimized as a release
/// build is, where the calls are replaced by their bodies.
#[track_caller]
fn assert_locality_at_every_level(source: &str, function: &str, expected: &[(&str, bool)]) {
    assert_locality(source, function, expected);
    assert_program_locality(&Program::optimized(source), function, expected);
}

#[track_caller]
fn assert_program_locality(program: &Program, function: &str, expected: &[(&str, bool)]) {
    let actual = program.classify(function);
    for (name, local) in expected {
        let found = actual
            .iter()
            .find(|(actual, _)| actual == name)
            .unwrap_or_else(|| panic!("no local `{name}` in {actual:?}"));
        assert_eq!(
            found.1, *local,
            "`{name}` thread-local should be {local}; all: {actual:?}"
        );
    }
}

/// A linked program holds the code of every package, so a call into a
/// dependency is judged by what the dependency's function does, like any other.
#[test]
fn dependency_calls_are_seen_through() {
    let mut db = make_db();
    db.dependency("dep");
    db.file(
        "<builtin>/dep/lib.baml",
        r#"
function fresh() -> int[] { [1] }
function read(xs: int[]) -> int { xs[0] }
function publish(xs: int[]) -> int { scope { own child = spawn { xs.length() }; await child } }
"#,
    );
    let file = db.file(
        "test.baml",
        r#"
function recurse(xs: int[], n: int) -> int {
    if (n > 0) { recurse(xs, n - 1) } else { dep.read(xs) }
}
function main() -> int {
    let made = dep.fresh();
    let passed = [2];
    let recursive = [3];
    let published = [4];
    dep.publish(published);
    dep.read(passed) + recurse(recursive, 1) + made[0] + passed[0] + recursive[0]
}
"#,
    );
    assert_program_locality(
        &Program::of(&db, file),
        "main",
        &[
            ("made", true),
            ("passed", true),
            ("recursive", true),
            ("published", false),
        ],
    );
}

#[test]
fn fresh_array_built_and_read_is_thread_local() {
    assert_locality(
        r#"
function main() -> int {
  let xs = [1, 2];
  xs.push(3);
  xs[0] + xs.length()
}
"#,
        "main",
        &[("xs", true)],
    );
}

#[test]
fn iterated_array_is_shared() {
    // Under BEP-110, `for (borrow x in xs)` over an array lowers directly
    // without escaping through an opaque iterator, so `xs` stays thread-local.
    assert_locality(
        r#"
function main() -> int {
  own xs = [1, 2];
  own total = 0;
  for (borrow x in xs) { total += x; }
  total
}
"#,
        "main",
        &[("xs", true)],
    );
}

#[test]
fn returning_an_object_keeps_it_thread_local() {
    assert_locality(
        r#"
function main() -> int[] {
  let xs = [1];
  xs[0] = 2;
  xs
}
"#,
        "main",
        &[("xs", true)],
    );
}

#[test]
fn parameters_are_shared() {
    assert_locality(
        r#"
function main(ys: int[]) -> int {
  borrow zs = ys;
  zs[0]
}
"#,
        "main",
        &[("ys", false), ("zs", false)],
    );
}

/// Leaks its argument: `reverse` is a builtin the analysis does not know.
/// A callee that hands its argument to another task: a leak however precise
/// the analysis of builtins becomes.
const LEAK: &str =
    "function keep(xs: int[]) -> int { scope { own child = spawn { xs.length() }; await child } }";

#[test]
fn passing_to_a_leaking_call_shares_every_alias() {
    assert_locality(
        &format!(
            r#"
{LEAK}
function main() -> int {{
  own xs = [1];
  borrow alias = xs;
  keep(alias)
}}
"#
        ),
        "main",
        &[("xs", false), ("alias", false)],
    );
}

#[test]
fn storing_into_a_shared_object_shares_the_value() {
    assert_locality(
        r#"
class Box {
  mut items: int[]
}
function main(mut b: Box) -> int {
  own xs = [1];
  b.items = xs;
  b.items[0]
}
"#,
        "main",
        &[("xs", false)],
    );
}

#[test]
fn storing_into_a_fresh_object_keeps_both_thread_local() {
    assert_locality(
        r#"
class Box {
  items: int[]
}
function main() -> int {
  own xs = [1];
  own b = Box { items: xs };
  b.items[0]
}
"#,
        "main",
        &[("xs", true), ("b", true)],
    );
}

#[test]
fn leaking_a_loaded_element_shares_what_was_stored() {
    assert_locality(
        &format!(
            r#"
{LEAK}
function main() -> int {{
  own inner = [1];
  own outer = [inner];
  borrow again = outer[0];
  keep(again)
}}
"#
        ),
        "main",
        &[("inner", false), ("again", false), ("outer", true)],
    );
}

#[test]
fn pushing_onto_a_shared_array_shares_the_item() {
    assert_locality(
        r#"
function main(mut out: int[][]) -> int {
  own xs = [1];
  out.push(own xs);
  out[0][0]
}
"#,
        "main",
        &[("xs", false)],
    );
}

#[test]
fn method_receivers_follow_the_method_summary() {
    assert_locality(
        r#"
class Point {
  mut x: int
  function get(self) -> int { self.x }
}
function main() -> int {
  own p = Point { x: 1 };
  own q = Point { x: 2 };
  q.x = 3;
  p.get() + q.x
}
"#,
        "main",
        &[("p", true), ("q", true)],
    );
}

#[test]
fn closures_share_what_they_capture() {
    assert_locality(
        r#"
function main() -> int {
  own xs = [1];
  borrow f = () -> int { xs[0] };
  f()
}
"#,
        "main",
        &[("xs", false)],
    );
}

#[test]
fn spawned_work_shares_its_plan() {
    assert_locality(
        r#"
function first(xs: int[]) -> int { xs[0] }
function main() -> int {
  own xs = [1];
  own ys = [2];
  scope {
    own f = spawn { first(xs) };
    ys[0] + await f
  }
}
"#,
        "main",
        &[("xs", false), ("ys", true)],
    );
}

#[test]
fn thrown_values_are_shared() {
    assert_locality(
        r#"
function main() -> int {
  let xs = [1];
  if (xs[0] > 0) { throw xs; }
  0
}
"#,
        "main",
        &[("xs", false)],
    );
}

#[test]
fn string_keyed_maps_stay_thread_local() {
    assert_locality_at_every_level(
        r#"
function main() -> int {
  let m = {"a": 1};
  m["b"] = 2;
  if (m.has("a")) { m["a"] } else { 0 }
}
"#,
        "main",
        &[("m", true)],
    );
}

#[test]
fn map_values_that_leak_share_the_map_contents() {
    assert_locality_at_every_level(
        &format!(
            r#"
{LEAK}
function main() -> int {{
  let xs = [1];
  let m = {{"a": xs}};
  keep(m["a"])
}}
"#
        ),
        "main",
        &[("xs", false), ("m", true)],
    );
}

#[test]
fn an_iterator_that_leaks_shares_its_array() {
    assert_locality(
        r#"
function drain<T>(it: T) -> int { scope { own child = spawn { `${it}`.length() }; await child } }
function main() -> int {
  own xs = [1, 2];
  drain(xs.iter())
}
"#,
        "main",
        &[("xs", false)],
    );
}

#[test]
fn a_callee_that_only_reads_keeps_arguments_thread_local() {
    assert_locality(
        r#"
function first(xs: int[]) -> int { xs[0] + xs.length() }
function main() -> int {
  let xs = [1];
  first(xs) + xs[0]
}
"#,
        "main",
        &[("xs", true)],
    );
}

#[test]
fn a_fresh_return_value_is_thread_local_in_the_caller() {
    assert_locality(
        r#"
function make(n: int) -> int[] { [n, n + 1] }
function main() -> int {
  let xs = make(1);
  xs[0] = 3;
  xs[1]
}
"#,
        "main",
        &[("xs", true)],
    );
}

#[test]
fn a_returned_argument_aliases_it_in_the_caller() {
    assert_locality(
        &format!(
            r#"
{LEAK}
function same(xs: int[]) -> int[] lends {{ xs }} {{ lend xs }}
function main() -> int {{
  own xs = [1];
  borrow ys = same(xs);
  keep(ys)
}}
"#
        ),
        "main",
        &[("xs", false), ("ys", false)],
    );
}

#[test]
fn a_callee_that_stores_one_argument_in_another_links_them() {
    assert_locality(
        r#"
function put(mut out: int[][], own xs: int[]) -> int { out.push(own xs) }
function main(mut shared: int[][]) -> int {
  own xs = [1];
  own fresh: int[][] = [];
  own ys = [2];
  put(mut shared, own xs);
  put(mut fresh, own ys);
  shared[0][0] + fresh[0][0]
}
"#,
        "main",
        &[("xs", false), ("fresh", true), ("ys", true)],
    );
}

#[test]
fn a_recursive_callee_that_only_reads_keeps_arguments_thread_local() {
    assert_locality(
        r#"
function walk(xs: int[], n: int) -> int {
  if (n == 0) { xs[0] } else { walk(xs, n - 1) }
}
function main() -> int {
  let xs = [1];
  walk(xs, 3)
}
"#,
        "main",
        &[("xs", true)],
    );
}

#[test]
fn a_recursive_callee_that_spawns_at_its_base_case_shares_arguments() {
    assert_locality(
        r#"
function walk(xs: int[], n: int) -> int {
  if (n == 0) {
    scope {
      own child = spawn { xs.length() };
      await child
    }
  } else {
    walk(xs, n - 1)
  }
}
function main() -> int {
  let xs = [1];
  walk(xs, 3)
}
"#,
        "main",
        &[("xs", false)],
    );
}

#[test]
fn mutually_recursive_callees_share_what_either_leaks() {
    assert_locality(
        r#"
function even(xs: int[], n: int) -> int {
  if (n == 0) { xs[0] } else { odd(xs, n - 1) }
}
function odd(xs: int[], n: int) -> int {
  if (n == 0) {
    scope {
      own child = spawn { xs.length() };
      await child
    }
  } else {
    even(xs, n - 1)
  }
}
function main() -> int {
  let xs = [1];
  let ys = [2];
  even(xs, 3) + ys[0]
}
"#,
        "main",
        &[("xs", false), ("ys", true)],
    );
}

#[test]
fn leaks_compose_through_calls() {
    assert_locality(
        &format!(
            r#"
{LEAK}
function forward(xs: int[]) -> int {{ keep(xs) }}
function main() -> int {{
  let xs = [1];
  forward(xs)
}}
"#
        ),
        "main",
        &[("xs", false)],
    );
}

#[test]
fn immutable_values_do_not_share_their_neighbours() {
    assert_locality(
        &format!(
            r#"
{LEAK}
function shout(s: string) -> int {{ [s].reverse().length() }}
class Named {{
  name: string
  items: int[]
}}
function main() -> int {{
  let n = Named {{ name: "a", items: [1] }};
  let name = n.name;
  shout(name) + shout(n.name) + n.items[0]
}}
"#
        ),
        "main",
        &[("n", true)],
    );
}

#[test]
fn builtin_calls_on_a_field_receiver_are_seen_through() {
    assert_locality(
        r#"
class Queue {
  mut items: int[]
}
function main() -> int {
  let q = Queue { items: [] };
  q.items.push(1);
  q.items.length() + q.items[0]
}
"#,
        "main",
        &[("q", true)],
    );
}

#[test]
fn collected_map_keys_and_values_share_the_entries() {
    assert_locality(
        &format!(
            r#"
{LEAK}
function main() -> int {{
  let xs = [1];
  let m = {{"a": xs}};
  let ks = m.keys().collect();
  let vs = m.values().collect();
  keep(vs[0]) + ks.length()
}}
"#
        ),
        "main",
        // Iterator dispatch can conservatively share its source and cursor;
        // the child's sharing must survive collection through either adapter.
        &[("xs", false)],
    );
}

#[test]
fn map_entry_tuple_slots_alias_values_read_through_get() {
    assert_locality(
        r#"
function main() -> int {
    own xs = [1];
    own m: map<string, int[]> = {};
    m.set("a", own xs);
    borrow pairs = m.entries().collect();
    borrow extracted = pairs[0].1;
    scope {
        own worker = spawn { extracted.length() };
        borrow from_get: int[] = m.get("a") else { return 0; };
        from_get.length() + await worker
    }
}
"#,
        "main",
        &[("xs", false), ("extracted", false), ("from_get", false)],
    );
}

#[test]
fn native_map_entry_pair_preserves_child_aliases() {
    assert_locality(
        r#"
function main() -> int {
    own xs = [1];
    own m: map<string, int[]> = {};
    m.set("a", own xs);
    own it = m.entries();
    match (it.next()) {
        borrow pair: (string, int[]) => {
            borrow extracted = pair.1;
            scope {
                own worker = spawn { extracted.length() };
                borrow from_get: int[] = m.get("a") else { return 0; };
                from_get.length() + await worker
            }
        },
        _ => 0,
    }
}
"#,
        "main",
        &[("xs", false), ("extracted", false), ("from_get", false)],
    );
}

#[test]
fn class_keyed_maps_stay_opaque() {
    assert_locality(
        r#"
class Key {
  k: int
}
function main(own key: Key) -> int {
  own m: map<Key, int[]> = {};
  own xs = [1];
  m[key] = xs;
  m.length()
}
"#,
        "main",
        &[("xs", false), ("m", false)],
    );
}

#[test]
fn comparing_with_null_runs_no_user_code() {
    assert_locality(
        r#"
class Node {
  next: Node?
  value: int
}
function main() -> int {
  let n = Node { next: null, value: 1 };
  let m = Node { next: null, value: 2 };
  let o = Node { next: null, value: 3 };
  if (o.next == null && n != m) { n.value + o.value } else { 0 }
}
"#,
        "main",
        &[("n", false), ("m", false), ("o", true)],
    );
}

#[test]
fn fresh_results_of_declared_builtins_are_thread_local() {
    assert_locality(
        r#"
function main(s: string) -> int {
  own parts = s.split(",");
  own lines = s.lines();
  own cps = s.to_code_points();
  parts.length() + lines.length() + cps[0]
}
"#,
        "main",
        &[("parts", true), ("lines", true), ("cps", true)],
    );
}

#[test]
fn inserting_into_a_shared_array_shares_the_item() {
    assert_locality(
        r#"
function main(mut shared: int[][]) -> int {
  own xs = [1];
  own ys = [2];
  own zs = [3];
  shared.insert(own xs, 0);
  shared.unshift(own ys);
  own local: int[][] = [];
  local.insert(own zs, 0);
  shared[0][0] + local[0][0] + local.length()
}
"#,
        "main",
        &[("xs", false), ("ys", false), ("zs", true), ("local", true)],
    );
}

const MASKED: &str = r#"
function total(xs: int[], ys: int[]) -> int { xs[0] + ys[0] }
function forward(xs: int[], mut shared: int[][]) -> int {
  own mine = [1];
  shared.push(own mine);
  total(xs, [2])
}
function leaky(xs: int[]) -> int {
  scope {
    own child = spawn { xs.length() };
    await child
  }
}
function main(mut outside: int[][]) -> int {
  own xs = [1];
  forward(xs, mut outside) + leaky([3])
}
"#;

/// An object from a parameter is the caller's to judge: shared in the body,
/// and no leak in what callers see.
#[test]
fn a_parameter_is_as_shared_as_its_argument() {
    assert_locality(
        MASKED,
        "forward",
        // `mine` is stored into `shared`'s contents: as local as `shared` is.
        &[("xs", false), ("shared", false), ("mine", false)],
    );
    for flow in param_flows(MASKED, "forward") {
        assert!(
            flow.leaks == Shared::Nothing && !flow.to_return && flow.into_params == 0,
            "{flow:?}"
        );
    }
}

#[test]
fn a_parameter_the_body_leaks_is_a_leak_for_callers() {
    assert_eq!(param_flows(MASKED, "leaky")[0].leaks, Shared::Whole);
}

#[test]
fn callers_keep_what_a_callee_only_reads() {
    // `forward(xs, outside)`: a fresh array stays local, a parameter does not.
    assert_locality(MASKED, "main", &[("xs", true), ("outside", false)]);
    // Neither leaks through `forward` or `total`.
    assert_eq!(param_flows(MASKED, "main")[0].leaks, Shared::Nothing);
}

#[test]
fn native_effects_match_functions_written_in_rust() {
    use baml_bcu::mir::{BuiltinKind, HeapEscapeReturn, NATIVE_ESCAPE_EFFECTS};

    let program = Program::of_source("function main() -> int { 0 }");
    for (key, effect) in NATIVE_ESCAPE_EFFECTS {
        let function = program
            .linked
            .funcs
            .iter()
            .map(|(_, func)| &func.body)
            .find(|function| {
                matches!(
                    &function.kind,
                    MirFunctionKind::Builtin {
                        kind: BuiltinKind::Vm,
                        native_key__vm_only: Some(native),
                        ..
                    } if native == key
                )
            })
            .unwrap_or_else(|| panic!("no Rust function `{key}`"));
        assert_eq!(function.arity, effect.arity, "{key}");
        for &index in effect.effect.keeps {
            assert!(index < effect.arity, "{key}: keeps {index}");
        }
        if let HeapEscapeReturn::Fresh(indices) = effect.effect.returns {
            for &index in indices {
                assert!(index < effect.arity, "{key}: Fresh {index}");
            }
        }
    }
}

#[test]
fn callbacks_share_elements_without_sharing_the_receiver() {
    let source = r#"
class Item { value: int }
function main() -> int {
  own item = Item { value: 1 };
  own items = [item];
  own mapped = items.map((x: Item) -> Item { Item { value: x.value } });
  mapped[0].value + items.length()
}
"#;
    // `map` does not know what its callback does with an element.
    assert_locality(
        source,
        "main",
        &[("item", false), ("items", true), ("mapped", true)],
    );
    // With the callback seen through, it keeps nothing.
    assert_program_locality(
        &Program::optimized(source),
        "main",
        &[("item", true), ("items", true), ("mapped", true)],
    );
}

/// A callback nobody sees through may keep each element, never the array.
#[test]
fn an_unknown_callback_shares_the_elements_only() {
    assert_locality_at_every_level(
        r#"
class Item { value: int }
function main(mut f: mut (x: Item) -> Item) -> int {
  own item = Item { value: 1 };
  own items = [item];
  own mapped = items.map(mut f);
  mapped[0].value + items.length()
}
"#,
        "main",
        &[("item", false), ("items", true), ("mapped", true)],
    );
}

/// Equality runs a class's own `eq`, but never against a value that cannot
/// change.
#[test]
fn equality_shares_objects_only_with_objects() {
    assert_locality_at_every_level(
        r#"
class Item { value: int }
function main(other: unknown, text: string) -> bool {
  own compared = Item { value: 1 };
  borrow kept: unknown = compared;
  own a = kept == other;
  own plain = Item { value: 2 };
  borrow unkept: unknown = plain;
  own b = unkept == text;
  a && b && compared.value == plain.value
}
"#,
        "main",
        &[("compared", false), ("plain", true)],
    );
}

#[test]
fn string_conversion_overrides_share_elements_without_sharing_the_receiver() {
    assert_locality_at_every_level(
        r#"
class Item { value: int }
function main() -> int {
  let item = Item { value: 1 };
  let items = [item];
  let text = items.join(",");
  items.length() + text.length()
}
"#,
        "main",
        &[("item", false), ("items", true)],
    );
}

#[test]
fn awaited_objects_are_shared() {
    assert_locality(
        r#"
function main() -> int {
    own xs = scope {
        own child = spawn { [42] };
        await child
    };
    xs[0]
}
"#,
        "main",
        &[("xs", false)],
    );
}

#[test]
fn global_objects_are_shared() {
    assert_locality(
        r#"
const SHARED = [42];
function main() -> int {
    borrow xs = SHARED;
    xs[0]
}
"#,
        "main",
        &[("xs", false)],
    );
}

#[test]
fn sysop_results_are_shared() {
    assert_locality(
        r#"
function main() -> bool {
    let glob = baml.glob.new("*");
    glob.matches("file")
}
"#,
        "main",
        &[("glob", false)],
    );
}

#[test]
fn an_uncaptured_alias_of_a_captured_value_is_shared() {
    assert_locality(
        r#"
function main() -> int {
    own original = [1];
    borrow captured = original;
    borrow read = () -> int { captured[0] };
    original[0] + read()
}
"#,
        "main",
        &[("original", false)],
    );
}

#[test]
fn an_explicit_spawn_plan_is_shared() {
    assert_locality(
        r#"
function main() -> int {
    let plan = baml.spawn.Plan<int, never> {
        body: () -> int throws never { 1 },
        name: null,
        semaphores: [],
        cancel_tokens: [],
        root: false,
    };
    let child = baml.spawn.__spawn(plan);
    await child
}
"#,
        "main",
        &[("plan", false)],
    );
}

#[test]
fn sysop_arguments_are_shared() {
    // A sys-op receives its object arguments as heap handles.
    assert_locality(
        r#"
function main() -> int {
    own options = baml.glob.ScanOptions {
        cwd: null,
        dot: true,
        absolute: null,
        follow_symlinks: null,
        throw_error_on_broken_symlink: null,
        only_files: null,
    };
    own fresh = baml.glob.ScanOptions {
        cwd: null,
        dot: true,
        absolute: null,
        follow_symlinks: null,
        throw_error_on_broken_symlink: null,
        only_files: null,
    };
    own paths = baml.glob.new("*").scan(options);
    if (fresh.dot == true) { paths.length() } else { 0 }
}
"#,
        "main",
        &[("options", false), ("fresh", true)],
    );
}

#[test]
fn fields_of_a_finalized_instance_are_shared() {
    // The collector runs `drop` in a VM of its own once the instance is
    // garbage, while `main` may still hold the array.
    assert_locality(
        r#"
class Resource {
    mut log: int[],
    implements baml.Drop {
        function drop(last self) -> void throws never { self.log.push(0); }
    }
}
class Plain {
    mut log: int[],
}
function main() -> int {
    own held = [1];
    own resource = Resource { log: held };
    own kept = [2];
    own plain = Plain { log: kept };
    resource.log.push(3);
    plain.log.push(4);
    resource.log[0] + plain.log[0]
}
"#,
        "main",
        &[
            ("held", false),
            ("kept", true),
            ("resource", true),
            ("plain", true),
        ],
    );
}

#[test]
fn fields_of_a_finalized_instance_built_in_a_callee_are_shared() {
    assert_locality(
        r#"
class Resource {
    mut log: int[],
    implements baml.Drop {
        function drop(last self) -> void throws never { self.log.push(0); }
    }
}
function abandon(own log: int[]) -> void throws never {
    own resource = Resource { log };
    resource.log.push(-1);
}
function main() -> int {
    own log: int[] = [1];
    abandon(own log);
    0
}
"#,
        "main",
        &[("log", false)],
    );
}

/// The finalizer of a dependency's class is found in the linked program, like
/// that of any other class.
#[test]
fn only_dependency_classes_with_a_finalizer_share_their_fields() {
    let mut db = make_db();
    db.dependency("dep");
    db.file(
        "<builtin>/dep/lib.baml",
        r#"
class Box {
    mut items: int[],
}
class Resource {
    mut items: int[],
    implements baml.Drop {
        function drop(last self) -> void throws never { self.items.push(0); }
    }
}
"#,
    );
    let file = db.file(
        "test.baml",
        r#"
function main() -> int {
    own items = [1];
    own boxed = dep.Box { items };
    own held = [2];
    own resource = dep.Resource { items: held };
    boxed.items.push(2);
    resource.items.push(3);
    boxed.items[0] + resource.items[0]
}
"#,
    );
    assert_program_locality(
        &Program::of(&db, file),
        "main",
        &[("items", true), ("held", false)],
    );
}

#[test]
fn review_late_publication_through_returned_alias() {
    assert_locality(
        r#"
function identity(xs: int[]) -> int[] lends { xs } { lend xs }
function publish(xs: int[]) -> void { scope { own child = spawn { xs.length() }; await child; } }
function main() -> int {
    own xs = [1];
    xs.push(2);
    borrow alias = identity(xs);
    publish(alias);
    xs[0]
}
"#,
        "main",
        &[("xs", false), ("alias", false)],
    );
}

#[test]
fn review_map_callback_returns_shared_array() {
    assert_locality_at_every_level(
        r#"
function main(shared: baml.sync.Mutex<int[]>) -> int {
    own mapped = [1].map((n: int) -> baml.sync.Mutex<int[]> { shared.clone() });
    borrow item = mapped[0];
    item.with((g) -> { g.push(2); });
    item.with((g) -> { g[0] })
}
"#,
        "main",
        &[("mapped", true), ("item", false)],
    );
}

#[test]
fn review_defer_publishes_array_after_local_access() {
    assert_locality(
        r#"
function publish(xs: int[]) -> void { scope { own child = spawn { xs.length() }; await child; } }
function main() -> int {
    own xs = [1];
    defer { publish(xs); }
    xs.push(2);
    xs[0]
}
"#,
        "main",
        &[("xs", false)],
    );
}

#[test]
fn review_a_local_container_can_hold_shared_contents() {
    let program = Program::of_source(
        r#"
function read(nested: int[][]) -> int { nested[0][0] }
function main(own shared: int[]) -> int {
    own nested = [shared];
    borrow inner = nested[0];
    read(nested) + inner[0]
}
"#,
    );
    assert_program_locality(&program, "main", &[("nested", true), ("inner", false)]);
    let (read, _) = program.function("read");
    let flows = &program.escape.summary(read).unwrap().params;
    assert_eq!(flows[..], [ParamFlow::default()]);
}

#[test]
fn review_parameters_past_the_masked_ones_leak() {
    let params = (0..65)
        .map(|i| format!("p{i}: int[]"))
        .collect::<Vec<_>>()
        .join(", ");
    let source = format!("function main({params}) -> int {{ p64[0] }}");
    let flows = param_flows(&source, "main");
    assert_eq!(flows[63].leaks, Shared::Nothing);
    assert_eq!(flows[64].leaks, Shared::Whole);
    assert_locality(&source, "main", &[("p63", false), ("p64", false)]);
}

#[test]
fn review_a_callee_that_starts_spawning_shares_its_argument() {
    use salsa::Setter;
    let mut db = make_db();
    let source = r#"
function helper(xs: int[]) -> int { xs.length() }
function main() -> int { let xs = [1]; helper(xs); xs[0] }
"#;
    let file = db.file("test.baml", source);
    assert_program_locality(&Program::of(&db, file), "main", &[("xs", true)]);
    file.set_text(&mut db).to(source.replace(
        "xs.length()",
        "scope { own child = spawn { xs.length() }; await child }",
    ));
    assert_program_locality(&Program::of(&db, file), "main", &[("xs", false)]);
}
