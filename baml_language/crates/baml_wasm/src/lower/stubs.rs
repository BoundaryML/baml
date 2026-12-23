//! Frameless stubs: trampolines, class hook adapters, cleanup adapters, and
//! the program init function with its trampoline.
//!
//! A trampoline has the `TrampolineFn` type `(worker, args, argc, out,
//! type_args, ntypeargs)`. It takes the callee's `fp` from `worker.top_fp`,
//! unpacks the arguments as the native trampolines do, calls the internal
//! function, and checks the status word. When the status word is nonzero it
//! returns without storing a result: on suspension the runtime owns the
//! continuation, and on an exception the runtime reads the worker.
//! Otherwise it reboxes the result, stores it to `out` when `out` is not
//! null, and restores `worker.top_fp`.

use baml_bcu::{FuncId as MirFuncId, LocalTypeDecl, TypeDefId};
use baml_native_plan::{
    reach::{CallValAbi, CompiledFuncId, HookKind, RustCallAbi, ScalarAbi, TypeKey},
    static_meta::instance_value_header,
    symbol_names::{class_hook_symbol, trampoline_symbol},
};
use bex2_abi::{
    CLOSURE_CAPTURES_OFFSET, INSTANCE_SLOTS_OFFSET, INSTANCE_TYPE_ARGS_OFFSET,
    OS_WORKER_STATUS_OFFSET, OS_WORKER_TOP_FP_OFFSET, PANIC_BIT, RUST_INSTANCE_SLOTS_OFFSET,
    RUST_INSTANCE_TYPE_ARGS_OFFSET, TAG_OBJ_TYPE, VALUE_SIZE, WORD_SIZE,
};
use bex2_heap_types::{TAG_TRUNC_CLASS, TruncatedTypeTag};
use rustc_hash::FxHashMap;
use wasm_encoder::{Instruction as I, ValType};

use super::{
    CompileError, ModCx, UnsupportedMir,
    func::{abi_param, abi_results, mem},
    u32_of,
};
use crate::ir::{
    BlockId, Callee, Effects, FuncId, Function, Inst, LocalClass, LocalId, Operand, OverflowAction,
    ResultBox, ResumeDelivery, SafepointCall, Terminator,
};

pub(crate) const TRAMPOLINE_PARAMS: [ValType; 6] = [ValType::I32; 6];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HookSelfKind {
    None,
    BamlInstance,
    RustInstance,
}

pub(crate) struct HookStub {
    pub(crate) class: TypeDefId,
    pub(crate) kind: HookKind,
    pub(crate) target: CompiledFuncId,
    pub(crate) func: FuncId,
    self_kind: HookSelfKind,
    min_arity: usize,
    is_panic: bool,
    inst_hdr: u64,
}

pub(crate) struct Bep092Stub {
    pub(crate) fid: MirFuncId,
    pub(crate) import: FuncId,
}

/// Declared stubs.
pub(crate) struct Stubs {
    pub(crate) trampolines: FxHashMap<CompiledFuncId, FuncId>,
    pub(crate) class_hooks: Vec<HookStub>,
    pub(crate) bep092: Vec<Bep092Stub>,
    /// The program init function (BAML ABI) and its trampoline.
    pub(crate) init: Option<FuncId>,
    pub(crate) init_trampoline: Option<FuncId>,
}

fn bep092_type(k: ScalarAbi) -> ValType {
    match k {
        ScalarAbi::Int => ValType::I64,
        ScalarAbi::Float => ValType::F64,
        ScalarAbi::Bool => ValType::I32,
    }
}

/// The wasm signature of a BEP-092 Rust function import.
pub(crate) fn bep092_signature(abi: &RustCallAbi) -> (Vec<ValType>, Vec<ValType>) {
    match abi {
        RustCallAbi::BareScalar {
            params,
            ret,
            catch_unwind,
        } => {
            let mut p = Vec::with_capacity(usize::from(*catch_unwind) + params.len());
            if *catch_unwind {
                p.push(ValType::I32);
            }
            p.extend(params.iter().map(|&k| bep092_type(k)));
            let r = ret.map_or_else(Vec::new, |k| vec![bep092_type(k)]);
            (p, r)
        }
        RustCallAbi::MarshaledSync { .. } => (vec![ValType::I32; 3], vec![]),
        RustCallAbi::Async { .. } => (vec![ValType::I32; 2], vec![ValType::I32]),
    }
}

