//! Adversarial tests of site planning, frames, and suspension: IR shapes
//! that a front end rarely produces but the IR permits, each checked by
//! running the module in Node against the mock runtime or by inspecting the
//! encoder's output.

#![allow(
    clippy::many_single_char_names,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

mod common;

use baml_wasm::{
    Callee, Effects, EmitError, Inst, LocalClass, ModuleBases, ModuleBuilder, Operand, ParamKind,
    ResumeDelivery, SafepointCall, Terminator, validate_module,
};
use common::*;
use wasm_encoder::{Instruction as I, ValType};

const P_I64: [ParamKind; 1] = [ParamKind::Scalar(ValType::I64)];

/// A call whose result is only the payload half of a `Value` pair while the
/// header half is live across the call. The reload after the call must not
/// overwrite the result with the payload saved before the call, on the
/// direct path or on the resume path.
///
/// `f(n) = { v = (0, 5); v.payload = maybe_suspend(n); trace(v.header); v.payload }`
#[test]
fn partial_value_result_is_not_clobbered_by_reload() {
    for effects in [ALLOC, SUSPEND] {
        let mut mb = builder();
        let mock = Mock::declare(&mut mb);
        let f = mb.declare_function("f", &P_I64, &[ValType::I64]);
        let mut fb = Fb::new(mb.new_function(f));
        fb.f.set_overflow(mock.overflow());
        let n = fb.f.param(0)[0];
        let v = fb.f.new_value_local();
        fb.i64c(0).set(v.header).i64c(5).set(v.payload);
        let resume = if effects.may_suspend {
            ResumeDelivery::I64(v.payload)
        } else {
            ResumeDelivery::None
        };
        fb.safepoint(
            mock.maybe_suspend,
            vec![Operand::Local(n)],
            vec![v.payload],
            effects,
            resume,
            None,
        );
        fb.get(v.header).call(mock.trace);
        fb.term(Terminator::Return(vec![Operand::Local(v.payload)]));
        mb.define_function(f, fb.finish()).unwrap();
        mb.export_function(f, "f");
        let m = mb.finish().unwrap();
        // maybe_suspend(3) returns 10 at once; maybe_suspend(7) suspends
        // (unless the call is declared non-suspending, in which case only
        // the direct path is exercised) and resumes with 22.
        let mut calls = vec![CallSpec::i64("f", &[3])];
        if effects.may_suspend {
            calls.push(CallSpec::i64("f", &[7]));
        }
        let out = run_one(m, true, calls);
        assert_eq!(out[0].results, ["10"], "direct path, effects {effects:?}");
        assert_eq!(out[0].trace, ["0"]);
        if effects.may_suspend {
            assert_eq!(out[1].mode, "resumed");
            assert_eq!(out[1].results, ["22"], "resume path");
        }
    }
}

/// One function with 400 suspendable sites in a chain (a 400-way resume
/// `br_table`, site ids past one LEB byte), each adding its resume value to
/// an accumulator that is live across every site, with a reference and a
/// `Value` live across all of them under collection stress.
#[test]
fn hundreds_of_suspendable_sites_in_one_function() {
    const SITES: i64 = 400;
    let mut mb = builder();
    let mock = Mock::declare(&mut mb);
    let f = mb.declare_function("f", &P_I64, &[ValType::I64]);
    let mut fb = Fb::new(mb.new_function(f));
    fb.f.set_overflow(mock.overflow());
    let n = fb.f.param(0)[0];
    let acc = fb.f.new_local(ValType::I64, LocalClass::Scalar);
    let t = fb.f.new_local(ValType::I64, LocalClass::Scalar);
    let r = fb.f.new_local(ValType::I32, LocalClass::RawRef);
    let v = fb.f.new_value_local();
    fb.alloc(&mock, Operand::I64(1000), r);
    fb.safepoint(
        mock.suspend_val,
        vec![Operand::I64(2)], // 7, odd: boxed
        vec![v.header, v.payload],
        SUSPEND,
        ResumeDelivery::Value {
            header: v.header,
            payload: v.payload,
        },
        None,
    );
    for k in 0..SITES {
        // Alternate the always-suspending and the sometimes-immediate import.
        let callee = if k % 2 == 0 {
            mock.suspend_int
        } else {
            mock.maybe_suspend
        };
        fb.get(n).i64c(k).i(I::I64Add).set(t);
        fb.safepoint(
            callee,
            vec![Operand::Local(t)],
            vec![t],
            SUSPEND,
            ResumeDelivery::I64(t),
            None,
        );
        fb.get(acc).get(t).i(I::I64Add).set(acc);
    }
    fb.get(r).call(mock.get).get(acc).i(I::I64Add).set(acc);
    fb.get(v.header)
        .get(v.payload)
        .call(mock.unbox)
        .get(acc)
        .i(I::I64Add)
        .set(acc);
    fb.term(Terminator::Return(vec![Operand::Local(acc)]));
    mb.define_function(f, fb.finish()).unwrap();
    mb.export_function(f, "f");
    let m = mb.finish().unwrap();
    assert_eq!(i64::from(m.site_count), SITES + 2);
    let expect = |n: i64| -> i64 { (0..SITES).map(|k| (n + k) * 3 + 1).sum::<i64>() + 1000 + 7 };
    for stress in [false, true] {
        let out = run_one(
            m.clone(),
            stress,
            vec![CallSpec::i64("f", &[0]), CallSpec::i64("f", &[5])],
        );
        assert_eq!(out[0].results, [expect(0).to_string()], "stress {stress}");
        assert_eq!(out[1].results, [expect(5).to_string()], "stress {stress}");
        assert!(out[0].suspends >= 201);
    }
}

