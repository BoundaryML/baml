//! Hand-written IR run in Node against the mock runtime: frames, spills,
//! collection, suspension, exceptions, tail calls, and stack limits.

// Test IR builders use short local names, and the random-program code casts
// small bounded test values between integer types.
#![allow(
    clippy::many_single_char_names,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

mod common;

use baml_wasm::{
    Callee, Effects, EmitError, FunctionAbi, Inst, LocalClass, Operand, OverflowAction, ParamKind,
    ResultBox, ResumeDelivery, SafepointCall, Terminator,
    site_table::{RefKind, decode_site_table},
};
use common::*;
use wasm_encoder::{Instruction as I, ValType};

const P_I64: [ParamKind; 1] = [ParamKind::Scalar(ValType::I64)];

fn lt_s(fb: &mut Fb, a: baml_wasm::LocalId, b: baml_wasm::LocalId, c: baml_wasm::LocalId) {
    fb.get(a).get(b).i(I::I64LtS).set(c);
}

fn add_to(fb: &mut Fb, dst: baml_wasm::LocalId, src: baml_wasm::LocalId) {
    fb.get(dst).get(src).i(I::I64Add).set(dst);
}

fn incr(fb: &mut Fb, l: baml_wasm::LocalId) {
    fb.get(l).i64c(1).i(I::I64Add).set(l);
}

#[test]
fn straight_line() {
    let mut mb = builder();
    let id = mb.declare_function(
        "f",
        &[
            ParamKind::Scalar(ValType::I64),
            ParamKind::Scalar(ValType::I64),
        ],
        &[ValType::I64],
    );
    let mut fb = Fb::new(mb.new_function(id));
    let (a, b) = (fb.f.param(0)[0], fb.f.param(1)[0]);
    fb.get(a).get(b).i(I::I64Mul).i64c(3).i(I::I64Add).set(a);
    fb.term(Terminator::Return(vec![Operand::Local(a)]));
    mb.define_function(id, fb.finish()).unwrap();
    mb.export_function(id, "f");
    let m = mb.finish().unwrap();
    assert_eq!(m.function("f").unwrap().frame_size, 0);
    let out = run_one(
        m,
        false,
        vec![CallSpec::i64("f", &[6, 7]), CallSpec::i64("f", &[-2, 5])],
    );
    assert_eq!(out[0].results, ["45"]);
    assert_eq!(out[1].results, ["-7"]);
}

/// sum(n) = 0 + 1 + ... + (n - 1), and a nested loop
/// nested(n) = sum over i < n, j < i of i * j.
#[test]
fn loops_and_nested_loops() {
    let mut mb = builder();
    let sum = mb.declare_function("sum", &P_I64, &[ValType::I64]);
    {
        let mut fb = Fb::new(mb.new_function(sum));
        let n = fb.f.param(0)[0];
        let i = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        let s = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        let c = fb.f.new_local(ValType::I32, LocalClass::Scalar);
        let (head, body, exit) = (fb.block(), fb.block(), fb.block());
        fb.goto(head);
        fb.at(head);
        lt_s(&mut fb, i, n, c);
        fb.term(Terminator::Branch {
            cond: c,
            then_block: body,
            else_block: exit,
        });
        fb.at(body);
        add_to(&mut fb, s, i);
        incr(&mut fb, i);
        fb.goto(head);
        fb.at(exit)
            .term(Terminator::Return(vec![Operand::Local(s)]));
        mb.define_function(sum, fb.finish()).unwrap();
    }
    let nested = mb.declare_function("nested", &P_I64, &[ValType::I64]);
    {
        let mut fb = Fb::new(mb.new_function(nested));
        let n = fb.f.param(0)[0];
        let i = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        let j = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        let s = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        let c = fb.f.new_local(ValType::I32, LocalClass::Scalar);
        let (ohead, iinit, ihead, ibody, onext, exit) = (
            fb.block(),
            fb.block(),
            fb.block(),
            fb.block(),
            fb.block(),
            fb.block(),
        );
        fb.goto(ohead);
        fb.at(ohead);
        lt_s(&mut fb, i, n, c);
        fb.term(Terminator::Branch {
            cond: c,
            then_block: iinit,
            else_block: exit,
        });
        fb.at(iinit).i64c(0).set(j).goto(ihead);
        fb.at(ihead);
        lt_s(&mut fb, j, i, c);
        fb.term(Terminator::Branch {
            cond: c,
            then_block: ibody,
            else_block: onext,
        });
        fb.at(ibody)
            .get(s)
            .get(i)
            .get(j)
            .i(I::I64Mul)
            .i(I::I64Add)
            .set(s);
        incr(&mut fb, j);
        fb.goto(ihead);
        fb.at(onext);
        incr(&mut fb, i);
        fb.goto(ohead);
        fb.at(exit)
            .term(Terminator::Return(vec![Operand::Local(s)]));
        mb.define_function(nested, fb.finish()).unwrap();
    }
    mb.export_function(sum, "sum");
    mb.export_function(nested, "nested");
    let m = mb.finish().unwrap();
    let out = run_one(
        m,
        false,
        vec![
            CallSpec::i64("sum", &[0]),
            CallSpec::i64("sum", &[100]),
            CallSpec::i64("nested", &[10]),
        ],
    );
    assert_eq!(out[0].results, ["0"]);
    assert_eq!(out[1].results, ["4950"]);
    let want: i64 = (0..10).flat_map(|i| (0..i).map(move |j| i * j)).sum();
    assert_eq!(out[2].results, [want.to_string()]);
}

/// Switch with shared and default targets inside a loop:
/// f(n) = sum over i < n of [10, 20, 10, 40][i % 5] (default 1).
#[test]
fn switch_in_loop() {
    let mut mb = builder();
    let id = mb.declare_function("f", &P_I64, &[ValType::I64]);
    let mut fb = Fb::new(mb.new_function(id));
    let n = fb.f.param(0)[0];
    let i = fb.f.new_local(ValType::I64, LocalClass::Scalar);
    let s = fb.f.new_local(ValType::I64, LocalClass::Scalar);
    let c = fb.f.new_local(ValType::I32, LocalClass::Scalar);
    let (head, body, a10, a20, a40, dflt, latch, exit) = (
        fb.block(),
        fb.block(),
        fb.block(),
        fb.block(),
        fb.block(),
        fb.block(),
        fb.block(),
        fb.block(),
    );
    fb.goto(head);
    fb.at(head);
    lt_s(&mut fb, i, n, c);
    fb.term(Terminator::Branch {
        cond: c,
        then_block: body,
        else_block: exit,
    });
    fb.at(body)
        .get(i)
        .i64c(5)
        .i(I::I64RemU)
        .i(I::I32WrapI64)
        .set(c);
    fb.term(Terminator::Switch {
        index: c,
        targets: vec![a10, a20, a10, a40],
        default: dflt,
    });
    for (b, v) in [(a10, 10), (a20, 20), (a40, 40), (dflt, 1)] {
        fb.at(b).get(s).i64c(v).i(I::I64Add).set(s).goto(latch);
    }
    fb.at(latch);
    incr(&mut fb, i);
    fb.goto(head);
    fb.at(exit)
        .term(Terminator::Return(vec![Operand::Local(s)]));
    mb.define_function(id, fb.finish()).unwrap();
    mb.export_function(id, "f");
    let out = run_one(mb.finish().unwrap(), false, vec![CallSpec::i64("f", &[23])]);
    let want: i64 = (0..23).map(|i| [10, 20, 10, 40, 1][i % 5]).sum();
    assert_eq!(out[0].results, [want.to_string()]);
}