/// Declares trampolines, class hook adapters, BEP-092 imports, and the init
/// function.
pub(crate) fn declare_stubs(cx: &mut ModCx<'_>) -> Stubs {
    declare_stubs_inner(cx, false)
}

pub(crate) fn declare_stubs_scion(cx: &mut ModCx<'_>) -> Stubs {
    declare_stubs_inner(cx, true)
}

fn declare_stubs_inner(cx: &mut ModCx<'_>, scion: bool) -> Stubs {
    let reach = cx.reach;
    let program = cx.program;
    let mut trampolines = FxHashMap::default();
    for &cf in &reach.trampoline_funcs {
        let f = cx
            .mb
            .declare_raw_function(&trampoline_symbol(cf), &TRAMPOLINE_PARAMS, &[]);
        trampolines.insert(cf, f);
    }
    let mut class_hooks = Vec::new();
    for &tid in &reach.types {
        let Some(hooks) = reach.class_hooks.get(&tid) else {
            continue;
        };
        let (self_kind, is_panic) = match &program.type_def(tid).1.decl {
            LocalTypeDecl::Class(cls) => (
                if cls.rust.is_some() || cls.rust_type__vm_only.is_some() {
                    HookSelfKind::RustInstance
                } else {
                    HookSelfKind::BamlInstance
                },
                cls.is_panic,
            ),
            _ => (HookSelfKind::None, false),
        };
        for (kind, sk, min_arity) in [
            (HookKind::FromJson, HookSelfKind::None, 1),
            (HookKind::ToJson, self_kind, 1),
            (HookKind::Eq, self_kind, 2),
            (HookKind::Hash, self_kind, 2),
            (HookKind::ToString, self_kind, 1),
            (HookKind::Cleanup, self_kind, 1),
        ] {
            let Some(target) = hooks[kind as usize] else {
                continue;
            };
            let params: &[ValType] = if kind == HookKind::Cleanup {
                &[ValType::I32, ValType::I32]
            } else {
                &TRAMPOLINE_PARAMS
            };
            let func = cx
                .mb
                .declare_raw_function(&class_hook_symbol(kind, tid), params, &[]);
            class_hooks.push(HookStub {
                class: tid,
                kind,
                target,
                func,
                self_kind: sk,
                min_arity,
                is_panic,
                inst_hdr: instance_value_header(cx.reloc.type_def(tid), is_panic),
            });
        }
    }
    let mut bep092 = Vec::new();
    if !scion {
        for spec in reach.rust_fns() {
            let (p, r) = bep092_signature(&spec.abi);
            let import = cx.import_named(&spec.symbol_name, &p, &r);
            bep092.push(Bep092Stub {
                fid: spec.fid,
                import,
            });
        }
    }
    let has_init = reach
        .init_funcs
        .iter()
        .any(|&f| reach.compiled_func_id(f).is_some());
    let (init, init_trampoline) = if has_init {
        let f =
            cx.mb
                .declare_baml_function("__baml_program_init", &[], &[ValType::I64, ValType::I64]);
        let t =
            cx.mb
                .declare_raw_function("__baml_program_init_trampoline", &TRAMPOLINE_PARAMS, &[]);
        (Some(f), Some(t))
    } else {
        (None, None)
    };
    Stubs {
        trampolines,
        class_hooks,
        bep092,
        init,
        init_trampoline,
    }
}

/// A minimal emitter for stub bodies.
struct E {
    f: Function,
    cur: BlockId,
}

impl E {
    fn i(&mut self, ins: I<'static>) {
        self.f.push(self.cur, Inst::Wasm(ins));
    }
    fn get(&mut self, l: LocalId) {
        self.i(I::LocalGet(l.index()));
    }
    fn set(&mut self, l: LocalId) {
        self.i(I::LocalSet(l.index()));
    }
    fn scalar(&mut self, t: ValType) -> LocalId {
        self.f.new_local(t, LocalClass::Scalar)
    }
    fn block(&mut self) -> BlockId {
        self.f.new_block()
    }
    fn goto(&mut self, b: BlockId) {
        self.f.terminate(self.cur, Terminator::Goto(b));
    }
    /// Branches on the `i32` on the stack.
    fn br(&mut self, t: BlockId, e: BlockId) {
        let c = self.scalar(ValType::I32);
        self.set(c);
        self.f.terminate(
            self.cur,
            Terminator::Branch {
                cond: c,
                then_block: t,
                else_block: e,
            },
        );
    }
    /// `if cond { then } else { else }` writing locals; `cond` is on the stack.
    fn if_else(&mut self, then_f: impl FnOnce(&mut E), else_f: impl FnOnce(&mut E)) {
        let t = self.block();
        let e = self.block();
        let j = self.block();
        self.br(t, e);
        self.cur = t;
        then_f(self);
        self.goto(j);
        self.cur = e;
        else_f(self);
        self.goto(j);
        self.cur = j;
    }
}

