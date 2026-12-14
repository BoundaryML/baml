//! Linker tests: program modules built with `ModuleBuilder` are linked into
//! a rustc-built runtime-like module (`tests/fixtures/rtmini.rs`, see its
//! header for the build command) and run in Node. A program instantiated
//! separately against the runtime's exports is the reference behaviour.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::too_many_lines
)]

use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use baml_native_plan::runtime_imports::{
    AbiType, Availability, Effects as RtEffects, RUNTIME_IMPORTS, RtImport, RuntimeImport,
};
use baml_wasm::{
    Callee, EncodedModule, FuncId, Function, Inst, ModuleBases, ModuleBuilder, Operand,
    RuntimeConfig, Terminator, WorkerLayout,
    link::{
        ExportFilter, FuncSig, ImportProblem, LinkError, LinkOptions, LinkedModule,
        RuntimeModuleInfo, TableRoots, check_runtime_imports, format_import_mismatches, link,
        runtime_import_signature,
    },
};
use wasm_encoder::{Instruction as I, MemArg, ValType};
use wasmparser::{KnownCustom, Name, Parser, Payload};

// ---------------------------------------------------------------- fixtures

fn fixture(name: &str) -> Vec<u8> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    std::fs::read(&p).unwrap_or_else(|e| panic!("read {}: {e}", p.display()))
}

fn runtime() -> Vec<u8> {
    fixture("rtmini.wasm")
}

fn runtime_relocs() -> Vec<u8> {
    fixture("rtmini_relocs.wasm")
}

/// The worker layout is irrelevant to these programs (they use only raw
/// functions), but the builder needs one.
fn config() -> RuntimeConfig {
    RuntimeConfig::new(WorkerLayout {
        stack_limit: 0,
        top_fp: 8,
        status: 16,
        resume_value: 32,
    })
}

const WORKER_COUNTER: u64 = 0;
const WORKER_LAST: u64 = 16;

/// Options for tests: the default keep-list plus program functions named
/// `p_*`.
fn test_options() -> LinkOptions {
    let mut o = LinkOptions::default();
    o.exports.prefixes.push("p_".into());
    o
}

// ---------------------------------------------------------------- program helpers

/// A program under construction.
struct Prog {
    mb: ModuleBuilder,
    info: RuntimeModuleInfo,
    imports: Vec<(String, FuncId)>,
}

impl Prog {
    fn new(info: &RuntimeModuleInfo) -> Prog {
        Prog::with_bases(info, info.bases)
    }

    fn with_bases(info: &RuntimeModuleInfo, bases: ModuleBases) -> Prog {
        Prog {
            mb: ModuleBuilder::new(config(), bases),
            info: info.clone(),
            imports: Vec::new(),
        }
    }

    /// Imports a runtime export with the signature the runtime declares.
    fn rt(&mut self, name: &str) -> FuncId {
        if let Some((_, id)) = self.imports.iter().find(|(n, _)| n == name) {
            return *id;
        }
        let sig = self
            .info
            .function(name)
            .unwrap_or_else(|| panic!("runtime exports no `{name}`"))
            .clone();
        let id = self
            .mb
            .import_function("env", name, &sig.params, &sig.results);
        self.imports.push((name.to_string(), id));
        id
    }

    /// Declares, defines, and optionally exports a raw function whose body is
    /// straight-line code ending in `term`.
    fn raw(
        &mut self,
        name: &str,
        params: &[ValType],
        results: &[ValType],
        export: bool,
        body: impl FnOnce(&mut Prog, &mut Function) -> Terminator,
    ) -> FuncId {
        let id = self.mb.declare_raw_function(name, params, results);
        let mut f = self.mb.new_function(id);
        let t = body(self, &mut f);
        let e = f.entry();
        f.terminate(e, t);
        self.mb.define_function(id, f).unwrap();
        if export {
            self.mb.export_function(id, name);
        }
        id
    }

    fn finish(self) -> EncodedModule {
        self.mb.finish().unwrap()
    }
}

fn push(f: &mut Function, insts: impl IntoIterator<Item = Inst>) {
    let e = f.entry();
    f.extend(e, insts);
}

fn w(i: I<'static>) -> Inst {
    Inst::Wasm(i)
}

fn mem64(offset: u64) -> MemArg {
    MemArg {
        offset,
        align: 3,
        memory_index: 0,
    }
}

/// Adds an immutable `i32` global holding `value` and exports it as `name`.
/// `ModuleBuilder` does not export globals; the real descriptor export
/// (`BAML_PROGRAM`) has this shape.
fn add_global_export(bytes: &[u8], name: &str, value: i32) -> Vec<u8> {
    use wasm_encoder::{
        ConstExpr, ExportKind, ExportSection, GlobalSection, GlobalType, Module, RawSection,
        reencode::{Reencode, RoundtripReencoder},
    };
    let mut module = Module::new();
    let mut global_imports = 0;
    for p in Parser::new(0).parse_all(bytes) {
        let p = p.unwrap();
        if let Payload::ImportSection(r) = &p {
            for i in r.clone().into_imports() {
                if matches!(i.unwrap().ty, wasmparser::TypeRef::Global(_)) {
                    global_imports += 1;
                }
            }
        }
        if let Payload::ExportSection(r) = &p {
            let mut g = GlobalSection::new();
            g.global(
                GlobalType {
                    val_type: ValType::I32,
                    mutable: false,
                    shared: false,
                },
                &ConstExpr::i32_const(value),
            );
            module.section(&g);
            let mut ex = ExportSection::new();
            for e in r.clone() {
                let e = e.unwrap();
                ex.export(
                    e.name,
                    RoundtripReencoder.export_kind(e.kind).unwrap(),
                    e.index,
                );
            }
            ex.export(name, ExportKind::Global, global_imports);
            module.section(&ex);
            continue;
        }
        if let Some((id, range)) = p.as_section() {
            module.section(&RawSection {
                id,
                data: &bytes[range],
            });
        }
    }
    module.finish()
}

// ---------------------------------------------------------------- Node runner

