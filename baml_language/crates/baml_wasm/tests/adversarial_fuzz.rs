//! Differential fuzzing at the IR level: random [`Function`]s are built
//! directly (not lowered from a higher-level program), run in Node against
//! the mock runtime, and compared with a small interpreter of the IR itself
//! (`Inst` sequences and `Terminator`s), independent of the planner.
//!
//! The generator deliberately produces shapes a front end rarely emits:
//! back edges and self loops through branches, switch arms, and safepoint
//! `next` edges; switches with zero, one, or hundreds of arms, duplicate
//! targets, and a default equal to an arm; handler blocks shared by many
//! sites; sites whose result local is also an argument or one half of a
//! `Value` pair; out-pointer results delivered to the frame; effects declared
//! wider than the callee's behaviour; tail calls to suspending imports;
//! unreachable and empty blocks.
//!
//! Termination: every body block decrements a fuel local `F`. Branch
//! conditions and switch indices are forced to the `else`/`default` edge once
//! `F <= 0`, and those edges and every `Goto` go forward. The only other
//! back edges are `next` edges of `throw_if(F)` sites, which raise within
//! five iterations. The interpreter also has a step budget; programs that
//! exceed it are skipped.

#![allow(
    clippy::many_single_char_names,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::too_many_lines,
    clippy::too_many_arguments,
    clippy::cast_precision_loss
)]

mod common;

use std::collections::HashMap;

use baml_wasm::{
    BlockId, Callee, Effects, EncodedModule, FuncId, Function, Inst, LocalClass, LocalId,
    ModuleBuilder, Operand, ParamKind, ResumeDelivery, RuntimeConfig, SafepointCall, Terminator,
};
use common::{CallSpec, Case, LAYOUT, Mock, bases, run_cases};
use wasm_encoder::{Instruction as I, MemArg, ValType};

// ---------------------------------------------------------------------------
// Random numbers.

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn pct(&mut self, p: u64) -> bool {
        self.next() % 100 < p
    }
    fn pick<T: Copy>(&mut self, v: &[T]) -> T {
        v[self.below(v.len())]
    }
}

// ---------------------------------------------------------------------------
// The program: functions as IR blocks, mirrored for the interpreter.

#[derive(Clone)]
struct GBlock {
    insts: Vec<Inst>,
    term: Terminator,
}

struct GFunc {
    id: FuncId,
    local_types: Vec<ValType>,
    blocks: Vec<GBlock>,
    entry: usize,
    scratch: u32,
}

struct Program {
    mock: Mock,
    funcs: Vec<GFunc>,
}

/// Generator options.
#[derive(Clone, Copy)]
struct Opts {
    funcs: usize,
    blocks: usize,
    stmts: usize,
    /// Extra `Value` locals ("ballast"), boxed at entry and summed at exit,
    /// so they are live across every site.
    ballast: usize,
    frame_for_every_call: bool,
    huge_switch: bool,
}

const FUEL: i64 = 8;

fn mem(offset: u32, align: u32) -> MemArg {
    MemArg {
        offset: u64::from(offset),
        align,
        memory_index: 0,
    }
}

struct Locals {
    s: Vec<LocalId>,
    fuel: LocalId,
    i: LocalId,
    d: LocalId,
    c: LocalId,
    v: Vec<(LocalId, LocalId)>,
    r: Vec<LocalId>,
    ballast: Vec<(LocalId, LocalId)>,
}

struct FuncGen<'a> {
    r: &'a mut Rng,
    f: Function,
    mirror: Vec<Option<GBlock>>,
    l: Locals,
    mock: Mock,
    me: usize,
    callees: Vec<FuncId>,
    /// Handler blocks and the smallest body index their target exceeds.
    handlers: Vec<(BlockId, usize)>,
    propagate: BlockId,
    body: Vec<BlockId>,
    exit: BlockId,
    scratch: u32,
    opts: Opts,
}