/// How a stub obtains the callee's type arguments.
#[derive(Clone, Copy)]
enum TypeArgSource {
    /// From `type_args`/`ntypeargs`, falling back to the closure's captured
    /// type arguments, then `Unknown`.
    Trampoline,
    /// From `type_args`/`ntypeargs` (if given), then the receiver's own
    /// type arguments, then `Unknown`.
    Hook(HookSelfKind),
}

struct Callee2<'s> {
    func: FuncId,
    is_closure: bool,
    type_arity: usize,
    param_abis: &'s [CallValAbi],
    ret_abi: CallValAbi,
}

fn unknown_type_payload(cx: &ModCx<'_>, e: &mut E) {
    let idx = cx.reach.static_types.index(&TypeKey::Unknown);
    if let Some(sc_cell) = &cx.scion {
        let id = sc_cell.borrow().baked.types[idx].allocation();
        e.f.push(e.cur, Inst::ArenaDataAddr { id, addend: 0 });
        e.i(I::I64ExtendI32U);
        return;
    }
    let seg = cx
        .statics
        .types
        .expect("static_types always contains Unknown");
    e.f.push(
        e.cur,
        Inst::DataAddr {
            segment: seg,
            offset: u32_of(idx * WORD_SIZE),
        },
    );
    e.i(I::I64Load32U(mem(0, 2)));
}

/// Pushes the arguments of one unpacked value parameter read from slot
/// `slot` of `args` (or the omitted value when `slot >= argc`).
fn push_value_arg(
    e: &mut E,
    abi: CallValAbi,
    args: LocalId,
    argc: LocalId,
    slot: usize,
    ops: &mut Vec<Operand>,
) {
    let h = e.scalar(ValType::I64);
    let p = e.scalar(ValType::I64);
    e.get(argc);
    e.i(I::I32Const(i32::try_from(slot).expect("slot fits i32")));
    e.i(I::I32GtU);
    let off = u32_of(slot * VALUE_SIZE);
    e.if_else(
        |e| {
            e.get(args);
            e.i(I::I64Load(mem(off, 3)));
            e.set(h);
            e.get(args);
            e.i(I::I64Load(mem(off + 8, 3)));
            e.set(p);
        },
        |e| {
            e.i(I::I64Const(i64::from(TruncatedTypeTag::OMITTED.raw())));
            e.set(h);
            e.i(I::I64Const(0));
            e.set(p);
        },
    );
    push_adapted(e, abi, h, p, ops);
}

/// Adapts a boxed `(h, p)` to the callee's parameter ABI.
fn push_adapted(e: &mut E, abi: CallValAbi, h: LocalId, p: LocalId, ops: &mut Vec<Operand>) {
    match abi {
        CallValAbi::Boxed => {
            ops.push(Operand::Local(h));
            ops.push(Operand::Local(p));
        }
        CallValAbi::Int => ops.push(Operand::Local(p)),
        CallValAbi::Float => {
            let f = e.scalar(ValType::F64);
            e.get(p);
            e.i(I::F64ReinterpretI64);
            e.set(f);
            ops.push(Operand::Local(f));
        }
        CallValAbi::Bool => {
            let b = e.scalar(ValType::I32);
            e.get(p);
            e.i(I::I32WrapI64);
            e.set(b);
            ops.push(Operand::Local(b));
        }
    }
}

