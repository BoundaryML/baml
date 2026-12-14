//! Random programs for differential testing: a generator, a reference
//! interpreter, and a lowering to the IR.
//!
//! A program is a list of functions `(n: i64) -> i64`. Function `i` may call
//! or tail-call only functions `j > i`, so calls terminate. Each function has
//! scalar (`S`), Value (`V`), and raw reference (`R`) variables and a fuel
//! counter that every block exit decrements; when it runs out the function
//! returns `S0 + S1 + S2`. The CFG edges are arbitrary, so the graphs are
//! often irreducible.

use baml_wasm::{
    BlockId, Callee, Effects, EncodedModule, FuncId, LocalClass, LocalId, Operand, ResumeDelivery,
    SafepointCall, Terminator, ValueLocal,
};
use wasm_encoder::{Instruction as I, ValType};

use super::{ALLOC, Fb, Mock, SUSPEND, SUSPEND_THROW, THROW, builder, propagate_block};

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    /// True with probability `p` percent.
    pub fn pct(&mut self, p: u64) -> bool {
        self.next() % 100 < p
    }
}

pub const NS: usize = 3;
pub const NV: usize = 2;
pub const NR: usize = 2;

#[derive(Clone, Copy, Debug)]
pub enum Var {
    S(usize),
    V(usize),
    R(usize),
}

#[derive(Clone, Debug)]
pub enum Expr {
    Read(Var),
    Const(i64),
    Add(Box<Expr>, Box<Expr>),
    Sub(Box<Expr>, Box<Expr>),
    Xor(Box<Expr>, Box<Expr>),
    Mul(Box<Expr>, i64),
}

#[derive(Clone, Copy, Debug)]
pub enum OnExc {
    /// Catch: `S0 = code; trace(code)`, then continue at this block (after a
    /// fuel check).
    Catch(usize),
    Propagate,
}

#[derive(Clone, Debug)]
pub enum Stmt {
    SetS(usize, Expr),
    SetV {
        d: usize,
        e: Expr,
        boxed: bool,
    },
    SetR(usize, Expr),
    Call {
        d: usize,
        f: usize,
        e: Expr,
        exc: OnExc,
    },
    SuspendInt {
        d: usize,
        e: Expr,
        maybe: bool,
    },
    SuspendVal {
        d: usize,
        e: Expr,
    },
    SuspendThrow {
        d: usize,
        e: Expr,
        exc: OnExc,
    },
    ThrowIf {
        e: Expr,
        exc: OnExc,
    },
    Trace(Expr),
    Gc,
}

#[derive(Clone, Debug)]
pub enum Term {
    Goto(usize),
    Branch(Expr, usize, usize),
    Switch(Expr, [usize; 3], usize),
    Return(Expr),
    TailCall(usize, Expr),
}

#[derive(Clone, Debug)]
pub struct LBlock {
    pub stmts: Vec<Stmt>,
    pub term: Term,
}

#[derive(Clone, Debug)]
pub struct RFunc {
    pub blocks: Vec<LBlock>,
    pub fuel: i64,
}

