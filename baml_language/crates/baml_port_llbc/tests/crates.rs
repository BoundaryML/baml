//! Ports each `tests/crates/*` binary, packs it into a native executable and
//! checks that it prints what the Rust original does. Needs `CHARON` and
//! `BAML_CLI`, as `fixtures.rs` does.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn tool(var: &str) -> PathBuf {
    PathBuf::from(
        std::env::var_os(var).unwrap_or_else(|| panic!("set {var} to run the crate tests")),
    )
}

fn run(command: &mut Command) -> Output {
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{command:?} failed:\n{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

/// Ports the crate `name`; `in_baml` must run as BAML, with a statement of
/// each of `outlined` left in Rust, and `classes` be no handles.
fn port_and_run(name: &str, in_baml: &[&str], outlined: &[&str], classes: &[&str]) {
    port_with(name, &[], in_baml, outlined, classes);
}

/// [`port_and_run`], with `options` for the `cargo` command. Gives the report
/// of which functions run where.
fn port_with(
    name: &str,
    options: &[&str],
    in_baml: &[&str],
    outlined: &[&str],
    classes: &[&str],
) -> String {
    let krate = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/crates")
        .join(name);
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR")).join("crates");
    let out = tmp.join(name);
    let _ = std::fs::remove_dir_all(&out);
    let original = run(Command::new(env!("CARGO"))
        .args(["run", "--quiet", "--locked", "--manifest-path"])
        .arg(krate.join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", tmp.join("original")));

    let port = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_baml_port_llbc"));
        command
            .env("CHARON", tool("CHARON"))
            .env("BAML_CLI", tool("BAML_CLI"))
            .arg("--out")
            .arg(&out);
        command
    };
    run(port().arg("cargo").args(options).arg(&krate));
    run(port().arg("fill"));
    let boundary = std::fs::read_to_string(out.join("boundary.txt")).unwrap();
    // A copy of a generic function has a number after its name.
    let is_copy = |rest: &str| {
        let number = rest.strip_prefix('#').unwrap_or_default();
        !number.is_empty() && number.bytes().all(|c| c.is_ascii_digit())
    };
    let handles = boundary.split("\n# ").next().unwrap_or_default();
    for t in classes {
        assert!(
            !handles.contains(&format!("\n{t} := ")),
            "{t} is a handle:\n{boundary}"
        );
    }
    for f in in_baml {
        let listed = boundary.lines().any(|l| {
            l.strip_prefix(&format!("baml {f}"))
                .is_some_and(|rest| rest.is_empty() || is_copy(rest))
        });
        assert!(listed, "{f} does not run as BAML:\n{boundary}");
    }
    for f in outlined {
        let listed = boundary.lines().any(|l| {
            l.split_once(" (")
                .and_then(|(name, _)| name.strip_prefix(f))
                .is_some_and(|rest| rest.is_empty() || is_copy(rest))
        });
        assert!(listed, "{f} has no outline:\n{boundary}");
    }

    let binary = tmp.join(format!("{name}.port"));
    run(Command::new(tool("BAML_CLI"))
        .args([
            "pack",
            "main",
            "--native",
            "--agent-skill-check",
            "off",
            "-o",
        ])
        .arg(&binary)
        .current_dir(&out));
    let ported = run(&mut Command::new(&binary));
    assert_eq!(
        String::from_utf8_lossy(&ported.stdout),
        String::from_utf8_lossy(&original.stdout)
    );
    boundary
}

#[test]
fn written() {
    let fns = [
        "written::tally_after",
        "written::tally_or_fail",
        "written::tally_until",
        "written::tally_some",
        "written::second_reader",
        "written::own_tally",
        "written::own_part",
        "written::noted",
        "written::byte_at",
        "written::own_list",
        "written::started",
        "written::start_or_show",
        "written::ended",
        "written::checked",
        "written::file_end",
    ];
    let mut in_baml = vec!["written::main"];
    in_baml.extend(fns);
    port_and_run("written", &in_baml, &fns, &["written::Tally"]);
}

/// Statements left in Rust are lent what holds handles and is none: a `&`
/// gets what the handles hold back in them, a `&mut` gives new ones, and
/// the function drops what it owns when the statements leave it. Those that
/// move a part of a handle out run to the end of the function, where they
/// drop the rest of it: after all that the function made later. What the
/// function may have given away before them it drops when they leave only
/// if it still has it, and a block that ends the function does at its end
/// what the function does at its own.
#[test]
fn lent() {
    let fns = [
        "lent::whole",
        "lent::named_before",
        "lent::through",
        "lent::fields",
        "lent::fails",
        "lent::written",
        "lent::left",
        "lent::left_failing",
        "lent::rewritten",
        "lent::reached",
        "lent::parted",
        "lent::ended",
        "lent::ended_after",
        "lent::given_or_kept",
        "lent::given_or_left",
        "lent::job",
        "lent::ended_in",
    ];
    let mut in_baml = vec!["lent::main", "lent::failed", "lent::rewrites"];
    in_baml.extend(fns);
    let boundary = port_with(
        "lent",
        &["--package", "lent", "--leaf", "keyring"],
        &in_baml,
        &fns,
        &["lent::Options", "lent::Config"],
    );
    let said = [
        "\nkeyring::Key := Leaf\n",
        "\nlent::whole (options) := let stamped = stamp (& (* options) ,",
        "\nlent::fields (config_options) := ",
        "\nlent::written (options) := let refit = refit (& mut (* options) ,",
        "\nlent::stamp_with := parameter `options`: another parameter may reach it\n",
        "\nlent::Plan<Key> := holds keyring::Ring\n",
        "\nlent::ended (plan) := let ring = plan . ring ;",
        "\nlent::ended_after (id, plan) := let witness = Key :: new (id + 3) ;",
        "\nlent::job (options) := let turned = checked (& (* options) , & | n | n * 3) ? ;",
        "\nlent::ended_in (plan) := let ring = plan . ring ;",
    ];
    for said in said {
        assert!(boundary.contains(said), "no {said:?} in:\n{boundary}");
    }
}

#[test]
fn outlines() {
    let boundary = port_with(
        "outlines",
        &[],
        &[
            "outlines::main",
            "outlines::{Printer<S>}::print",
            "outlines::bytes_after",
            "outlines::length_after",
            "outlines::longest_name",
            "outlines::printer_for",
            "outlines::seek_all",
            "outlines::sought",
            "outlines::{Search}::first_at",
            "outlines::{Search}::report",
            "outlines::{Settings}::catalog",
            "outlines::{Settings}::names",
            "outlines::{Settings}::order",
            "outlines::rest_after",
            "outlines::word_after",
            "outlines::first_bytes",
        ],
        &[
            "outlines::first_bytes",
            "outlines::bytes_after",
            "outlines::length_after",
            "outlines::longest_name",
            "outlines::seek_all",
            "outlines::sought",
            "outlines::{Search}::first_at",
            "outlines::{Search}::report",
        ],
        &["outlines::Search", "outlines::Patterns"],
    );
    // An outline does not leave a borrow of a local that ends with it.
    let kept = [
        "\noutlines::rest_after (text, by) := let mut cursor",
        "let rest = & cursor . get_ref () [at ..] ; let size = rest . len () ;\n",
        "\noutlines::word_after (text, by) := let at = ",
        ". unwrap_or (0) as usize ;\n",
    ];
    for kept in kept {
        assert!(boundary.contains(kept), "no {kept:?} in:\n{boundary}");
    }
}

#[test]
fn any_errors() {
    port_and_run(
        "any_errors",
        &[
            "any_errors::main",
            "any_errors::number",
            "any_errors::small",
            "any_errors::is_broken_pipe",
            "any_errors::depth",
            "any_errors::show",
        ],
        &[],
        &["any_errors::Failure"],
    );
}

#[test]
fn files() {
    port_and_run(
        "files",
        &[
            "files::main",
            "files::patterns_from_reader",
            "files::all_bytes",
            "files::pieces",
            "files::halves",
            "files::tree",
            "files::about",
            "files::written",
            "files::moved",
        ],
        &[],
        &[],
    );
}

#[test]
fn in_outs() {
    port_and_run(
        "in_outs",
        &["in_outs::main", "in_outs::run", "in_outs::show"],
        &[],
        &["in_outs::State", "in_outs::Totals"],
    );
}

#[test]
fn borrows() {
    port_and_run(
        "borrows",
        &["borrows::main"],
        &[],
        &["borrows::Input", "borrows::Piece"],
    );
}

#[test]
fn leaves() {
    let boundary = port_with(
        "leaves",
        &["--leaf", "engine", "--leaf", "leaves::hot"],
        &[
            "leaves::main",
            "leaves::lines",
            "leaves::check",
            "leaves::marks",
            "leaves::setup",
            "leaves::describe",
            "leaves::{Label}::new",
            "leaves::{Reader}::new",
            "leaves::{Reader}::read",
        ],
        &[],
        &[
            "leaves::Label",
            "leaves::Mode",
            "leaves::Reader",
            "engine::Input",
        ],
    );
    assert!(
        boundary.contains("\nrust leaves::hot::replace\n"),
        "{boundary}"
    );
}

#[test]
fn tested() {
    port_and_run(
        "tested",
        &["tested::main", "tested::notes", "tested::sizes::sizes"],
        &[],
        &[],
    );
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("crates/tested");
    let tests = std::fs::read_to_string(out.join("baml_src/tested/tests/tested.tests.baml"));
    let tests = tests.unwrap();
    let kept = [
        "stays_in_rust",
        "panics_in_rust",
        "gives_a_result_in_rust",
        "made_by_a_macro",
        "made_for_a_harness_in_rust",
    ];
    for kept in kept {
        let binding = format!("rust function {kept}()");
        assert!(tests.contains(&binding), "{kept} is not in Rust:\n{tests}");
    }
    // A test in a module written in its file keeps only a statement in Rust.
    assert!(
        tests.contains("rust function keeps_a_statement_in_rust__outline("),
        "{tests}"
    );
    assert!(
        !tests.contains("rust function keeps_a_statement_in_rust()"),
        "{tests}"
    );
    let ran = run(Command::new(tool("BAML_CLI"))
        .args(["test", "--native", "--all"])
        .current_dir(&out));
    let ran =
        String::from_utf8_lossy(&ran.stdout).into_owned() + &String::from_utf8_lossy(&ran.stderr);
    assert!(ran.contains("10 passed, 0 failed"), "{ran}");
}

#[test]
fn runtimes() {
    port_with(
        "runtimes",
        &["--leaf", "remote"],
        &[
            "runtimes::main",
            "runtimes::blocks",
            "runtimes::joined",
            "runtimes::failing",
            "runtimes::timed",
            "runtimes::aborted",
            "runtimes::fetched",
            "runtimes::found",
        ],
        &[],
        &[],
    );
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("crates/runtimes");
    let read = |file: &str| std::fs::read_to_string(out.join("baml_src").join(file)).unwrap();
    // No test stays in Rust, and tokio's runtime is not in the port.
    let tests = read("runtimes/tests/runtimes.tests.baml");
    assert!(!tests.contains("rust function"), "{tests}");
    assert!(!out.join("baml_src/tokio").exists());
    // The futures of the crate kept in Rust run there, behind `async` bindings.
    let remote = read("remote/remote.baml");
    // Such a binding returns an error that is a handle, which it can't throw.
    let kept = [
        "double(n: int) -> int",
        "Client_fetch(this: Client, key: string) -> bigint throws string",
        "Client_measure(this: Client, key: string) -> (Failure?, bigint?)",
        "Client_check(this: Client, key: string) -> Failure?",
    ];
    for kept in kept {
        let binding = format!("//rust:async\nrust function {kept}");
        assert!(remote.contains(&binding), "{remote}");
    }
    let ran = run(Command::new(tool("BAML_CLI"))
        .args(["test", "--native", "--all"])
        .current_dir(&out));
    let ran =
        String::from_utf8_lossy(&ran.stdout).into_owned() + &String::from_utf8_lossy(&ran.stderr);
    assert!(ran.contains("7 passed, 0 failed"), "{ran}");
}

/// A call that names an `Option` for a type parameter with a ported trait,
/// and gets one back, can't give it the class that stands in for it: what
/// makes the call stays in Rust, and the rest runs as BAML.
#[test]
fn seeds() {
    port_and_run(
        "seeds",
        &[
            "seeds::main",
            "seeds::read",
            "seeds::entry",
            "seeds::Access::next",
        ],
        &[],
        &[],
    );
}

/// An impl that gives an enum of two variants for a type of its trait that
/// has a bound has no `implements`: what gives a value of its type to a type
/// parameter of the trait stays in Rust.
#[test]
fn sheets() {
    port_and_run("sheets", &["sheets::main", "sheets::blank"], &[], &[]);
}

/// Locals declared with no value, and given one in a branch of a statement
/// that stays in Rust, are declared by the outline of the statement.
#[test]
fn deferred() {
    port_and_run("deferred", &["deferred::main", "deferred::shown"], &[], &[]);
}

#[test]
fn fallible() {
    port_and_run("fallible", &["fallible::main", "fallible::parse"], &[], &[]);
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR")).join("crates");
    let fails = |binary: PathBuf| {
        let failed = Command::new(binary)
            .env("FALLIBLE_MORE", "two")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&failed.stderr).into_owned();
        (failed.status.code(), stderr)
    };
    let original = fails(tmp.join("original/debug/fallible"));
    assert_eq!(original.0, Some(1));
    assert_eq!(fails(tmp.join("fallible.port")), original);
}

#[test]
fn failures() {
    port_and_run("failures", &["failures::main", "failures::parse"], &[], &[]);
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR")).join("crates");
    let fails = |binary: PathBuf| {
        let failed = Command::new(binary)
            .env("FAILURES_MORE", "two")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&failed.stderr).into_owned();
        (failed.status.code(), stderr)
    };
    let original = fails(tmp.join("original/debug/failures"));
    assert_eq!(original.0, Some(1));
    assert_eq!(fails(tmp.join("failures.port")), original);
}

/// A crate that is not translated: the port has its types without what
/// they hold, and each is a handle where rustc found it can be, as Charon's
/// driver wrote down. So a `main` that fails with the crate's error runs as
/// BAML, with what converts other errors into it, takes its values and
/// gives them back; a type that is not `Send`, or a use of a generic one
/// with an argument that is not, stays behind a function kept in Rust. Two
/// handles are equal when Rust finds what they hold equal.
#[test]
fn opaques() {
    let boundary = port_with(
        "opaques",
        &["--package", "opaques", "--leaf", "locker"],
        &[
            "opaques::main",
            "opaques::parse",
            "opaques::halved",
            "opaques::tallied",
            "opaques::within",
            "opaques::seal",
            "opaques::opened",
            "opaques::graded",
            "opaques::describe",
        ],
        &[],
        &[],
    );
    let said = [
        "\nlocker::Fault := Leaf\n",
        "\nlocker::Tally := Leaf\n",
        "\nlocker::Sealed<String> := handle in ",
        "\nrust opaques::scratched\n",
        "\nrust opaques::shared\n",
        "result: locker::Scratch can't be a handle: not Send: rustc finds no Send for it",
        "<Rc<str>>: result: locker::Sealed can't be a handle: not Send: ",
    ];
    for said in said {
        assert!(boundary.contains(said), "no {said:?} in:\n{boundary}");
    }
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR")).join("crates");
    let fails = |binary: PathBuf| {
        let failed = Command::new(binary)
            .env("OPAQUES_MORE", "two")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&failed.stderr).into_owned();
        (failed.status.code(), stderr)
    };
    let original = fails(tmp.join("original/debug/opaques"));
    assert_eq!(original.0, Some(1));
    assert_eq!(fails(tmp.join("opaques.port")), original);
    let ran = run(Command::new(tool("BAML_CLI"))
        .args(["test", "--native", "--all"])
        .current_dir(tmp.join("opaques")));
    let ran =
        String::from_utf8_lossy(&ran.stdout).into_owned() + &String::from_utf8_lossy(&ran.stderr);
    assert!(ran.contains("2 passed, 0 failed"), "{ran}");
}