/// Pushes the callee's type arguments.
#[allow(clippy::too_many_arguments)]
fn push_type_args(
    cx: &ModCx<'_>,
    e: &mut E,
    src: TypeArgSource,
    type_arity: usize,
    ta: Option<(LocalId, LocalId)>,
    closure: Option<LocalId>,
    self_ptr: Option<LocalId>,
    ops: &mut Vec<Operand>,
) {
    let ty_hdr = i64::from(TAG_OBJ_TYPE.raw());
    for t in 0..type_arity {
        let h = e.scalar(ValType::I64);
        let p = e.scalar(ValType::I64);
        // Default: Unknown.
        e.i(I::I64Const(ty_hdr));
        e.set(h);
        unknown_type_payload(cx, e);
        e.set(p);
        let t32 = i32::try_from(t).expect("type arg index fits i32");
        // Fallback sources first, so the explicit argument wins last.
        match src {
            TypeArgSource::Trampoline => {
                if let Some(clo) = closure {
                    e.get(clo);
                    e.i(I::I64Load32U(mem(
                        u32_of(CLOSURE_CAPTURES_OFFSET + t * WORD_SIZE),
                        2,
                    )));
                    e.set(p);
                }
            }
            TypeArgSource::Hook(kind) => {
                if let Some(sp) = self_ptr {
                    let (count_off, rust) = match kind {
                        HookSelfKind::BamlInstance => (INSTANCE_TYPE_ARGS_OFFSET, false),
                        HookSelfKind::RustInstance => (RUST_INSTANCE_TYPE_ARGS_OFFSET, true),
                        HookSelfKind::None => (0, false),
                    };
                    if kind != HookSelfKind::None {
                        e.get(sp);
                        e.i(I::I32Load16U(mem(u32_of(count_off), 1)));
                        e.i(I::I32Const(t32));
                        e.i(I::I32GtU);
                        e.if_else(
                            |e| {
                                let sh = e.scalar(ValType::I64);
                                let spay = e.scalar(ValType::I64);
                                if rust {
                                    e.i(I::I64Const(ty_hdr));
                                    e.set(sh);
                                    e.get(sp);
                                    e.i(I::I64Load32U(mem(
                                        u32_of(RUST_INSTANCE_SLOTS_OFFSET + t * WORD_SIZE),
                                        2,
                                    )));
                                    e.set(spay);
                                } else {
                                    let off = u32_of(INSTANCE_SLOTS_OFFSET + t * VALUE_SIZE);
                                    e.get(sp);
                                    e.i(I::I64Load(mem(off, 3)));
                                    e.set(sh);
                                    e.get(sp);
                                    e.i(I::I64Load(mem(off + 8, 3)));
                                    e.set(spay);
                                }
                                e.get(spay);
                                e.i(I::I64Const(0));
                                e.i(I::I64Ne);
                                e.if_else(
                                    |e| {
                                        e.get(sh);
                                        e.set(h);
                                        e.get(spay);
                                        e.set(p);
                                    },
                                    |_| {},
                                );
                            },
                            |_| {},
                        );
                    }
                }
            }
        }
        if let Some((ta_ptr, nta)) = ta {
            e.get(nta);
            e.i(I::I32Const(t32));
            e.i(I::I32GtU);
            let off = u32_of(t * VALUE_SIZE);
            e.if_else(
                |e| {
                    e.get(ta_ptr);
                    e.i(I::I64Load(mem(off, 3)));
                    e.set(h);
                    e.get(ta_ptr);
                    e.i(I::I64Load(mem(off + 8, 3)));
                    e.set(p);
                },
                |_| {},
            );
        }
        ops.push(Operand::Local(h));
        ops.push(Operand::Local(p));
    }
}