#[derive(Clone, Debug)]
pub struct Program {
    pub funcs: Vec<RFunc>,
    /// Whether variables `V` and `R` and safepoints are used.
    pub safepoints: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct GenOpts {
    pub safepoints: bool,
    pub funcs: usize,
    pub max_blocks: usize,
    pub max_stmts: usize,
    pub fuel: i64,
}

fn gen_var(r: &mut Rng, sp: bool) -> Var {
    if !sp {
        return Var::S(r.below(NS));
    }
    match r.below(4) {
        0 | 1 => Var::S(r.below(NS)),
        2 => Var::V(r.below(NV)),
        _ => Var::R(r.below(NR)),
    }
}

fn gen_expr(r: &mut Rng, sp: bool, depth: u32) -> Expr {
    if depth == 0 || r.pct(35) {
        return if r.pct(70) {
            Expr::Read(gen_var(r, sp))
        } else {
            Expr::Const(r.below(41) as i64 - 20)
        };
    }
    let a = Box::new(gen_expr(r, sp, depth - 1));
    match r.below(4) {
        0 => Expr::Add(a, Box::new(gen_expr(r, sp, depth - 1))),
        1 => Expr::Sub(a, Box::new(gen_expr(r, sp, depth - 1))),
        2 => Expr::Xor(a, Box::new(gen_expr(r, sp, depth - 1))),
        _ => Expr::Mul(a, r.below(7) as i64 - 3),
    }
}

pub fn generate(seed: u64, o: GenOpts) -> Program {
    let mut r = Rng::new(seed);
    let sp = o.safepoints;
    let mut funcs = Vec::new();
    for fi in 0..o.funcs {
        let nb = 1 + r.below(o.max_blocks);
        let callable = fi + 1 < o.funcs;
        let mut blocks = Vec::new();
        for _ in 0..nb {
            let exc = |r: &mut Rng| {
                if r.pct(60) {
                    OnExc::Catch(r.below(nb))
                } else {
                    OnExc::Propagate
                }
            };
            let mut stmts = Vec::new();
            for _ in 0..r.below(o.max_stmts + 1) {
                let e = gen_expr(&mut r, sp, 2);
                let s = if !sp {
                    if r.pct(25) {
                        Stmt::Trace(e)
                    } else {
                        Stmt::SetS(r.below(NS), e)
                    }
                } else {
                    match r.below(12) {
                        0 | 1 => Stmt::SetS(r.below(NS), e),
                        2 => Stmt::SetV {
                            d: r.below(NV),
                            e,
                            boxed: r.pct(60),
                        },
                        3 => Stmt::SetR(r.below(NR), e),
                        4 if callable => Stmt::Call {
                            d: r.below(NS),
                            f: fi + 1 + r.below(o.funcs - fi - 1),
                            e,
                            exc: exc(&mut r),
                        },
                        5 => Stmt::SuspendInt {
                            d: r.below(NS),
                            e,
                            maybe: r.pct(50),
                        },
                        6 => Stmt::SuspendVal { d: r.below(NV), e },
                        7 if r.pct(30) => Stmt::SuspendThrow {
                            d: r.below(NS),
                            e,
                            exc: exc(&mut r),
                        },
                        8 => Stmt::ThrowIf {
                            e,
                            exc: exc(&mut r),
                        },
                        9 => Stmt::Gc,
                        _ => Stmt::Trace(e),
                    }
                };
                stmts.push(s);
            }
            let e = gen_expr(&mut r, sp, 2);
            let term = match r.below(10) {
                0..=2 => Term::Goto(r.below(nb)),
                3..=5 => Term::Branch(e, r.below(nb), r.below(nb)),
                6 | 7 => Term::Switch(e, [r.below(nb), r.below(nb), r.below(nb)], r.below(nb)),
                8 if callable && sp && r.pct(50) => {
                    Term::TailCall(fi + 1 + r.below(o.funcs - fi - 1), e)
                }
                _ => Term::Return(e),
            };
            blocks.push(LBlock { stmts, term });
        }
        funcs.push(RFunc {
            blocks,
            fuel: o.fuel,
        });
    }
    Program {
        funcs,
        safepoints: sp,
    }
}

// ---------------------------------------------------------------------------
// Reference interpreter

pub struct Interp<'a> {
    pub p: &'a Program,
    pub trace: Vec<String>,
    pub steps: u64,
    pub budget: u64,
}

pub struct OutOfBudget;

struct Frame {
    s: [i64; NS],
    v: [i64; NV],
    r: [i64; NR],
    fuel: i64,
}

impl Frame {
    fn read(&self, v: Var) -> i64 {
        match v {
            Var::S(k) => self.s[k],
            Var::V(k) => self.v[k],
            Var::R(k) => self.r[k],
        }
    }
    fn eval(&self, e: &Expr) -> i64 {
        match e {
            Expr::Read(v) => self.read(*v),
            Expr::Const(c) => *c,
            Expr::Add(a, b) => self.eval(a).wrapping_add(self.eval(b)),
            Expr::Sub(a, b) => self.eval(a).wrapping_sub(self.eval(b)),
            Expr::Xor(a, b) => self.eval(a) ^ self.eval(b),
            Expr::Mul(a, c) => self.eval(a).wrapping_mul(*c),
        }
    }
    fn exit_value(&self) -> i64 {
        self.s[0].wrapping_add(self.s[1]).wrapping_add(self.s[2])
    }
}