impl FuncGen<'_> {
    fn new_block(&mut self) -> BlockId {
        let b = self.f.new_block();
        self.mirror.push(None);
        assert_eq!(self.mirror.len(), self.f.num_blocks());
        b
    }

    fn set(&mut self, b: BlockId, insts: Vec<Inst>, term: Terminator) {
        for i in &insts {
            self.f.push(b, i.clone());
        }
        self.f.terminate(b, term.clone());
        self.mirror[b.index()] = Some(GBlock { insts, term });
    }

    fn s(&mut self) -> LocalId {
        let s = self.l.s.clone();
        self.r.pick(&s)
    }

    fn v(&mut self) -> (LocalId, LocalId) {
        let v = self.l.v.clone();
        self.r.pick(&v)
    }

    fn rr(&mut self) -> LocalId {
        let r = self.l.r.clone();
        self.r.pick(&r)
    }

    /// A target strictly after body block `k` (or the exit block).
    fn forward(&mut self, k: usize) -> BlockId {
        let n = self.body.len();
        let j = k + 1 + self.r.below(n - k);
        if j >= n { self.exit } else { self.body[j] }
    }

    /// Any body block, or the exit.
    fn any(&mut self) -> BlockId {
        let n = self.body.len();
        let j = self.r.below(n + 1);
        if j >= n { self.exit } else { self.body[j] }
    }

    fn stmt(&mut self, out: &mut Vec<Inst>) {
        let g = Inst::local_get;
        let st = Inst::local_set;
        match self.r.below(15) {
            0 => {
                let (a, b, c) = (self.s(), self.s(), self.s());
                out.extend([g(b), g(c), I::I64Add.into(), st(a)]);
            }
            1 => {
                let (a, b) = (self.s(), self.s());
                let k = self.r.below(100) as i64 - 50;
                out.extend([
                    g(b),
                    Inst::i64_const(3),
                    I::I64Mul.into(),
                    Inst::i64_const(k),
                    I::I64Add.into(),
                    st(a),
                ]);
            }
            2 => {
                let (a, b, c) = (self.s(), self.s(), self.s());
                out.extend([g(b), g(c), I::I64Xor.into(), st(a)]);
            }
            3 => {
                let a = self.s();
                out.extend([g(a), Inst::Call(self.mock.trace)]);
            }
            4 => {
                let (a, (h, p)) = (self.s(), self.v());
                out.extend([g(h), g(p), Inst::Call(self.mock.unbox), st(a)]);
                if self.r.pct(50) {
                    out.extend([g(a), Inst::Call(self.mock.trace)]);
                }
            }
            5 => {
                let (a, r) = (self.s(), self.rr());
                out.extend([g(r), Inst::Call(self.mock.get), st(a)]);
            }
            6 => {
                let ((h1, p1), (h2, p2)) = (self.v(), self.v());
                out.extend([g(h2), st(h1), g(p2), st(p1)]);
            }
            7 => {
                let ((h, p), b) = (self.v(), self.s());
                out.extend([Inst::i64_const(0), st(h), g(b), st(p)]);
            }
            8 => {
                let a = self.s();
                out.extend([g(a), I::I32WrapI64.into(), st(self.l.i)]);
            }
            9 => {
                let a = self.s();
                out.extend([
                    g(self.l.i),
                    I::I64ExtendI32S.into(),
                    g(a),
                    I::I64Add.into(),
                    st(a),
                ]);
            }
            10 => {
                let a = self.s();
                out.extend([
                    g(a),
                    Inst::i64_const(0xffff),
                    I::I64And.into(),
                    I::F64ConvertI64S.into(),
                    st(self.l.d),
                ]);
            }
            11 => {
                let a = self.s();
                out.extend([
                    g(self.l.d),
                    I::I64ReinterpretF64.into(),
                    g(a),
                    I::I64Xor.into(),
                    st(a),
                ]);
            }
            12 => {
                let a = self.s();
                out.extend([g(self.l.d), I::I64TruncSatF64S.into(), st(a)]);
            }
            13 => {
                let (a, b) = (self.rr(), self.rr());
                out.extend([g(b), st(a)]);
            }
            _ => {
                let (h, p) = self.v();
                out.extend([
                    g(h),
                    g(p),
                    Inst::Call(self.mock.unbox),
                    Inst::Call(self.mock.trace),
                ]);
            }
        }
    }

    /// `C = F > 0 ? (S & 1) : 0`
    fn cond(&mut self, out: &mut Vec<Inst>) {
        let a = self.s();
        out.extend([
            Inst::local_get(a),
            Inst::i64_const(1),
            I::I64And.into(),
            I::I32WrapI64.into(),
            Inst::i32_const(0),
            Inst::local_get(self.l.fuel),
            Inst::i64_const(0),
            I::I64GtS.into(),
            I::Select.into(),
            Inst::local_set(self.l.c),
        ]);
    }

    /// `C = F > 0 ? (S & mask) : big`
    fn index(&mut self, out: &mut Vec<Inst>, mask: i64) {
        let a = self.s();
        out.extend([
            Inst::local_get(a),
            Inst::i64_const(mask),
            I::I64And.into(),
            I::I32WrapI64.into(),
            Inst::i32_const(100_000),
            Inst::local_get(self.l.fuel),
            Inst::i64_const(0),
            I::I64GtS.into(),
            I::Select.into(),
            Inst::local_set(self.l.c),
        ]);
    }

    /// A handler whose target is after body block `k`.
    fn handler(&mut self, k: usize) -> BlockId {
        if self.r.pct(25) {
            let ok: Vec<BlockId> = self
                .handlers
                .iter()
                .filter(|(_, after)| *after >= k)
                .map(|(b, _)| *b)
                .collect();
            if !ok.is_empty() {
                return self.r.pick(&ok);
            }
        }
        if self.r.pct(20) {
            return self.propagate;
        }
        let h = self.new_block();
        let a = self.s();
        let t = self.forward(k);
        let after = self
            .body
            .iter()
            .position(|&b| b == t)
            .map_or(usize::MAX, |j| j - 1);
        let mut insts = vec![Inst::Call(self.mock.catch_), Inst::local_set(a)];
        if self.r.pct(50) {
            insts.extend([Inst::local_get(a), Inst::Call(self.mock.trace)]);
        }
        self.set(h, insts, Terminator::Goto(t));
        self.handlers.push((h, after));
        h
    }

    fn widen(&mut self, e: Effects) -> Effects {
        Effects {
            may_collect: e.may_collect || self.r.pct(30),
            may_throw: e.may_throw || self.r.pct(20),
            may_suspend: e.may_suspend || self.r.pct(20),
        }
    }

    fn site(
        &mut self,
        k: usize,
        insts: &mut Vec<Inst>,
        callee: FuncId,
        args: Vec<Operand>,
        results: Vec<LocalId>,
        effects: Effects,
        resume: ResumeDelivery,
        next: BlockId,
    ) -> Terminator {
        let _ = insts;
        let effects = self.widen(effects);
        let resume = if effects.may_suspend {
            resume
        } else {
            ResumeDelivery::None
        };
        let on_exception = if effects.may_throw {
            Some(self.handler(k))
        } else {
            None
        };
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

    fn terminator(&mut self, k: usize, insts: &mut Vec<Inst>) -> Terminator {
        let m = self.mock;
        let choice = self.r.below(22);
        match choice {
            0 | 1 => Terminator::Goto(self.forward(k)),
            2..=4 => {
                self.cond(insts);
                let then_block = self.any();
                let else_block = self.forward(k);
                Terminator::Branch {
                    cond: self.l.c,
                    then_block,
                    else_block,
                }
            }
            5 | 6 => {
                let arms = if self.opts.huge_switch && self.r.pct(30) {
                    300 + self.r.below(200)
                } else {
                    self.r.pick(&[0, 1, 1, 2, 3, 5, 8])
                };
                self.index(insts, 0x1ff);
                let default = self.forward(k);
                let mut targets = Vec::new();
                for _ in 0..arms {
                    targets.push(if self.r.pct(20) { default } else { self.any() });
                }
                Terminator::Switch {
                    index: self.l.c,
                    targets,
                    default,
                }
            }
            7 => {
                let a = self.s();
                Terminator::Return(vec![Operand::Local(a)])
            }
            8 if self.me > 0 => {
                // Tail call: to a later BAML function, or to a suspending
                // import. Not from `main`: its caller is the root, and a
                // suspension with no BAML frame left on the task stack has
                // no site to resume (see the report on this gap).
                let a = self.s();
                if !self.callees.is_empty() && self.r.pct(60) {
                    let c = self.r.pick(&self.callees.clone());
                    Terminator::TailCall {
                        callee: Callee::Direct(c),
                        args: vec![Operand::IncomingFp, Operand::Local(a)],
                    }
                } else {
                    let c = self
                        .r
                        .pick(&[m.suspend_int, m.maybe_suspend, m.suspend_throw]);
                    Terminator::TailCall {
                        callee: Callee::Direct(c),
                        args: vec![Operand::Local(a)],
                    }
                }
            }
            9 => {
                let (a, r) = (self.s(), self.rr());
                let next = self.forward(k);
                self.site(
                    k,
                    insts,
                    m.alloc,
                    vec![Operand::Local(a)],
                    vec![r],
                    common::ALLOC,
                    ResumeDelivery::I32(r),
                    next,
                )
            }
            10 => {
                let next = self.forward(k);
                self.site(
                    k,
                    insts,
                    m.gc,
                    vec![],
                    vec![],
                    common::ALLOC,
                    ResumeDelivery::None,
                    next,
                )
            }
            11 => {
                let (a, b) = (self.s(), self.s());
                let next = self.forward(k);
                let callee = if self.r.pct(50) {
                    m.suspend_int
                } else {
                    m.maybe_suspend
                };
                self.site(
                    k,
                    insts,
                    callee,
                    vec![Operand::Local(a)],
                    vec![b],
                    common::SUSPEND,
                    ResumeDelivery::I64(b),
                    next,
                )
            }
            12 => {
                let (a, (h, p)) = (self.s(), self.v());
                let next = self.forward(k);
                self.site(
                    k,
                    insts,
                    m.suspend_val,
                    vec![Operand::Local(a)],
                    vec![h, p],
                    common::SUSPEND,
                    ResumeDelivery::Value {
                        header: h,
                        payload: p,
                    },
                    next,
                )
            }
            13 => {
                let a = self.s();
                let next = self.forward(k);
                let i = self.l.i;
                self.site(
                    k,
                    insts,
                    m.suspend_i32,
                    vec![Operand::Local(a)],
                    vec![i],
                    common::SUSPEND,
                    ResumeDelivery::I32(i),
                    next,
                )
            }
            14 => {
                let a = self.s();
                let next = self.forward(k);
                let d = self.l.d;
                self.site(
                    k,
                    insts,
                    m.suspend_f64,
                    vec![Operand::Local(a)],
                    vec![d],
                    common::SUSPEND,
                    ResumeDelivery::F64(d),
                    next,
                )
            }
            15 => {
                // Out-pointer result: suspend_out writes to frame scratch (or
                // the driver delivers there on resume); a fresh block loads it.
                let a = self.s();
                let (h, p) = self.v();
                let target = self.forward(k);
                let load = self.new_block();
                let sc = self.scratch;
                self.set(
                    load,
                    vec![
                        Inst::FrameAddr(sc),
                        I::I64Load(mem(0, 3)).into(),
                        Inst::local_set(h),
                        Inst::FrameAddr(sc),
                        I::I64Load(mem(8, 3)).into(),
                        Inst::local_set(p),
                    ],
                    Terminator::Goto(target),
                );
                self.site(
                    k,
                    insts,
                    m.suspend_out,
                    vec![Operand::Local(a), Operand::FrameAddr(sc)],
                    vec![],
                    common::SUSPEND,
                    ResumeDelivery::ToFrame(sc),
                    load,
                )
            }
            16 => {
                let (a, b) = (self.s(), self.s());
                let next = self.forward(k);
                let mut t = self.site(
                    k,
                    insts,
                    m.suspend_throw,
                    vec![Operand::Local(a)],
                    vec![b],
                    common::SUSPEND_THROW,
                    ResumeDelivery::I64(b),
                    next,
                );
                if let Terminator::Safepoint(sc) = &mut t
                    && sc.on_exception.is_none()
                {
                    sc.effects.may_throw = true;
                    sc.on_exception = Some(self.handler(k));
                }
                t
            }
            17 => {
                // throw_if(F) whose normal successor may be a back edge or
                // the block itself: raises within five iterations.
                let next = self.any();
                let fuel = self.l.fuel;
                let mut t = self.site(
                    k,
                    insts,
                    m.throw_if,
                    vec![Operand::Local(fuel)],
                    vec![],
                    common::THROW,
                    ResumeDelivery::None,
                    next,
                );
                if let Terminator::Safepoint(sc) = &mut t {
                    let h = self.handler(k);
                    sc.on_exception = Some(h);
                }
                t
            }
            18 => {
                // The payload half of a Value receives the result while the
                // header (set to 0 here) is live across the call.
                let (a, (h, p)) = (self.s(), self.v());
                insts.extend([Inst::i64_const(0), Inst::local_set(h)]);
                let next = self.forward(k);
                self.site(
                    k,
                    insts,
                    m.maybe_suspend,
                    vec![Operand::Local(a)],
                    vec![p],
                    common::SUSPEND,
                    ResumeDelivery::I64(p),
                    next,
                )
            }
            _ if !self.callees.is_empty() => {
                let c = self.r.pick(&self.callees.clone());
                let (a, b) = (self.s(), self.s());
                let next = self.forward(k);
                let h = self.handler(k);
                Terminator::Safepoint(Box::new(SafepointCall {
                    callee: Callee::Direct(c),
                    args: vec![Operand::FrameAddr(0), Operand::Local(a)],
                    results: vec![b],
                    effects: Effects::ALL,
                    resume: ResumeDelivery::I64(b),
                    next,
                    on_exception: Some(h),
                }))
            }
            _ => Terminator::Goto(self.forward(k)),
        }
    }
}

