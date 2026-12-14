//! Adversarial linker tests: hand-built program modules with shapes the
//! emitter does not produce (no imports, imports of one name with different
//! kinds, passive segments, `ref.func` only in a global initialiser, data
//! past 4 GiB), and mutated or truncated inputs, which must give an error,
//! never a panic or an invalid module.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

use std::{path::PathBuf, process::Command};

use baml_wasm::link::{ExportFilter, ImportProblem, LinkError, LinkOptions, TableRoots, link};
use wasm_encoder::{
    CodeSection, ConstExpr, DataCountSection, DataSection, ElementSection, Elements, EntityType,
    ExportKind, ExportSection, Function, FunctionSection, GlobalSection, GlobalType, ImportSection,
    Instruction as I, MemArg, MemoryType, Module, NameMap, NameSection, RefType, TableType,
    TypeSection, ValType,
};

fn fixture(name: &str) -> Vec<u8> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
}

/// The fixture runtime's initial memory size in bytes (17 pages) and table
/// length.
const RT_DATA_END: u32 = 17 * 65536;
const RT_TABLE_LEN: u32 = 37;

fn memory_import(imports: &mut ImportSection) {
    imports.import(
        "env",
        "memory",
        EntityType::Memory(MemoryType {
            minimum: 1,
            maximum: None,
            memory64: false,
            shared: false,
            page_size_log2: None,
        }),
    );
}

fn table_import(imports: &mut ImportSection, minimum: u64) {
    imports.import(
        "env",
        "__indirect_function_table",
        EntityType::Table(TableType {
            element_type: RefType::FUNCREF,
            table64: false,
            minimum,
            maximum: None,
            shared: false,
        }),
    );
}