/// `Ok(Ok(v))` returned `v`; `Ok(Err(c))` raised exception `c`.
pub type RunResult = Result<Result<i64, i64>, OutOfBudget>;

fn susp(v: i64) -> i64 {
    v.wrapping_mul(3).wrapping_add(1)
}

impl Interp<'_> {
    pub fn run(&mut self, fi: usize, n: i64) -> RunResult {
        let f = &self.p.funcs[fi];
        let mut fr = Frame {
            s: [0; NS],
            v: [0; NV],
            r: [0; NR],
            fuel: f.fuel,
        };
        for k in 0..NS {
            fr.s[k] = n.wrapping_add(k as i64);
        }
        if self.p.safepoints {
            fr.v[0] = n;
            fr.v[1] = n.wrapping_add(1);
            for k in 0..NR {
                fr.r[k] = n.wrapping_add(10 + k as i64);
            }
        }
        let mut cur = 0;
        'blocks: loop {
            self.steps += 1;
            if self.steps > self.budget {
                return Err(OutOfBudget);
            }
            let b = &f.blocks[cur];
            for st in &b.stmts {
                let mut raised = None;
                match st {
                    Stmt::SetS(d, e) => fr.s[*d] = fr.eval(e),
                    Stmt::SetV { d, e, .. } => fr.v[*d] = fr.eval(e),
                    Stmt::SetR(d, e) => fr.r[*d] = fr.eval(e),
                    // A call that raises still writes its result local
                    // (with zero), as the IR specifies.
                    Stmt::Call { d, f, e, exc } => match self.run(*f, fr.eval(e))? {
                        Ok(x) => fr.s[*d] = x,
                        Err(c) => {
                            fr.s[*d] = 0;
                            raised = Some((c, *exc));
                        }
                    },
                    Stmt::SuspendInt { d, e, .. } => fr.s[*d] = susp(fr.eval(e)),
                    Stmt::SuspendVal { d, e } => fr.v[*d] = susp(fr.eval(e)),
                    Stmt::SuspendThrow { d, e, exc } => {
                        raised = Some((fr.eval(e), *exc));
                        fr.s[*d] = 0;
                    }
                    Stmt::ThrowIf { e, exc } => {
                        let v = fr.eval(e);
                        if (v as u64).is_multiple_of(5) {
                            raised = Some((v, *exc));
                        }
                    }
                    Stmt::Trace(e) => self.trace.push(fr.eval(e).to_string()),
                    Stmt::Gc => {}
                }
                if let Some((c, exc)) = raised {
                    match exc {
                        OnExc::Propagate => return Ok(Err(c)),
                        OnExc::Catch(t) => {
                            fr.s[0] = c;
                            self.trace.push(c.to_string());
                            fr.fuel -= 1;
                            if fr.fuel <= 0 {
                                return Ok(Ok(fr.exit_value()));
                            }
                            cur = t;
                            continue 'blocks;
                        }
                    }
                }
            }
            match &b.term {
                Term::Return(e) => return Ok(Ok(fr.eval(e))),
                Term::TailCall(g, e) => {
                    let a = fr.eval(e);
                    return self.run(*g, a);
                }
                _ => {}
            }
            fr.fuel -= 1;
            if fr.fuel <= 0 {
                return Ok(Ok(fr.exit_value()));
            }
            cur = match &b.term {
                Term::Goto(t) => *t,
                Term::Branch(e, a, b) => {
                    if fr.eval(e) & 1 != 0 {
                        *a
                    } else {
                        *b
                    }
                }
                Term::Switch(e, ts, d) => {
                    let i = (fr.eval(e) as u64) % 3;
                    // Index 3 never occurs; the default is still a target.
                    ts.get(i as usize).copied().unwrap_or(*d)
                }
                Term::Return(_) | Term::TailCall(..) => unreachable!(),
            };
        }
    }
}