/// Mutual recursion through frames of two sizes (16 and 80 bytes) to
/// exactly the stack limit and one frame beyond, with a suspension in the
/// deepest frame so that the whole chain is resumed frame by frame.
///
/// ```text
/// a(n) = n == 0 ? suspend_int(0) : b(n - 1) + 1
/// b(n) = n == 0 ? suspend_int(0) : a(n - 1) + 1   (b has 64 bytes of scratch)
/// ```
#[test]
fn mutual_recursion_to_exactly_the_stack_limit() {
    let mut mb = builder();
    let mock = Mock::declare(&mut mb);
    let a = mb.declare_function("a", &P_I64, &[ValType::I64]);
    let b = mb.declare_function("b", &P_I64, &[ValType::I64]);
    for (me, other, scratch) in [(a, b, 0), (b, a, 64)] {
        let mut fb = Fb::new(mb.new_function(me));
        fb.f.set_overflow(mock.overflow());
        if scratch > 0 {
            fb.f.reserve_scratch(scratch, 16);
        }
        let prop = propagate_block(&mut fb.f);
        let n = fb.f.param(0)[0];
        let c = fb.f.new_local(ValType::I32, LocalClass::Scalar);
        let x = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        let (base, step) = (fb.block(), fb.block());
        fb.get(n).i(I::I64Eqz).set(c);
        fb.term(Terminator::Branch {
            cond: c,
            then_block: base,
            else_block: step,
        });
        fb.at(base);
        fb.safepoint(
            mock.suspend_int,
            vec![Operand::I64(0)],
            vec![x],
            SUSPEND,
            ResumeDelivery::I64(x),
            None,
        );
        fb.term(Terminator::Return(vec![Operand::Local(x)]));
        fb.at(step).get(n).i64c(1).i(I::I64Sub).set(x);
        fb.call_baml(other, vec![Operand::Local(x)], x, prop);
        fb.get(x).i64c(1).i(I::I64Add).set(x);
        fb.term(Terminator::Return(vec![Operand::Local(x)]));
        mb.define_function(me, fb.finish()).unwrap();
    }
    mb.export_function(a, "a");
    let m = mb.finish().unwrap();
    let (sa, sb) = (
        m.function("a").unwrap().frame_size,
        m.function("b").unwrap().frame_size,
    );
    assert_eq!((sa, sb), (16, 80));
    // a(n) uses frames a, b, a, ... : n + 1 frames.
    let depth = |n: u32| -> u32 { (0..=n).map(|k| if k % 2 == 0 { sa } else { sb }).sum() };
    let n = 301;
    let exact = STACK_HI - depth(n);
    let call = |limit: u32| CallSpec {
        stack_limit: Some(limit),
        ..CallSpec::i64("a", &[i64::from(n)])
    };
    let out = run_one(m, true, vec![call(exact), call(exact + 1), call(exact - 1)]);
    assert_eq!(out[0].exception, None);
    assert_eq!(out[0].results, [(1 + i64::from(n)).to_string()]);
    assert_eq!(out[0].mode, "resumed");
    assert_eq!(out[1].exception.as_deref(), Some("-999"));
    assert_eq!(out[2].results, [(1 + i64::from(n)).to_string()]);
}