#[test]
fn depths() {
    let boundary = port_with(
        "depths",
        &["--max-depth", "1"],
        // `num-integer` is two dependencies away, behind `num`, but `inner`
        // names what it defines.
        &["depths::main", "inner::ways", "num_integer::binomial"],
        &[],
        &[],
    );
    let two_away = "\nrust num_traits::identities::impl_One_for_u32::one\n";
    assert!(boundary.contains(two_away), "{boundary}");
}

#[test]
fn bounds() {
    port_and_run(
        "bounds",
        &[
            "bounds::main",
            "bounds::show",
            "sinks::{Printer<W>}::sink_with_path",
        ],
        &[],
        &["sinks::Sink<'p, M, W>"],
    );
}

#[test]
fn args() {
    port_and_run(
        "args",
        &[
            "args::main",
            "args::{args::Parser}::parse",
            "lexopt::{lexopt::Parser}::next",
        ],
        &[],
        &["args::Low", "lexopt::Parser"],
    );
}

#[test]
fn pools() {
    port_and_run("pools", &["pools::main", "pools::{Set}::new"], &[], &[]);
}

#[test]
fn threads() {
    port_and_run(
        "threads",
        &[
            "threads::main",
            "threads::visit",
            "threads::searched",
            "threads::listed",
            "threads::objects",
            "threads::{threads::Worker<'_0>}::run",
            "threads::{Cache}::node",
            "threads::{Reader}::read_to_end",
            "threads::tried",
            "threads::dropped",
            "threads::kept",
        ],
        &[],
        &["threads::Worker", "threads::Stack", "threads::Noisy"],
    );
}