// ---------------------------------------------------------------------------
// Lowering to the IR

/// Which functions can suspend (directly or through calls and tail calls).
pub fn suspends(p: &Program) -> Vec<bool> {
    let mut out = vec![false; p.funcs.len()];
    for fi in (0..p.funcs.len()).rev() {
        let mut s = false;
        for b in &p.funcs[fi].blocks {
            for st in &b.stmts {
                match st {
                    Stmt::SuspendInt { .. }
                    | Stmt::SuspendVal { .. }
                    | Stmt::SuspendThrow { .. } => {
                        s = true;
                    }
                    Stmt::Call { f, .. } => s |= out[*f],
                    _ => {}
                }
            }
            if let Term::TailCall(g, _) = b.term {
                s |= out[g];
            }
        }
        out[fi] = s;
    }
    out
}

struct Locals {
    s: [LocalId; NS],
    v: [ValueLocal; NV],
    r: [LocalId; NR],
    fuel: LocalId,
    t64: LocalId,
    c32: LocalId,
    rtmp: LocalId,
}

fn emit_expr(fb: &mut Fb, l: &Locals, m: &Mock, e: &Expr) {
    match e {
        Expr::Read(Var::S(k)) => {
            fb.get(l.s[*k]);
        }
        Expr::Read(Var::V(k)) => {
            fb.get(l.v[*k].header).get(l.v[*k].payload).call(m.unbox);
        }
        Expr::Read(Var::R(k)) => {
            fb.get(l.r[*k]).call(m.get);
        }
        Expr::Const(c) => {
            fb.i64c(*c);
        }
        Expr::Add(a, b) | Expr::Sub(a, b) | Expr::Xor(a, b) => {
            emit_expr(fb, l, m, a);
            emit_expr(fb, l, m, b);
            fb.i(match e {
                Expr::Add(..) => I::I64Add,
                Expr::Sub(..) => I::I64Sub,
                _ => I::I64Xor,
            });
        }
        Expr::Mul(a, c) => {
            emit_expr(fb, l, m, a);
            fb.i64c(*c).i(I::I64Mul);
        }
    }
}