fn gen_func(
    r: &mut Rng,
    mb: &ModuleBuilder,
    mock: Mock,
    ids: &[FuncId],
    me: usize,
    opts: Opts,
) -> (Function, GFunc) {
    let mut f = mb.new_function(ids[me]);
    f.set_overflow(mock.overflow());
    let n = f.param(0)[0];
    let mut s = vec![n];
    for _ in 0..3 {
        s.push(f.new_local(ValType::I64, LocalClass::Scalar));
    }
    let fuel = f.new_local(ValType::I64, LocalClass::Scalar);
    let i = f.new_local(ValType::I32, LocalClass::Scalar);
    let d = f.new_local(ValType::F64, LocalClass::Scalar);
    let c = f.new_local(ValType::I32, LocalClass::Scalar);
    let v: Vec<(LocalId, LocalId)> = (0..3)
        .map(|_| {
            let v = f.new_value_local();
            (v.header, v.payload)
        })
        .collect();
    let rr: Vec<LocalId> = (0..2)
        .map(|_| f.new_local(ValType::I32, LocalClass::RawRef))
        .collect();
    let ballast: Vec<(LocalId, LocalId)> = (0..opts.ballast)
        .map(|_| {
            let v = f.new_value_local();
            (v.header, v.payload)
        })
        .collect();
    let scratch = f.reserve_scratch(16, 16);
    let placeholder = f.entry();
    let mut g = FuncGen {
        r,
        mirror: vec![None; f.num_blocks()],
        f,
        l: Locals {
            s,
            fuel,
            i,
            d,
            c,
            v,
            r: rr,
            ballast,
        },
        mock,
        me,
        callees: ids[me + 1..].to_vec(),
        handlers: Vec::new(),
        propagate: placeholder,
        body: Vec::new(),
        exit: placeholder,
        scratch,
        opts,
    };
    let entry = g.f.entry();
    let propagate = g.new_block();
    g.set(propagate, vec![], Terminator::Return(vec![Operand::I64(0)]));
    g.propagate = propagate;
    let nb = 1 + g.r.below(opts.blocks);
    g.body = (0..nb).map(|_| g.new_block()).collect();
    g.exit = g.new_block();

    // Entry: initialise locals, box the R locals and the ballast.
    let (s, l) = (g.l.s.clone(), &g.l);
    let mut init = vec![
        Inst::i64_const(FUEL),
        Inst::local_set(l.fuel),
        Inst::i64_const(1),
        Inst::local_set(s[1]),
        Inst::i64_const(2),
        Inst::local_set(s[2]),
        Inst::local_get(s[0]),
        Inst::i64_const(3),
        I::I64Mul.into(),
        Inst::local_set(s[3]),
    ];
    for (k, &(h, p)) in l.v.iter().enumerate() {
        init.extend([
            Inst::i64_const(0),
            Inst::local_set(h),
            Inst::local_get(s[0]),
            Inst::i64_const(k as i64),
            I::I64Add.into(),
            Inst::local_set(p),
        ]);
    }
    let mut cur = entry;
    let mut cur_insts = init;
    let allocs: Vec<(LocalId, Operand)> =
        g.l.r
            .iter()
            .enumerate()
            .map(|(k, &r)| (r, Operand::I64(100 + k as i64)))
            .collect();
    for (r, op) in allocs {
        let next = g.new_block();
        g.set(
            cur,
            cur_insts,
            common::sp(
                mock.alloc,
                vec![op],
                vec![r],
                common::ALLOC,
                ResumeDelivery::None,
                next,
                None,
            ),
        );
        cur = next;
        cur_insts = vec![];
    }
    // Ballast: inline ints, except the first and the last three, which
    // hold boxes (header 1) from suspend_val with odd results (v * 3 + 1 is
    // odd for even v).
    let ballast = g.l.ballast.clone();
    for (k, &(h, p)) in ballast.iter().enumerate() {
        cur_insts.extend([
            Inst::i64_const(0),
            Inst::local_set(h),
            Inst::i64_const(k as i64),
            Inst::local_set(p),
        ]);
    }
    let boxed: Vec<usize> = (0..ballast.len())
        .filter(|&k| k == 0 || k + 3 >= ballast.len())
        .collect();
    for k in boxed {
        let (h, p) = ballast[k];
        let next = g.new_block();
        g.set(
            cur,
            cur_insts,
            common::sp(
                mock.suspend_val,
                vec![Operand::I64(2 * k as i64)],
                vec![h, p],
                common::SUSPEND,
                ResumeDelivery::Value {
                    header: h,
                    payload: p,
                },
                next,
                None,
            ),
        );
        cur = next;
        cur_insts = vec![];
    }
    let b0 = g.body[0];
    g.set(cur, cur_insts, Terminator::Goto(b0));

    // Body blocks.
    for k in 0..nb {
        let b = g.body[k];
        let mut insts = vec![
            Inst::local_get(g.l.fuel),
            Inst::i64_const(1),
            I::I64Sub.into(),
            Inst::local_set(g.l.fuel),
        ];
        let ns = g.r.below(opts.stmts + 1);
        for _ in 0..ns {
            g.stmt(&mut insts);
        }
        let t = g.terminator(k, &mut insts);
        g.set(b, insts, t);
    }
    // Exit: S0 + S1 + unbox(V0) + sum of ballast.
    let mut ex = vec![];
    let (s, v0) = (g.l.s.clone(), g.l.v[0]);
    ex.extend([
        Inst::local_get(s[0]),
        Inst::local_get(s[1]),
        I::I64Add.into(),
        Inst::local_get(v0.0),
        Inst::local_get(v0.1),
        Inst::Call(mock.unbox),
        I::I64Add.into(),
    ]);
    for &(h, p) in &g.l.ballast.clone() {
        ex.extend([
            Inst::local_get(h),
            Inst::local_get(p),
            Inst::Call(mock.unbox),
            I::I64Add.into(),
        ]);
    }
    ex.push(Inst::local_set(s[2]));
    let exit = g.exit;
    g.set(exit, ex, Terminator::Return(vec![Operand::Local(s[2])]));
    // An unreachable block and an empty unreferenced block.
    let dead = g.new_block();
    g.set(
        dead,
        vec![Inst::local_get(s[0]), Inst::Call(mock.trace)],
        Terminator::Unreachable,
    );
    let dead2 = g.new_block();
    g.set(dead2, vec![], Terminator::Goto(dead2));

    let local_types = (0..)
        .map_while(|i| {
            // Local ids are dense; probe with local_type on the generated ids.
            if i < g.total_locals() {
                Some(g.f.local_type(local_id_of(&g, i)))
            } else {
                None
            }
        })
        .collect();
    let gf = GFunc {
        id: ids[me],
        local_types,
        blocks: g
            .mirror
            .iter()
            .map(|b| b.clone().expect("every block is set"))
            .collect(),
        entry: entry.index(),
        scratch,
    };
    (g.f, gf)
}