#[test]
fn slices() {
    port_and_run(
        "slices",
        &[
            "slices::main",
            "slices::line",
            "slices::words",
            "slices::after",
        ],
        &[],
        &["slices::Buffer", "slices::Reader"],
    );
}

#[test]
fn recursive() {
    port_and_run(
        "recursive",
        &[
            "recursive::main",
            "recursive::text",
            "recursive::depth",
            "recursive::describe",
        ],
        &[],
        &[
            "recursive::Node",
            "recursive::Repeat",
            "recursive::Style",
            "recursive::Failure",
        ],
    );
}

#[test]
fn handles() {
    port_and_run(
        "handles",
        &[
            "handles::main",
            "handles::show_kinds",
            "handles::show_kept",
            "handles::show_nowhere",
            "handles::show_dropped",
            "handles::show_each",
            "handles::show_seen",
            "handles::show_inferred",
            "handles::chosen",
            "handles::build",
            "handles::describe",
            "handles::report",
        ],
        &[],
        &[],
    );
}

#[test]
fn derefs() {
    let boundary = port_with(
        "derefs",
        &[],
        &[
            "derefs::main",
            "derefs::settings",
            "derefs::describe",
            "wraps::{Text}::new",
        ],
        &[],
        &["derefs::Settings", "wraps::Text"],
    );
    for kept in ["wraps::initial", "wraps::total"] {
        let kept = format!("\nrust {kept}\n");
        assert!(boundary.contains(&kept), "{boundary}");
    }
    // The fields that could be taken for those of what their types
    // dereference to are as they were written, or the copy would not build.
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("crates/derefs");
    let wraps = std::fs::read_to_string(out.join("rust/derefs/wraps/src/lib.rs")).unwrap();
    for kept in [
        "pub struct Outer(Pair, u32);",
        "pub struct Holder<T>(T);",
        "pub struct Spare(Pair);",
    ] {
        assert!(wraps.contains(kept), "{kept} is not as written:\n{wraps}");
    }
    assert!(!wraps.contains("pub start: u8"), "{wraps}");
    assert!(wraps.contains("pub bytes: Vec<u8>"), "{wraps}");
}