/// Calls the internal function inline, checks the status word, reboxes the
/// result, stores it to `out`, restores `worker.top_fp`, and returns.
fn call_and_finish(
    e: &mut E,
    callee: &Callee2<'_>,
    ops: Vec<Operand>,
    fp: LocalId,
    out: Option<LocalId>,
) {
    for o in ops {
        match o {
            Operand::Local(l) => e.get(l),
            Operand::I32(v) => e.i(I::I32Const(v)),
            Operand::I64(v) => e.i(I::I64Const(v)),
            Operand::F64(v) => e.i(I::F64Const(v.into())),
            Operand::Worker => e.f.push(e.cur, Inst::WorkerAddr),
            Operand::DataAddr { segment, offset } => {
                e.f.push(e.cur, Inst::DataAddr { segment, offset });
            }
            Operand::ArenaRoAddr { id, addend } => {
                e.f.push(e.cur, Inst::ArenaRoAddr { id, addend });
            }
            Operand::ArenaDataAddr { id, addend } => {
                e.f.push(e.cur, Inst::ArenaDataAddr { id, addend });
            }
            Operand::FuncTableIndex(fid) => e.f.push(e.cur, Inst::FuncTableIndex(fid)),
            Operand::FrameAddr(_) | Operand::IncomingFp => unreachable!("stubs have no frame"),
        }
    }
    e.f.push(e.cur, Inst::Call(callee.func));
    let results = abi_results(callee.ret_abi);
    let rl: Vec<LocalId> = results.iter().map(|&t| e.scalar(t)).collect();
    for &r in rl.iter().rev() {
        e.set(r);
    }
    // Suspending: return at once.
    e.f.push(e.cur, Inst::WorkerAddr);
    e.i(I::I32Load16U(mem(u32_of(OS_WORKER_STATUS_OFFSET), 1)));
    let ret = e.block();
    let not_susp = e.block();
    e.i(I::I32Const(0xFF00));
    e.i(I::I32And);
    e.br(ret, not_susp);
    e.cur = not_susp;
    e.f.push(e.cur, Inst::WorkerAddr);
    e.get(fp);
    e.i(I::I32Store(mem(u32_of(OS_WORKER_TOP_FP_OFFSET), 2)));
    if let Some(out) = out {
        e.f.push(e.cur, Inst::WorkerAddr);
        e.i(I::I32Load8U(mem(u32_of(OS_WORKER_STATUS_OFFSET), 0)));
        e.i(I::I32Eqz);
        e.get(out);
        e.i(I::I32Const(0));
        e.i(I::I32Ne);
        e.i(I::I32And);
        let store = e.block();
        e.br(store, ret);
        e.cur = store;
        let (h, p) = (e.scalar(ValType::I64), e.scalar(ValType::I64));
        match callee.ret_abi {
            CallValAbi::Boxed => {
                e.get(rl[0]);
                e.set(h);
                e.get(rl[1]);
                e.set(p);
            }
            CallValAbi::Int => {
                e.i(I::I64Const(i64::from(TruncatedTypeTag::INT.raw())));
                e.set(h);
                e.get(rl[0]);
                e.set(p);
            }
            CallValAbi::Float => {
                e.i(I::I64Const(i64::from(TruncatedTypeTag::FLOAT.raw())));
                e.set(h);
                e.get(rl[0]);
                e.i(I::I64ReinterpretF64);
                e.set(p);
            }
            CallValAbi::Bool => {
                e.i(I::I64Const(i64::from(TruncatedTypeTag::BOOL.raw())));
                e.set(h);
                e.get(rl[0]);
                e.i(I::I64ExtendI32U);
                e.set(p);
            }
        }
        e.get(out);
        e.get(h);
        e.i(I::I64Store(mem(0, 3)));
        e.get(out);
        e.get(p);
        e.i(I::I64Store(mem(8, 3)));
    }
    e.goto(ret);
    e.cur = ret;
    e.f.terminate(ret, Terminator::Return(vec![]));
}

fn load_fp(e: &mut E) -> LocalId {
    let fp = e.scalar(ValType::I32);
    e.f.push(e.cur, Inst::WorkerAddr);
    e.i(I::I32Load(mem(u32_of(OS_WORKER_TOP_FP_OFFSET), 2)));
    e.set(fp);
    fp
}

fn build_trampoline(
    cx: &ModCx<'_>,
    func: FuncId,
    callee: &Callee2<'_>,
    src: TypeArgSource,
    min_arity: usize,
) -> Function {
    let f = cx.mb.new_function(func);
    let cur = f.entry();
    let mut e = E { f, cur };
    let p: Vec<LocalId> = (0..6).map(|i| e.f.param(i)[0]).collect();
    let (args, argc, out, ta, nta) = (p[1], p[2], p[3], p[4], p[5]);
    let fp = load_fp(&mut e);
    let mut ops = vec![Operand::Local(fp)];
    let mut closure = None;
    let mut base = 0usize;
    if callee.is_closure {
        match src {
            TypeArgSource::Trampoline => {
                let c = e.scalar(ValType::I32);
                e.get(args);
                e.i(I::I32Load(mem(u32_of(bex2_abi::VALUE_PAYLOAD_OFFSET), 2)));
                e.set(c);
                ops.push(Operand::Local(c));
                closure = Some(c);
                base = 1;
            }
            TypeArgSource::Hook(..) => ops.push(Operand::I32(0)),
        }
    }
    let self_ptr = match src {
        TypeArgSource::Hook(kind) if callee.type_arity > 0 && kind != HookSelfKind::None => {
            let s = e.scalar(ValType::I32);
            e.get(args);
            e.i(I::I32Load(mem(u32_of(bex2_abi::VALUE_PAYLOAD_OFFSET), 2)));
            e.set(s);
            Some(s)
        }
        _ => None,
    };
    push_type_args(
        cx,
        &mut e,
        src,
        callee.type_arity,
        Some((ta, nta)),
        closure,
        self_ptr,
        &mut ops,
    );
    let _ = min_arity;
    for (i, &abi) in callee.param_abis.iter().enumerate() {
        push_value_arg(&mut e, abi, args, argc, base + i, &mut ops);
    }
    call_and_finish(&mut e, callee, ops, fp, Some(out));
    e.f
}