/// Adds the program's functions to a module; function 0 is exported as
/// `main`. Returns the encoded module.
pub fn lower(p: &Program) -> EncodedModule {
    let mut mb = builder();
    let mock = Mock::declare(&mut mb);
    let p_i64 = [baml_wasm::ParamKind::Scalar(ValType::I64)];
    let ids: Vec<FuncId> = (0..p.funcs.len())
        .map(|i| mb.declare_function(&format!("f{i}"), &p_i64, &[ValType::I64]))
        .collect();
    let susp = suspends(p);
    for (fi, rf) in p.funcs.iter().enumerate() {
        let mut fb = Fb::new(mb.new_function(ids[fi]));
        fb.f.set_overflow(mock.overflow());
        let n = fb.f.param(0)[0];
        let sc = |fb: &mut Fb| fb.f.new_local(ValType::I64, LocalClass::Scalar);
        let l = Locals {
            s: [sc(&mut fb), sc(&mut fb), sc(&mut fb)],
            v: [fb.f.new_value_local(), fb.f.new_value_local()],
            r: [
                fb.f.new_local(ValType::I32, LocalClass::RawRef),
                fb.f.new_local(ValType::I32, LocalClass::RawRef),
            ],
            fuel: sc(&mut fb),
            t64: sc(&mut fb),
            c32: fb.f.new_local(ValType::I32, LocalClass::Scalar),
            rtmp: fb.f.new_local(ValType::I32, LocalClass::RawRef),
        };
        let propagate = propagate_block(&mut fb.f);
        let entries: Vec<BlockId> = rf.blocks.iter().map(|_| fb.block()).collect();
        // Exit: return S0 + S1 + S2.
        let exit = fb.block();
        fb.at(exit)
            .get(l.s[0])
            .get(l.s[1])
            .i(I::I64Add)
            .get(l.s[2])
            .i(I::I64Add)
            .set(l.t64);
        fb.term(Terminator::Return(vec![Operand::Local(l.t64)]));

        // Prelude.
        fb.at(fb.f.entry());
        for k in 0..NS {
            fb.get(n).i64c(k as i64).i(I::I64Add).set(l.s[k]);
        }
        fb.i64c(rf.fuel).set(l.fuel);
        if p.safepoints {
            fb.i64c(0).set(l.v[0].header).get(n).set(l.v[0].payload);
            fb.get(n).i64c(1).i(I::I64Add).set(l.t64);
            fb.alloc(&mock, Operand::Local(l.t64), l.rtmp);
            fb.i64c(1)
                .set(l.v[1].header)
                .get(l.rtmp)
                .i(I::I64ExtendI32U)
                .set(l.v[1].payload);
            for k in 0..NR {
                fb.get(n).i64c(10 + k as i64).i(I::I64Add).set(l.t64);
                fb.alloc(&mock, Operand::Local(l.t64), l.r[k]);
            }
        }
        fb.goto(entries[0]);

        // `fuel -= 1; if fuel > 0 goto target else exit`, at the cursor.
        let fuel_check = |fb: &mut Fb, target: BlockId| {
            fb.get(l.fuel).i64c(1).i(I::I64Sub).set(l.fuel);
            fb.get(l.fuel).i64c(0).i(I::I64GtS).set(l.c32);
            fb.term(Terminator::Branch {
                cond: l.c32,
                then_block: target,
                else_block: exit,
            });
        };
        let exc_target = |fb: &mut Fb, exc: OnExc| -> BlockId {
            match exc {
                OnExc::Propagate => propagate,
                OnExc::Catch(t) => {
                    let h = fb.block();
                    let save = fb.cur;
                    fb.at(h)
                        .call(mock.catch_)
                        .set(l.s[0])
                        .get(l.s[0])
                        .call(mock.trace);
                    fuel_check(fb, entries[t]);
                    fb.at(save);
                    h
                }
            }
        };

        for (bi, b) in rf.blocks.iter().enumerate() {
            fb.at(entries[bi]);
            for st in &b.stmts {
                match st {
                    Stmt::SetS(d, e) => {
                        emit_expr(&mut fb, &l, &mock, e);
                        fb.set(l.s[*d]);
                    }
                    Stmt::SetV { d, e, boxed } => {
                        emit_expr(&mut fb, &l, &mock, e);
                        fb.set(l.t64);
                        if *boxed {
                            fb.alloc(&mock, Operand::Local(l.t64), l.rtmp);
                            fb.i64c(1).set(l.v[*d].header);
                            fb.get(l.rtmp).i(I::I64ExtendI32U).set(l.v[*d].payload);
                        } else {
                            fb.i64c(0)
                                .set(l.v[*d].header)
                                .get(l.t64)
                                .set(l.v[*d].payload);
                        }
                    }
                    Stmt::SetR(d, e) => {
                        emit_expr(&mut fb, &l, &mock, e);
                        fb.set(l.t64);
                        fb.alloc(&mock, Operand::Local(l.t64), l.r[*d]);
                    }
                    Stmt::Call { d, f, e, exc } => {
                        emit_expr(&mut fb, &l, &mock, e);
                        fb.set(l.t64);
                        let h = exc_target(&mut fb, *exc);
                        let next = fb.block();
                        let dst = l.s[*d];
                        fb.term(Terminator::Safepoint(Box::new(SafepointCall {
                            callee: Callee::Direct(ids[*f]),
                            args: vec![Operand::FrameAddr(0), Operand::Local(l.t64)],
                            results: vec![dst],
                            effects: Effects {
                                may_collect: true,
                                may_throw: true,
                                may_suspend: susp[*f],
                            },
                            resume: ResumeDelivery::I64(dst),
                            next,
                            on_exception: Some(h),
                        })));
                        fb.at(next);
                    }
                    Stmt::SuspendInt { d, e, maybe } => {
                        emit_expr(&mut fb, &l, &mock, e);
                        fb.set(l.t64);
                        let callee = if *maybe {
                            mock.maybe_suspend
                        } else {
                            mock.suspend_int
                        };
                        let dst = l.s[*d];
                        fb.safepoint(
                            callee,
                            vec![Operand::Local(l.t64)],
                            vec![dst],
                            SUSPEND,
                            ResumeDelivery::I64(dst),
                            None,
                        );
                    }
                    Stmt::SuspendVal { d, e } => {
                        emit_expr(&mut fb, &l, &mock, e);
                        fb.set(l.t64);
                        let v = l.v[*d];
                        fb.safepoint(
                            mock.suspend_val,
                            vec![Operand::Local(l.t64)],
                            vec![v.header, v.payload],
                            SUSPEND,
                            ResumeDelivery::Value {
                                header: v.header,
                                payload: v.payload,
                            },
                            None,
                        );
                    }
                    Stmt::SuspendThrow { d, e, exc } => {
                        emit_expr(&mut fb, &l, &mock, e);
                        fb.set(l.t64);
                        let h = exc_target(&mut fb, *exc);
                        let dst = l.s[*d];
                        fb.safepoint(
                            mock.suspend_throw,
                            vec![Operand::Local(l.t64)],
                            vec![dst],
                            SUSPEND_THROW,
                            ResumeDelivery::I64(dst),
                            Some(h),
                        );
                    }
                    Stmt::ThrowIf { e, exc } => {
                        emit_expr(&mut fb, &l, &mock, e);
                        fb.set(l.t64);
                        let h = exc_target(&mut fb, *exc);
                        fb.safepoint(
                            mock.throw_if,
                            vec![Operand::Local(l.t64)],
                            vec![],
                            THROW,
                            ResumeDelivery::None,
                            Some(h),
                        );
                    }
                    Stmt::Trace(e) => {
                        emit_expr(&mut fb, &l, &mock, e);
                        fb.call(mock.trace);
                    }
                    Stmt::Gc => {
                        fb.safepoint(mock.gc, vec![], vec![], ALLOC, ResumeDelivery::None, None);
                    }
                }
            }
            match &b.term {
                Term::Return(e) => {
                    emit_expr(&mut fb, &l, &mock, e);
                    fb.set(l.t64);
                    fb.term(Terminator::Return(vec![Operand::Local(l.t64)]));
                    continue;
                }
                Term::TailCall(g, e) => {
                    emit_expr(&mut fb, &l, &mock, e);
                    fb.set(l.t64);
                    fb.term(Terminator::TailCall {
                        callee: Callee::Direct(ids[*g]),
                        args: vec![Operand::IncomingFp, Operand::Local(l.t64)],
                    });
                    continue;
                }
                _ => {}
            }
            let t = fb.block();
            fuel_check(&mut fb, t);
            fb.at(t);
            match &b.term {
                Term::Goto(x) => fb.goto(entries[*x]),
                Term::Branch(e, a, bb) => {
                    emit_expr(&mut fb, &l, &mock, e);
                    fb.i64c(1).i(I::I64And).i(I::I32WrapI64).set(l.c32);
                    fb.term(Terminator::Branch {
                        cond: l.c32,
                        then_block: entries[*a],
                        else_block: entries[*bb],
                    });
                }
                Term::Switch(e, ts, d) => {
                    emit_expr(&mut fb, &l, &mock, e);
                    fb.i64c(3).i(I::I64RemU).i(I::I32WrapI64).set(l.c32);
                    fb.term(Terminator::Switch {
                        index: l.c32,
                        targets: ts.iter().map(|t| entries[*t]).collect(),
                        default: entries[*d],
                    });
                }
                Term::Return(_) | Term::TailCall(..) => unreachable!(),
            }
        }
        mb.define_function(ids[fi], fb.finish()).unwrap();
    }
    mb.export_function(ids[0], "main");
    mb.finish().unwrap()
}
