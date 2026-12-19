#[test]
fn baml_test() {
    let executed = run_baml_tests(
        concat!(env!("CARGO_MANIFEST_DIR"), "/../baml_tests/baml_src"),
        "medium",
    );
    if cfg!(debug_assertions) {
        assert_runs_every_opcode(&executed);
    }
}

const OPCODES_RUN_ELSEWHERE: &[&str] = &[
    "Unreachable",
    "AllocVariant",
    "Copy",
    "TraceHookRich",
    "JumpIfFalse",
    "LoadMapElement",
    "StoreMapElement",
    "LtEq",
    "GtEq",
    "CmpBigintNotEq",
    "Sub",
    "Mul",
    "Div",
    "StoreVar2",
];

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

fn run_baml_tests(project: &str, telemetry: &str) -> Vec<String> {
    let tmp = tempfile::tempdir().expect("tempdir for corpus home");
    let executed_opcodes = tmp.path().join("executed-opcodes.txt");
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("config.toml"), "[update]\nauto_check = false\n").unwrap();
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_baml-cli"))
        .args(["test", "--all", "--project-dir", project])
        .env("BAML_CLI_ALLOW_DIRECT", "1")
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
