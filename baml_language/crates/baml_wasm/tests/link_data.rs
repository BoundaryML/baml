//! Static data shaking (`TableRoots::Relocations` with data symbols): the
//! linker keeps exactly the data that live code and live data refer to, and
//! the code that live data refers to.
//!
//! The runtime is `tests/fixtures/rtdata.rs` (see its header for the build
//! command). Its `t_*` exports exercise vtables, data-to-data pointers,
//! addresses into the middle of a symbol, strings, function-pointer tables,
//! mutable statics, a static only the program reads, and weak references.
//! Each is run in Node on the module as built and after linking with each
//! table-roots mode, and the results must agree.

#![allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]

use std::{
    io::Write as _,
    path::PathBuf,
    process::{Command, Stdio},
};

use baml_wasm::link::{
    ExportFilter, LinkOptions, LinkedModule, RuntimeModuleInfo, TableRoots, link, link_with_report,
};
use wasm_encoder::{
    CodeSection, EntityType, ExportKind, ExportSection, Function, FunctionSection, ImportSection,
    Instruction as I, MemArg, MemoryType, Module, TypeSection, ValType,
};
use wasmparser::{KnownCustom, Name, Parser, Payload};

fn runtime() -> Vec<u8> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rtdata_relocs.wasm");
    std::fs::read(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
}

/// A program with one export, `p_cell`, that loads the `i64` at `addr`: a
/// runtime address compiled in as a constant.
fn program(addr: u32) -> Vec<u8> {
    let mut m = Module::new();
    let mut types = TypeSection::new();
    types.ty().function([], [ValType::I64]);
    m.section(&types);
    let mut imports = ImportSection::new();
    imports.import(
        "env",
        "memory",
        EntityType::Memory(MemoryType {
            minimum: 0,
            maximum: None,
            memory64: false,
            shared: false,
            page_size_log2: None,
        }),
    );
    m.section(&imports);
    let mut funcs = FunctionSection::new();
    funcs.function(0);
    m.section(&funcs);
    let mut exports = ExportSection::new();
    exports.export("p_cell", ExportKind::Func, 0);
    m.section(&exports);
    let mut code = CodeSection::new();
    let mut f = Function::new([]);
    f.instruction(&I::I32Const(addr.cast_signed()));
    f.instruction(&I::I64Load(MemArg {
        offset: 0,
        align: 3,
        memory_index: 0,
    }));
    f.instruction(&I::End);
    code.function(&f);
    m.section(&code);
    m.finish()
}

/// The calls every module must answer the same, as JavaScript expressions on
/// `e` (the exports).
const CALLS: &[&str] = &[
    "e.t_shapes(0)",
    "e.t_shapes(1)",
    "e.t_chain(5n)",
    "e.t_middle()",
    "e.t_string_sum()",
    "e.t_ops(0, 6n, 7n)",
    "e.t_ops(1, 6n, 7n)",
    "e.t_counter()",
    "e.t_counter()",
];

/// Runs `calls` on `module` in Node and returns each result as text.
fn run(module: &[u8], calls: &[&str]) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("m.wasm");
    std::fs::write(&path, module).unwrap();
    let script = format!(
        "const fs = require('fs');\n\
         const m = new WebAssembly.Module(fs.readFileSync({path:?}));\n\
         const e = new WebAssembly.Instance(m, {{}}).exports;\n\
         const out = [];\n\
         for (const f of [{calls}]) {{ try {{ out.push(String(f())); }} catch (err) {{ out.push('trap: ' + err.message); }} }}\n\
         console.log(JSON.stringify(out));\n",
        path = path.display().to_string(),
        calls = calls
            .iter()
            .map(|c| format!("() => {c}"))
            .collect::<Vec<_>>()
            .join(", "),
    );
    let mut child = Command::new("node")
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("these tests need `node` on PATH");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "node failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

fn options(roots: TableRoots, features: &[&str]) -> LinkOptions {
    let mut exports = ExportFilter::with_features(features.iter().copied());
    exports.names = vec!["memory".into(), "__indirect_function_table".into()];
    exports.prefixes.retain(|p| p != "baml_wasm_");
    exports.prefixes.push("t_".into());
    exports.prefixes.push("p_".into());
    LinkOptions {
        exports,
        table_roots: roots,
        keep_names: true,
        ..LinkOptions::default()
    }
}

fn cells_addr(rt: &[u8]) -> u32 {
    let info = RuntimeModuleInfo::parse(rt).unwrap();
    info.globals["CELLS"].const_i32.unwrap() as u32
}

fn function_names(bytes: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    for p in Parser::new(0).parse_all(bytes) {
        if let Payload::CustomSection(c) = p.unwrap()
            && let KnownCustom::Name(r) = c.as_known()
        {
            for n in r {
                if let Name::Function(map) = n.unwrap() {
                    for f in map {
                        out.push(f.unwrap().name.to_string());
                    }
                }
            }
        }
    }
    out
}

fn has(names: &[String], fragment: &str) -> bool {
    names.iter().any(|n| n.contains(fragment))
}