/// References live across allocations, with a collection (moving every
/// object) at every allocation.
#[test]
fn values_live_across_collecting_calls() {
    let mut mb = builder();
    let mock = Mock::declare(&mut mb);
    let id = mb.declare_function("f", &P_I64, &[ValType::I64]);
    let mut fb = Fb::new(mb.new_function(id));
    fb.f.set_overflow(mock.overflow());
    let n = fb.f.param(0)[0];
    let r = fb.f.new_local(ValType::I32, LocalClass::RawRef);
    let t = fb.f.new_local(ValType::I32, LocalClass::RawRef);
    let v = fb.f.new_value_local();
    let v2 = fb.f.new_value_local();
    let i = fb.f.new_local(ValType::I64, LocalClass::Scalar);
    let s = fb.f.new_local(ValType::I64, LocalClass::Scalar);
    let c = fb.f.new_local(ValType::I32, LocalClass::Scalar);
    fb.alloc(&mock, Operand::I64(100), r);
    let tmp = fb.f.new_local(ValType::I32, LocalClass::RawRef);
    fb.alloc(&mock, Operand::I64(200), tmp);
    fb.i64c(1)
        .set(v.header)
        .get(tmp)
        .i(I::I64ExtendI32U)
        .set(v.payload);
    fb.i64c(0).set(v2.header).i64c(7).set(v2.payload);
    let (head, body, exit) = (fb.block(), fb.block(), fb.block());
    fb.goto(head);
    fb.at(head);
    lt_s(&mut fb, i, n, c);
    fb.term(Terminator::Branch {
        cond: c,
        then_block: body,
        else_block: exit,
    });
    fb.at(body);
    fb.alloc(&mock, Operand::Local(i), t);
    fb.get(s).get(t).call(mock.get).i(I::I64Add);
    fb.get(r).call(mock.get).i(I::I64Add);
    fb.get(v.header)
        .get(v.payload)
        .call(mock.unbox)
        .i(I::I64Add);
    fb.get(v2.header)
        .get(v2.payload)
        .call(mock.unbox)
        .i(I::I64Add)
        .set(s);
    incr(&mut fb, i);
    fb.goto(head);
    fb.at(exit).get(s).get(r).call(mock.get).i(I::I64Add).set(s);
    fb.term(Terminator::Return(vec![Operand::Local(s)]));
    mb.define_function(id, fb.finish()).unwrap();
    mb.export_function(id, "f");
    let m = mb.finish().unwrap();
    let out = run_one(m, true, vec![CallSpec::i64("f", &[50])]);
    let want: i64 = (0..50).map(|i| i + 100 + 200 + 7).sum::<i64>() + 100;
    assert_eq!(out[0].results, [want.to_string()]);
    assert!(out[0].gcs >= 52, "collections: {}", out[0].gcs);
    assert!(out[0].moved >= 100, "objects moved: {}", out[0].moved);
}

/// A suspendable call inside a loop, with references, a Value, and scalars
/// live across it. Covers `I64`, `Value`, and immediate-completion deliveries.
#[test]
fn suspend_in_loop() {
    let mut mb = builder();
    let mock = Mock::declare(&mut mb);
    let id = mb.declare_function("f", &P_I64, &[ValType::I64]);
    let mut fb = Fb::new(mb.new_function(id));
    fb.f.set_overflow(mock.overflow());
    let n = fb.f.param(0)[0];
    let r = fb.f.new_local(ValType::I32, LocalClass::RawRef);
    let tmp = fb.f.new_local(ValType::I32, LocalClass::RawRef);
    let v = fb.f.new_value_local();
    let y = fb.f.new_value_local();
    let x = fb.f.new_local(ValType::I64, LocalClass::Scalar);
    let i = fb.f.new_local(ValType::I64, LocalClass::Scalar);
    let s = fb.f.new_local(ValType::I64, LocalClass::Scalar);
    let c = fb.f.new_local(ValType::I32, LocalClass::Scalar);
    fb.alloc(&mock, Operand::I64(5), r);
    fb.alloc(&mock, Operand::I64(6), tmp);
    fb.i64c(1)
        .set(v.header)
        .get(tmp)
        .i(I::I64ExtendI32U)
        .set(v.payload);
    let (head, body, exit) = (fb.block(), fb.block(), fb.block());
    fb.goto(head);
    fb.at(head);
    lt_s(&mut fb, i, n, c);
    fb.term(Terminator::Branch {
        cond: c,
        then_block: body,
        else_block: exit,
    });
    fb.at(body);
    fb.safepoint(
        mock.suspend_int,
        vec![Operand::Local(i)],
        vec![x],
        SUSPEND,
        ResumeDelivery::I64(x),
        None,
    );
    fb.get(s)
        .get(x)
        .i(I::I64Add)
        .get(r)
        .call(mock.get)
        .i(I::I64Add);
    fb.get(v.header)
        .get(v.payload)
        .call(mock.unbox)
        .i(I::I64Add)
        .set(s);
    fb.safepoint(
        mock.suspend_val,
        vec![Operand::Local(i)],
        vec![y.header, y.payload],
        SUSPEND,
        ResumeDelivery::Value {
            header: y.header,
            payload: y.payload,
        },
        None,
    );
    fb.safepoint(
        mock.maybe_suspend,
        vec![Operand::Local(i)],
        vec![x],
        SUSPEND,
        ResumeDelivery::I64(x),
        None,
    );
    fb.get(s)
        .get(x)
        .i(I::I64Add)
        .get(y.header)
        .get(y.payload)
        .call(mock.unbox)
        .i(I::I64Add)
        .set(s);
    incr(&mut fb, i);
    fb.goto(head);
    fb.at(exit)
        .term(Terminator::Return(vec![Operand::Local(s)]));
    mb.define_function(id, fb.finish()).unwrap();
    mb.export_function(id, "f");
    let m = mb.finish().unwrap();
    for stress in [false, true] {
        let out = run_one(
            m.clone(),
            stress,
            vec![CallSpec::i64("f", &[12]), CallSpec::i64("f", &[0])],
        );
        let want: i64 = (0..12).map(|i| (3 * i + 1) + 5 + 6 + 2 * (3 * i + 1)).sum();
        assert_eq!(out[0].results, [want.to_string()]);
        assert_eq!(out[0].mode, "resumed");
        assert_eq!(
            out[0].suspends,
            12 * 2 + 8,
            "maybe_suspend completes at once for i % 3 == 0"
        );
        assert_eq!(out[1].results, ["0"]);
        assert_eq!(out[1].mode, "direct");
    }
}