#[test]
fn searching() {
    port_and_run(
        "searching",
        &[
            "searching::main",
            "searching::run",
            "searching::search",
            "searching::files",
            "searching::print_stats",
            "searching::{Args}::walk",
            "searching::{Args}::sort",
            "searching::{HaystackBuilder}::build_from_result",
        ],
        &["searching::types"],
        &[],
    );
}

#[test]
fn errors() {
    port_and_run(
        "errors",
        &[
            "errors::main",
            "errors::types",
            "errors::globs",
            "errors::limit",
            "errors::counted",
            "errors::add_lines",
            "errors::checked_size",
        ],
        &[],
        &[],
    );
}

#[test]
fn loops() {
    port_and_run(
        "loops",
        &[
            "loops::main",
            "loops::{Worker}::count",
            "loops::{Worker}::list",
            "loops::{Worker}::search",
            "loops::{Worker}::nested",
            "loops::{Worker}::scan",
            "loops::{Worker}::check",
            "loops::{Worker}::emit",
        ],
        &["loops::{Worker}::search", "loops::{Worker}::scan"],
        &[],
    );
}

#[test]
fn generics() {
    port_and_run(
        "generics",
        &[
            "generics::main",
            "generics::{Stack<T>}::width",
            "generics::number",
            "generics::parse",
            "generics::{Outcome<T>}::and_then",
            "generics::impl_Context_for_Result::context",
            "generics::run",
            "generics::{Worker<W>}::search",
            "generics::intervals::check",
            "generics::intervals::impl_Interval_for_Bytes::folded",
            "generics::ids::check",
            "generics::ids::shift_all",
            "generics::ids::{WithIds<I>}::new",
            "generics::ids::impl_Iterator_for_WithIds::next",
            "generics::ids::impl_Iterator_for_Twice::next",
            "generics::ids::impl_Iterator_for_Doubled::next",
            "generics::pieces::check",
            "generics::pieces::{Piece}::new",
            "generics::pieces::join",
            "generics::ranges::check",
            "generics::ranges::bounds",
            "generics::visitors::run",
            "generics::visitors::{Parser}::parse",
        ],
        &["generics::{Worker<W>}::search"],
        &[
            "generics::intervals::Set<generics::intervals::Bytes>",
            "generics::intervals::Set<Chars>",
            "generics::visitors::Parser",
        ],
    );
}