impl FuncGen<'_> {
    fn all_locals(&self) -> Vec<LocalId> {
        let mut v = vec![self.f.frame_local()];
        v.extend(self.l.s.iter().copied());
        v.extend([self.l.fuel, self.l.i, self.l.d, self.l.c]);
        for &(h, p) in self.l.v.iter().chain(&self.l.ballast) {
            v.extend([h, p]);
        }
        v.extend(self.l.r.iter().copied());
        v
    }
    fn total_locals(&self) -> usize {
        self.all_locals()
            .iter()
            .map(|l| l.index() as usize)
            .max()
            .unwrap()
            + 1
    }
}

fn local_id_of(g: &FuncGen<'_>, i: usize) -> LocalId {
    // Every index below `total_locals` is the `fp` parameter, the frame
    // local, or one of the generated locals.
    if let Some(l) = g.all_locals().into_iter().find(|l| l.index() as usize == i) {
        return l;
    }
    // Index 0 is `fp`: same type as the frame local.
    assert_eq!(i, 0, "unknown local {i}");
    g.f.frame_local()
}

fn generate(seed: u64, opts: Opts) -> (Program, EncodedModule) {
    let mut r = Rng(seed);
    let mut config = RuntimeConfig::new(LAYOUT);
    config.frame_for_every_call = opts.frame_for_every_call;
    let mut mb = ModuleBuilder::new(config, bases());
    let mock = Mock::declare(&mut mb);
    let ids: Vec<FuncId> = (0..opts.funcs)
        .map(|i| {
            mb.declare_function(
                &format!("f{i}"),
                &[ParamKind::Scalar(ValType::I64)],
                &[ValType::I64],
            )
        })
        .collect();
    let mut funcs = Vec::new();
    for me in 0..opts.funcs {
        let (f, gf) = gen_func(&mut r, &mb, mock, &ids, me, opts);
        mb.define_function(ids[me], f).unwrap();
        funcs.push(gf);
    }
    mb.export_function(ids[0], "main");
    let m = mb.finish().unwrap_or_else(|e| panic!("seed {seed}: {e}"));
    (Program { mock, funcs }, m)
}

