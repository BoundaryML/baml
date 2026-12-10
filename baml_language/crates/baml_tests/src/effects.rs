//! BEP-91 effect inference (`baml_compiler2_hir_ty::effects`): the
//! verification cases of the BEP's page A, plus callback instantiation.

#[cfg(test)]
mod tests {
    use baml_compiler2_hir_ty::effects::{Hole, function_effects};
    use baml_db::ProjectDatabase;

    use crate::engine::TestDbExt;

    /// `name`'s effects as sorted strings: tag names, and holes by kind
    /// (`Param(f)`, `InterfaceMethod(m)`, `Field(f)`, `Indirect`, `Top`).
    fn effects_of(db: &ProjectDatabase, file: baml_base::SourceFile, name: &str) -> Vec<String> {
        let function = *baml_compiler2_hir::item_data::file_functions(db, file)
            .iter()
            .find(|&&loc| {
                baml_compiler2_hir::item_data::function_data(db, loc)
                    .name
                    .as_str()
                    == name
            })
            .unwrap_or_else(|| panic!("function `{name}` not found"));
        let effects = function_effects(db, function);
        let mut out: Vec<String> = effects.tags.iter().map(|t| t.name().to_string()).collect();
        out.extend(effects.holes.iter().map(|hole| match hole {
            Hole::InterfaceMethod { method, .. } => format!("InterfaceMethod({method})"),
            Hole::Param(name) => format!("Param({name})"),
            Hole::Indirect => "Indirect".to_string(),
            Hole::Top => "Top".to_string(),
            Hole::Dispatch(method) => format!("Dispatch({method})"),
        }));
        out.sort();
        out
    }

    fn check(source: &str, expected: &[(&str, &[&str])]) {
        let mut db = crate::compiler2_tir::support::make_db();
        let file = db.file("test.baml", source);
        for (name, want) in expected {
            assert_eq!(effects_of(&db, file, name), *want, "effects of `{name}`");
        }
    }

    #[test]
    fn a_builtin_call_incurs_its_declared_tags() {
        check(
            r#"
function load(path: string) -> string { baml.fs.read(path) }
function say(s: string) -> null { baml.io.println(s) }
function pure(x: int) -> int { x + 1 }
"#,
            &[
                ("load", &["FsRead", "RustIo"]),
                ("say", &["Console", "RustIo"]),
                ("pure", &[]),
            ],
        );
    }

    #[test]
    fn a_callback_parameter_is_instantiated_per_call() {
        check(
            r#"
function each(xs: int[], f: (int) -> null) -> null {
    for (let x in xs) { f(x) }
    null
}
function loud() -> null { each([1, 2], (x) -> { baml.io.println("x") }) }
function quiet() -> null { each([1, 2], (x) -> { null }) }
function named() -> null { each(f = (x) -> { baml.io.println("n") }, xs = [1]) }
function forwards(g: (int) -> null) -> null { each([1], g) }
"#,
            &[
                ("each", &["Param(f)"]),
                ("loud", &["Console", "RustIo"]),
                ("quiet", &[]),
                ("named", &["Console", "RustIo"]),
                ("forwards", &["Param(g)"]),
            ],
        );
    }

    #[test]
    fn a_method_callback_skips_the_bound_receiver() {
        check(
            r#"
class Runner {
    n: int,
    function run(self, f: () -> null) -> null { f() }
}
function go() -> null {
    let r = Runner { n: 1 };
    r.run(() -> { baml.io.println("x") })
}
"#,
            &[("go", &["Console", "RustIo"])],
        );
    }

    #[test]
    fn a_native_function_calls_the_callable_it_is_handed() {
        check(
            r#"
function lengths(paths: string[]) -> int[] {
    paths.map((p) -> { baml.fs.read(p) catch (e) { _ => "" } }).map((s) -> { s.length() })
}
"#,
            &[("lengths", &["FsRead", "RustIo"])],
        );
    }

    #[test]
    fn mutually_recursive_functions_share_one_effect() {
        check(
            r#"
function ping(n: int) -> null {
    if (n > 0) { pong(n - 1) } else { baml.io.println("done") }
}
function pong(n: int) -> null { ping(n) }
"#,
            &[
                ("ping", &["Console", "RustIo"]),
                ("pong", &["Console", "RustIo"]),
            ],
        );
    }

