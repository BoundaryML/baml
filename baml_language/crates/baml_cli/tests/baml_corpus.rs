//! Execute the shared BAML runtime corpus with Cargo's prebuilt CLI.
//!
//! This test belongs to `baml_cli` so `CARGO_BIN_EXE_baml-cli` selects the exact
//! binary built by the outer invocation, including its profile and features.
//! Compiler snapshots remain in `baml_tests::corpus`.

/// Execute `baml test`
#[test]
fn baml_test() {
    let executed = run_baml_tests(
        concat!(env!("CARGO_MANIFEST_DIR"), "/../baml_tests/baml_src"),
        "medium",
    );
    // Only a debug `baml-cli` (the test's own profile) records opcodes.
    if cfg!(debug_assertions) {
        assert_runs_every_opcode(&executed);
    }
}

/// Opcodes no corpus program runs. `bex_vm`'s
/// `opcodes_the_corpus_never_runs_pass_the_operand_depth_check` runs these
/// same ones, under the same debug-build checks; keep the two lists equal.
const OPCODES_RUN_ELSEWHERE: &[&str] = &[
    // Raises; no correct program reaches it.
    "Unreachable",
    // Kept for older bytecode; the compiler no longer emits them.
    "AllocVariant",
    "Copy",
    "TraceHookRich",
    "JumpIfFalse",
    // Map access compiles to `baml.Map` calls; these handlers refuse to run.
    "LoadMapElement",
    "StoreMapElement",
    // Corpus comparisons of these kinds take the typed or driver paths.
    "LtEq",
    "GtEq",
    "CmpBigintNotEq",
    // Chosen for an operand read straight from a cell a spawned closure can
    // write; lowering copies such a read into a local first, and arithmetic
    // on any other operand takes the typed instruction.
    "Sub",
    "Mul",
    "Div",
    // Two adjacent `StoreVar`s in one block, which no corpus program emits.
    "StoreVar2",
];

/// Every instruction a debug `baml-cli` runs passes the dispatch loop's
/// operand-depth assertion, which ties the load-time stack check's effect
/// table to the VM's handlers. Running every opcode means no handler escapes
/// that assertion.
fn assert_runs_every_opcode(executed: &[String]) {
    let missing: Vec<String> = (0..=u8::MAX)
        .filter_map(|byte| bex_vm_types::bytecode::OpCode::try_from(byte).ok())
        .map(|op| format!("{op:?}"))
        .filter(|name| !executed.contains(name) && !OPCODES_RUN_ELSEWHERE.contains(&name.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "the corpus never runs these opcodes, so their handlers escape the \
         debug-build stack-effect check: {missing:?}"
    );
}

#[test]
fn tracing_disabled() {
    let _ = run_baml_tests(
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/trace_disabled"),
        "off",
    );
}

/// Run the corpus with a debug `baml-cli`, returning the opcodes it ran.
fn run_baml_tests(project: &str, telemetry: &str) -> Vec<String> {
    // Isolate the CLI's home per run so tests stay out of the user's real home.
    let tmp = tempfile::tempdir().expect("tempdir for corpus home");
    let executed_opcodes = tmp.path().join("executed-opcodes.txt");
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("config.toml"), "[update]\nauto_check = false\n").unwrap();
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_baml-cli"))
        .args(["test", "--all", "--project-dir", project])
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("BAML_TELEMETRY", telemetry)
        .env("BAML_HOME", &home)
        .env("BAML_DEBUG_EXECUTED_OPCODES", &executed_opcodes)
        .status()
        .expect("baml_cli test should not fail");
    assert!(status.success());
    if !cfg!(debug_assertions) {
        return Vec::new();
    }
    std::fs::read_to_string(&executed_opcodes)
        .expect("a debug baml-cli writes the opcodes it ran")
        .lines()
        .map(str::to_string)
        .collect()
}