// ---------------------------------------------------------------------------
// The IR interpreter.

#[derive(Clone, Copy, Debug, PartialEq)]
enum W {
    I32(i32),
    I64(i64),
    F64(u64),
}

impl W {
    fn i32(self) -> i32 {
        match self {
            W::I32(v) => v,
            other => panic!("expected i32, got {other:?}"),
        }
    }
    fn i64(self) -> i64 {
        match self {
            W::I64(v) => v,
            other => panic!("expected i64, got {other:?}"),
        }
    }
    fn f64(self) -> f64 {
        match self {
            W::F64(v) => f64::from_bits(v),
            other => panic!("expected f64, got {other:?}"),
        }
    }
    fn zero(t: ValType) -> W {
        match t {
            ValType::I32 => W::I32(0),
            ValType::I64 => W::I64(0),
            ValType::F64 => W::F64(0),
            t => panic!("unsupported local type {t:?}"),
        }
    }
}

/// Frame addresses are modelled as `FRAME_TAG + offset`.
const FRAME_TAG: i32 = 0x4000_0000;

#[derive(Debug)]
struct Budget;

struct Interp<'a> {
    p: &'a Program,
    trace: Vec<String>,
    /// Box contents; a pointer is `index + 1`.
    heap: Vec<i64>,
    exc: Option<i64>,
    steps: u64,
}