fn func(insts: &[I<'static>]) -> Function {
    let mut f = Function::new([]);
    for i in insts {
        f.instruction(i);
    }
    f.instruction(&I::End);
    f
}

/// The default options without the `BAML_PROGRAM` descriptor, which these
/// hand-built programs do not have.
fn options() -> LinkOptions {
    LinkOptions {
        keep_names: true,
        exports: ExportFilter {
            names: vec!["memory".into(), "__indirect_function_table".into()],
            prefixes: vec!["baml_wasm_".into()],
        },
        ..LinkOptions::default()
    }
}

/// Instantiates a linked module in Node with stub host imports, calls
/// `export` with no arguments, and returns the result as a string.
fn run_export(bytes: &[u8], export: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let wasm = dir.path().join("m.wasm");
    std::fs::write(&wasm, bytes).unwrap();
    let script = dir.path().join("run.mjs");
    std::fs::write(
        &script,
        r#"
import { readFileSync } from 'node:fs';
const m = new WebAssembly.Module(readFileSync(process.argv[2]));
const stub = { now_ns: () => 0n, write: () => {}, random_fill: () => {} };
const imports = {};
for (const i of WebAssembly.Module.imports(m)) {
  imports[i.module] ??= {};
  imports[i.module][i.name] = stub[i.name];
}
const inst = new WebAssembly.Instance(m, imports);
process.stdout.write(String(inst.exports[process.argv[3]]()));
"#,
    )
    .unwrap();
    let out = Command::new("node")
        .arg(&script)
        .arg(&wasm)
        .arg(export)
        .output()
        .expect("node");
    assert!(
        out.status.success(),
        "node failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

/// A program with no imports at all links, and its export runs.
#[test]
fn program_without_imports_links() {
    let mut m = Module::new();
    let mut types = TypeSection::new();
    types.ty().function([], [ValType::I64]);
    m.section(&types);
    let mut fs = FunctionSection::new();
    fs.function(0);
    m.section(&fs);
    let mut ex = ExportSection::new();
    ex.export("baml_wasm_p0", ExportKind::Func, 0);
    m.section(&ex);
    let mut code = CodeSection::new();
    code.function(&func(&[I::I64Const(42)]));
    m.section(&code);
    let linked = link(&fixture("rtmini.wasm"), &m.finish(), &options()).unwrap();
    assert_eq!(run_export(&linked.bytes, "baml_wasm_p0"), "42");
}

/// Two imports with one name and different kinds: only the one whose kind
/// does not match the runtime's export is reported.
#[test]
fn one_name_imported_as_two_kinds() {
    let mut m = Module::new();
    let mut types = TypeSection::new();
    types
        .ty()
        .function([ValType::I64, ValType::I64], [ValType::I64]);
    m.section(&types);
    let mut imports = ImportSection::new();
    imports.import("a", "baml_rt_add", EntityType::Function(0));
    imports.import(
        "b",
        "baml_rt_add",
        EntityType::Global(GlobalType {
            val_type: ValType::I32,
            mutable: false,
            shared: false,
        }),
    );
    imports.import("c", "memory", EntityType::Function(0));
    m.section(&imports);
    match link(&fixture("rtmini.wasm"), &m.finish(), &options()) {
        Err(LinkError::Imports(v)) => {
            let got: Vec<(&str, &str)> = v
                .iter()
                .map(|u| {
                    assert!(matches!(u.problem, ImportProblem::WrongKind { .. }), "{u}");
                    (u.module.as_str(), u.name.as_str())
                })
                .collect();
            assert_eq!(got, [("b", "baml_rt_add"), ("c", "memory")]);
        }
        other => panic!("expected Imports, got {:?}", other.map(|_| ())),
    }
}

/// A program segment that would end past the 32-bit address or table-index
/// space is a layout error, not an output the linker reports as its own
/// bug (`Validation`/`Internal`) or a panic.
#[test]
fn segments_past_the_32_bit_space_are_layout_errors() {
    // Data: 32 bytes at 0xFFFF_FFF0.
    let mut m = Module::new();
    let mut imports = ImportSection::new();
    memory_import(&mut imports);
    m.section(&imports);
    let mut data = DataSection::new();
    data.active(0, &ConstExpr::i32_const(-16), [1u8; 32]);
    m.section(&data);
    let Ok(r) = std::panic::catch_unwind(|| link(&fixture("rtmini.wasm"), &m.finish(), &options()))
    else {
        panic!("data: the linker panicked");
    };
    match r {
        Err(LinkError::Layout(_)) => {}
        other => panic!("data: expected Layout, got {:?}", other.map(|_| ())),
    }

    // Elements: two slots at 0xFFFF_FFFF.
    let mut m = Module::new();
    let mut types = TypeSection::new();
    types.ty().function([], []);
    m.section(&types);
    let mut imports = ImportSection::new();
    table_import(&mut imports, 1);
    m.section(&imports);
    let mut fs = FunctionSection::new();
    fs.function(0);
    m.section(&fs);
    let mut el = ElementSection::new();
    el.active(
        None,
        &ConstExpr::i32_const(-1),
        Elements::Functions(vec![0, 0].into()),
    );
    m.section(&el);
    let mut code = CodeSection::new();
    code.function(&func(&[]));
    m.section(&code);
    let Ok(r) = std::panic::catch_unwind(|| link(&fixture("rtmini.wasm"), &m.finish(), &options()))
    else {
        panic!("elements: the linker panicked");
    };
    match r {
        Err(LinkError::Layout(_)) => {}
        other => panic!("elements: expected Layout, got {:?}", other.map(|_| ())),
    }
}

/// Passive data and element segments of the program are renumbered after
/// the runtime's: `memory.init`, `data.drop`, `table.init`, and `elem.drop`
/// in program code must name the program's own segments.
#[test]
fn passive_segments_are_renumbered() {
    let mut m = Module::new();
    let mut types = TypeSection::new();
    types.ty().function([], [ValType::I64]); // 0
    m.section(&types);
    let mut imports = ImportSection::new();
    memory_import(&mut imports);
    // The program writes slot RT_TABLE_LEN with table.init.
    table_import(&mut imports, u64::from(RT_TABLE_LEN) + 1);
    m.section(&imports);
    let mut fs = FunctionSection::new();
    fs.function(0); // 0: entry
    fs.function(0); // 1: callee through the table
    m.section(&fs);
    let mut ex = ExportSection::new();
    ex.export("baml_wasm_p0", ExportKind::Func, 0);
    m.section(&ex);
    let mut el = ElementSection::new();
    el.passive(Elements::Functions(vec![1].into()));
    m.section(&el);
    m.section(&DataCountSection { count: 2 });
    let slot = RT_TABLE_LEN as i32;
    let addr = RT_DATA_END as i32;
    let mut code = CodeSection::new();
    code.function(&func(&[
        // memory.init 0: copy the 8-byte passive segment to `addr`.
        I::I32Const(addr),
        I::I32Const(0),
        I::I32Const(8),
        I::MemoryInit {
            mem: 0,
            data_index: 0,
        },
        I::DataDrop(0),
        // table.init 0: put function 1 in `slot`, then call it.
        I::I32Const(slot),
        I::I32Const(0),
        I::I32Const(1),
        I::TableInit {
            elem_index: 0,
            table: 0,
        },
        I::ElemDrop(0),
        I::I32Const(addr),
        I::I64Load(MemArg {
            offset: 0,
            align: 3,
            memory_index: 0,
        }),
        I::I32Const(slot),
        I::CallIndirect {
            type_index: 0,
            table_index: 0,
        },
        I::I64Add,
    ]));
    code.function(&func(&[I::I64Const(1000)]));
    m.section(&code);
    let mut data = DataSection::new();
    // Program data must start at or after the runtime's memory; the active
    // segment also makes the linker grow the memory to cover `addr`.
    data.passive(7u64.to_le_bytes());
    data.active(0, &ConstExpr::i32_const(addr + 64), [0u8; 8]);
    m.section(&data);
    let bytes = m.finish();
    let linked = link(&fixture("rtmini.wasm"), &bytes, &options()).unwrap();
    assert_eq!(run_export(&linked.bytes, "baml_wasm_p0"), "1007");
}

/// A program function referenced only by `ref.func` in the initialiser of
/// an exported global is kept, in both table-root modes.
#[test]
fn ref_func_only_in_a_global_initialiser_is_kept() {
    let mut m = Module::new();
    let mut types = TypeSection::new();
    types.ty().function([], [ValType::I64]);
    m.section(&types);
    let mut fs = FunctionSection::new();
    fs.function(0); // 0: unreferenced, removed
    fs.function(0); // 1: referenced by the global
    m.section(&fs);
    let mut gs = GlobalSection::new();
    gs.global(
        GlobalType {
            val_type: ValType::Ref(RefType::FUNCREF),
            mutable: false,
            shared: false,
        },
        &ConstExpr::ref_func(1),
    );
    m.section(&gs);
    let mut ex = ExportSection::new();
    ex.export("baml_wasm_g", ExportKind::Global, 0);
    m.section(&ex);
    let mut code = CodeSection::new();
    code.function(&func(&[I::I64Const(1)]));
    code.function(&func(&[I::I64Const(2)]));
    m.section(&code);
    let mut names = NameSection::new();
    let mut fnames = NameMap::new();
    fnames.append(0, "p_removed");
    fnames.append(1, "p_kept");
    names.functions(&fnames);
    m.section(&names);
    let bytes = m.finish();
    for roots in [TableRoots::AllSlots, TableRoots::Relocations] {
        let opts = LinkOptions {
            table_roots: roots,
            ..options()
        };
        let linked = link(&fixture("rtmini_relocs.wasm"), &bytes, &opts)
            .unwrap_or_else(|e| panic!("{roots:?}: {e}"));
        let names = function_names(&linked.bytes);
        assert!(names.iter().any(|n| n == "p_kept"), "{roots:?}: {names:?}");
        assert!(!names.iter().any(|n| n == "p_removed"), "{roots:?}");
        // The global's initialiser names the kept function.
        let printed = global_ref_func_target(&linked.bytes);
        assert_eq!(
            names_by_index(&linked.bytes)
                .get(&printed)
                .map(String::as_str),
            Some("p_kept"),
            "{roots:?}"
        );
    }
}

fn function_names(bytes: &[u8]) -> Vec<String> {
    names_by_index(bytes).into_values().collect()
}

fn names_by_index(bytes: &[u8]) -> std::collections::BTreeMap<u32, String> {
    let mut out = std::collections::BTreeMap::new();
    for p in wasmparser::Parser::new(0).parse_all(bytes) {
        if let wasmparser::Payload::CustomSection(c) = p.unwrap()
            && let wasmparser::KnownCustom::Name(r) = c.as_known()
        {
            for n in r {
                if let wasmparser::Name::Function(m) = n.unwrap() {
                    for e in m {
                        let e = e.unwrap();
                        out.insert(e.index, e.name.to_string());
                    }
                }
            }
        }
    }
    out
}

/// The function index in the last defined global's `ref.func` initialiser.
fn global_ref_func_target(bytes: &[u8]) -> u32 {
    let mut target = None;
    for p in wasmparser::Parser::new(0).parse_all(bytes) {
        if let wasmparser::Payload::GlobalSection(r) = p.unwrap() {
            for g in r {
                let g = g.unwrap();
                let mut ops = g.init_expr.get_operators_reader();
                if let Ok(wasmparser::Operator::RefFunc { function_index }) = ops.read() {
                    target = Some(function_index);
                }
            }
        }
    }
    target.expect("a ref.func global")
}

/// A small program that imports from the runtime, for the mutation tests.
fn small_program() -> Vec<u8> {
    let mut m = Module::new();
    let mut types = TypeSection::new();
    types
        .ty()
        .function([ValType::I64, ValType::I64], [ValType::I64]);
    types.ty().function([], [ValType::I64]);
    m.section(&types);
    let mut imports = ImportSection::new();
    memory_import(&mut imports);
    table_import(&mut imports, 1);
    imports.import("env", "baml_rt_add", EntityType::Function(0));
    m.section(&imports);
    let mut fs = FunctionSection::new();
    fs.function(1);
    m.section(&fs);
    let mut ex = ExportSection::new();
    ex.export("baml_wasm_p0", ExportKind::Func, 1);
    m.section(&ex);
    let mut el = ElementSection::new();
    el.active(
        None,
        &ConstExpr::i32_const(RT_TABLE_LEN as i32),
        Elements::Functions(vec![1].into()),
    );
    m.section(&el);
    let mut code = CodeSection::new();
    code.function(&func(&[I::I64Const(2), I::I64Const(3), I::Call(0)]));
    m.section(&code);
    let mut data = DataSection::new();
    data.active(0, &ConstExpr::i32_const(RT_DATA_END as i32), [5u8; 24]);
    m.section(&data);
    let mut names = NameSection::new();
    let mut fnames = NameMap::new();
    fnames.append(0, "imported_add");
    fnames.append(1, "p0");
    names.functions(&fnames);
    m.section(&names);
    m.finish()
}

/// Links mutated inputs and checks that the linker returns an error or a
/// valid module and never panics or reports its own bug.
fn link_mutants(name: &str, mutants: impl Iterator<Item = (String, Vec<u8>, Vec<u8>)>) -> usize {
    let mut n = 0;
    let mut problems = Vec::new();
    for (what, rt, pr) in mutants {
        for roots in [TableRoots::AllSlots, TableRoots::Relocations] {
            let opts = LinkOptions {
                table_roots: roots,
                keep_names: true,
                keep_custom_sections: true,
                ..options()
            };
            n += 1;
            match std::panic::catch_unwind(|| link(&rt, &pr, &opts)) {
                Err(e) => {
                    let msg = e
                        .downcast_ref::<String>()
                        .cloned()
                        .or_else(|| e.downcast_ref::<&str>().map(ToString::to_string))
                        .unwrap_or_default();
                    problems.push(format!("{what} {roots:?}: panic: {msg}"));
                }
                Ok(Err(e @ (LinkError::Internal(_) | LinkError::Validation(_)))) => {
                    problems.push(format!("{what} {roots:?}: {e}"));
                }
                Ok(Ok(out)) => {
                    let mut v = wasmparser::Validator::new_with_features(
                        wasmparser::WasmFeatures::WASM2 | wasmparser::WasmFeatures::TAIL_CALL,
                    );
                    if let Err(e) = v.validate_all(&out.bytes) {
                        problems.push(format!("{what} {roots:?}: invalid output: {e}"));
                    }
                }
                Ok(Err(_)) => {}
            }
        }
    }
    assert!(
        problems.is_empty(),
        "{name}: {} problems:\n{}",
        problems.len(),
        problems.join("\n")
    );
    n
}

fn custom_section_ranges(bytes: &[u8]) -> Vec<(String, std::ops::Range<usize>)> {
    let mut v = Vec::new();
    for p in wasmparser::Parser::new(0).parse_all(bytes) {
        if let wasmparser::Payload::CustomSection(c) = p.unwrap() {
            v.push((
                c.name().to_string(),
                c.data_offset()..c.data_offset() + c.data().len(),
            ));
        }
    }
    v
}

/// Byte mutations in the runtime's `linking`, `reloc.*`, and `name`
/// sections (which input validation does not check) and in the program.
#[test]
fn mutated_custom_sections_never_panic() {
    let rt = fixture("rtmini_relocs.wasm");
    let pr = small_program();
    // The unmutated pair links.
    link(&rt, &pr, &options()).unwrap();
    let mut seed = 0x1234_5678_9abc_def0_u64;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let sections = custom_section_ranges(&rt);
    let mut mutants = Vec::new();
    for (name, range) in &sections {
        if !(name == "linking" || name.starts_with("reloc.") || name == "name") {
            continue;
        }
        for k in 0..60 {
            let mut m = rt.clone();
            let flips = 1 + (rnd() % 3) as usize;
            for _ in 0..flips {
                let at = range.start + (rnd() as usize) % range.len();
                m[at] = if k % 3 == 0 {
                    rnd() as u8
                } else {
                    m[at] ^ (1 << (rnd() % 8))
                };
            }
            mutants.push((format!("{name} mutant {k}"), m, pr.clone()));
        }
    }
    let pr_sections = custom_section_ranges(&pr);
    for k in 0..150 {
        let mut m = pr.clone();
        let at = (rnd() as usize) % m.len();
        m[at] ^= 1 << (rnd() % 8);
        let _ = &pr_sections;
        mutants.push((format!("program mutant {k} at {at}"), rt.clone(), m));
    }
    let n = link_mutants("mutations", mutants.into_iter());
    assert!(n > 700);
}

/// Every prefix of either input (cut at regular intervals and inside the
/// custom sections) is an error, never a panic.
#[test]
fn truncated_inputs_never_panic() {
    let rt = fixture("rtmini_relocs.wasm");
    let pr = small_program();
    let mut mutants = Vec::new();
    for cut in (0..rt.len()).step_by(211) {
        mutants.push((
            format!("runtime cut at {cut}"),
            rt[..cut].to_vec(),
            pr.clone(),
        ));
    }
    for cut in 0..pr.len() {
        mutants.push((
            format!("program cut at {cut}"),
            rt.clone(),
            pr[..cut].to_vec(),
        ));
    }
    link_mutants("truncation", mutants.into_iter());
}