/// A function with one suspendable site, for the checks below.
fn one_site_module(bases: ModuleBases, data: usize) -> Result<baml_wasm::EncodedModule, EmitError> {
    let mut mb = ModuleBuilder::new(config(), bases);
    let mock = Mock::declare(&mut mb);
    if data > 0 {
        mb.add_data(&vec![7u8; data], 16);
    }
    let f = mb.declare_function("f", &P_I64, &[ValType::I64]);
    let mut fb = Fb::new(mb.new_function(f));
    fb.f.set_overflow(mock.overflow());
    let n = fb.f.param(0)[0];
    for _ in 0..2 {
        fb.safepoint(
            mock.suspend_int,
            vec![Operand::Local(n)],
            vec![n],
            SUSPEND,
            ResumeDelivery::I64(n),
            None,
        );
    }
    fb.term(Terminator::Return(vec![Operand::Local(n)]));
    mb.define_function(f, fb.finish()).unwrap();
    mb.export_function(f, "f");
    mb.finish()
}

/// Bases at the top of their ranges must give an error or a valid module,
/// never a panic or an invalid module.
#[test]
fn extreme_bases_are_errors_not_panics() {
    let cases = [
        (
            "site ids past u32::MAX",
            ModuleBases {
                site_base: u32::MAX,
                ..bases()
            },
            0,
        ),
        (
            "table slots past u32::MAX",
            ModuleBases {
                table_base: u32::MAX,
                ..bases()
            },
            0,
        ),
        (
            "data past 4 GiB",
            ModuleBases {
                data_base: 0xFFFF_FF00,
                ..bases()
            },
            4096,
        ),
    ];
    for (what, b, data) in cases {
        let Ok(r) = std::panic::catch_unwind(|| one_site_module(b, data)) else {
            panic!("{what}: the emitter panicked");
        };
        // An error is fine; a module must be valid.
        if let Ok(m) = r
            && let Err(e) = validate_module(&m.bytes)
        {
            panic!("{what}: the emitter returned an invalid module: {e}");
        }
    }
}

/// Reading the incoming `fp` through an operand or as a branch condition is
/// rejected like `local.get` of it: in resume mode its low bit is set, so a
/// callee passed `fp` instead of `FrameAddr(0)` would start in resume mode.
#[test]
fn incoming_fp_operands_are_rejected() {
    type Build = fn(&mut Fb, &Mock, baml_wasm::LocalId, baml_wasm::FuncId);
    let cases: [(&str, Build); 2] = [
        ("fp passed as a callee's fp", |fb, mock, fp, f| {
            let x = fb.f.new_local(ValType::I64, LocalClass::Scalar);
            let prop = propagate_block(&mut fb.f);
            fb.safepoint(
                mock.suspend_int,
                vec![Operand::I64(1)],
                vec![x],
                SUSPEND,
                ResumeDelivery::I64(x),
                None,
            );
            let next = fb.block();
            fb.term(Terminator::Safepoint(Box::new(SafepointCall {
                callee: Callee::Direct(f),
                args: vec![Operand::Local(fp), Operand::Local(x)],
                results: vec![x],
                effects: Effects::ALL,
                resume: ResumeDelivery::I64(x),
                next,
                on_exception: Some(prop),
            })));
            fb.at(next)
                .term(Terminator::Return(vec![Operand::Local(x)]));
        }),
        ("branch on fp", |fb, _, fp, _| {
            let (t, e) = (fb.block(), fb.block());
            fb.term(Terminator::Branch {
                cond: fp,
                then_block: t,
                else_block: e,
            });
            fb.at(t).term(Terminator::Return(vec![Operand::I64(1)]));
            fb.at(e).term(Terminator::Return(vec![Operand::I64(0)]));
        }),
    ];
    for (what, build) in cases {
        let mut mb = builder();
        let mock = Mock::declare(&mut mb);
        let f = mb.declare_function("f", &P_I64, &[ValType::I64]);
        let mut fb = Fb::new(mb.new_function(f));
        fb.f.set_overflow(mock.overflow());
        let fp = fp_local();
        build(&mut fb, &mock, fp, f);
        mb.define_function(f, fb.finish()).unwrap();
        match mb.finish() {
            Err(EmitError::InvalidIr { .. }) => {}
            other => panic!("{what}: expected InvalidIr, got {:?}", other.map(|_| ())),
        }
    }
}

/// The `fp` parameter of a BAML function is local 0. `LocalId` has no
/// public constructor; the frame local of a raw-ABI function without
/// parameters is also local 0.
fn fp_local() -> baml_wasm::LocalId {
    let raw = baml_wasm::Function::new("r", baml_wasm::FunctionAbi::Raw, &[], &[]);
    let zero = raw.frame_local();
    assert_eq!(zero.index(), 0);
    zero
}