/// Suspension in nested loops and in both arms of a branch.
#[test]
fn suspend_in_nested_loops_and_branch_arms() {
    let mut mb = builder();
    let mock = Mock::declare(&mut mb);
    let id = mb.declare_function("f", &P_I64, &[ValType::I64]);
    let mut fb = Fb::new(mb.new_function(id));
    fb.f.set_overflow(mock.overflow());
    let n = fb.f.param(0)[0];
    let r = fb.f.new_local(ValType::I32, LocalClass::RawRef);
    let x = fb.f.new_local(ValType::I64, LocalClass::Scalar);
    let i = fb.f.new_local(ValType::I64, LocalClass::Scalar);
    let j = fb.f.new_local(ValType::I64, LocalClass::Scalar);
    let s = fb.f.new_local(ValType::I64, LocalClass::Scalar);
    let c = fb.f.new_local(ValType::I32, LocalClass::Scalar);
    let yv = fb.f.new_value_local();
    fb.alloc(&mock, Operand::I64(1000), r);
    let (ohead, iinit, ihead, ibody, odd, even, join, onext, exit) = (
        fb.block(),
        fb.block(),
        fb.block(),
        fb.block(),
        fb.block(),
        fb.block(),
        fb.block(),
        fb.block(),
        fb.block(),
    );
    fb.goto(ohead);
    fb.at(ohead);
    lt_s(&mut fb, i, n, c);
    fb.term(Terminator::Branch {
        cond: c,
        then_block: iinit,
        else_block: exit,
    });
    fb.at(iinit).i64c(0).set(j).goto(ihead);
    fb.at(ihead);
    lt_s(&mut fb, j, i, c);
    fb.term(Terminator::Branch {
        cond: c,
        then_block: ibody,
        else_block: onext,
    });
    fb.at(ibody)
        .get(i)
        .get(j)
        .i(I::I64Add)
        .i64c(1)
        .i(I::I64And)
        .i(I::I32WrapI64)
        .set(c);
    fb.term(Terminator::Branch {
        cond: c,
        then_block: odd,
        else_block: even,
    });
    // odd: x = suspend_int(i * 10 + j)
    fb.at(odd)
        .get(i)
        .i64c(10)
        .i(I::I64Mul)
        .get(j)
        .i(I::I64Add)
        .set(x);
    fb.safepoint(
        mock.suspend_int,
        vec![Operand::Local(x)],
        vec![x],
        SUSPEND,
        ResumeDelivery::I64(x),
        None,
    );
    fb.goto(join);
    // even: x = unbox(suspend_val(i * 10 + j))
    fb.at(even)
        .get(i)
        .i64c(10)
        .i(I::I64Mul)
        .get(j)
        .i(I::I64Add)
        .set(x);
    fb.safepoint(
        mock.suspend_val,
        vec![Operand::Local(x)],
        vec![yv.header, yv.payload],
        SUSPEND,
        ResumeDelivery::Value {
            header: yv.header,
            payload: yv.payload,
        },
        None,
    );
    fb.get(yv.header).get(yv.payload).call(mock.unbox).set(x);
    fb.goto(join);
    fb.at(join)
        .get(s)
        .get(x)
        .i(I::I64Add)
        .get(r)
        .call(mock.get)
        .i(I::I64Add)
        .set(s);
    incr(&mut fb, j);
    fb.goto(ihead);
    fb.at(onext);
    incr(&mut fb, i);
    fb.goto(ohead);
    fb.at(exit)
        .term(Terminator::Return(vec![Operand::Local(s)]));
    mb.define_function(id, fb.finish()).unwrap();
    mb.export_function(id, "f");
    let m = mb.finish().unwrap();
    let out = run_one(m, true, vec![CallSpec::i64("f", &[7])]);
    let want: i64 = (0..7i64)
        .flat_map(|i| (0..i).map(move |j| 3 * (i * 10 + j) + 1 + 1000))
        .sum();
    assert_eq!(out[0].results, [want.to_string()]);
    assert_eq!(out[0].suspends, 21);
}

/// Builds a(n) -> b -> c where c suspends twice; b loops calling c twice, so
/// a resumed b creates new frames that suspend again. Every frame holds
/// references and scalars across its calls.
///
/// - `c(n) = unbox(suspend_val(suspend_int(n))) + 1`
/// - `b(n) = c(n) + c(n + 1) + 2n + unbox(box(n + 1))`
/// - `a(n) = b(n) + 1000 * get(box(n))`
fn deep_module() -> baml_wasm::EncodedModule {
    let mut mb = builder();
    let mock = Mock::declare(&mut mb);
    let a = mb.declare_function("a", &P_I64, &[ValType::I64]);
    let b = mb.declare_function("b", &P_I64, &[ValType::I64]);
    let c = mb.declare_function("c", &P_I64, &[ValType::I64]);
    {
        let mut fb = Fb::new(mb.new_function(c));
        fb.f.set_overflow(mock.overflow());
        let n = fb.f.param(0)[0];
        let z = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        let w = fb.f.new_value_local();
        fb.safepoint(
            mock.suspend_int,
            vec![Operand::Local(n)],
            vec![z],
            SUSPEND,
            ResumeDelivery::I64(z),
            None,
        );
        fb.safepoint(
            mock.suspend_val,
            vec![Operand::Local(z)],
            vec![w.header, w.payload],
            SUSPEND,
            ResumeDelivery::Value {
                header: w.header,
                payload: w.payload,
            },
            None,
        );
        fb.get(w.header)
            .get(w.payload)
            .call(mock.unbox)
            .i64c(1)
            .i(I::I64Add)
            .set(z);
        fb.term(Terminator::Return(vec![Operand::Local(z)]));
        mb.define_function(c, fb.finish()).unwrap();
    }
    {
        let mut fb = Fb::new(mb.new_function(b));
        fb.f.set_overflow(mock.overflow());
        let prop = propagate_block(&mut fb.f);
        let n = fb.f.param(0)[0];
        let s = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        let k = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        let y = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        let arg = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        let cnd = fb.f.new_local(ValType::I32, LocalClass::Scalar);
        let t = fb.f.new_local(ValType::I32, LocalClass::RawRef);
        let v = fb.f.new_value_local();
        fb.get(n).i64c(2).i(I::I64Mul).set(s);
        fb.get(n).i64c(1).i(I::I64Add).set(arg);
        fb.alloc(&mock, Operand::Local(arg), t);
        fb.i64c(1)
            .set(v.header)
            .get(t)
            .i(I::I64ExtendI32U)
            .set(v.payload);
        let (head, body, exit) = (fb.block(), fb.block(), fb.block());
        fb.goto(head);
        fb.at(head).get(k).i64c(2).i(I::I64LtS).set(cnd);
        fb.term(Terminator::Branch {
            cond: cnd,
            then_block: body,
            else_block: exit,
        });
        fb.at(body).get(n).get(k).i(I::I64Add).set(arg);
        fb.call_baml(c, vec![Operand::Local(arg)], y, prop);
        add_to(&mut fb, s, y);
        incr(&mut fb, k);
        fb.goto(head);
        fb.at(exit)
            .get(s)
            .get(v.header)
            .get(v.payload)
            .call(mock.unbox)
            .i(I::I64Add)
            .set(s);
        fb.term(Terminator::Return(vec![Operand::Local(s)]));
        mb.define_function(b, fb.finish()).unwrap();
    }
    {
        let mut fb = Fb::new(mb.new_function(a));
        fb.f.set_overflow(mock.overflow());
        let prop = propagate_block(&mut fb.f);
        let n = fb.f.param(0)[0];
        let r = fb.f.new_local(ValType::I32, LocalClass::RawRef);
        let x = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        fb.alloc(&mock, Operand::Local(n), r);
        fb.call_baml(b, vec![Operand::Local(n)], x, prop);
        fb.get(x)
            .get(r)
            .call(mock.get)
            .i64c(1000)
            .i(I::I64Mul)
            .i(I::I64Add)
            .set(x);
        fb.term(Terminator::Return(vec![Operand::Local(x)]));
        mb.define_function(a, fb.finish()).unwrap();
    }
    mb.export_function(a, "a");
    mb.finish().unwrap()
}