const HDR_BOX: i64 = 1;

impl Interp<'_> {
    fn alloc(&mut self, v: i64) -> i32 {
        self.heap.push(v);
        self.heap.len() as i32
    }

    fn unbox(&self, h: i64, p: i64) -> i64 {
        match h {
            0 => p,
            HDR_BOX => self.heap[(p as usize) - 1],
            _ => panic!("unbox: bad header {h}"),
        }
    }

    fn func_index(&self, id: FuncId) -> Option<usize> {
        self.p.funcs.iter().position(|f| f.id == id)
    }

    /// Calls an import; returns its results.
    fn import(&mut self, id: FuncId, args: &[W], scratch: &mut HashMap<u32, i64>) -> Vec<W> {
        let m = self.p.mock;
        let three = |v: i64| v.wrapping_mul(3).wrapping_add(1);
        if id == m.trace {
            self.trace.push(args[0].i64().to_string());
            vec![]
        } else if id == m.unbox {
            vec![W::I64(self.unbox(args[0].i64(), args[1].i64()))]
        } else if id == m.get {
            let p = args[0].i32();
            assert!(p > 0, "get(null)");
            vec![W::I64(self.heap[(p as usize) - 1])]
        } else if id == m.catch_ {
            let c = self.exc.take().expect("catch_ without an exception");
            vec![W::I64(c)]
        } else if id == m.alloc {
            vec![W::I32(self.alloc(args[0].i64()))]
        } else if id == m.gc {
            vec![]
        } else if id == m.suspend_int || id == m.maybe_suspend {
            vec![W::I64(three(args[0].i64()))]
        } else if id == m.suspend_val {
            let r = three(args[0].i64());
            if r % 2 != 0 {
                let p = self.alloc(r);
                vec![W::I64(HDR_BOX), W::I64(i64::from(p))]
            } else {
                vec![W::I64(0), W::I64(r)]
            }
        } else if id == m.suspend_i32 {
            vec![W::I32(three(args[0].i64()) as i32)]
        } else if id == m.suspend_f64 {
            vec![W::F64(three(args[0].i64()) as u64)]
        } else if id == m.suspend_out {
            let off = (args[1].i32() - FRAME_TAG) as u32;
            scratch.insert(off, 0);
            scratch.insert(off + 8, three(args[0].i64()));
            vec![]
        } else if id == m.suspend_throw {
            self.exc = Some(args[0].i64());
            vec![W::I64(0)]
        } else if id == m.throw_if {
            if (args[0].i64() as u64).is_multiple_of(5) {
                self.exc = Some(args[0].i64());
            }
            vec![]
        } else {
            panic!("interpreter: unknown import {id:?}")
        }
    }

    fn call(&mut self, id: FuncId, args: &[W]) -> Result<Vec<W>, Budget> {
        match self.func_index(id) {
            Some(fi) => self.run(fi, args),
            None => {
                let mut dummy = HashMap::new();
                Ok(self.import(id, args, &mut dummy))
            }
        }
    }

    fn operand(locals: &[W], o: &Operand) -> W {
        match *o {
            Operand::Local(l) => locals[l.index() as usize],
            Operand::I32(v) => W::I32(v),
            Operand::I64(v) => W::I64(v),
            Operand::F64(v) => W::F64(v.to_bits()),
            Operand::FrameAddr(off) => W::I32(FRAME_TAG + off as i32),
            Operand::IncomingFp => W::I32(0),
            // The generator never emits the worker operand; the interpreter has no worker.
            Operand::Worker => unreachable!("generator does not emit Operand::Worker"),
        }
    }

    fn run(&mut self, fi: usize, args: &[W]) -> Result<Vec<W>, Budget> {
        let p = self.p;
        let f = &p.funcs[fi];
        let mut locals: Vec<W> = f.local_types.iter().map(|&t| W::zero(t)).collect();
        // args[0] is fp.
        for (k, a) in args.iter().enumerate().skip(1) {
            locals[k] = *a;
        }
        let mut scratch: HashMap<u32, i64> = HashMap::new();
        let _ = f.scratch;
        let mut b = f.entry;
        loop {
            self.steps += 1;
            if self.steps > 50_000 {
                return Err(Budget);
            }
            let blk = &f.blocks[b];
            let mut st: Vec<W> = Vec::new();
            for inst in &blk.insts {
                match inst {
                    Inst::Wasm(i) => match i {
                        I::LocalGet(l) => st.push(locals[*l as usize]),
                        I::LocalSet(l) => locals[*l as usize] = st.pop().unwrap(),
                        I::I64Const(v) => st.push(W::I64(*v)),
                        I::I32Const(v) => st.push(W::I32(*v)),
                        I::I64Add | I::I64Sub | I::I64Mul | I::I64Xor | I::I64And | I::I64GtS => {
                            let b2 = st.pop().unwrap().i64();
                            let a2 = st.pop().unwrap().i64();
                            st.push(match i {
                                I::I64Add => W::I64(a2.wrapping_add(b2)),
                                I::I64Sub => W::I64(a2.wrapping_sub(b2)),
                                I::I64Mul => W::I64(a2.wrapping_mul(b2)),
                                I::I64Xor => W::I64(a2 ^ b2),
                                I::I64And => W::I64(a2 & b2),
                                _ => W::I32(i32::from(a2 > b2)),
                            });
                        }
                        I::I32WrapI64 => {
                            let a2 = st.pop().unwrap().i64();
                            st.push(W::I32(a2 as i32));
                        }
                        I::I64ExtendI32S => {
                            let a2 = st.pop().unwrap().i32();
                            st.push(W::I64(i64::from(a2)));
                        }
                        I::F64ConvertI64S => {
                            let a2 = st.pop().unwrap().i64();
                            st.push(W::F64((a2 as f64).to_bits()));
                        }
                        I::I64ReinterpretF64 => {
                            let a2 = st.pop().unwrap();
                            let W::F64(bits) = a2 else { panic!() };
                            st.push(W::I64(bits as i64));
                        }
                        I::I64TruncSatF64S => {
                            let a2 = st.pop().unwrap().f64();
                            st.push(W::I64(a2 as i64));
                        }
                        I::Select => {
                            let c = st.pop().unwrap().i32();
                            let y = st.pop().unwrap();
                            let x = st.pop().unwrap();
                            st.push(if c != 0 { x } else { y });
                        }
                        I::I64Load(ma) => {
                            let a2 = st.pop().unwrap().i32();
                            let off = (a2 - FRAME_TAG) as u32 + ma.offset as u32;
                            st.push(W::I64(*scratch.get(&off).unwrap_or(&0)));
                        }
                        other => panic!("interpreter: unsupported {other:?}"),
                    },
                    Inst::FrameAddr(off) => st.push(W::I32(FRAME_TAG + *off as i32)),
                    Inst::Call(id) => {
                        let ty = self.import_arity(*id);
                        let at = st.len() - ty;
                        let a: Vec<W> = st.split_off(at);
                        let r = self.import(*id, &a, &mut scratch);
                        st.extend(r);
                    }
                    other => panic!("interpreter: unsupported {other:?}"),
                }
            }
            assert!(st.is_empty(), "block leaves values on the stack");
            match &blk.term {
                Terminator::Goto(t) => b = t.index(),
                Terminator::Branch {
                    cond,
                    then_block,
                    else_block,
                } => {
                    b = if locals[cond.index() as usize].i32() != 0 {
                        then_block.index()
                    } else {
                        else_block.index()
                    };
                }
                Terminator::Switch {
                    index,
                    targets,
                    default,
                } => {
                    let i = locals[index.index() as usize].i32() as u32 as usize;
                    b = targets.get(i).unwrap_or(default).index();
                }
                Terminator::Return(ops) => {
                    return Ok(ops.iter().map(|o| Self::operand(&locals, o)).collect());
                }
                Terminator::TailCall { callee, args } => {
                    let Callee::Direct(id) = callee else { panic!() };
                    let a: Vec<W> = args.iter().map(|o| Self::operand(&locals, o)).collect();
                    return self.call(*id, &a);
                }
                Terminator::Unreachable => panic!("interpreter reached unreachable"),
                Terminator::Safepoint(sc) => {
                    let Callee::Direct(id) = sc.callee else {
                        panic!()
                    };
                    let a: Vec<W> = sc.args.iter().map(|o| Self::operand(&locals, o)).collect();
                    let r = match self.func_index(id) {
                        Some(fi2) => self.run(fi2, &a)?,
                        None => self.import(id, &a, &mut scratch),
                    };
                    for (l, v) in sc.results.iter().zip(r) {
                        locals[l.index() as usize] = v;
                    }
                    if self.exc.is_some() {
                        assert!(sc.effects.may_throw, "undeclared exception");
                        b = sc.on_exception.unwrap().index();
                    } else {
                        b = sc.next.index();
                    }
                }
            }
        }
    }

    fn import_arity(&self, id: FuncId) -> usize {
        let m = self.p.mock;
        if id == m.trace || id == m.get {
            1
        } else if id == m.unbox {
            2
        } else if id == m.catch_ {
            0
        } else {
            panic!("interpreter: non-safepoint call to {id:?}")
        }
    }
}