/// A safepoint in the stack-overflow block would store a site id and
/// spills at `my`, which is below `worker.stack_limit`: outside the task
/// stack. Planning must reject it.
#[test]
fn site_in_overflow_block_is_rejected() {
    let mut mb = builder();
    let mock = Mock::declare(&mut mb);
    let f = mb.declare_function("f", &P_I64, &[ValType::I64]);
    let mut fb = Fb::new(mb.new_function(f));
    let r = fb.f.new_local(ValType::I32, LocalClass::RawRef);
    let ov = fb.block();
    fb.at(ov).call(mock.stack_overflow);
    fb.alloc(&mock, Operand::I64(1), r);
    fb.get(r).call(mock.get).call(mock.trace);
    fb.term(Terminator::Return(vec![Operand::I64(-1)]));
    fb.f.set_overflow(baml_wasm::OverflowAction::Block(ov));
    fb.at(fb.f.entry());
    fb.safepoint(mock.gc, vec![], vec![], ALLOC, ResumeDelivery::None, None);
    fb.term(Terminator::Return(vec![Operand::I64(0)]));
    mb.define_function(f, fb.finish()).unwrap();
    match mb.finish() {
        Err(EmitError::InvalidIr { .. }) => {}
        other => panic!("expected InvalidIr, got {:?}", other.map(|_| ())),
    }
}

/// Frame addresses outside the reserved scratch space (or in a function
/// without scratch, where `my` is the caller's frame) would overwrite the
/// frame header, spill slots, or the caller's frame.
#[test]
fn frame_addresses_outside_scratch_are_rejected() {
    type Build = fn(&mut Fb, &Mock);
    let cases: [(&str, Build); 3] = [
        ("FrameAddr without scratch", |fb, _| {
            fb.i(Inst::FrameAddr(16))
                .i64c(5)
                .i(I::I64Store(wasm_encoder::MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                }))
                .term(Terminator::Return(vec![Operand::I64(0)]));
        }),
        ("FrameAddr past scratch", |fb, _| {
            fb.f.reserve_scratch(16, 16);
            fb.i(Inst::FrameAddr(48))
                .i(I::Drop)
                .term(Terminator::Return(vec![Operand::I64(0)]));
        }),
        ("ToFrame past scratch", |fb, mock| {
            let sc = fb.f.reserve_scratch(8, 8);
            fb.safepoint(
                mock.suspend_out,
                vec![Operand::I64(1), Operand::FrameAddr(sc)],
                vec![],
                SUSPEND,
                ResumeDelivery::ToFrame(sc),
                None,
            );
            fb.term(Terminator::Return(vec![Operand::I64(0)]));
        }),
    ];
    for (what, build) in cases {
        let mut mb = builder();
        let mock = Mock::declare(&mut mb);
        let f = mb.declare_function("f", &P_I64, &[ValType::I64]);
        let mut fb = Fb::new(mb.new_function(f));
        fb.f.set_overflow(mock.overflow());
        build(&mut fb, &mock);
        mb.define_function(f, fb.finish()).unwrap();
        match mb.finish() {
            Err(EmitError::InvalidIr { .. }) => {}
            other => panic!("{what}: expected InvalidIr, got {:?}", other.map(|_| ())),
        }
    }
}