fn deep_expected(n: i64) -> i64 {
    let c = |n: i64| 3 * (3 * n + 1) + 1 + 1;
    let b = c(n) + c(n + 1) + 2 * n + (n + 1);
    b + 1000 * n
}

#[test]
fn suspension_several_frames_deep_and_resuspend() {
    let m = deep_module();
    for stress in [false, true] {
        let out = run_one(
            m.clone(),
            stress,
            vec![CallSpec::i64("a", &[4]), CallSpec::i64("a", &[-9])],
        );
        assert_eq!(out[0].results, [deep_expected(4).to_string()]);
        assert_eq!(out[1].results, [deep_expected(-9).to_string()]);
        assert_eq!(out[0].suspends, 4);
        // Each suspension resumes c; each c completion resumes b; b's
        // completion resumes a.
        assert_eq!(out[0].resumes, 4 + 2 + 1);
    }
}

/// An exception raised in a callee after it was resumed is caught by the
/// caller; one delivered by the driver on resume (`suspend_throw`) too; and
/// an uncaught one reaches the root.
#[test]
fn exception_after_resume() {
    let mut mb = builder();
    let mock = Mock::declare(&mut mb);
    let thrower = mb.declare_function("thrower", &P_I64, &[ValType::I64]);
    let resume_throws = mb.declare_function("resume_throws", &P_I64, &[ValType::I64]);
    let catcher = mb.declare_function("catcher", &P_I64, &[ValType::I64]);
    let uncaught = mb.declare_function("uncaught", &P_I64, &[ValType::I64]);
    {
        // thrower(n): x = suspend_int(n); throw_(x); return 0
        let mut fb = Fb::new(mb.new_function(thrower));
        fb.f.set_overflow(mock.overflow());
        let prop = propagate_block(&mut fb.f);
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
        fb.safepoint(
            mock.throw_,
            vec![Operand::Local(x)],
            vec![],
            THROW,
            ResumeDelivery::None,
            Some(prop),
        );
        fb.term(Terminator::Return(vec![Operand::I64(0)]));
        mb.define_function(thrower, fb.finish()).unwrap();
    }
    {
        // resume_throws(n): x = suspend_throw(n); return x
        let mut fb = Fb::new(mb.new_function(resume_throws));
        fb.f.set_overflow(mock.overflow());
        let prop = propagate_block(&mut fb.f);
        let n = fb.f.param(0)[0];
        let x = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        fb.safepoint(
            mock.suspend_throw,
            vec![Operand::Local(n)],
            vec![x],
            SUSPEND_THROW,
            ResumeDelivery::I64(x),
            Some(prop),
        );
        fb.term(Terminator::Return(vec![Operand::Local(x)]));
        mb.define_function(resume_throws, fb.finish()).unwrap();
    }
    {
        // catcher(n): r = box(9); y = thrower(n) catch e => e + 1000 + get(r);
        //             z = resume_throws(n + 1) catch e => e + 50000 + get(r)
        let mut fb = Fb::new(mb.new_function(catcher));
        fb.f.set_overflow(mock.overflow());
        let n = fb.f.param(0)[0];
        let r = fb.f.new_local(ValType::I32, LocalClass::RawRef);
        let y = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        let z = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        let arg = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        let (h1, h2, no_throw) = (fb.block(), fb.block(), fb.block());
        fb.alloc(&mock, Operand::I64(9), r);
        fb.call_baml(thrower, vec![Operand::Local(n)], y, h1);
        fb.goto(no_throw);
        fb.at(h1)
            .call(mock.catch_)
            .i64c(1000)
            .i(I::I64Add)
            .get(r)
            .call(mock.get)
            .i(I::I64Add)
            .set(y);
        fb.get(n).i64c(1).i(I::I64Add).set(arg);
        fb.call_baml(resume_throws, vec![Operand::Local(arg)], z, h2);
        fb.goto(no_throw);
        fb.at(h2)
            .call(mock.catch_)
            .i64c(50000)
            .i(I::I64Add)
            .get(r)
            .call(mock.get)
            .i(I::I64Add)
            .set(z);
        fb.get(y).get(z).i(I::I64Add).set(y);
        fb.term(Terminator::Return(vec![Operand::Local(y)]));
        fb.at(no_throw)
            .term(Terminator::Return(vec![Operand::I64(-1)]));
        mb.define_function(catcher, fb.finish()).unwrap();
    }
    {
        // uncaught(n) = thrower(n) + 1, propagating
        let mut fb = Fb::new(mb.new_function(uncaught));
        fb.f.set_overflow(mock.overflow());
        let prop = propagate_block(&mut fb.f);
        let n = fb.f.param(0)[0];
        let y = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        fb.call_baml(thrower, vec![Operand::Local(n)], y, prop);
        fb.term(Terminator::Return(vec![Operand::Local(y)]));
        mb.define_function(uncaught, fb.finish()).unwrap();
    }
    mb.export_function(catcher, "catcher");
    mb.export_function(uncaught, "uncaught");
    let m = mb.finish().unwrap();
    for stress in [false, true] {
        let out = run_one(
            m.clone(),
            stress,
            vec![
                CallSpec::i64("catcher", &[5]),
                CallSpec::i64("uncaught", &[2]),
            ],
        );
        assert_eq!(out[0].exception, None);
        assert_eq!(
            out[0].results,
            [(16 + 1000 + 9 + 6 + 50000 + 9).to_string()]
        );
        assert_eq!(out[1].exception.as_deref(), Some("7"));
    }
}