fn build_cleanup_adapter(cx: &ModCx<'_>, h: &HookStub, callee: &Callee2<'_>) -> Function {
    let f = cx.mb.new_function(h.func);
    let cur = f.entry();
    let mut e = E { f, cur };
    let obj = e.f.param(1)[0];
    let fp = load_fp(&mut e);
    let mut ops = vec![Operand::Local(fp)];
    if callee.is_closure {
        ops.push(Operand::I32(0));
    }
    push_type_args(
        cx,
        &mut e,
        TypeArgSource::Hook(h.self_kind),
        callee.type_arity,
        None,
        None,
        Some(obj),
        &mut ops,
    );
    let hl = e.scalar(ValType::I64);
    let pl = e.scalar(ValType::I64);
    if let Some(sc_cell) = &cx.scion {
        let slot = {
            let mut sc = sc_cell.borrow_mut();
            let sc = &mut *sc;
            let off = sc.baked.local_type_tags[&h.class];
            sc.baked.intern_own_tag(&mut sc.arena, off)
        };
        let tag_l = e.scalar(ValType::I64);
        e.f.push(
            e.cur,
            Inst::ArenaDataAddr {
                id: slot,
                addend: 0,
            },
        );
        e.i(I::I64Load(mem(0, 3)));
        e.set(tag_l);
        e.get(tag_l);
        e.i(I::I64Const(TAG_TRUNC_CLASS.raw().cast_signed()));
        e.get(tag_l);
        e.i(I::I64Const(i64::from(u32::MAX)));
        e.i(I::I64LeU);
        e.i(I::Select);
        if h.is_panic {
            e.i(I::I64Const(PANIC_BIT.cast_signed()));
            e.i(I::I64Or);
        }
        e.set(hl);
    } else {
        e.i(I::I64Const(h.inst_hdr.cast_signed()));
        e.set(hl);
    }
    e.get(obj);
    e.i(I::I64ExtendI32U);
    e.set(pl);
    push_adapted(&mut e, callee.param_abis[0], hl, pl, &mut ops);
    for &abi in &callee.param_abis[1..] {
        let oh = e.scalar(ValType::I64);
        let op = e.scalar(ValType::I64);
        e.i(I::I64Const(i64::from(TruncatedTypeTag::OMITTED.raw())));
        e.set(oh);
        push_adapted(&mut e, abi, oh, op, &mut ops);
    }
    call_and_finish(&mut e, callee, ops, fp, None);
    e.f
}

