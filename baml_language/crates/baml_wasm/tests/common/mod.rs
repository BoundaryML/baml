//! Shared harness: the mock runtime's imports, IR helpers, and a runner that
//! executes encoded modules in Node against `tests/mock_runtime.mjs`.

#![allow(dead_code, unreachable_pub)]

pub mod randprog;

use std::{path::PathBuf, process::Command};

use baml_wasm::{
    BlockId, Callee, Effects, EncodedModule, FuncId, Function, ModuleBases, ModuleBuilder, Operand,
    OverflowAction, ResumeDelivery, RuntimeConfig, SafepointCall, Terminator, WorkerLayout,
    validate_module,
};
use wasm_encoder::ValType;

/// Worker layout the mock runtime is told about through the manifest.
pub const LAYOUT: WorkerLayout = WorkerLayout {
    stack_limit: 0,
    top_fp: 8,
    status: 16,
    resume_value: 32,
};

pub const STACK_LO: u32 = 65536;
pub const STACK_HI: u32 = STACK_LO + 256 * 1024;

/// The mock-runtime configuration. The engine stack charge is off, so frame
/// sizes are the frame layout alone; `engine_stack_charge_is_added_to_frames`
/// in `protocol.rs` covers the charge.
pub fn config() -> RuntimeConfig {
    RuntimeConfig {
        engine_stack_charge: false,
        ..RuntimeConfig::new(LAYOUT)
    }
}

pub fn bases() -> ModuleBases {
    ModuleBases {
        data_base: 4096,
        table_base: 1,
        site_base: 1,
    }
}

pub fn builder() -> ModuleBuilder {
    ModuleBuilder::new(config(), bases())
}

/// The mock runtime's imports (module `mock`).
#[derive(Clone, Copy, Debug)]
pub struct Mock {
    /// `(i64) -> i32`: allocate a box holding the int. Collects.
    pub alloc: FuncId,
    /// `(i32) -> i64`: read a box. Not a safepoint; traps on a stale pointer.
    pub get: FuncId,
    /// `(i64, i64) -> i64`: the int a test Value holds. Not a safepoint.
    pub unbox: FuncId,
    /// `()`: force a collection.
    pub gc: FuncId,
    /// `(i64)`: record a trace entry. Not a safepoint.
    pub trace: FuncId,
    /// `(i64) -> i64`: suspend; resumes with `v * 3 + 1` (inline int).
    pub suspend_int: FuncId,
    /// `(i64) -> (i64, i64)`: suspend; resumes with `v * 3 + 1` as a Value,
    /// boxed when odd.
    pub suspend_val: FuncId,
    /// `(i64) -> i64`: returns `v * 3 + 1` at once if `v % 3 == 0`
    /// (unsigned), else suspends like `suspend_int`.
    pub maybe_suspend: FuncId,
    /// `(i64, i32)`: writes `(0, v * 3 + 1)` to the out-pointer at once if
    /// `v % 3 == 0`, else suspends and resumes with that value.
    pub suspend_out: FuncId,
    /// `(i64) -> f64`: always suspends; resumes with payload `v * 3 + 1`.
    pub suspend_f64: FuncId,
    /// `(i64) -> i32`: always suspends; resumes with payload `v * 3 + 1`.
    pub suspend_i32: FuncId,
    /// `(i64) -> i64`: suspend; resumes with exception `v`.
    pub suspend_throw: FuncId,
    /// `(i64)`: raise exception `v`.
    pub throw_: FuncId,
    /// `(i64)`: raise exception `v` if `v % 5 == 0` (unsigned).
    pub throw_if: FuncId,
    /// `() -> i64`: clear the pending exception and return its code.
    pub catch_: FuncId,
    /// `()`: raise the stack-overflow exception (code -999).
    pub stack_overflow: FuncId,
}