const INPUTS: [i64; 4] = [0, 1, 6, -13];

fn check(seeds: std::ops::Range<u64>, opts: Opts, stress: &[bool], min_run: usize) {
    let mut cases = Vec::new();
    let mut expected = Vec::new();
    for seed in seeds {
        let (p, module) = generate(seed, opts);
        let mut exp = Vec::new();
        let mut ok = true;
        for &n in &INPUTS {
            let mut it = Interp {
                p: &p,
                trace: Vec::new(),
                heap: Vec::new(),
                exc: None,
                steps: 0,
            };
            match it.run(0, &[W::I32(0), W::I64(n)]) {
                Ok(r) => {
                    let res = match it.exc {
                        Some(c) => Err(c),
                        None => Ok(r[0].i64()),
                    };
                    exp.push((res, it.trace));
                }
                Err(Budget) => ok = false,
            }
        }
        if !ok {
            continue;
        }
        for &gc_stress in stress {
            cases.push(Case {
                module: module.clone(),
                gc_stress,
                calls: INPUTS
                    .iter()
                    .map(|&n| CallSpec::i64("main", &[n]))
                    .collect(),
            });
            expected.push((seed, gc_stress, exp.clone()));
        }
    }
    assert!(cases.len() >= min_run, "only {} cases ran", cases.len());
    let outcomes = run_cases(&cases);
    let mut failures = Vec::new();
    // The generated set must exercise suspension and collection at all.
    let (mut suspends, mut gcs) = (0, 0);
    for o in outcomes.iter().flatten().flatten() {
        suspends += o.suspends;
        gcs += o.gcs;
    }
    assert!(
        suspends > 0 && gcs > 0,
        "{suspends} suspensions, {gcs} collections"
    );
    for ((seed, stress, exp), outs) in expected.iter().zip(&outcomes) {
        for ((n, (want, want_trace)), got) in INPUTS.iter().zip(exp).zip(outs) {
            let what = format!("seed {seed} stress {stress} main({n})");
            match got {
                Err(e) => {
                    failures.push(format!("{what}: error {}", e.lines().next().unwrap_or("")));
                }
                Ok(got) => {
                    let got_res = match &got.exception {
                        Some(c) => Err(c.clone()),
                        None => Ok(got.results.first().cloned().unwrap_or_default()),
                    };
                    let want_res = match want {
                        Ok(v) => Ok(v.to_string()),
                        Err(c) => Err(c.to_string()),
                    };
                    if got_res != want_res || &got.trace != want_trace {
                        failures.push(format!(
                            "{what}: want {want_res:?} trace {want_trace:?}, got {got_res:?} trace {:?}",
                            got.trace
                        ));
                    }
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        failures
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

const BASE: Opts = Opts {
    funcs: 3,
    blocks: 8,
    stmts: 4,
    ballast: 0,
    frame_for_every_call: true,
    huge_switch: false,
};

#[test]
fn ir_fuzz_small_functions() {
    check(0..300, BASE, &[false, true], 300);
}

#[test]
fn ir_fuzz_many_blocks_and_huge_switches() {
    let opts = Opts {
        funcs: 2,
        blocks: 30,
        stmts: 2,
        huge_switch: true,
        ..BASE
    };
    check(10_000..10_120, opts, &[false, true], 120);
}

#[test]
fn ir_fuzz_without_frames_for_every_call() {
    let opts = Opts {
        frame_for_every_call: false,
        ..BASE
    };
    check(20_000..20_200, opts, &[true], 150);
}

/// Hundreds of `Value` locals live across every site: frame offsets need
/// two- and three-byte LEBs, and every one is a root at every collection.
#[test]
fn ir_fuzz_large_frames() {
    let opts = Opts {
        funcs: 2,
        blocks: 5,
        stmts: 2,
        ballast: 1100,
        ..BASE
    };
    check(30_000..30_006, opts, &[true], 6);
}