/// The bytes of the output's data section entries, concatenated.
fn data_bytes(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for p in Parser::new(0).parse_all(bytes) {
        if let Payload::DataSection(r) = p.unwrap() {
            for d in r {
                out.extend_from_slice(d.unwrap().data);
            }
        }
    }
    out
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn link_ok(rt: &[u8], roots: TableRoots, features: &[&str]) -> LinkedModule {
    link(rt, &program(cells_addr(rt) + 8), &options(roots, features)).unwrap()
}

#[test]
fn shaken_data_runs_like_the_unlinked_module() {
    let rt = runtime();
    let expected = run(&rt, CALLS);
    assert_eq!(
        expected,
        [
            "494",
            "124",
            "367",
            "284160122",
            "2530",
            "13",
            "42",
            "42",
            "43"
        ]
        .map(str::to_string)
        .to_vec(),
        "the fixture's own results"
    );
    for roots in [
        TableRoots::AllSlots,
        TableRoots::RelocationsKeepData,
        TableRoots::Relocations,
    ] {
        let m = link_ok(&rt, roots, &[]);
        let mut calls = CALLS.to_vec();
        calls.push("e.p_cell()");
        let mut want = expected.clone();
        want.push("222222".into());
        assert_eq!(run(&m.bytes, &calls), want, "{roots:?}");
    }
}

#[test]
fn unreferenced_data_and_the_code_it_points_to_are_removed() {
    let rt = runtime();
    let keep = link_ok(&rt, TableRoots::RelocationsKeepData, &[]);
    let shaken = link_ok(&rt, TableRoots::Relocations, &[]);
    assert!(shaken.stats.used_data_symbols);
    assert!(!keep.stats.used_data_symbols);
    assert!(shaken.stats.data_symbols_removed > 0);
    assert!(shaken.stats.runtime_data_bytes_after < keep.stats.runtime_data_bytes_after);
    assert!(shaken.bytes.len() < keep.bytes.len());

    let k = function_names(&keep.bytes);
    let s = function_names(&shaken.bytes);
    // Reached only through data that only removed exports read.
    for dead in ["Circle", "dead_link_fn", "op_dead_pow"] {
        assert!(has(&k, dead), "{dead} is kept when all data is kept");
        assert!(!has(&s, dead), "{dead} is removed with its data");
    }
    // Reached through live data.
    for live in [
        "Square",
        "Rect",
        "add_ten",
        "times_three",
        "minus_one",
        "op_add",
        "op_mul",
    ] {
        assert!(has(&s, live), "{live} is reached through live data");
    }
    let kd = data_bytes(&keep.bytes);
    let sd = data_bytes(&shaken.bytes);
    assert!(contains(&kd, b"zz farewell text"));
    assert!(!contains(&sd, b"zz farewell text"), "dead string is zeroed");
    assert!(contains(&sd, b"static greeting text, kept"));
}

#[test]
fn a_static_only_the_program_reads_is_kept() {
    let rt = runtime();
    let addr = cells_addr(&rt);
    // The program reads `CELLS[1]` by a constant address and nothing in the
    // runtime reads `CELLS`; the address equals no export's value, but lies
    // in the symbol an exported global points at.
    let m = link(
        &rt,
        &program(addr + 8),
        &options(TableRoots::Relocations, &[]),
    )
    .unwrap();
    assert_eq!(run(&m.bytes, &["e.p_cell()"]), ["222222"]);
    assert!(contains(&data_bytes(&m.bytes), &222_222i64.to_le_bytes()));
}

#[test]
fn weak_references_follow_the_feature_export() {
    let rt = runtime();
    let calls = ["e.t_weak(5n)"];
    // Unlinked, and linked with the feature export: the hook is there.
    assert_eq!(run(&rt, &calls), ["5007"]);
    let with = link_ok(&rt, TableRoots::Relocations, &["test_hook"]);
    assert_eq!(run(&with.bytes, &calls), ["5007"]);
    assert!(has(&function_names(&with.bytes), "weak_target"));
    // Without it, the weak reference does not keep the hook, and the
    // static reads as `None`.
    let without = link_ok(&rt, TableRoots::Relocations, &[]);
    assert_eq!(run(&without.bytes, &calls), ["-1"]);
    assert!(!has(&function_names(&without.bytes), "weak_target"));
    // Modes without data-level information keep every reference.
    for roots in [TableRoots::AllSlots, TableRoots::RelocationsKeepData] {
        let m = link_ok(&rt, roots, &[]);
        assert_eq!(run(&m.bytes, &calls), ["5007"], "{roots:?}");
    }
}

#[test]
fn reports_explain_why_items_are_kept() {
    let rt = runtime();
    let (m, report) = link_with_report(
        &rt,
        &program(cells_addr(&rt) + 8),
        &options(TableRoots::Relocations, &[]),
    )
    .unwrap();
    assert!(report.data_symbols_used);
    // `minus_one` is kept by `L3`, which `L2` points to, which `L1` points
    // to, which `t_chain` takes the address of, which is exported.
    let node = report
        .find("minus_one")
        .into_iter()
        .find(|n| matches!(n, baml_wasm::link::Node::Func(_)))
        .unwrap();
    let chain = report.format_chain(node);
    let lines: Vec<&str> = chain.lines().collect();
    assert!(lines[0].contains("minus_one"), "{chain}");
    assert!(
        lines.iter().any(|l| l.contains("data") && l.contains("L3")),
        "{chain}"
    );
    assert!(
        lines.iter().any(|l| l.contains("data") && l.contains("L1")),
        "{chain}"
    );
    assert!(
        lines.last().unwrap().contains("export `t_chain`"),
        "{chain}"
    );
    // Removed items have no chain.
    let dead = report.find("dead_link_fn");
    assert!(!dead.is_empty());
    assert!(dead.iter().all(|&n| report.chain(n).is_empty()));
    // What-if: without `t_chain`'s reference to `L1`, the chain's functions
    // would go.
    let t_chain = report
        .find("t_chain")
        .into_iter()
        .find(|n| matches!(n, baml_wasm::link::Node::Func(_)))
        .unwrap();
    assert!(report.bytes_if_unreferenced(&[t_chain]) > 0);
    assert!(report.retained_bytes(t_chain) >= report.bytes_if_unreferenced(&[t_chain]));
    let text = report.render(10);
    assert!(text.contains("live code by crate"), "{text}");
    assert_eq!(m.stats.used_data_symbols, report.data_symbols_used);
}