impl Mock {
    pub fn declare(mb: &mut ModuleBuilder) -> Mock {
        use ValType::{I32, I64};
        Mock {
            alloc: mb.import_function("mock", "alloc", &[I64], &[I32]),
            get: mb.import_function("mock", "get", &[I32], &[I64]),
            unbox: mb.import_function("mock", "unbox", &[I64, I64], &[I64]),
            gc: mb.import_function("mock", "gc", &[], &[]),
            trace: mb.import_function("mock", "trace", &[I64], &[]),
            suspend_int: mb.import_function("mock", "suspend_int", &[I64], &[I64]),
            suspend_val: mb.import_function("mock", "suspend_val", &[I64], &[I64, I64]),
            maybe_suspend: mb.import_function("mock", "maybe_suspend", &[I64], &[I64]),
            suspend_out: mb.import_function("mock", "suspend_out", &[I64, I32], &[]),
            suspend_f64: mb.import_function("mock", "suspend_f64", &[I64], &[ValType::F64]),
            suspend_i32: mb.import_function("mock", "suspend_i32", &[I64], &[I32]),
            suspend_throw: mb.import_function("mock", "suspend_throw", &[I64], &[I64]),
            throw_: mb.import_function("mock", "throw_", &[I64], &[]),
            throw_if: mb.import_function("mock", "throw_if", &[I64], &[]),
            catch_: mb.import_function("mock", "catch_", &[], &[I64]),
            stack_overflow: mb.import_function("mock", "stack_overflow", &[], &[]),
        }
    }

    pub fn overflow(&self) -> OverflowAction {
        OverflowAction::CallAndReturn(self.stack_overflow)
    }
}

pub const ALLOC: Effects = Effects {
    may_collect: true,
    may_throw: false,
    may_suspend: false,
};
pub const SUSPEND: Effects = Effects {
    may_collect: true,
    may_throw: false,
    may_suspend: true,
};
pub const SUSPEND_THROW: Effects = Effects {
    may_collect: true,
    may_throw: true,
    may_suspend: true,
};
pub const THROW: Effects = Effects {
    may_collect: false,
    may_throw: true,
    may_suspend: false,
};

/// A safepoint terminator.
pub fn sp(
    callee: FuncId,
    args: Vec<Operand>,
    results: Vec<baml_wasm::LocalId>,
    effects: Effects,
    resume: ResumeDelivery,
    next: BlockId,
    on_exception: Option<BlockId>,
) -> Terminator {
    Terminator::Safepoint(Box::new(SafepointCall {
        callee: Callee::Direct(callee),
        args,
        results,
        effects,
        resume,
        next,
        on_exception,
    }))
}

/// A call to a BAML function `(fp, i64) -> i64` with all effects; the result
/// goes to `dst`.
pub fn call_baml(
    callee: FuncId,
    args: Vec<Operand>,
    dst: baml_wasm::LocalId,
    next: BlockId,
    on_exception: BlockId,
) -> Terminator {
    let mut a = vec![Operand::FrameAddr(0)];
    a.extend(args);
    sp(
        callee,
        a,
        vec![dst],
        Effects::ALL,
        ResumeDelivery::I64(dst),
        next,
        Some(on_exception),
    )
}

/// Adds a block that returns zeros of the function's results (propagates
/// a pending exception).
pub fn propagate_block(f: &mut Function) -> BlockId {
    let b = f.new_block();
    let zeros = f
        .results()
        .iter()
        .map(|t| match t {
            ValType::I32 => Operand::I32(0),
            ValType::F64 => Operand::F64(0.0),
            _ => Operand::I64(0),
        })
        .collect();
    f.terminate(b, Terminator::Return(zeros));
    b
}

#[derive(Clone, Debug)]
pub enum Arg {
    I32(i32),
    I64(i64),
    F64(f64),
}

#[derive(Clone, Copy, Debug)]
pub enum ResultKind {
    None,
    I32,
    I64,
    F64,
    Value,
}

#[derive(Clone, Debug)]
pub struct CallSpec {
    pub export: String,
    pub args: Vec<Arg>,
    pub result: ResultKind,
    pub stack_limit: Option<u32>,
    /// Call the export without the `fp` argument (a raw-ABI function).
    pub raw: bool,
}

impl CallSpec {
    pub fn i64(export: &str, args: &[i64]) -> CallSpec {
        CallSpec {
            export: export.to_string(),
            args: args.iter().map(|&a| Arg::I64(a)).collect(),
            result: ResultKind::I64,
            stack_limit: None,
            raw: false,
        }
    }
}