#[derive(Clone, Debug)]
enum Step {
    Call(&'static str, Vec<Arg>),
    CallOwned(String, Vec<Arg>),
    Global(&'static str),
    ReadU64(u32),
    TableSize,
    CallSlot(&'static str, Vec<Arg>),
}

#[derive(Clone, Debug)]
enum Arg {
    I32(i32),
    I64(i64),
    Global(&'static str),
}

enum Input {
    Merged(Vec<u8>),
    Separate {
        runtime: Vec<u8>,
        program: Vec<u8>,
        memory_pages: u64,
        table_size: u64,
    },
}

impl Input {
    fn separate(runtime: &[u8], program: &[u8], m: &EncodedModule, bases: ModuleBases) -> Input {
        Input::Separate {
            runtime: runtime.to_vec(),
            program: program.to_vec(),
            memory_pages: (u64::from(bases.data_base) + u64::from(m.data_len)).div_ceil(65536),
            table_size: u64::from(bases.table_base + m.table_len),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Outcome {
    results: Vec<String>,
    host: Vec<String>,
    imports: Vec<String>,
}

fn run(cases: &[(Input, Vec<Step>)]) -> Vec<Outcome> {
    let dir = tempfile::tempdir().unwrap();
    let mut jcases = Vec::new();
    for (i, (input, steps)) in cases.iter().enumerate() {
        let write = |tag: &str, b: &[u8]| -> String {
            let p = dir.path().join(format!("c{i}_{tag}.wasm"));
            std::fs::write(&p, b).unwrap();
            p.to_str().unwrap().to_string()
        };
        let mut c = match input {
            Input::Merged(b) => serde_json::json!({ "merged": write("merged", b) }),
            Input::Separate {
                runtime,
                program,
                memory_pages,
                table_size,
            } => serde_json::json!({
                "runtime": write("rt", runtime),
                "program": write("prog", program),
                "memory_pages": memory_pages,
                "table_size": table_size,
            }),
        };
        let arg = |a: &Arg| match a {
            Arg::I32(v) => serde_json::json!(["i32", v.to_string()]),
            Arg::I64(v) => serde_json::json!(["i64", v.to_string()]),
            Arg::Global(n) => serde_json::json!(["global", n]),
        };
        let steps: Vec<serde_json::Value> = steps
            .iter()
            .map(|s| match s {
                Step::Call(n, a) => {
                    serde_json::json!({ "call": n, "args": a.iter().map(arg).collect::<Vec<_>>() })
                }
                Step::CallOwned(n, a) => {
                    serde_json::json!({ "call": n, "args": a.iter().map(arg).collect::<Vec<_>>() })
                }
                Step::Global(n) => serde_json::json!({ "global": n }),
                Step::ReadU64(a) => serde_json::json!({ "read_u64": a }),
                Step::TableSize => serde_json::json!({ "table_size": true }),
                Step::CallSlot(g, a) => {
                    serde_json::json!({ "call_slot": g, "args": a.iter().map(arg).collect::<Vec<_>>() })
                }
            })
            .collect();
        c["steps"] = serde_json::json!(steps);
        jcases.push(c);
    }
    let mpath = dir.path().join("manifest.json");
    std::fs::write(&mpath, serde_json::json!({ "cases": jcases }).to_string()).unwrap();
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/link_runner.mjs");
    let out = node(&script, &mpath);
    let v: serde_json::Value = serde_json::from_slice(&out).expect("node output is JSON");
    v["outcomes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| {
            if let Some(e) = o.get("error") {
                panic!("{}", e.as_str().unwrap_or("?"));
            }
            let strs = |k: &str| -> Vec<String> {
                o[k].as_array()
                    .unwrap()
                    .iter()
                    .map(|x| x.as_str().unwrap().to_string())
                    .collect()
            };
            Outcome {
                results: strs("results"),
                host: strs("host"),
                imports: strs("imports"),
            }
        })
        .collect()
}

fn node(script: &Path, manifest: &Path) -> Vec<u8> {
    let mut child = Command::new("node")
        .arg(script)
        .arg(manifest)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("baml_wasm tests need `node` (version 22 or later) on PATH");
    let mut so = child.stdout.take().unwrap();
    let mut se = child.stderr.take().unwrap();
    let t1 = std::thread::spawn(move || {
        let mut b = Vec::new();
        so.read_to_end(&mut b).ok();
        b
    });
    let t2 = std::thread::spawn(move || {
        let mut b = Vec::new();
        se.read_to_end(&mut b).ok();
        b
    });
    let status = child.wait().unwrap();
    let stdout = t1.join().unwrap();
    let stderr = t2.join().unwrap();
    assert!(
        status.success(),
        "node failed: {}",
        String::from_utf8_lossy(&stderr)
    );
    stdout
}

// ---------------------------------------------------------------- module inspection

/// Function names from the `name` section.
fn function_names(bytes: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    for p in Parser::new(0).parse_all(bytes) {
        if let Payload::CustomSection(c) = p.unwrap()
            && let KnownCustom::Name(r) = c.as_known()
        {
            for n in r {
                if let Name::Function(m) = n.unwrap() {
                    for f in m {
                        out.push(f.unwrap().name.to_string());
                    }
                }
            }
        }
    }
    out
}

fn custom_section_names(bytes: &[u8]) -> Vec<String> {
    Parser::new(0)
        .parse_all(bytes)
        .filter_map(|p| match p.unwrap() {
            Payload::CustomSection(c) => Some(c.name().to_string()),
            _ => None,
        })
        .collect()
}

fn export_names(bytes: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    for p in Parser::new(0).parse_all(bytes) {
        if let Payload::ExportSection(r) = p.unwrap() {
            for e in r {
                out.push(e.unwrap().name.to_string());
            }
        }
    }
    out
}

fn import_names(bytes: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    for p in Parser::new(0).parse_all(bytes) {
        if let Payload::ImportSection(r) = p.unwrap() {
            for i in r.into_imports() {
                let i = i.unwrap();
                out.push(format!("{}.{}", i.module, i.name));
            }
        }
    }
    out
}

fn has_name(names: &[String], fragment: &str) -> bool {
    names.iter().any(|n| n.contains(fragment))
}

// ---------------------------------------------------------------- the basic program

const DATA_U64: u64 = 0x1122_3344_5566_7788;
const WORDS: [u32; 4] = [1, 2, 3, 4];

/// A program that exercises every kind of link between the two modules.
struct Basic {
    module: EncodedModule,
    bytes: Vec<u8>,
    data_addr: u32,
    descriptor: u32,
}

fn basic_program(info: &RuntimeModuleInfo) -> Basic {
    use ValType::{I32, I64};
    let mut p = Prog::new(info);
    let data_addr = p.mb.add_data(&DATA_U64.to_le_bytes(), 8);
    let mut words = Vec::new();
    for w in WORDS {
        words.extend_from_slice(&w.to_le_bytes());
    }
    let words_addr = p.mb.add_data(&words, 4);
    let out_addr = p.mb.add_data(&[0; 16], 8);
    let mut desc = Vec::new();
    for word in [1u32, data_addr] {
        desc.extend_from_slice(&word.to_le_bytes());
    }
    let descriptor = p.mb.add_data(&desc, 4);

    // p_add(a, b) = baml_rt_add(a, b), as a tail call.
    p.raw("p_add", &[I64, I64], &[I64], true, |p, f| {
        let (a, b) = (f.param(0)[0], f.param(1)[0]);
        Terminator::TailCall {
            callee: Callee::Direct(p.rt("baml_rt_add")),
            args: vec![Operand::Local(a), Operand::Local(b)],
        }
    });
    // p_read() = baml_rt_read_u64(data_addr)
    p.raw("p_read", &[], &[I64], true, |p, f| {
        let r = f.new_local(I64, baml_wasm::LocalClass::Scalar);
        let call = p.rt("baml_rt_read_u64");
        push(
            f,
            [
                Inst::i32_const(data_addr as i32),
                Inst::Call(call),
                Inst::local_set(r),
            ],
        );
        Terminator::Return(vec![Operand::Local(r)])
    });
    // p_wsum() = baml_rt_weighted_sum(words, 4)
    p.raw("p_wsum", &[], &[I64], true, |p, f| {
        let r = f.new_local(I64, baml_wasm::LocalClass::Scalar);
        let call = p.rt("baml_rt_weighted_sum");
        push(
            f,
            [
                Inst::i32_const(words_addr as i32),
                Inst::i32_const(4),
                Inst::Call(call),
                Inst::local_set(r),
            ],
        );
        Terminator::Return(vec![Operand::Local(r)])
    });
    // cb(worker, x) = x * 10 + worker.counter; called by the runtime.
    let cb = p.raw("cb", &[I32, I64], &[I64], false, |_, f| {
        let (wk, x) = (f.param(0)[0], f.param(1)[0]);
        push(
            f,
            [
                Inst::local_get(x),
                Inst::i64_const(10),
                w(I::I64Mul),
                Inst::local_get(wk),
                w(I::I64Load(mem64(WORKER_COUNTER))),
                w(I::I64Add),
                Inst::local_set(x),
            ],
        );
        Terminator::Return(vec![Operand::Local(x)])
    });
    // p_callback(x) = baml_rt_call_back(worker, &cb, x)
    p.raw("p_callback", &[I64], &[I64], true, |p, f| {
        let x = f.param(0)[0];
        let call = p.rt("baml_rt_call_back");
        push(
            f,
            [
                Inst::WorkerAddr,
                Inst::FuncTableIndex(cb),
                Inst::local_get(x),
                Inst::Call(call),
                Inst::local_set(x),
            ],
        );
        Terminator::Return(vec![Operand::Local(x)])
    });
    // p_worker(off) = *(u64*)(worker + off)
    p.raw("p_worker_last", &[], &[I64], true, |_, f| {
        let r = f.new_local(I64, baml_wasm::LocalClass::Scalar);
        push(
            f,
            [
                Inst::WorkerAddr,
                w(I::I64Load(mem64(WORKER_LAST))),
                Inst::local_set(r),
            ],
        );
        Terminator::Return(vec![Operand::Local(r)])
    });
    p.raw("p_bump", &[], &[I64], true, |p, f| {
        let r = f.new_local(I64, baml_wasm::LocalClass::Scalar);
        let call = p.rt("baml_rt_worker_bump");
        push(f, [Inst::WorkerAddr, Inst::Call(call), Inst::local_set(r)]);
        Terminator::Return(vec![Operand::Local(r)])
    });
    p.raw("p_apply", &[I32, I64, I64], &[I64], true, |p, f| {
        let (k, a, b) = (f.param(0)[0], f.param(1)[0], f.param(2)[0]);
        Terminator::TailCall {
            callee: Callee::Direct(p.rt("baml_rt_apply")),
            args: vec![Operand::Local(k), Operand::Local(a), Operand::Local(b)],
        }
    });
    p.raw("p_unary", &[I32, I64], &[I64], true, |p, f| {
        let (k, x) = (f.param(0)[0], f.param(1)[0]);
        Terminator::TailCall {
            callee: Callee::Direct(p.rt("baml_rt_unary")),
            args: vec![Operand::Local(k), Operand::Local(x)],
        }
    });
    // p_pair(h, p) = make_pair(h, p).h ^ make_pair(h, p).p
    p.raw("p_pair", &[I64, I64], &[I64], true, |p, f| {
        let (h, v) = (f.param(0)[0], f.param(1)[0]);
        let call = p.rt("baml_rt_make_pair");
        push(
            f,
            [
                Inst::i32_const(out_addr as i32),
                Inst::local_get(h),
                Inst::local_get(v),
                Inst::Call(call),
                Inst::i32_const(out_addr as i32),
                w(I::I64Load(mem64(0))),
                Inst::i32_const(out_addr as i32),
                w(I::I64Load(mem64(8))),
                w(I::I64Xor),
                Inst::local_set(h),
            ],
        );
        Terminator::Return(vec![Operand::Local(h)])
    });
    p.raw("p_now", &[], &[I64], true, |p, _| Terminator::TailCall {
        callee: Callee::Direct(p.rt("baml_rt_now")),
        args: vec![],
    });
    // p_alloc(n) = baml_rt_alloc_fill(n, 0xAB) as an address.
    p.raw("p_alloc", &[I32], &[I32], true, |p, f| {
        let n = f.param(0)[0];
        let call = p.rt("baml_rt_alloc_fill");
        push(
            f,
            [
                Inst::local_get(n),
                Inst::i32_const(0xAB),
                Inst::Call(call),
                Inst::local_set(n),
            ],
        );
        Terminator::Return(vec![Operand::Local(n)])
    });
    let module = p.finish();
    let bytes = add_global_export(&module.bytes, "BAML_PROGRAM", descriptor as i32);
    Basic {
        module,
        bytes,
        data_addr,
        descriptor,
    }
}

fn basic_steps(b: &Basic) -> Vec<Step> {
    vec![
        Step::Call("p_add", vec![Arg::I64(40), Arg::I64(2)]),
        Step::Call("p_read", vec![]),
        Step::Call("p_wsum", vec![]),
        Step::Call("p_callback", vec![Arg::I64(7)]),
        Step::Call("p_worker_last", vec![]),
        Step::Call("p_bump", vec![]),
        Step::Call("p_apply", vec![Arg::I32(0), Arg::I64(5), Arg::I64(3)]),
        Step::Call("p_apply", vec![Arg::I32(2), Arg::I64(5), Arg::I64(3)]),
        Step::Call("p_unary", vec![Arg::I32(0), Arg::I64(21)]),
        Step::Call("p_unary", vec![Arg::I32(1), Arg::I64(21)]),
        Step::Call("p_pair", vec![Arg::I64(1), Arg::I64(2)]),
        Step::Call("p_now", vec![]),
        // The runtime's allocator must not hand out the program's data.
        Step::Call("p_alloc", vec![Arg::I32(200_000)]),
        Step::Call("p_read", vec![]),
        Step::Global("BAML_PROGRAM"),
        Step::Call(
            "baml_wasm_register_program",
            vec![Arg::Global("BAML_PROGRAM")],
        ),
        Step::Call("baml_wasm_registered", vec![]),
        Step::ReadU64(b.data_addr),
        Step::TableSize,
    ]
}

fn expected_basic(b: &Basic) -> impl Fn(&[String]) {
    let descriptor = b.descriptor;
    let data_end = b.module.data_len + b.data_addr;
    move |r: &[String]| {
        assert_eq!(r[0], "42", "p_add");
        assert_eq!(r[1], DATA_U64.to_string(), "p_read");
        assert_eq!(r[2], "51", "p_wsum: 1*2 + 2*3 + 3*5 + 4*7");
        assert_eq!(r[3], "1070", "p_callback: 7 * 10 + counter 1000");
        assert_eq!(r[4], "1070", "worker.last after the callback");
        assert_eq!(r[5], "1002", "p_bump: counter 1000, +1 by the callback, +1");
        assert_eq!(r[6], "8", "OPS[0] = add");
        assert_eq!(r[7], "15", "OPS[2] = mul");
        assert_eq!(r[8], "42", "double");
        assert_eq!(r[9], "-21", "negate");
        assert_eq!(r[10], ((1u64 ^ 0x5555) ^ 3).to_string(), "p_pair");
        assert_eq!(r[11], "123456789", "p_now");
        let ptr = u64::from(r[12].parse::<i64>().unwrap() as u32);
        assert!(
            ptr >= u64::from(data_end),
            "allocation at {ptr:#x} must lie past the program data ending at {data_end:#x}"
        );
        assert_eq!(r[13], DATA_U64.to_string(), "program data intact");
        assert_eq!(r[14], descriptor.to_string(), "BAML_PROGRAM");
        assert_eq!(r[15], "1", "descriptor word 0 read by the runtime");
        assert_eq!(r[16], descriptor.to_string(), "baml_wasm_registered");
        assert_eq!(r[17], DATA_U64.to_string(), "memory at data_addr");
    }
}

// ---------------------------------------------------------------- tests

#[test]
fn runtime_info_reports_bases_and_exports() {
    let info = RuntimeModuleInfo::parse(&runtime()).unwrap();
    assert_eq!(info.memory_pages, 17);
    assert_eq!(info.bases.data_base, 17 * 65536);
    assert_eq!(u64::from(info.bases.table_base), info.table_size);
    assert!(info.table_size > 1);
    assert_eq!(info.bases.site_base, 1);
    assert_eq!(info.memory_export.as_deref(), Some("memory"));
    assert_eq!(
        info.table_export.as_deref(),
        Some("__indirect_function_table")
    );
    assert_eq!(
        info.function("baml_rt_make_pair"),
        Some(&FuncSig {
            params: vec![ValType::I32, ValType::I64, ValType::I64],
            results: vec![],
        })
    );
    assert_eq!(
        info.function("baml_rt_call_back").unwrap().to_string(),
        "(i32, i32, i64) -> (i64)"
    );
    let worker = &info.globals["BAML_WASM_WORKER"];
    assert_eq!(worker.ty, ValType::I32);
    assert!(!worker.mutable);
    let addr = worker.const_i32.unwrap() as u32;
    assert!(addr >= 1 << 20 && addr < info.bases.data_base);
    // The relocatable build has the same layout.
    let info2 = RuntimeModuleInfo::parse(&runtime_relocs()).unwrap();
    assert_eq!(info2.bases, info.bases);
}

#[test]
fn runtime_import_signatures_follow_the_wasm32_c_abi() {
    let sig = |imp: RtImport| runtime_import_signature(imp.entry()).to_string();
    // (Value, Usize) -> (Value): out-pointer first, Value as two i64.
    assert_eq!(sig(RtImport::AwaitSlow), "(i32, i64, i64, i32) -> ()");
    assert_eq!(sig(RtImport::StringLen), "(i64, i64) -> (i64)");
    // I8 result.
    assert_eq!(sig(RtImport::SafepointPoll), "(i32) -> (i32)");
    assert_eq!(sig(RtImport::YieldTask), "() -> ()");
    // (Ptr, Ptr, Ptr, I64, Value, Ptr) -> ()
    assert_eq!(
        sig(RtImport::AllocBoundMethod),
        "(i32, i32, i32, i64, i64, i64, i32) -> ()"
    );
    // Every entry lowers without panicking.
    for imp in RUNTIME_IMPORTS {
        let _ = runtime_import_signature(imp);
    }
}

fn fake_import(
    symbol: &'static str,
    params: &'static [AbiType],
    results: &'static [AbiType],
) -> RuntimeImport {
    RuntimeImport {
        id: RtImport::YieldTask,
        symbol,
        params,
        results,
        effects: RtEffects::NONE,
        availability: Availability::Always,
    }
}

#[test]
fn runtime_import_check_reports_missing_and_mismatched_entries() {
    let info = RuntimeModuleInfo::parse(&runtime()).unwrap();
    let table = [
        fake_import(
            "baml_rt_add",
            &[AbiType::I64, AbiType::I64],
            &[AbiType::I64],
        ),
        fake_import(
            "baml_rt_make_pair",
            &[AbiType::I64, AbiType::I64],
            &[AbiType::Value],
        ),
        fake_import("baml_rt_unary", &[AbiType::I64], &[AbiType::I64]),
        fake_import("baml_rt_missing", &[AbiType::Ptr], &[]),
        fake_import("BAML_WASM_WORKER", &[], &[]),
    ];
    let bad = check_runtime_imports(&info, &table);
    let symbols: Vec<_> = bad.iter().map(|m| m.symbol).collect();
    assert_eq!(
        symbols,
        ["baml_rt_unary", "baml_rt_missing", "BAML_WASM_WORKER"]
    );
    let report = format_import_mismatches(&bad);
    assert_eq!(
        report,
        "3 runtime import(s) do not match the runtime module (2 missing, 1 with a different type)\n  \
         baml_rt_missing: expected (i32) -> (), but the runtime module does not export it\n  \
         BAML_WASM_WORKER: expected () -> (), but the runtime module does not export it\n  \
         baml_rt_unary: expected (i64) -> (i64), but the runtime module exports (i32, i64) -> (i64)"
    );
    assert_eq!(
        format_import_mismatches(&check_runtime_imports(&info, &table[..2])),
        "all runtime imports match the runtime module"
    );
    // The real table against this fixture: everything is missing, and the
    // report has one line per entry.
    let all = check_runtime_imports(&info, RUNTIME_IMPORTS);
    assert_eq!(all.len(), RUNTIME_IMPORTS.len());
    assert_eq!(
        format_import_mismatches(&all).lines().count(),
        RUNTIME_IMPORTS.len() + 1
    );
}

#[test]
fn linked_program_runs_like_separately_instantiated_modules() {
    let rt = runtime();
    let info = RuntimeModuleInfo::parse(&rt).unwrap();
    let b = basic_program(&info);
    let linked = link(&rt, &b.bytes, &test_options()).unwrap();
    let steps = basic_steps(&b);
    let out = run(&[
        (Input::Merged(linked.bytes.clone()), steps.clone()),
        (Input::separate(&rt, &b.bytes, &b.module, info.bases), steps),
    ]);
    let check = expected_basic(&b);
    check(&out[0].results);
    check(&out[1].results);
    // Table: the runtime's slots, then the program's.
    assert_eq!(
        out[0].results[18],
        (info.table_size + u64::from(b.module.table_len)).to_string()
    );
    assert_eq!(out[0].results[..12], out[1].results[..12]);
    assert_eq!(
        linked.table_size,
        info.table_size + u64::from(b.module.table_len)
    );
    assert_eq!(
        linked.memory_pages,
        (u64::from(info.bases.data_base) + u64::from(b.module.data_len)).div_ceil(65536)
    );
}

#[test]
fn tree_shaking_removes_unused_runtime_code_and_imports() {
    let rt = runtime();
    let info = RuntimeModuleInfo::parse(&rt).unwrap();
    let b = basic_program(&info);
    let mut opts = test_options();
    opts.keep_names = true;
    let unshaken = link(
        &rt,
        &b.bytes,
        &LinkOptions {
            tree_shake: false,
            ..opts.clone()
        },
    )
    .unwrap();
    let shaken = link(&rt, &b.bytes, &opts).unwrap();
    let names = function_names(&shaken.bytes);
    let all_names = function_names(&unshaken.bytes);
    for unused in [
        "baml_rt_unused_log",
        "baml_rt_unused_sort",
        "baml_rt_unused_random",
        "baml_rt_unused_unary",
    ] {
        assert!(has_name(&all_names, unused), "{unused} before shaking");
        assert!(!has_name(&names, unused), "{unused} after shaking");
    }
    for used in [
        "baml_rt_add",
        "baml_rt_apply",
        "baml_rt_call_back",
        "op_mul",
        "k_double",
        "p_callback",
        "cb",
        "baml_wasm_register_program",
    ] {
        assert!(has_name(&names, used), "{used} must survive");
    }
    // Address-taken functions stay with the conservative table roots.
    assert!(has_name(&names, "k_unused_triple"));
    // Host imports used only by removed code are gone.
    assert_eq!(import_names(&rt).len(), 3);
    assert_eq!(import_names(&shaken.bytes), ["baml_host.now_ns"]);
    assert_eq!(
        shaken.stats.imports_removed,
        ["baml_host.write", "baml_host.random_fill"]
    );
    assert!(shaken.stats.functions_removed > 10, "{:?}", shaken.stats);
    assert_eq!(unshaken.stats.functions_removed, 0);
    assert!(shaken.stats.globals_removed >= 1, "unused OPS global");
    assert!(shaken.bytes.len() < unshaken.bytes.len());

    // Everything still runs, and the host sees only the import it needs.
    let steps = basic_steps(&b);
    let out = run(&[(Input::Merged(shaken.bytes), steps)]);
    expected_basic(&b)(&out[0].results);
    assert_eq!(out[0].imports, ["baml_host.now_ns"]);
}

#[test]
fn default_exports_keep_only_host_entry_points() {
    let rt = runtime();
    let info = RuntimeModuleInfo::parse(&rt).unwrap();
    let b = basic_program(&info);
    let linked = link(&rt, &b.bytes, &LinkOptions::default()).unwrap();
    let mut ex = export_names(&linked.bytes);
    ex.sort();
    assert_eq!(
        ex,
        [
            "BAML_PROGRAM",
            "__indirect_function_table",
            "baml_wasm_alloc",
            "baml_wasm_init",
            "baml_wasm_register_program",
            "baml_wasm_registered",
            "memory",
        ]
    );
    // Program functions are reachable only through the table now; the
    // callback and its descriptor still work through the runtime.
    let out = run(&[(
        Input::Merged(linked.bytes),
        vec![
            Step::Call("baml_wasm_init", vec![]),
            Step::Call(
                "baml_wasm_register_program",
                vec![Arg::Global("BAML_PROGRAM")],
            ),
        ],
    )]);
    assert_eq!(out[0].results, ["1000", "1"]);
    assert!(out[0].imports.is_empty(), "{:?}", out[0].imports);

    // A keep-list name that neither module exports is an error.
    let mut opts = LinkOptions::default();
    opts.exports.names.push("nope".into());
    assert_eq!(
        link(&rt, &b.bytes, &opts).unwrap_err(),
        LinkError::MissingExport("nope".into())
    );
    // Keeping the same name from both modules is an error.
    let mut p = Prog::new(&info);
    p.raw("baml_wasm_init", &[], &[ValType::I32], true, |_, _| {
        Terminator::Return(vec![Operand::I32(0)])
    });
    let dup = add_global_export(&p.finish().bytes, "BAML_PROGRAM", 0);
    assert_eq!(
        link(&rt, &dup, &LinkOptions::default()).unwrap_err(),
        LinkError::DuplicateExport("baml_wasm_init".into())
    );
}

#[test]
fn unresolved_and_mismatched_imports_are_all_reported() {
    use ValType::{F64, I32, I64};
    let rt = runtime();
    let info = RuntimeModuleInfo::parse(&rt).unwrap();
    let mut mb = ModuleBuilder::new(config(), info.bases);
    mb.import_function("env", "baml_rt_add", &[I64, I64], &[I64]);
    mb.import_function("env", "baml_rt_nope", &[I32], &[]);
    mb.import_function("env", "baml_rt_apply", &[I64, I64, I64], &[I64]);
    mb.import_function("env", "memory", &[], &[F64]);
    let m = mb.finish().unwrap();
    let err = link(&rt, &m.bytes, &test_options()).unwrap_err();
    let LinkError::Imports(list) = &err else {
        panic!("{err}")
    };
    let got: Vec<(&str, &ImportProblem)> =
        list.iter().map(|u| (u.name.as_str(), &u.problem)).collect();
    assert_eq!(
        got,
        [
            ("baml_rt_nope", &ImportProblem::NotExported),
            (
                "baml_rt_apply",
                &ImportProblem::TypeMismatch {
                    found: "func (i32, i64, i64) -> (i64)".into()
                }
            ),
            (
                "memory",
                &ImportProblem::WrongKind {
                    found: "memory".into()
                }
            ),
        ]
    );
    assert_eq!(
        err.to_string(),
        "3 program import(s) do not match the runtime module's exports:\n  \
         - `env.baml_rt_nope` func (i32) -> (): not exported by the runtime module\n  \
         - `env.baml_rt_apply` func (i64, i64, i64) -> (i64): the runtime module exports func (i32, i64, i64) -> (i64)\n  \
         - `env.memory` func () -> (f64): the runtime module exports a memory with this name"
    );

    // Global type mismatches: the worker imported as a mutable global.
    let bytes = mutable_worker_import();
    let err = link(&rt, &bytes, &test_options()).unwrap_err();
    assert_eq!(
        err.to_string(),
        "1 program import(s) do not match the runtime module's exports:\n  \
         - `env.BAML_WASM_WORKER` global (mut i32): the runtime module exports global i32"
    );
}

/// A minimal program that imports `BAML_WASM_WORKER` as a mutable global.
fn mutable_worker_import() -> Vec<u8> {
    use wasm_encoder::{EntityType, GlobalType, ImportSection, Module};
    let mut m = Module::new();
    let mut imports = ImportSection::new();
    imports.import(
        "env",
        "BAML_WASM_WORKER",
        EntityType::Global(GlobalType {
            val_type: ValType::I32,
            mutable: true,
            shared: false,
        }),
    );
    m.section(&imports);
    m.finish()
}

#[test]
fn layout_conflicts_are_rejected() {
    let rt = runtime();
    let info = RuntimeModuleInfo::parse(&rt).unwrap();
    // Data below the runtime's memory end.
    let mut p = Prog::with_bases(
        &info,
        ModuleBases {
            data_base: info.bases.data_base - 4096,
            ..info.bases
        },
    );
    p.mb.add_data(&[1, 2, 3], 1);
    let m = p.finish();
    let err = link(&rt, &m.bytes, &test_options()).unwrap_err();
    assert!(
        matches!(&err, LinkError::Layout(s) if s.contains("overlaps the runtime module's memory")),
        "{err}"
    );
    // Table slots inside the runtime's table.
    let mut p = Prog::with_bases(
        &info,
        ModuleBases {
            table_base: info.bases.table_base - 1,
            ..info.bases
        },
    );
    let f = p.raw("f", &[], &[], false, |_, _| Terminator::Return(vec![]));
    p.mb.table_index(f);
    let m = p.finish();
    let err = link(&rt, &m.bytes, &test_options()).unwrap_err();
    assert!(
        matches!(&err, LinkError::Layout(s) if s.contains("overlaps the runtime module's table")),
        "{err}"
    );
}

#[test]
fn names_are_kept_or_stripped() {
    let rt = runtime();
    let info = RuntimeModuleInfo::parse(&rt).unwrap();
    let b = basic_program(&info);
    let stripped = link(&rt, &b.bytes, &test_options()).unwrap();
    assert!(custom_section_names(&stripped.bytes).is_empty());

    let mut opts = test_options();
    opts.keep_names = true;
    opts.keep_custom_sections = true;
    let kept = link(&rt, &b.bytes, &opts).unwrap();
    assert_eq!(
        custom_section_names(&kept.bytes),
        ["name", "producers", "target_features"]
    );
    // Names follow the new indices: the name of each exported function is
    // the export's own name.
    let mut func_name = std::collections::BTreeMap::<u32, String>::new();
    let mut exports = Vec::new();
    for p in Parser::new(0).parse_all(&kept.bytes) {
        match p.unwrap() {
            Payload::CustomSection(c) => {
                if let KnownCustom::Name(r) = c.as_known() {
                    for n in r {
                        if let Name::Function(m) = n.unwrap() {
                            for f in m {
                                let f = f.unwrap();
                                func_name.insert(f.index, f.name.to_string());
                            }
                        }
                    }
                }
            }
            Payload::ExportSection(r) => {
                for e in r {
                    let e = e.unwrap();
                    if e.kind == wasmparser::ExternalKind::Func {
                        exports.push((e.name.to_string(), e.index));
                    }
                }
            }
            _ => {}
        }
    }
    assert!(exports.len() > 10);
    for (name, idx) in &exports {
        assert_eq!(func_name.get(idx), Some(name), "export {name} at {idx}");
    }
    // Same behaviour with and without names.
    let steps = basic_steps(&b);
    let out = run(&[
        (Input::Merged(stripped.bytes), steps.clone()),
        (Input::Merged(kept.bytes), steps),
    ]);
    assert_eq!(out[0], out[1]);
}

#[test]
fn linking_is_deterministic() {
    let rt = runtime();
    let info = RuntimeModuleInfo::parse(&rt).unwrap();
    let b = basic_program(&info);
    for opts in [
        test_options(),
        LinkOptions {
            keep_names: true,
            keep_custom_sections: true,
            ..test_options()
        },
    ] {
        let a = link(&rt, &b.bytes, &opts).unwrap();
        let c = link(&rt, &b.bytes, &opts).unwrap();
        assert_eq!(a.bytes, c.bytes);
        assert_eq!(a.stats, c.stats);
    }
    let rr = runtime_relocs();
    let opts = LinkOptions {
        table_roots: TableRoots::Relocations,
        ..test_options()
    };
    assert_eq!(
        link(&rr, &b.bytes, &opts).unwrap().bytes,
        link(&rr, &b.bytes, &opts).unwrap().bytes
    );
}

#[test]
fn relocation_table_roots_clear_unreferenced_slots_only() {
    let rr = runtime_relocs();
    let info = RuntimeModuleInfo::parse(&rr).unwrap();
    let b = basic_program(&info);
    let mut opts = test_options();
    opts.keep_names = true;
    opts.exports.names.push("UNUSED_OPS".into());
    let conservative = link(&rr, &b.bytes, &opts).unwrap();
    opts.table_roots = TableRoots::Relocations;
    let refined = link(&rr, &b.bytes, &opts).unwrap();
    assert!(refined.stats.used_relocations);
    assert!(!conservative.stats.used_relocations);
    assert_eq!(conservative.stats.table_slots_cleared, 0);
    assert!(
        refined.stats.table_slots_cleared >= 2,
        "{:?}",
        refined.stats
    );
    let names = function_names(&refined.bytes);
    // Taken only by `pick_unused`, which only a removed export calls.
    assert!(!has_name(&names, "k_unused_triple"));
    assert!(!has_name(&names, "k_unused_square"));
    assert!(has_name(
        &function_names(&conservative.bytes),
        "k_unused_triple"
    ));
    // Taken in code of a reachable function.
    assert!(has_name(&names, "k_double"));
    assert!(has_name(&names, "k_negate"));
    // Referenced only through static data (`OPS`), called indirectly.
    for op in ["op_add", "op_sub", "op_mul", "op_xor_rot"] {
        assert!(has_name(&names, op), "{op} is referenced from data");
    }
    assert!(refined.bytes.len() < conservative.bytes.len());
    // Without relocation sections the option falls back to all slots.
    let plain = link(&runtime(), &b.bytes, &opts).unwrap();
    assert!(!plain.stats.used_relocations);
    assert!(has_name(&function_names(&plain.bytes), "k_unused_triple"));

    // Every data-referenced operation still runs through its table slot, and
    // the table keeps its size (cleared slots are null, not removed).
    // Referenced only from static data that only removed code reads.
    assert!(has_name(&names, "op_only_in_data"));
    assert!(!has_name(&names, "baml_rt_unused_apply"));

    let mut steps = basic_steps(&b);
    for k in 0..4 {
        steps.push(Step::Call(
            "p_apply",
            vec![Arg::I32(k), Arg::I64(9), Arg::I64(4)],
        ));
    }
    steps.push(Step::CallSlot("UNUSED_OPS", vec![Arg::I64(5), Arg::I64(3)]));
    let out = run(&[
        (Input::Merged(refined.bytes), steps.clone()),
        (Input::Merged(conservative.bytes), steps),
    ]);
    expected_basic(&b)(&out[0].results);
    assert_eq!(out[0].results, out[1].results);
    let n = out[0].results.len();
    assert_eq!(
        out[0].results[n - 5..],
        [
            "13",
            "5",
            "36",
            ((9i64 ^ 4).rotate_left(7)).to_string().as_str(),
            "5003"
        ]
    );
}

// ---------------------------------------------------------------- property test

/// xorshift64*.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn small(&mut self) -> i64 {
        self.below(2001) as i64 - 1000
    }
}

/// Generates a random program: `n` exported functions `p_f<i>(i64, i64) ->
/// i64` of straight-line code over runtime calls, program data, the worker,
/// callbacks through the table, and calls to earlier functions, some ending
/// in tail calls.
fn random_program(info: &RuntimeModuleInfo, seed: u64) -> (EncodedModule, Vec<u8>, Vec<Step>) {
    use ValType::{I32, I64};
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut p = Prog::new(info);
    let n_items = 1 + rng.below(4) as usize;
    let items: Vec<u32> = (0..n_items)
        .map(|_| {
            let v = rng.next();
            p.mb.add_data(&v.to_le_bytes(), 8)
        })
        .collect();
    let n_words = 1 + rng.below(8) as u32;
    let mut words = Vec::new();
    for _ in 0..n_words {
        words.extend_from_slice(&(rng.next() as u32).to_le_bytes());
    }
    let words_addr = p.mb.add_data(&words, 4);
    let out_addr = p.mb.add_data(&[0; 16], 8);

    // Callbacks the runtime calls through the table.
    let n_cb = 1 + rng.below(3) as usize;
    let mut cbs = Vec::new();
    for j in 0..n_cb {
        let (m, c, use_rt) = (rng.small(), rng.small(), rng.below(2) == 0);
        cbs.push(
            p.raw(&format!("cb{j}"), &[I32, I64], &[I64], false, |p, f| {
                let (wk, x) = (f.param(0)[0], f.param(1)[0]);
                push(
                    f,
                    [
                        Inst::local_get(x),
                        Inst::i64_const(m),
                        w(I::I64Mul),
                        Inst::local_get(wk),
                        w(I::I64Load(mem64(WORKER_COUNTER))),
                        w(I::I64Xor),
                        Inst::local_set(x),
                    ],
                );
                if use_rt {
                    Terminator::TailCall {
                        callee: Callee::Direct(p.rt("baml_rt_add")),
                        args: vec![Operand::Local(x), Operand::I64(c)],
                    }
                } else {
                    Terminator::Return(vec![Operand::Local(x)])
                }
            }),
        );
    }

    let n_funcs = 1 + rng.below(5) as usize;
    let mut funcs: Vec<FuncId> = Vec::new();
    for i in 0..n_funcs {
        let n_stmts = 1 + rng.below(8) as usize;
        let choices: Vec<u64> = (0..n_stmts * 4 + 4).map(|_| rng.next()).collect();
        let earlier = funcs.clone();
        let cbs = cbs.clone();
        let items = items.clone();
        let id = p.raw(&format!("p_f{i}"), &[I64, I64], &[I64], true, |p, f| {
            let mut vals = vec![f.param(0)[0], f.param(1)[0]];
            let mut ch = choices.into_iter();
            let mut pick = |n: u64| ch.next().unwrap() % n;
            for _ in 0..n_stmts {
                let a = vals[pick(vals.len() as u64) as usize];
                let b = vals[pick(vals.len() as u64) as usize];
                let dst = f.new_local(I64, baml_wasm::LocalClass::Scalar);
                let mut code: Vec<Inst> = Vec::new();
                match pick(13) {
                    0 => code.extend([Inst::local_get(a), Inst::local_get(b), w(I::I64Add)]),
                    1 => code.extend([Inst::local_get(a), Inst::local_get(b), w(I::I64Mul)]),
                    2 => code.extend([Inst::local_get(a), Inst::local_get(b), w(I::I64Xor)]),
                    3 => code.extend([
                        Inst::local_get(a),
                        Inst::local_get(b),
                        Inst::Call(p.rt("baml_rt_add")),
                    ]),
                    4 => code.extend([
                        Inst::i32_const(pick(8) as i32),
                        Inst::local_get(a),
                        Inst::local_get(b),
                        Inst::Call(p.rt("baml_rt_apply")),
                    ]),
                    5 => code.extend([
                        Inst::i32_const(pick(4) as i32),
                        Inst::local_get(a),
                        Inst::Call(p.rt("baml_rt_unary")),
                    ]),
                    6 => code.extend([
                        Inst::i32_const(items[pick(items.len() as u64) as usize] as i32),
                        Inst::Call(p.rt("baml_rt_read_u64")),
                        Inst::local_get(a),
                        w(I::I64Add),
                    ]),
                    7 => code.extend([
                        Inst::i32_const(words_addr as i32),
                        Inst::i32_const(1 + pick(u64::from(n_words)) as i32),
                        Inst::Call(p.rt("baml_rt_weighted_sum")),
                    ]),
                    8 => code.extend([
                        Inst::WorkerAddr,
                        Inst::FuncTableIndex(cbs[pick(cbs.len() as u64) as usize]),
                        Inst::local_get(a),
                        Inst::Call(p.rt("baml_rt_call_back")),
                    ]),
                    9 => code.extend([
                        Inst::WorkerAddr,
                        Inst::Call(p.rt("baml_rt_worker_bump")),
                        Inst::WorkerAddr,
                        w(I::I64Load(mem64(WORKER_LAST))),
                        w(I::I64Add),
                    ]),
                    10 if !earlier.is_empty() => code.extend([
                        Inst::local_get(a),
                        Inst::local_get(b),
                        Inst::Call(earlier[pick(earlier.len() as u64) as usize]),
                    ]),
                    11 => code.extend([
                        Inst::i32_const(out_addr as i32),
                        Inst::local_get(a),
                        Inst::local_get(b),
                        Inst::Call(p.rt("baml_rt_make_pair")),
                        Inst::i32_const(out_addr as i32),
                        w(I::I64Load(mem64(0))),
                        Inst::i32_const(out_addr as i32),
                        w(I::I64Load(mem64(8))),
                        w(I::I64Sub),
                    ]),
                    12 => code.extend([
                        Inst::Call(p.rt("baml_rt_now")),
                        Inst::local_get(a),
                        w(I::I64Sub),
                    ]),
                    _ => code.extend([Inst::i64_const(pick(1000) as i64)]),
                }
                code.push(Inst::local_set(dst));
                push(f, code);
                vals.push(dst);
            }
            let last = *vals.last().unwrap();
            let other = vals[pick(vals.len() as u64) as usize];
            match pick(4) {
                0 => Terminator::TailCall {
                    callee: Callee::Direct(p.rt("baml_rt_add")),
                    args: vec![Operand::Local(last), Operand::Local(other)],
                },
                1 if !earlier.is_empty() => Terminator::TailCall {
                    callee: Callee::Direct(earlier[pick(earlier.len() as u64) as usize]),
                    args: vec![Operand::Local(other), Operand::Local(last)],
                },
                _ => Terminator::Return(vec![Operand::Local(last)]),
            }
        });
        funcs.push(id);
    }
    let module = p.finish();
    let bytes = add_global_export(&module.bytes, "BAML_PROGRAM", items[0] as i32);
    let mut steps = Vec::new();
    for i in 0..n_funcs {
        for _ in 0..2 {
            steps.push(Step::CallOwned(
                format!("p_f{i}"),
                vec![Arg::I64(rng.small()), Arg::I64(rng.small())],
            ));
        }
    }
    steps.push(Step::Global("BAML_PROGRAM"));
    (module, bytes, steps)
}

#[test]
fn random_programs_match_separate_instantiation() {
    let rt = runtime();
    let rr = runtime_relocs();
    let info = RuntimeModuleInfo::parse(&rt).unwrap();
    let mut cases = Vec::new();
    let mut linked: Vec<LinkedModule> = Vec::new();
    for seed in 0..80u64 {
        let (module, bytes, steps) = random_program(&info, seed);
        let use_relocs = seed % 2 == 1;
        let opts = LinkOptions {
            tree_shake: seed % 5 != 0,
            keep_names: seed % 3 == 0,
            keep_custom_sections: seed % 7 == 0,
            table_roots: if use_relocs {
                TableRoots::Relocations
            } else {
                TableRoots::AllSlots
            },
            exports: ExportFilter {
                prefixes: vec!["baml_wasm_".into(), "p_".into()],
                ..ExportFilter::default()
            },
        };
        let base = if use_relocs { &rr } else { &rt };
        let l = link(base, &bytes, &opts).unwrap_or_else(|e| panic!("seed {seed}: {e}"));
        assert_eq!(
            link(base, &bytes, &opts).unwrap().bytes,
            l.bytes,
            "seed {seed}: not deterministic"
        );
        cases.push((Input::Merged(l.bytes.clone()), steps.clone()));
        cases.push((Input::separate(base, &bytes, &module, info.bases), steps));
        linked.push(l);
    }
    let out = run(&cases);
    for (seed, pair) in out.chunks(2).enumerate() {
        assert_eq!(
            pair[0].results, pair[1].results,
            "seed {seed}: merged and separate results differ"
        );
        assert!(
            !pair[0]
                .results
                .iter()
                .any(|r| r.starts_with("trap") || r.starts_with("error")),
            "seed {seed}: {:?}",
            pair[0].results
        );
    }
    assert!(linked.iter().any(|l| l.stats.table_slots_cleared > 0));
}

#[test]
fn stale_relocation_sections_are_rejected() {
    use wasm_encoder::reencode::{Reencode, RoundtripReencoder};
    // Re-encoding shrinks the padded LEBs in the code, so the relocation
    // offsets (copied verbatim as custom sections) no longer match.
    let rr = runtime_relocs();
    let mut module = wasm_encoder::Module::new();
    RoundtripReencoder
        .parse_core_module(&mut module, Parser::new(0), &rr)
        .unwrap();
    let stale = module.finish();
    assert!(custom_section_names(&stale).contains(&"reloc.CODE".to_string()));
    assert_ne!(stale.len(), rr.len());
    let info = RuntimeModuleInfo::parse(&stale).unwrap();
    let b = basic_program(&info);
    let opts = LinkOptions {
        table_roots: TableRoots::Relocations,
        ..test_options()
    };
    let err = link(&stale, &b.bytes, &opts).unwrap_err();
    assert!(
        matches!(
            &err,
            LinkError::InvalidInput {
                which: baml_wasm::link::Which::Runtime,
                ..
            }
        ),
        "{err}"
    );
    // The conservative mode does not read the relocations.
    link(&stale, &b.bytes, &test_options()).unwrap();
}