/// A resumed function tail-calls: once to a function that suspends again
/// (its frame replaces the caller's), once to a frameless function.
#[test]
fn tail_call_from_resumed_function() {
    let mut mb = builder();
    let mock = Mock::declare(&mut mb);
    let main = mb.declare_function("main", &P_I64, &[ValType::I64]);
    let t = mb.declare_function("t", &P_I64, &[ValType::I64]);
    let u = mb.declare_function("u", &P_I64, &[ValType::I64]);
    let dbl = mb.declare_function("dbl", &P_I64, &[ValType::I64]);
    {
        // t(n): x = maybe_suspend(n); if x odd: return_call u(x) else return_call dbl(x)
        let mut fb = Fb::new(mb.new_function(t));
        fb.f.set_overflow(mock.overflow());
        let n = fb.f.param(0)[0];
        let x = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        let c = fb.f.new_local(ValType::I32, LocalClass::Scalar);
        fb.safepoint(
            mock.maybe_suspend,
            vec![Operand::Local(n)],
            vec![x],
            SUSPEND,
            ResumeDelivery::I64(x),
            None,
        );
        let (odd, even) = (fb.block(), fb.block());
        fb.get(x).i64c(1).i(I::I64And).i(I::I32WrapI64).set(c);
        fb.term(Terminator::Branch {
            cond: c,
            then_block: odd,
            else_block: even,
        });
        fb.at(odd).term(Terminator::TailCall {
            callee: Callee::Direct(u),
            args: vec![Operand::IncomingFp, Operand::Local(x)],
        });
        fb.at(even).term(Terminator::TailCall {
            callee: Callee::Direct(dbl),
            args: vec![Operand::IncomingFp, Operand::Local(x)],
        });
        mb.define_function(t, fb.finish()).unwrap();
    }
    {
        // u(m): r = box(m); y = suspend_int(m); return y + get(r)
        let mut fb = Fb::new(mb.new_function(u));
        fb.f.set_overflow(mock.overflow());
        let m = fb.f.param(0)[0];
        let r = fb.f.new_local(ValType::I32, LocalClass::RawRef);
        let y = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        fb.alloc(&mock, Operand::Local(m), r);
        fb.safepoint(
            mock.suspend_int,
            vec![Operand::Local(m)],
            vec![y],
            SUSPEND,
            ResumeDelivery::I64(y),
            None,
        );
        fb.get(y).get(r).call(mock.get).i(I::I64Add).set(y);
        fb.term(Terminator::Return(vec![Operand::Local(y)]));
        mb.define_function(u, fb.finish()).unwrap();
    }
    {
        let mut fb = Fb::new(mb.new_function(dbl));
        let m = fb.f.param(0)[0];
        fb.get(m).i64c(2).i(I::I64Mul).set(m);
        fb.term(Terminator::Return(vec![Operand::Local(m)]));
        mb.define_function(dbl, fb.finish()).unwrap();
    }
    {
        // main(n): r = box(77); x = t(n); return x + get(r)
        let mut fb = Fb::new(mb.new_function(main));
        fb.f.set_overflow(mock.overflow());
        let prop = propagate_block(&mut fb.f);
        let n = fb.f.param(0)[0];
        let r = fb.f.new_local(ValType::I32, LocalClass::RawRef);
        let x = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        fb.alloc(&mock, Operand::I64(77), r);
        fb.call_baml(t, vec![Operand::Local(n)], x, prop);
        fb.get(x).get(r).call(mock.get).i(I::I64Add).set(x);
        fb.term(Terminator::Return(vec![Operand::Local(x)]));
        mb.define_function(main, fb.finish()).unwrap();
    }
    mb.export_function(main, "main");
    mb.export_function(t, "t");
    let m = mb.finish().unwrap();
    assert_eq!(m.function("dbl").unwrap().frame_size, 0);
    let expect = |n: i64| {
        let x = 3 * n + 1;
        let tv = if x % 2 != 0 { 3 * x + 1 + x } else { 2 * x };
        tv + 77
    };
    for stress in [false, true] {
        // 2: suspends, x = 7 odd -> u suspends. 4: suspends, x = 13 -> u.
        // 1: suspends, x = 4 even -> dbl. 3: completes at once, x = 10 -> dbl.
        // 6: completes at once, x = 19 -> u, which suspends.
        let calls = [2, 4, 1, 3, 6]
            .iter()
            .map(|&n| CallSpec::i64("main", &[n]))
            .collect();
        let out = run_one(m.clone(), stress, calls);
        for (o, n) in out.iter().zip([2, 4, 1, 3, 6]) {
            assert_eq!(o.results, [expect(n).to_string()], "n = {n}");
        }
        assert_eq!(out[3].mode, "direct");
        // t as the root task: the thunk of t delivers u's result.
        let out = run_one(m.clone(), stress, vec![CallSpec::i64("t", &[2])]);
        assert_eq!(out[0].results, [(expect(2) - 77).to_string()]);
    }
}