#[test]
fn processes() {
    port_and_run(
        "processes",
        &[
            "processes::main",
            "processes::{Reader}::new",
            "processes::{Reader}::close",
            "processes::impl_Read_for_Reader::read",
            "processes::impl_Drop_for_Reader::drop",
            "processes::stops_early",
            "processes::from_file",
            "processes::through_pipes",
            "processes::at_once",
            "processes::found",
            "processes::finds",
        ],
        &[],
        &["processes::Reader"],
    );
}

#[test]
fn json() {
    let boundary = port_with(
        "json",
        &[],
        &[
            "json::main",
            "json::messages",
            "json::summary",
            "json::{Printer<W>}::message",
            "json::impl_Serialize_for_Message::serialize",
            "serde_json::value::to_value",
            "serde_json::ser::to_writer",
        ],
        &[],
        &["json::Printer", "json::Stats", "serde_json::value::Value"],
    );
    assert!(!boundary.contains("\nrust serde"), "{boundary}");
}

#[test]
fn versions() {
    port_and_run(
        "versions",
        &[
            "versions_bin::main",
            "versions_bin::total",
            "versions::distances",
            "versions::chosen",
        ],
        &[],
        &["versions::Distances"],
    );
}

#[test]
fn std_names() {
    let boundary = port_with(
        "std_names",
        &[],
        &["std_names::main", "std_names::sharing"],
        &[],
        &[],
    );
    // A constant that is not told from one of std's crate has no value.
    assert!(!boundary.contains("NoBody"), "{boundary}");
}