/// The program init function: calls each reachable package `$init` in
/// order with `Unknown` type arguments and stops at the first exception.
fn build_init(cx: &mut ModCx<'_>, func: FuncId) -> Function {
    let mut f = cx.mb.new_function(func);
    let mut cur = f.entry();
    let zeros = vec![Operand::I64(0), Operand::I64(0)];
    let exc = f.new_block();
    f.terminate(exc, Terminator::Return(zeros.clone()));
    let targets: Vec<CompiledFuncId> = cx
        .reach
        .init_funcs
        .iter()
        .filter_map(|&fid| cx.reach.compiled_func_id(fid))
        .collect();
    for cf in targets {
        let spec = &cx.reach.funcs[cf.as_usize()];
        let mut args = vec![Operand::FrameAddr(0)];
        for _ in 0..spec.type_arity {
            let h = f.new_local(ValType::I64, LocalClass::Scalar);
            let p = f.new_local(ValType::I64, LocalClass::Scalar);
            let mut e = E { f, cur };
            e.i(I::I64Const(i64::from(TAG_OBJ_TYPE.raw())));
            e.set(h);
            unknown_type_payload(cx, &mut e);
            e.set(p);
            f = e.f;
            args.push(Operand::Local(h));
            args.push(Operand::Local(p));
        }
        let results: Vec<LocalId> = abi_results(spec.ret_abi)
            .iter()
            .map(|&t| f.new_local(t, LocalClass::Scalar))
            .collect();
        let suspends = cx.may_suspend[cf.as_usize()];
        let resume = if !suspends {
            ResumeDelivery::None
        } else {
            match spec.ret_abi {
                CallValAbi::Boxed => ResumeDelivery::Value {
                    header: results[0],
                    payload: results[1],
                },
                CallValAbi::Int => ResumeDelivery::I64(results[0]),
                CallValAbi::Float => ResumeDelivery::F64(results[0]),
                CallValAbi::Bool => ResumeDelivery::I32(results[0]),
            }
        };
        let next = f.new_block();
        f.terminate(
            cur,
            Terminator::Safepoint(Box::new(SafepointCall {
                callee: Callee::Direct(cx.internal[cf.as_usize()]),
                args,
                results,
                effects: Effects {
                    may_collect: true,
                    may_throw: true,
                    may_suspend: suspends,
                },
                resume,
                next,
                on_exception: Some(exc),
            })),
        );
        cur = next;
    }
    f.terminate(cur, Terminator::Return(zeros));
    let overflow = cx.rt_import(baml_native_plan::runtime_imports::RtImport::SafepointOrOverflow);
    f.set_overflow(OverflowAction::CallWithWorkerAndReturn(overflow));
    f.set_result_box(ResultBox::Value);
    f
}

/// Defines all declared stubs.
pub(crate) fn define_stubs(cx: &mut ModCx<'_>, stubs: &Stubs) -> Result<(), CompileError> {
    let reach = cx.reach;
    let mut tramps: Vec<_> = stubs.trampolines.iter().map(|(&c, &f)| (c, f)).collect();
    tramps.sort_by_key(|&(c, _)| c.0);
    for (cf, func) in tramps {
        let spec = &reach.funcs[cf.as_usize()];
        let callee = Callee2 {
            func: cx.internal[cf.as_usize()],
            is_closure: spec.is_closure(),
            type_arity: spec.type_arity,
            param_abis: &spec.param_abis,
            ret_abi: spec.ret_abi,
        };
        let f = build_trampoline(cx, func, &callee, TypeArgSource::Trampoline, 0);
        cx.mb.define_function(func, &f)?;
    }
    for h in &stubs.class_hooks {
        let spec = &reach.funcs[h.target.as_usize()];
        if spec.arity() < h.min_arity {
            let construct = if h.kind == HookKind::Cleanup {
                "ClassHookAdapter(Cleanup)"
            } else {
                "ClassHookTrampoline"
            };
            return Err(UnsupportedMir {
                function: spec.display_name.clone(),
                construct: construct.to_string(),
                detail: format!(
                    "class hook requires arity >= {}, got {}",
                    h.min_arity,
                    spec.arity()
                ),
            }
            .into());
        }
        let callee = Callee2 {
            func: cx.internal[h.target.as_usize()],
            is_closure: spec.is_closure(),
            type_arity: spec.type_arity,
            param_abis: &spec.param_abis,
            ret_abi: spec.ret_abi,
        };
        let f = if h.kind == HookKind::Cleanup {
            build_cleanup_adapter(cx, h, &callee)
        } else {
            build_trampoline(
                cx,
                h.func,
                &callee,
                TypeArgSource::Hook(h.self_kind),
                h.min_arity,
            )
        };
        cx.mb.define_function(h.func, &f)?;
    }
    if let (Some(init), Some(tramp)) = (stubs.init, stubs.init_trampoline) {
        let f = build_init(cx, init);
        cx.mb.define_function(init, &f)?;
        let callee = Callee2 {
            func: init,
            is_closure: false,
            type_arity: 0,
            param_abis: &[],
            ret_abi: CallValAbi::Boxed,
        };
        let f = build_trampoline(cx, tramp, &callee, TypeArgSource::Trampoline, 0);
        cx.mb.define_function(tramp, &f)?;
    }
    let _ = abi_param;
    Ok(())
}