/// rec(n) = if n == 0 { 0 } else { rec(n - 1) + 1 }. Within the limit it
/// returns n; past it the prologue raises the stack-overflow exception.
#[test]
fn deep_recursion_hits_stack_limit() {
    // Both overflow actions: the import call with the exception exit, and a
    // lowering-supplied block (which raises through a plain call and
    // returns).
    for use_block in [false, true] {
        let mut mb = builder();
        let mock = Mock::declare(&mut mb);
        let rec = mb.declare_function("rec", &P_I64, &[ValType::I64]);
        let mut fb = Fb::new(mb.new_function(rec));
        if use_block {
            let ov = fb.block();
            fb.at(ov).call(mock.stack_overflow);
            fb.term(Terminator::Return(vec![Operand::I64(-1)]));
            fb.f.set_overflow(OverflowAction::Block(ov));
            fb.at(fb.f.entry());
        } else {
            fb.f.set_overflow(mock.overflow());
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
        fb.at(base).term(Terminator::Return(vec![Operand::I64(0)]));
        fb.at(step).get(n).i64c(1).i(I::I64Sub).set(x);
        fb.call_baml(rec, vec![Operand::Local(x)], x, prop);
        incr(&mut fb, x);
        fb.term(Terminator::Return(vec![Operand::Local(x)]));
        mb.define_function(rec, fb.finish()).unwrap();
        mb.export_function(rec, "rec");
        let m = mb.finish().unwrap();
        // Nothing is live across the call, but every calling function has a
        // frame (the 16-byte header).
        assert_eq!(m.function("rec").unwrap().frame_size, 16);
        let limit = STACK_HI - 16 * 1000;
        let call = |n| CallSpec {
            stack_limit: Some(limit),
            ..CallSpec::i64("rec", &[n])
        };
        let out = run_one(m, false, vec![call(999), call(1000), call(100_000)]);
        assert_eq!(out[0].results, ["999"]);
        assert_eq!(out[0].exception, None);
        assert_eq!(out[1].exception.as_deref(), Some("-999"));
        assert_eq!(out[2].exception.as_deref(), Some("-999"));
    }
}

/// With the engine stack charge on (the default), every frame reserves
/// `plan::engine_frame_charge(locals)` bytes above its layout, and the stack
/// limit counts them: recursion stops after fewer levels.
#[test]
fn engine_stack_charge_is_added_to_frames() {
    let build = |charge: bool| {
        let mut cfg = config();
        cfg.engine_stack_charge = charge;
        let mut mb = baml_wasm::ModuleBuilder::new(cfg, bases());
        let mock = Mock::declare(&mut mb);
        let rec = mb.declare_function("rec", &P_I64, &[ValType::I64]);
        let mut fb = Fb::new(mb.new_function(rec));
        fb.f.set_overflow(mock.overflow());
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
        fb.at(base).term(Terminator::Return(vec![Operand::I64(0)]));
        fb.at(step).get(n).i64c(1).i(I::I64Sub).set(x);
        fb.call_baml(rec, vec![Operand::Local(x)], x, prop);
        incr(&mut fb, x);
        fb.term(Terminator::Return(vec![Operand::Local(x)]));
        let locals = fb.f.num_locals();
        mb.define_function(rec, fb.finish()).unwrap();
        mb.export_function(rec, "rec");
        (mb.finish().unwrap(), locals)
    };
    let (plain, _) = build(false);
    let (charged, locals) = build(true);
    let plain_size = plain.function("rec").unwrap().frame_size;
    let size = charged.function("rec").unwrap().frame_size;
    assert_eq!(
        size,
        plain_size + baml_wasm::plan::engine_frame_charge(locals)
    );
    assert!(size > plain_size);
    let limit = STACK_HI - size * 100;
    let call = |n| CallSpec {
        stack_limit: Some(limit),
        ..CallSpec::i64("rec", &[n])
    };
    let out = run_one(charged, false, vec![call(99), call(100)]);
    assert_eq!(out[0].results, ["99"]);
    assert_eq!(out[1].exception.as_deref(), Some("-999"));
}

/// With `frame_for_every_call` off, a function with nothing to spill has no
/// frame and passes `fp` through; the collector walks past it.
#[test]
fn frameless_function_calling_through() {
    let mut cfg = config();
    cfg.frame_for_every_call = false;
    let mut mb = baml_wasm::ModuleBuilder::new(cfg, bases());
    let mock = Mock::declare(&mut mb);
    let main = mb.declare_function("main", &P_I64, &[ValType::I64]);
    let mid = mb.declare_function("mid", &P_I64, &[ValType::I64]);
    let leaf = mb.declare_function("leaf", &P_I64, &[ValType::I64]);
    {
        // leaf(n): r = box(n); s = box(n + 1); return get(r) + get(s)
        let mut fb = Fb::new(mb.new_function(leaf));
        fb.f.set_overflow(mock.overflow());
        let n = fb.f.param(0)[0];
        let r = fb.f.new_local(ValType::I32, LocalClass::RawRef);
        let s = fb.f.new_local(ValType::I32, LocalClass::RawRef);
        let a = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        fb.alloc(&mock, Operand::Local(n), r);
        fb.get(n).i64c(1).i(I::I64Add).set(a);
        fb.alloc(&mock, Operand::Local(a), s);
        fb.get(r)
            .call(mock.get)
            .get(s)
            .call(mock.get)
            .i(I::I64Add)
            .set(a);
        fb.term(Terminator::Return(vec![Operand::Local(a)]));
        mb.define_function(leaf, fb.finish()).unwrap();
    }
    {
        // mid(n) = leaf(n) + 1, nothing live across the call
        let mut fb = Fb::new(mb.new_function(mid));
        let prop = propagate_block(&mut fb.f);
        let n = fb.f.param(0)[0];
        let x = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        let next = fb.block();
        fb.term(baml_wasm::Terminator::Safepoint(Box::new(SafepointCall {
            callee: Callee::Direct(leaf),
            args: vec![Operand::FrameAddr(0), Operand::Local(n)],
            results: vec![x],
            effects: Effects {
                may_collect: true,
                may_throw: true,
                may_suspend: false,
            },
            resume: ResumeDelivery::None,
            next,
            on_exception: Some(prop),
        })));
        fb.at(next);
        incr(&mut fb, x);
        fb.term(Terminator::Return(vec![Operand::Local(x)]));
        mb.define_function(mid, fb.finish()).unwrap();
    }
    {
        // main(n): r = box(1000); x = mid(n); return x + get(r)
        let mut fb = Fb::new(mb.new_function(main));
        fb.f.set_overflow(mock.overflow());
        let prop = propagate_block(&mut fb.f);
        let n = fb.f.param(0)[0];
        let r = fb.f.new_local(ValType::I32, LocalClass::RawRef);
        let x = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        let next = fb.block();
        fb.alloc(&mock, Operand::I64(1000), r);
        fb.term(baml_wasm::Terminator::Safepoint(Box::new(SafepointCall {
            callee: Callee::Direct(mid),
            args: vec![Operand::FrameAddr(0), Operand::Local(n)],
            results: vec![x],
            effects: Effects {
                may_collect: true,
                may_throw: true,
                may_suspend: false,
            },
            resume: ResumeDelivery::None,
            next,
            on_exception: Some(prop),
        })));
        fb.at(next).get(x).get(r).call(mock.get).i(I::I64Add).set(x);
        fb.term(Terminator::Return(vec![Operand::Local(x)]));
        mb.define_function(main, fb.finish()).unwrap();
    }
    mb.export_function(main, "main");
    let m = mb.finish().unwrap();
    assert_eq!(m.function("mid").unwrap().frame_size, 0);
    assert_eq!(m.function("mid").unwrap().site_count, 0);
    assert!(m.function("main").unwrap().frame_size > 0);
    let out = run_one(m, true, vec![CallSpec::i64("main", &[20])]);
    assert_eq!(out[0].results, [(20 + 21 + 1 + 1000).to_string()]);
    assert!(out[0].gcs >= 3);
}

/// Scalars of each type are spilled only at suspendable sites; references at
/// every site. Checks the site table and the computed result.
#[test]
fn scalars_across_suspendable_and_plain_sites() {
    let mut mb = builder();
    let mock = Mock::declare(&mut mb);
    let f = mb.declare_function("f", &P_I64, &[ValType::F64]);
    let mut fb = Fb::new(mb.new_function(f));
    fb.f.set_overflow(mock.overflow());
    let n = fb.f.param(0)[0];
    let a = fb.f.new_local(ValType::I32, LocalClass::Scalar);
    let d = fb.f.new_local(ValType::F64, LocalClass::Scalar);
    let r = fb.f.new_local(ValType::I32, LocalClass::RawRef);
    let y = fb.f.new_local(ValType::I64, LocalClass::Scalar);
    let e = fb.f.new_local(ValType::F64, LocalClass::Scalar);
    fb.i32c(7).set(a);
    fb.get(n)
        .i(I::F64ConvertI64S)
        .i(wasm_encoder::Instruction::F64Const(0.5f64.into()))
        .i(I::F64Add)
        .set(d);
    // Plain site: a, d, n live (scalars, not spilled); r is defined here.
    fb.alloc(&mock, Operand::I64(40), r);
    // Suspendable site: a, d, n, r live; all spilled.
    fb.safepoint(
        mock.suspend_int,
        vec![Operand::Local(n)],
        vec![y],
        SUSPEND,
        ResumeDelivery::I64(y),
        None,
    );
    // Suspendable site delivering an f64 (the bits of 3 * n + 1).
    fb.safepoint(
        mock.suspend_int,
        vec![Operand::Local(n)],
        vec![y],
        SUSPEND,
        ResumeDelivery::I64(y),
        None,
    );
    fb.get(y).i(I::F64ReinterpretI64).set(e);
    // result = a + d + y + get(r) + (e is a tiny denormal; ignored by adding 0 * e)
    fb.get(a).i(I::F64ConvertI32S).get(d).i(I::F64Add);
    fb.get(y).i(I::F64ConvertI64S).i(I::F64Add);
    fb.get(r).call(mock.get).i(I::F64ConvertI64S).i(I::F64Add);
    fb.get(e)
        .i(wasm_encoder::Instruction::F64Const(0.0f64.into()))
        .i(I::F64Mul)
        .i(I::F64Add)
        .set(d);
    fb.term(Terminator::Return(vec![Operand::Local(d)]));
    mb.define_function(f, fb.finish()).unwrap();
    mb.export_function(f, "f");
    let m = mb.finish().unwrap();

    let data = data_segment(&m.bytes);
    let start = (m.site_table_addr - bases().data_base) as usize;
    let sites = decode_site_table(&data[start..start + m.site_table_len as usize]).unwrap();
    assert_eq!(sites.len(), 3);
    // Suspendable sites come first; both list only r.
    let fs = m.function("f").unwrap();
    assert_eq!(sites[0].thunk_table_index, fs.thunk_table_index.unwrap());
    assert_eq!(sites[0].refs.len(), 1);
    assert_eq!(sites[0].refs[0].kind, RefKind::RawPtr);
    assert_eq!(sites[2].thunk_table_index, 0);
    assert!(
        sites[2].refs.is_empty(),
        "r is not live across its own allocation"
    );
    // Frame: header (r or a scalar at 8) + n, a, d, r slots.
    assert_eq!(fs.frame_size, 48);

    let call = CallSpec {
        result: ResultKind::F64,
        ..CallSpec::i64("f", &[5])
    };
    for stress in [false, true] {
        let out = run_one(m.clone(), stress, vec![call.clone()]);
        assert_eq!(out[0].results, ["68.5"]); // 7 + 5.5 + 16 + 40
    }
}

fn data_segment(bytes: &[u8]) -> Vec<u8> {
    for p in wasmparser::Parser::new(0).parse_all(bytes) {
        if let Ok(wasmparser::Payload::DataSection(r)) = p {
            if let Some(d) = r.into_iter().next() {
                return d.unwrap().data.to_vec();
            }
        }
    }
    panic!("no data segment")
}

#[test]
fn derived_live_across_site_is_rejected() {
    for live in [true, false] {
        let mut mb = builder();
        let mock = Mock::declare(&mut mb);
        let f = mb.declare_function("f", &[ParamKind::RawRef], &[ValType::I64]);
        let mut fb = Fb::new(mb.new_function(f));
        fb.f.set_overflow(mock.overflow());
        let r = fb.f.param(0)[0];
        let d = fb.f.new_local(ValType::I32, LocalClass::Derived);
        let t = fb.f.new_local(ValType::I32, LocalClass::RawRef);
        let x = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        fb.get(r).i32c(8).i(I::I32Add).set(d);
        fb.alloc(&mock, Operand::I64(1), t);
        if live {
            fb.get(d)
                .i(wasm_encoder::Instruction::I64Load(wasm_encoder::MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                }))
                .set(x);
        } else {
            fb.get(r)
                .i32c(8)
                .i(I::I32Add)
                .i(wasm_encoder::Instruction::I64Load(wasm_encoder::MemArg {
                    offset: 0,
                    align: 3,
                    memory_index: 0,
                }))
                .set(x);
        }
        fb.term(Terminator::Return(vec![Operand::Local(x)]));
        mb.define_function(f, fb.finish()).unwrap();
        let res = mb.finish();
        if live {
            match res {
                Err(EmitError::DerivedLiveAcrossSite { local, .. }) => assert_eq!(local, d.index()),
                other => panic!("expected DerivedLiveAcrossSite, got {other:?}"),
            }
        } else {
            validate_module(&res.unwrap().bytes).unwrap();
        }
    }
}

