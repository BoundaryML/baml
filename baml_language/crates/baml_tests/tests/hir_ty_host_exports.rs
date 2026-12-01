//! What a host may call: `host_exports`, the rule the SDK symbol pool reads,
//! and the verdict on whether each export's types can cross.

use std::path::Path;

use baml_base::SourceRoot;
use baml_compiler2_hir_ty::host_exports::{HostParam, host_exports};
use baml_db::ProjectDatabase;
use baml_tests::engine::TestDbExt;
use baml_type::{HostVerdict, Name, Reason, Ty, Uncrossable};

fn program(dir: &str, source: &str) -> (ProjectDatabase, SourceRoot) {
    let root = Path::new("/tmp").join(dir);
    let mut db = ProjectDatabase::new();
    let workspace = db.workspace(&root);
    db.file(root.join("main.baml").as_path(), source);
    (db, workspace)
}

fn fqns(db: &ProjectDatabase, root: SourceRoot) -> Vec<String> {
    host_exports(db, root)
        .iter()
        .map(|export| export.fqn.clone())
        .collect()
}

fn verdict(db: &ProjectDatabase, root: SourceRoot, fqn: &str) -> HostVerdict {
    host_exports(db, root)
        .iter()
        .find(|export| export.fqn == fqn)
        .unwrap_or_else(|| panic!("{fqn} must be an export"))
        .verdict
        .clone()
}

// ── Which functions ─────────────────────────────────────────────────────────

/// Of an LLM function's companions only `@spec` and `@stream` reach hosts;
/// `@build_request`, `@render_prompt` and `@parse` stay BAML-internal.
#[test]
fn only_the_spec_and_stream_companions_are_exports() {
    let (db, root) = program(
        "host_exports_companions",
        "class Resume { name string }\nfunction extract_resume(resume: string) -> Resume {\n    client: \"openai/gpt-4o\"\n    prompt: `extract resume from ${resume} ${ctx.output_format()}`\n}\n",
    );
    let fqns = fqns(&db, root);
    for expected in [
        "user.extract_resume",
        "user.extract_resume@spec",
        "user.extract_resume@stream",
    ] {
        assert!(
            fqns.iter().any(|fqn| fqn == expected),
            "{expected} must be an export"
        );
    }
    for hidden in ["build_request", "render_prompt", "parse"] {
        let fqn = format!("user.extract_resume@{hidden}");
        assert!(!fqns.contains(&fqn), "{fqn} must not be an export");
    }
}

/// Nothing in `baml.sync` is callable from a host.
#[test]
fn sync_has_no_host_operations() {
    let (db, root) = program("host_exports_sync", "class Counter {\n    n int\n}\n");
    let fqns = fqns(&db, root);
    assert!(
        !fqns.iter().any(|fqn| fqn.starts_with("baml.sync.")),
        "baml.sync must have no exports"
    );
    // The standard library's other functions are exports, as dependencies.
    let exports = host_exports(&db, root);
    assert!(
        exports
            .iter()
            .any(|export| !export.local && export.fqn.starts_with("baml.")),
        "the standard library's functions are exports"
    );
}

/// Interface methods (default and required) and `implements` methods are
/// not callable as free functions or as class methods.
#[test]
fn interface_and_implements_methods_are_not_exports() {
    let (db, root) = program(
        "host_exports_interfaces",
        r#"
interface Callable {
  function run(self) -> int throws never { 1 }
}

class Box {
  implements Callable {}
}

implements Callable for int {
  function run(self) -> int throws never { self }
}

function top() -> int { 0 }
"#,
    );
    let local: Vec<String> = host_exports(&db, root)
        .iter()
        .filter(|export| export.local)
        .map(|export| export.fqn.clone())
        .collect();
    assert_eq!(local, ["user.top"]);
}