/// Thunks of a zero-result function and of a multi-result function boxed
/// by `ResultBox::Call`, both resumed after suspending.
///
/// ```text
/// g(n) = { x = suspend_int(n); trace(x) }            (no results)
/// h(n) = { x = suspend_int(n); (3, x) }               (i32, i64), boxed as (0, 10 * x + 3)
/// main(n) = { r = alloc(n); g(n + 1); get(r) + 1 }
/// ```
#[test]
fn zero_and_multi_result_thunks() {
    let mut mb = builder();
    let mock = Mock::declare(&mut mb);
    let boxer = mb.declare_raw_function(
        "box",
        &[ValType::I32, ValType::I64],
        &[ValType::I64, ValType::I64],
    );
    let g = mb.declare_function("g", &P_I64, &[]);
    let h = mb.declare_function("h", &P_I64, &[ValType::I32, ValType::I64]);
    let main = mb.declare_function("main", &P_I64, &[ValType::I64]);

    let mut fb = Fb::new(mb.new_function(boxer));
    let (a, b) = (fb.f.param(0)[0], fb.f.param(1)[0]);
    let p = fb.f.new_local(ValType::I64, LocalClass::Scalar);
    fb.get(b)
        .i64c(10)
        .i(I::I64Mul)
        .get(a)
        .i(I::I64ExtendI32U)
        .i(I::I64Add)
        .set(p);
    fb.term(Terminator::Return(vec![Operand::I64(0), Operand::Local(p)]));
    mb.define_function(boxer, fb.finish()).unwrap();

    for (id, multi) in [(g, false), (h, true)] {
        let mut fb = Fb::new(mb.new_function(id));
        fb.f.set_overflow(mock.overflow());
        let n = fb.f.param(0)[0];
        let x = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        fb.safepoint(
            mock.suspend_int,
            vec![Operand::Local(n)],
            vec![x],
            SUSPEND,
            ResumeDelivery::I64(x),
            None,
        );
        if multi {
            fb.f.set_result_box(baml_wasm::ResultBox::Call(boxer));
            fb.term(Terminator::Return(vec![Operand::I32(3), Operand::Local(x)]));
        } else {
            fb.get(x).call(mock.trace);
            fb.term(Terminator::Return(vec![]));
        }
        mb.define_function(id, fb.finish()).unwrap();
    }

    let mut fb = Fb::new(mb.new_function(main));
    fb.f.set_overflow(mock.overflow());
    let prop = propagate_block(&mut fb.f);
    let n = fb.f.param(0)[0];
    let r = fb.f.new_local(ValType::I32, LocalClass::RawRef);
    let t = fb.f.new_local(ValType::I64, LocalClass::Scalar);
    fb.alloc(&mock, Operand::Local(n), r);
    fb.get(n).i64c(1).i(I::I64Add).set(t);
    fb.safepoint(
        g,
        vec![Operand::FrameAddr(0), Operand::Local(t)],
        vec![],
        Effects::ALL,
        ResumeDelivery::None,
        Some(prop),
    );
    fb.get(r).call(mock.get).i64c(1).i(I::I64Add).set(t);
    fb.term(Terminator::Return(vec![Operand::Local(t)]));
    mb.define_function(main, fb.finish()).unwrap();
    mb.export_function(main, "main");
    mb.export_function(h, "h");
    let m = mb.finish().unwrap();
    let out = run_one(
        m,
        true,
        vec![
            CallSpec::i64("main", &[4]),
            CallSpec {
                result: ResultKind::Value,
                ..CallSpec::i64("h", &[7])
            },
        ],
    );
    assert_eq!(out[0].mode, "resumed");
    assert_eq!(out[0].results, ["5"]);
    assert_eq!(out[0].trace, ["16"]);
    assert_eq!(out[1].mode, "resumed");
    assert_eq!(out[1].results, ["0", "223"]);
}

/// A function with `n` sequential sites, each adding its result to an
/// accumulator live across all of them.
fn long_chain(n: i64, suspend: bool) -> baml_wasm::EncodedModule {
    let mut mb = builder();
    let mock = Mock::declare(&mut mb);
    let f = mb.declare_function("f", &P_I64, &[ValType::I64]);
    let mut fb = Fb::new(mb.new_function(f));
    fb.f.set_overflow(mock.overflow());
    let acc = fb.f.new_local(ValType::I64, LocalClass::Scalar);
    let t = fb.f.new_local(ValType::I64, LocalClass::Scalar);
    for k in 0..n {
        if suspend {
            fb.safepoint(
                mock.maybe_suspend,
                vec![Operand::I64(3 * k)],
                vec![t],
                SUSPEND,
                ResumeDelivery::I64(t),
                None,
            );
        } else {
            let r = fb.f.new_local(ValType::I32, LocalClass::RawRef);
            fb.alloc(&mock, Operand::I64(k), r);
            fb.get(r).call(mock.get).set(t);
        }
        fb.get(acc).get(t).i(I::I64Add).set(acc);
    }
    fb.term(Terminator::Return(vec![Operand::Local(acc)]));
    mb.define_function(f, fb.finish()).unwrap();
    mb.export_function(f, "f");
    mb.finish().unwrap()
}

/// Thousands of sequential sites in one function (a large generated
/// function): planning and structuring must not overflow the compiler's
/// own stack, and the module must run. Runs on a thread with the default
/// 2 MiB test stack.
#[test]
fn thousands_of_sequential_sites() {
    for (n, suspend) in [(5000, false), (3000, true)] {
        let m = std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(move || long_chain(n, suspend))
            .unwrap()
            .join()
            .unwrap_or_else(|_| panic!("n = {n}, suspend = {suspend}: the emitter panicked"));
        let want: i64 = if suspend {
            (0..n).map(|k| 9 * k + 1).sum()
        } else {
            (0..n).sum()
        };
        let out = run_one(m, false, vec![CallSpec::i64("f", &[0])]);
        assert_eq!(
            out[0].results,
            [want.to_string()],
            "n = {n}, suspend = {suspend}"
        );
    }
}