use baml_wasm::validate_module;

/// Indirect safepoint calls through the table, a raw-ABI entry function
/// (trampoline-like, no frame), out-pointer results delivered to the frame on
/// resume, `F64`/`I32` deliveries, and a function returning a `Value` that is
/// boxed by its thunk.
#[test]
fn indirect_raw_frame_delivery_and_value_results() {
    let mut mb = builder();
    let mock = Mock::declare(&mut mb);
    let g = mb.declare_function("g", &P_I64, &[ValType::I64]);
    let main = mb.declare_function("main", &P_I64, &[ValType::I64]);
    let tramp = mb.declare_raw_function("tramp", &[ValType::I64], &[ValType::I64]);
    let vf = mb.declare_function("vf", &P_I64, &[ValType::I64, ValType::I64]);
    let g_ty = mb.func_type(&[ValType::I32, ValType::I64], &[ValType::I64]);
    {
        // g(n): scratch out = suspend_out(n); x = out.payload;
        //       f = f64 delivery of suspend_int(x); i = i32 delivery of suspend_int(x)
        //       return x + bits(f) + i
        let mut fb = Fb::new(mb.new_function(g));
        fb.f.set_overflow(mock.overflow());
        let out = fb.f.reserve_scratch(16, 16);
        assert_eq!(out, 16);
        let n = fb.f.param(0)[0];
        let x = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        let fl = fb.f.new_local(ValType::F64, LocalClass::Scalar);
        let il = fb.f.new_local(ValType::I32, LocalClass::Scalar);
        let r = fb.f.new_local(ValType::I32, LocalClass::RawRef);
        fb.alloc(&mock, Operand::I64(500), r);
        fb.safepoint(
            mock.suspend_out,
            vec![Operand::Local(n), Operand::FrameAddr(out)],
            vec![],
            SUSPEND,
            ResumeDelivery::ToFrame(out),
            None,
        );
        fb.i(Inst::FrameAddr(out + 8))
            .i(I::I64Load(wasm_encoder::MemArg {
                offset: 0,
                align: 3,
                memory_index: 0,
            }))
            .set(x);
        fb.safepoint(
            mock.suspend_f64,
            vec![Operand::Local(x)],
            vec![fl],
            SUSPEND,
            ResumeDelivery::F64(fl),
            None,
        );
        fb.safepoint(
            mock.suspend_i32,
            vec![Operand::Local(x)],
            vec![il],
            SUSPEND,
            ResumeDelivery::I32(il),
            None,
        );
        fb.get(x)
            .get(fl)
            .i(I::I64ReinterpretF64)
            .i(I::I64Add)
            .get(il)
            .i(I::I64ExtendI32S)
            .i(I::I64Add);
        fb.get(r).call(mock.get).i(I::I64Add).set(x);
        fb.term(Terminator::Return(vec![Operand::Local(x)]));
        mb.define_function(g, fb.finish()).unwrap();
    }
    {
        // main(n): r = box(3); y = (call_indirect g)(n); return y * 10 + get(r)
        let mut fb = Fb::new(mb.new_function(main));
        fb.f.set_overflow(mock.overflow());
        let prop = propagate_block(&mut fb.f);
        let n = fb.f.param(0)[0];
        let idx = fb.f.new_local(ValType::I32, LocalClass::Scalar);
        let r = fb.f.new_local(ValType::I32, LocalClass::RawRef);
        let y = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        fb.alloc(&mock, Operand::I64(3), r);
        fb.i(Inst::FuncTableIndex(g)).set(idx);
        let next = fb.block();
        fb.term(Terminator::Safepoint(Box::new(SafepointCall {
            callee: Callee::Indirect {
                ty: g_ty,
                index: Operand::Local(idx),
            },
            args: vec![Operand::FrameAddr(0), Operand::Local(n)],
            results: vec![y],
            effects: Effects::ALL,
            resume: ResumeDelivery::I64(y),
            next,
            on_exception: Some(prop),
        })));
        fb.at(next)
            .get(y)
            .i64c(10)
            .i(I::I64Mul)
            .get(r)
            .call(mock.get)
            .i(I::I64Add)
            .set(y);
        fb.term(Terminator::Return(vec![Operand::Local(y)]));
        mb.define_function(main, fb.finish()).unwrap();
    }
    {
        // tramp(x): my = worker.top_fp; return g(my, x)
        let mut fb = Fb::new(mb.new_function(tramp));
        let x = fb.f.param(0)[0];
        let my = fb.f.frame_local();
        let y = fb.f.new_local(ValType::I64, LocalClass::Scalar);
        let prop = propagate_block(&mut fb.f);
        fb.i(Inst::WorkerAddr)
            .i(I::I32Load(wasm_encoder::MemArg {
                offset: u64::from(LAYOUT.top_fp),
                align: 2,
                memory_index: 0,
            }))
            .set(my);
        fb.call_baml(g, vec![Operand::Local(x)], y, prop);
        fb.term(Terminator::Return(vec![Operand::Local(y)]));
        mb.define_function(tramp, fb.finish()).unwrap();
    }
    {
        // vf(n): v = suspend_val(n); return v   (a Value result)
        let mut fb = Fb::new(mb.new_function(vf));
        fb.f.set_overflow(mock.overflow());
        assert_eq!(fb.f.abi(), FunctionAbi::Baml);
        let n = fb.f.param(0)[0];
        let v = fb.f.new_value_local();
        fb.safepoint(
            mock.suspend_val,
            vec![Operand::Local(n)],
            vec![v.header, v.payload],
            SUSPEND,
            ResumeDelivery::Value {
                header: v.header,
                payload: v.payload,
            },
            None,
        );
        fb.term(Terminator::Return(vec![
            Operand::Local(v.header),
            Operand::Local(v.payload),
        ]));
        let mut f = fb.finish();
        f.set_result_box(ResultBox::Value);
        mb.define_function(vf, f).unwrap();
    }
    mb.export_function(main, "main");
    mb.export_function(tramp, "tramp");
    mb.export_function(vf, "vf");
    let m = mb.finish().unwrap();
    assert_eq!(m.function("tramp").unwrap().frame_size, 0);
    let g_expect = |n: i64| {
        let x = 3 * n + 1;
        let s1 = 3 * x + 1;
        x + s1 + i64::from(s1 as i32) + 500
    };
    for stress in [false, true] {
        let tcall = |n| CallSpec {
            raw: true,
            ..CallSpec::i64("tramp", &[n])
        };
        let vcall = |n| CallSpec {
            result: ResultKind::Value,
            ..CallSpec::i64("vf", &[n])
        };
        let out = run_one(
            m.clone(),
            stress,
            vec![
                CallSpec::i64("main", &[3]),
                CallSpec::i64("main", &[4]),
                tcall(3),
                tcall(5),
                vcall(1),
                vcall(2),
            ],
        );
        assert_eq!(out[0].results, [(g_expect(3) * 10 + 3).to_string()]);
        assert_eq!(out[1].results, [(g_expect(4) * 10 + 3).to_string()]);
        assert_eq!(out[2].results, [g_expect(3).to_string()]);
        assert_eq!(out[3].results, [g_expect(5).to_string()]);
        assert_eq!(out[3].mode, "resumed");
        assert_eq!(out[4].results, ["0", "4"]);
        assert_eq!(out[4].mode, "resumed");
        // 7 is odd, so the mock delivers it boxed: header 1, a heap pointer.
        assert_eq!(out[5].results[0], "1");
    }
}