    #[test]
    fn closures_spawn_await_and_catch() {
        check(
            r#"
function stores() -> int {
    let f = () -> { baml.fs.read("x") };
    1
}
function calls_in_place() -> string { (() -> { baml.fs.read("x") })() }
function caught() -> string { baml.fs.read("p") catch (e) { _ => "" } }
function spawns(path: string) -> string {
    let fut = spawn { baml.fs.read(path) };
    await fut
}
"#,
            &[
                ("stores", &[]),
                ("calls_in_place", &["FsRead", "RustIo"]),
                ("caught", &["FsRead", "RustIo"]),
                ("spawns", &["FsRead", "RustIo", "Suspend"]),
            ],
        );
    }

    #[test]
    fn calls_decided_elsewhere_leave_holes_and_keep_known_tags() {
        check(
            r#"
interface Source {
    function get(self) -> string throws never;
}
class Retry {
    attempts: int,
    op: () -> string throws never,
}
function from_source(s: Source) -> string {
    baml.io.println("reading");
    s.get()
}
function run(r: Retry) -> string { (r.op)() }
function local() -> string {
    let f = () -> { "x" };
    f()
}
function compiles() -> reflect.Package {
    reflect.Package.compile({ "f.baml": "function f() -> int { 1 }" })
}
"#,
            &[
                ("compiles", &["RustIo", "Top"]),
                (
                    "from_source",
                    &[
                        "Console",
                        "Indirect",
                        "InterfaceMethod(get)",
                        "Param(s)",
                        "RustIo",
                    ],
                ),
                ("run", &["Param(r)"]),
                ("local", &[]),
            ],
        );
    }

    #[test]
    fn a_container_holds_the_effects_of_what_flows_into_it() {
        check(
            r#"
function fa() -> string { "a" }
function read_something() -> string { baml.fs.read("x") catch (e) { _ => "" } }
function say() -> string { baml.io.println("hi"); "" }
function from_literal() -> string {
    let fs = [fa, read_something];
    let x = fs[0];
    x()
}
function from_push() -> string {
    let hs: (() -> string throws never)[] = [];
    hs.push(say);
    hs[0]()
}
function through_alias() -> string {
    let a: (() -> string throws never)[] = [];
    let b = a;
    b.push(read_something);
    a[0]()
}
function pure_list() -> string {
    let fs = [fa];
    fs[0]()
}
"#,
            &[
                ("from_literal", &["FsRead", "RustIo"]),
                ("from_push", &["Console", "RustIo"]),
                ("through_alias", &["FsRead", "RustIo"]),
                ("pure_list", &[]),
            ],
        );
    }

    #[test]
    fn a_stored_function_costs_what_was_stored() {
        check(
            r#"
class Retry {
    attempts: int,
    op: () -> string throws never,
}
class Job {
    retry: Retry,
}
function run(r: Retry) -> string { (r.op)() }
function quiet() -> string { run(Retry { attempts: 1, op: () -> "x" }) }
function loud() -> string {
    run(Retry { attempts: 1, op: () -> { baml.io.println("trying"); "x" } })
}
function via_local() -> string {
    let r = Retry { attempts: 1, op: () -> { baml.fs.read("p") catch (e) { _ => "" } } };
    run(r)
}
function nested() -> string {
    let j = Job { retry: Retry { attempts: 1, op: () -> "x" } };
    (j.retry.op)()
}
"#,
            &[
                ("run", &["Param(r)"]),
                ("quiet", &[]),
                ("loud", &["Console", "RustIo"]),
                ("via_local", &["FsRead", "RustIo"]),
                ("nested", &[]),
            ],
        );
    }

    #[test]
    fn a_callee_that_stores_into_its_argument_widens_it() {
        check(
            r#"
class Retry {
    attempts: int,
    op: () -> string throws never,
}
function add(hs: (() -> string throws never)[]) -> null {
    hs.push(() -> { baml.io.println("added"); "" });
    null
}
function swap(r: Retry) -> null {
    r.op = () -> { baml.fs.read("p") catch (e) { _ => "" } };
    null
}
function after_add() -> string {
    let hs: (() -> string throws never)[] = [];
    add(hs);
    hs[0]()
}
function after_swap() -> string {
    let r = Retry { attempts: 1, op: () -> "x" };
    swap(r);
    (r.op)()
}
"#,
            &[
                ("after_add", &["Console", "RustIo"]),
                ("after_swap", &["FsRead", "RustIo"]),
            ],
        );
    }