#[test]
fn builders() {
    port_and_run(
        "builders",
        &[
            "args::Parser::try_parse",
            "args::{PossibleValue}::alias",
            "builders::{FileType}::to_possible_value",
            "builders::impl_ValueEnum_for_FileType::described",
            "builders::merge",
            "builders::separated",
        ],
        &[],
        &["args::PossibleValue"],
    );
}

/// A `log::Record` holds a `fmt::Arguments`, which borrows for one statement:
/// it crosses as a parameter, built in the binding for the call, so what logs
/// runs as BAML and no statement of it stays in Rust, where `module_path!`
/// would name another module.
#[test]
fn records() {
    let boundary = port_with(
        "records",
        &["--leaf", "sink"],
        &["records::main", "records::total", "records::checked"],
        &[],
        &["log::Record"],
    );
    let none = "\n# outlined: statements stay in Rust (0)\n";
    assert!(boundary.contains(none), "{boundary}");
}

/// Plain data that a crate kept in Rust takes and gives crosses by value,
/// with the std types it holds that are numbers in BAML (`NonZero`,
/// `Ipv4Addr` and `Ipv6Addr`) and its ranges of integers, an inclusive one
/// too, and one that iterating has emptied.
#[test]
fn wires() {
    port_with(
        "wires",
        &["--leaf", "vault"],
        &[
            "wires::main",
            "wires::describe",
            "wires::moved",
            "wires::widened",
            "wires::total",
            "wires::noted",
        ],
        &[],
        &[
            "vault::Limits",
            "vault::Host",
            "vault::Span",
            "vault::Ledger",
        ],
    );
}