/// A loop entered at two places (irreducible input) next to a suspendable
/// site whose landing creates another entry into a loop.
#[test]
fn irreducible_input() {
    let mut mb = builder();
    let mock = Mock::declare(&mut mb);
    let f = mb.declare_function("f", &P_I64, &[ValType::I64]);
    let mut fb = Fb::new(mb.new_function(f));
    fb.f.set_overflow(mock.overflow());
    let n = fb.f.param(0)[0];
    let s = fb.f.new_local(ValType::I64, LocalClass::Scalar);
    let c = fb.f.new_local(ValType::I32, LocalClass::Scalar);
    let (a, b, exit) = (fb.block(), fb.block(), fb.block());
    // entry: if n odd goto a else goto b; a -> b -> a cycle with exits.
    fb.get(n).i64c(1).i(I::I64And).i(I::I32WrapI64).set(c);
    fb.term(Terminator::Branch {
        cond: c,
        then_block: a,
        else_block: b,
    });
    fb.at(a).get(s).i64c(1).i(I::I64Add).set(s);
    fb.safepoint(
        mock.suspend_int,
        vec![Operand::Local(s)],
        vec![s],
        SUSPEND,
        ResumeDelivery::I64(s),
        None,
    );
    fb.get(s).call(mock.trace);
    fb.get(s).i64c(1000).i(I::I64GtS).set(c);
    fb.term(Terminator::Branch {
        cond: c,
        then_block: exit,
        else_block: b,
    });
    fb.at(b).get(s).i64c(2).i(I::I64Add).set(s);
    fb.get(s).call(mock.trace);
    fb.goto(a);
    fb.at(exit)
        .term(Terminator::Return(vec![Operand::Local(s)]));
    mb.define_function(f, fb.finish()).unwrap();
    mb.export_function(f, "f");
    let m = mb.finish().unwrap();
    let interp = |n: i64| {
        let mut s = 0i64;
        let mut tr = vec![];
        let mut at_a = n & 1 == 1;
        loop {
            if at_a {
                s = 3 * (s + 1) + 1;
                tr.push(s.to_string());
                if s > 1000 {
                    return (s, tr);
                }
            } else {
                s += 2;
                tr.push(s.to_string());
            }
            at_a = !at_a;
        }
    };
    let out = run_one(
        m,
        true,
        vec![CallSpec::i64("f", &[1]), CallSpec::i64("f", &[2])],
    );
    for (o, n) in out.iter().zip([1, 2]) {
        let (v, tr) = interp(n);
        assert_eq!(o.results, [v.to_string()]);
        assert_eq!(o.trace, tr);
    }
}

/// Malformed IR is reported, not encoded.
#[test]
fn invalid_ir_is_rejected() {
    type Build = fn(&mut Fb, &Mock);
    let cases: [(&str, Build); 5] = [
        ("writes the frame local", |fb, _| {
            let my = fb.f.frame_local();
            fb.i32c(0).set(my);
            fb.term(Terminator::Return(vec![Operand::I64(0)]));
        }),
        ("control instruction in a block", |fb, _| {
            fb.i(I::Br(0));
            fb.term(Terminator::Return(vec![Operand::I64(0)]));
        }),
        ("no terminator", |_, _| {}),
        ("delivery does not match results", |fb, mock| {
            let x = fb.f.new_local(ValType::I64, LocalClass::Scalar);
            fb.safepoint(
                mock.suspend_int,
                vec![Operand::I64(1)],
                vec![x],
                SUSPEND,
                ResumeDelivery::None,
                None,
            );
            fb.term(Terminator::Return(vec![Operand::Local(x)]));
        }),
        ("may_throw without a target", |fb, mock| {
            fb.safepoint(
                mock.throw_,
                vec![Operand::I64(1)],
                vec![],
                THROW,
                ResumeDelivery::None,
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
    // A function with a frame but no overflow action.
    let mut mb = builder();
    let mock = Mock::declare(&mut mb);
    let f = mb.declare_function("f", &P_I64, &[ValType::I64]);
    let mut fb = Fb::new(mb.new_function(f));
    fb.safepoint(mock.gc, vec![], vec![], ALLOC, ResumeDelivery::None, None);
    fb.term(Terminator::Return(vec![Operand::I64(0)]));
    mb.define_function(f, fb.finish()).unwrap();
    assert!(matches!(
        mb.finish(),
        Err(EmitError::MissingOverflowAction(_))
    ));
}