    #[test]
    fn field_and_computed_callable_callees_preserve_alias_flow() {
        let source = r#"
class Box {
    items: (() -> string throws never)[],
    get: () -> (() -> string throws never)[] throws never,
}
class Outer {
    inner: Box,
}
function make_getter(
    xs: (() -> string throws never)[],
) -> () -> (() -> string throws never)[] throws never {
    () -> { xs }
}
function via_field_call() -> string {
    let xs: (() -> string throws never)[] = [() -> { "ok" }];
    let b = Box { items: xs, get: () -> { xs } };
    let alias = (b.get)();
    alias.push(() -> { baml.io.println("boom"); "" });
    xs[0]()
}
function via_nested_field_call() -> string {
    let xs: (() -> string throws never)[] = [() -> { "ok" }];
    let o = Outer { inner: Box { items: xs, get: () -> { xs } } };
    let alias = (o.inner.get)();
    alias.push(() -> { baml.fs.read("p") catch (e) { _ => "" } });
    xs[0]()
}
function via_computed_callee() -> string {
    let xs: (() -> string throws never)[] = [() -> { "ok" }];
    let alias = make_getter(xs)();
    alias.push(() -> { baml.io.println("boom"); "" });
    xs[0]()
}
function pure_array_map_does_not_alias_callback_with_elements() -> int[] {
    let fns: (() -> string throws never)[] = [() -> { baml.io.println("unused"); "" }];
    fns.map((f) -> { 42 })
}
"#;
        let mut db = crate::compiler2_tir::support::make_db();
        let file = db.file("test.baml", source);
        baml_db::testing::assert_no_diagnostic_errors(&db);
        for (name, want) in [
            ("via_field_call", &["Console", "Indirect", "RustIo"][..]),
            (
                "via_nested_field_call",
                &["FsRead", "Indirect", "RustIo"][..],
            ),
            (
                "via_computed_callee",
                &["Console", "Indirect", "RustIo"][..],
            ),
            (
                "pure_array_map_does_not_alias_callback_with_elements",
                &[][..],
            ),
        ] {
            assert_eq!(effects_of(&db, file, name), want, "effects of `{name}`");
        }
    }

    #[test]
    fn a_returned_function_costs_what_the_callee_returns() {
        check(
            r#"
function reader(path: string) -> () -> string throws never {
    () -> { baml.fs.read(path) catch (e) { _ => "" } }
}
function identity(f: () -> string throws never) -> () -> string throws never { f }
function calls_returned() -> string { reader("p")() }
function passes_through() -> string { identity(() -> { baml.io.println("x"); "" })() }
"#,
            &[
                ("calls_returned", &["FsRead", "RustIo"]),
                ("passes_through", &["Console", "RustIo"]),
            ],
        );
    }

    #[test]
    fn reflection_tracks_converted_functions_and_the_package() {
        check(
            r#"
function loader() -> string { baml.fs.read("p") catch (e) { _ => "" } }
function pure() -> string { "x" }
function via_call_any() -> string {
    reflect.call_any(pure, {}) catch (e) { _ => "" }
}
function via_call_any_io() -> string {
    reflect.call_any(loader, {}) catch (e) { _ => "" }
}
function via_package() -> string {
    let f: () -> string throws never = reflect.Package.current().get_function("loader") catch (e) {
        _ => pure
    };
    f()
}
"#,
            &[
                ("via_call_any", &[]),
                ("via_call_any_io", &["FsRead", "RustIo"]),
                ("via_package", &["FsRead", "RustIo"]),
            ],
        );
    }

    /// `Package.current()` reads everything its package can run, which
    /// includes the caller itself: here `probe` reaches `writer` only through
    /// reflection, and `writer` reaches the only effect through a call back
    /// into `probe`. The package, `probe`, `writer`, `helper` and `caller`
    /// are solved as one cycle; `pure`, which reads nothing, stays outside it.
    #[test]
    fn the_package_is_solved_in_a_cycle_with_its_reflective_callers() {
        check(
            r#"
function pure() -> string { "x" }
function probe() -> string {
    let f: () -> string throws never = reflect.Package.current().get_function("writer") catch (e) {
        _ => pure
    };
    f()
}
function writer() -> string { helper() }
function helper() -> string {
    if (false) { probe() } else { baml.io.println("x"); "" }
}
function caller() -> string { probe() }
"#,
            &[
                ("pure", &[]),
                ("probe", &["Console", "RustIo"]),
                ("writer", &["Console", "RustIo"]),
                ("helper", &["Console", "RustIo"]),
                ("caller", &["Console", "RustIo"]),
            ],
        );
    }