/// What a crate kept in Rust is only given, as the methods of an impl, runs
/// there and makes no type a handle; and a value that holds handles crosses
/// where it is moved, with them.
#[test]
fn passed() {
    let boundary = port_with(
        "passed",
        &["--package", "passed", "--leaf", "source"],
        &["passed::main", "passed::run", "passed::shout"],
        &[],
        &["passed::Options", "passed::Mode"],
    );
    let said = [
        "\nsource::Level := Leaf\n",
        "\nsource::parse<Options> := Leaf\n",
        "\nrust passed::impl_Fill_for_Options::refill\n",
    ];
    for said in said {
        assert!(boundary.contains(said), "no {said:?} in:\n{boundary}");
    }
}

/// A `cmp::Ordering` crosses by value, to a function kept in Rust and from
/// one.
#[test]
fn ordered() {
    port_with(
        "ordered",
        &["--package", "ordered", "--leaf", "ranks"],
        &[
            "ordered::main",
            "ordered::name",
            "ordered::compare",
            "ordered::allowed",
        ],
        &[],
        &[],
    );
}

/// The methods a macro of a crate kept in Rust writes in anonymous `const _`
/// blocks are called through their types, so their callers run as BAML.
#[test]
fn blocks() {
    let boundary = port_with(
        "blocks",
        &["--package", "blocks", "--leaf", "flags"],
        &[
            "blocks::main",
            "blocks::describe",
            "blocks::widened",
            "blocks::quiet",
        ],
        &[],
        &[],
    );
    let said = [
        "\nflags::_::{Access}::bits := Leaf\n",
        "\nflags::_::impl_Named_for_Access::name := Leaf\n",
        "\nflags::_#1::impl_Named_for_Mode::of := Leaf\n",
    ];
    for said in said {
        assert!(boundary.contains(said), "no {said:?} in:\n{boundary}");
    }
}

/// A method a trait of a crate kept in Rust gives its types is bound for
/// each type it is called on.
#[test]
fn provided() {
    let boundary = port_with(
        "provided",
        &["--package", "provided", "--leaf", "shapes"],
        &[
            "provided::main",
            "provided::fence",
            "provided::report",
            "provided::names",
        ],
        &[],
        &[],
    );
    let said = [
        "\nshapes::Shape::perimeter<Square> := Leaf\n",
        "\nshapes::Shape::perimeter<Polygon> := Leaf\n",
        "\nshapes::Shape::describe<Square> := Leaf\n",
        "\nshapes::Shape::plural<Polygon> := Leaf\n",
        "\nshapes::impl_Shape_for_Polygon::describe := Leaf\n",
    ];
    for said in said {
        assert!(boundary.contains(said), "no {said:?} in:\n{boundary}");
    }
}