/// A method's name is its class's, `.`, and its own, as the program
/// descriptor spells it; local means declared by the program itself.
#[test]
fn methods_are_named_by_their_class() {
    let (db, root) = program(
        "host_exports_methods",
        r#"
class Counter {
  n int

  function bump(self) -> int { self.n + 1 }
  function zero() -> Counter { Counter { n: 0 } }
}
"#,
    );
    let local: Vec<String> = host_exports(&db, root)
        .iter()
        .filter(|export| export.local)
        .map(|export| export.fqn.clone())
        .collect();
    assert_eq!(local, ["user.Counter.bump", "user.Counter.zero"]);
}

/// The compiler injects `client` and `on_event` into an LLM function and its
/// `@stream` companion: a host never passes `client`, and passes `on_event`
/// as the injected listener. A user parameter named `on_event` elsewhere is
/// the function's own.
#[test]
fn injected_llm_parameters_are_recognised() {
    let (db, root) = program(
        "host_exports_injected",
        r#"
class Resume { name string }

function extract_resume(resume: string) -> Resume {
  client: "openai/gpt-4o"
  prompt: `extract resume from ${resume} ${ctx.output_format()}`
}

function Notify(on_event: string) -> string {
  on_event
}
"#,
    );
    let exports = host_exports(&db, root);
    let export = |fqn: &str| {
        exports
            .iter()
            .find(|export| export.fqn == fqn)
            .unwrap_or_else(|| panic!("{fqn} must be an export"))
    };
    for fqn in ["user.extract_resume", "user.extract_resume@stream"] {
        assert_eq!(
            export(fqn).param("client"),
            HostParam::InjectedClient,
            "{fqn}"
        );
        assert_eq!(
            export(fqn).param("on_event"),
            HostParam::InjectedListener,
            "{fqn}"
        );
        assert_eq!(export(fqn).param("resume"), HostParam::Own, "{fqn}");
    }
    assert_eq!(export("user.Notify").param("on_event"), HostParam::Own);
}

// ── Verdicts ────────────────────────────────────────────────────────────────

#[test]
fn a_map_with_int_keys_is_withheld_with_the_reason() {
    let (db, root) = program(
        "host_exports_map_keys",
        r#"
function int_keys(m: map<int, string>) -> int { 0 }
function string_keys(m: map<string, int>) -> int { 0 }
function returns_int_keys() -> map<int, string>[] { [] }
"#,
    );
    let int_string = Ty::Map {
        key: Box::new(Ty::Int),
        value: Box::new(Ty::String),
    };
    assert_eq!(
        verdict(&db, root, "user.int_keys"),
        HostVerdict::Withheld(Reason {
            param: Some(Name::new("m")),
            why: Uncrossable::MapKey(int_string.clone()),
        })
    );
    assert_eq!(verdict(&db, root, "user.string_keys"), HostVerdict::Crosses);
    assert_eq!(
        verdict(&db, root, "user.returns_int_keys"),
        HostVerdict::Withheld(Reason {
            param: None,
            why: Uncrossable::MapKey(int_string),
        })
    );
}

#[test]
fn a_never_parameter_is_withheld_but_a_never_result_crosses() {
    let (db, root) = program(
        "host_exports_never",
        r#"
function takes_never(x: never) -> int { 0 }
function fails(message: string) -> never {
  baml.sys.panic(message)
}
"#,
    );
    assert_eq!(
        verdict(&db, root, "user.takes_never"),
        HostVerdict::Withheld(Reason {
            param: Some(Name::new("x")),
            why: Uncrossable::Never,
        })
    );
    // The call throws; no value has to cross.
    assert_eq!(verdict(&db, root, "user.fails"), HostVerdict::Crosses);
}

#[test]
fn a_nested_class_crosses() {
    let (db, root) = program(
        "host_exports_nested_class",
        r#"
class Inner { x int }
class Outer {
  inner Inner
  items Inner[]
  by_name map<string, Inner>
}
function round_trip(outer: Outer) -> Outer { outer }
"#,
    );
    assert_eq!(verdict(&db, root, "user.round_trip"), HostVerdict::Crosses);
}