    #[test]
    fn an_llm_call_reaches_its_client_through_an_interface() {
        // The LLM function's body calls its generated companions, so calls in
        // the prompt are counted; the request itself goes through the client
        // interface, so its `Net` is behind an `InterfaceMethod` hole that a
        // whole-program consumer resolves (README, open question 3).
        let mut db = crate::compiler2_tir::support::make_db();
        let file = db.file(
            "test.baml",
            r#"
function Echo(question: string) -> string {
    client: "openai/gpt-4o-mini"
    prompt: `
        ${question}
    `
}
function ask() -> string { Echo("hi") }
"#,
        );
        let effects = effects_of(&db, file, "ask");
        assert!(
            effects.contains(&"InterfaceMethod(invoke)".to_string()),
            "{effects:?}"
        );
        assert!(!effects.contains(&"Net".to_string()), "{effects:?}");
    }

    #[test]
    fn constructs_that_call_interface_methods_without_a_call_expression() {
        check(
            r#"
class Lines {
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
            baml.iter.Done {  }
        }
    }
}
class Point {
    x: int,
}
function loops(l: Lines) -> null {
    for (let x in l) { }
    null
}
function compares(a: Point, b: Point) -> bool { a == b }
function compares_ints(a: int, b: int) -> bool { a == b }
function keyed(p: Point) -> int { let m = { p: 1 }; m[p] }
"#,
            &[
                ("loops", &["Dispatch(iter)", "Dispatch(next)"]),
                ("compares", &["Dispatch(eq)", "Dispatch(neq)"]),
                ("compares_ints", &[]),
                ("keyed", &["Dispatch(eq)", "Dispatch(hash)"]),
            ],
        );
    }

    #[test]
    fn natives_dispatch_only_what_they_declare() {
        check(
            r#"
class Point {
    x: int,
}
function keyed(p: Point) -> null {
    let m: map<Point, int> = {};
    m.set(p, 1);
    null
}
function joined(ps: Point[]) -> string { ps.join(", ") }
function mapped(ps: Point[]) -> int[] { ps.map((p) -> { p.x }) }
"#,
            &[
                ("keyed", &["Dispatch(eq)", "Dispatch(hash)"]),
                ("joined", &["Dispatch(to_string)"]),
                ("mapped", &[]),
            ],
        );
    }

    /// A recursive group whose only leaf effect is at its first member, which
    /// each other member reaches only back along the ring (`f{i}` calls
    /// `f{i-1}`). Salsa's fixpoint, entered at `f0`, carried the effect one
    /// link per iteration and panicked past its 200-iteration cap; solved
    /// as one cycle in source order, it takes two passes.
    #[test]
    fn a_long_recursive_group_converges() {
        const N: usize = 250;
        let mut source = String::from(
            "function f0(n: int) -> int { baml.io.println(\"x\"); if (n > 0) { f1(n - 1) } else { 0 } }\n",
        );
        for i in 1..N - 1 {
            source.push_str(&format!(
                "function f{i}(n: int) -> int {{ if (n > 0) {{ f{}(n - 1) + f{}(n - 1) }} else {{ 0 }} }}\n",
                i + 1,
                i - 1
            ));
        }
        source.push_str(&format!(
            "function f{}(n: int) -> int {{ f{}(n) }}\n",
            N - 1,
            N - 2
        ));
        let names: Vec<String> = (0..N).map(|i| format!("f{i}")).collect();
        let expected: Vec<(&str, &[&str])> = names
            .iter()
            .map(|name| (name.as_str(), &["Console", "RustIo"][..]))
            .collect();
        // Inferring `throws` recurses down the 250-deep call chain, which
        // outgrows a test thread's stack in a debug build.
        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .stack_size(256 * 1024 * 1024)
                .spawn_scoped(scope, || check(&source, &expected))
                .expect("spawning a thread")
                .join()
                .unwrap();
        });
    }
}