pub struct Case {
    pub module: EncodedModule,
    pub gc_stress: bool,
    pub calls: Vec<CallSpec>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub mode: String,
    pub results: Vec<String>,
    pub exception: Option<String>,
    pub trace: Vec<String>,
    pub gcs: u64,
    pub moved: u64,
    pub suspends: u64,
    pub resumes: u64,
}

fn node_available() {
    match Command::new("node").arg("--version").output() {
        Ok(o) if o.status.success() => {}
        _ => panic!(
            "baml_wasm tests need `node` (version 22 or later) on PATH to run generated modules"
        ),
    }
}

/// Validates every module, runs the cases in one Node process, and returns
/// each call's outcome (or the error text).
pub fn run_cases(cases: &[Case]) -> Vec<Vec<Result<Outcome, String>>> {
    node_available();
    let dir = tempfile::tempdir().expect("temp dir");
    let mut jcases = Vec::new();
    for (i, c) in cases.iter().enumerate() {
        if let Err(e) = validate_module(&c.module.bytes) {
            let p = dir.path().join(format!("invalid{i}.wasm"));
            std::fs::write(&p, &c.module.bytes).unwrap();
            let keep = dir.keep();
            panic!(
                "case {i}: {e}; module kept at {}",
                keep.join(format!("invalid{i}.wasm")).display()
            );
        }
        let path = dir.path().join(format!("m{i}.wasm"));
        std::fs::write(&path, &c.module.bytes).expect("write wasm");
        let calls: Vec<serde_json::Value> = c
            .calls
            .iter()
            .map(|call| {
                let args: Vec<serde_json::Value> = call
                    .args
                    .iter()
                    .map(|a| match a {
                        Arg::I32(v) => serde_json::json!(["i32", v.to_string()]),
                        Arg::I64(v) => serde_json::json!(["i64", v.to_string()]),
                        Arg::F64(v) => serde_json::json!(["f64", v.to_string()]),
                    })
                    .collect();
                let result = match call.result {
                    ResultKind::None => "none",
                    ResultKind::I32 => "i32",
                    ResultKind::I64 => "i64",
                    ResultKind::F64 => "f64",
                    ResultKind::Value => "value",
                };
                let mut o = serde_json::json!({
                    "export": call.export, "args": args, "result": result,
                });
                if call.raw {
                    o["raw"] = serde_json::json!(true);
                }
                if let Some(l) = call.stack_limit {
                    o["stack_limit"] = serde_json::json!(l);
                }
                o
            })
            .collect();
        jcases.push(serde_json::json!({
            "wasm": path.to_str().unwrap(),
            "site_table_addr": c.module.site_table_addr,
            "site_base": bases().site_base,
            "table_size": bases().table_base + c.module.table_len,
            "gc_stress": c.gc_stress,
            "calls": calls,
        }));
    }
    let manifest = serde_json::json!({
        "layout": {
            "stack_limit": LAYOUT.stack_limit,
            "top_fp": LAYOUT.top_fp,
            "status": LAYOUT.status,
            "resume_value": LAYOUT.resume_value,
        },
        "cases": jcases,
    });
    let mpath = dir.path().join("manifest.json");
    std::fs::write(&mpath, manifest.to_string()).expect("write manifest");
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/run_cases.mjs");
    let out = run_node_with_timeout(&script, &mpath, std::time::Duration::from_secs(120));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("node output is JSON");
    v["outcomes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|calls| {
            calls
                .as_array()
                .unwrap()
                .iter()
                .map(|o| {
                    if let Some(e) = o.get("error") {
                        return Err(e.as_str().unwrap_or("?").to_string());
                    }
                    let strs = |k: &str| -> Vec<String> {
                        o[k].as_array()
                            .unwrap()
                            .iter()
                            .map(|x| x.as_str().unwrap().to_string())
                            .collect()
                    };
                    let stat = |k: &str| o["stats"][k].as_u64().unwrap_or(0);
                    Ok(Outcome {
                        mode: o["mode"].as_str().unwrap().to_string(),
                        results: strs("results"),
                        exception: o["exception"].as_str().map(str::to_string),
                        trace: strs("trace"),
                        gcs: stat("gcs"),
                        moved: stat("moved"),
                        suspends: stat("suspends"),
                        resumes: stat("resumes"),
                    })
                })
                .collect()
        })
        .collect()
}

fn run_node_with_timeout(
    script: &std::path::Path,
    manifest: &std::path::Path,
    limit: std::time::Duration,
) -> std::process::Output {
    use std::{io::Read, process::Stdio};
    let mut child = Command::new("node")
        .arg("--stack-size=2000")
        .arg(script)
        .arg(manifest)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn node");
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
    let start = std::time::Instant::now();
    let status = loop {
        if let Some(st) = child.try_wait().expect("wait for node") {
            break st;
        }
        if start.elapsed() > limit {
            child.kill().ok();
            child.wait().ok();
            panic!("node did not finish within {limit:?} (a generated loop may not terminate)");
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    let out = std::process::Output {
        status,
        stdout: t1.join().unwrap(),
        stderr: t2.join().unwrap(),
    };
    assert!(
        out.status.success(),
        "node failed: {}\n{}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    out
}

/// Runs one module's calls and returns the outcomes, panicking on errors.
pub fn run_one(module: EncodedModule, gc_stress: bool, calls: Vec<CallSpec>) -> Vec<Outcome> {
    let res = run_cases(&[Case {
        module,
        gc_stress,
        calls,
    }]);
    res.into_iter()
        .next()
        .unwrap()
        .into_iter()
        .enumerate()
        .map(|(i, r)| r.unwrap_or_else(|e| panic!("call {i} failed: {e}")))
        .collect()
}

/// A cursor over a [`Function`] for writing test IR compactly.
pub struct Fb {
    pub f: Function,
    pub cur: BlockId,
}

impl Fb {
    pub fn new(f: Function) -> Fb {
        let cur = f.entry();
        Fb { f, cur }
    }

    pub fn i(&mut self, inst: impl Into<baml_wasm::Inst>) -> &mut Self {
        let c = self.cur;
        self.f.push(c, inst.into());
        self
    }

    pub fn get(&mut self, l: baml_wasm::LocalId) -> &mut Self {
        self.i(baml_wasm::Inst::local_get(l))
    }

    pub fn set(&mut self, l: baml_wasm::LocalId) -> &mut Self {
        self.i(baml_wasm::Inst::local_set(l))
    }

    pub fn i64c(&mut self, v: i64) -> &mut Self {
        self.i(baml_wasm::Inst::i64_const(v))
    }

    pub fn i32c(&mut self, v: i32) -> &mut Self {
        self.i(baml_wasm::Inst::i32_const(v))
    }

    /// A non-safepoint call.
    pub fn call(&mut self, f: FuncId) -> &mut Self {
        self.i(baml_wasm::Inst::Call(f))
    }

    pub fn block(&mut self) -> BlockId {
        self.f.new_block()
    }

    pub fn at(&mut self, b: BlockId) -> &mut Self {
        self.cur = b;
        self
    }

    pub fn term(&mut self, t: Terminator) {
        let c = self.cur;
        self.f.terminate(c, t);
    }

    pub fn goto(&mut self, b: BlockId) {
        self.term(Terminator::Goto(b));
    }

    /// Ends the current block with a safepoint and continues in a new block.
    pub fn safepoint(
        &mut self,
        callee: FuncId,
        args: Vec<Operand>,
        results: Vec<baml_wasm::LocalId>,
        effects: Effects,
        resume: ResumeDelivery,
        on_exception: Option<BlockId>,
    ) -> &mut Self {
        let next = self.block();
        self.term(sp(
            callee,
            args,
            results,
            effects,
            resume,
            next,
            on_exception,
        ));
        self.cur = next;
        self
    }

    /// `dst = callee(fp, args...)` for a BAML callee returning i64.
    pub fn call_baml(
        &mut self,
        callee: FuncId,
        args: Vec<Operand>,
        dst: baml_wasm::LocalId,
        on_exception: BlockId,
    ) -> &mut Self {
        let next = self.block();
        self.term(call_baml(callee, args, dst, next, on_exception));
        self.cur = next;
        self
    }

    /// `dst = alloc(v)` where `v` is an operand.
    pub fn alloc(&mut self, mock: &Mock, v: Operand, dst: baml_wasm::LocalId) -> &mut Self {
        self.safepoint(
            mock.alloc,
            vec![v],
            vec![dst],
            ALLOC,
            ResumeDelivery::None,
            None,
        )
    }

    pub fn finish(self) -> Function {
        self.f
    }
}
