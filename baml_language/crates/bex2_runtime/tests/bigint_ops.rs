//! `bigint` operators against `num_bigint`, at the limb boundaries.
#![cfg(not(stackless))]
#![allow(unsafe_code)]

use std::ptr;

use bex2_abi::{BigintOp, OSWorker, value_to_parts};
use bex2_heap::StackMaps;
use bex2_heap_types::Value;
use bex2_runtime::ops::{
    alloc_num_bigint, baml_rt_bigint_binop, baml_rt_bigint_cmp, baml_rt_bigint_from_le_bytes,
    baml_rt_bigint_neg, bigint_to_num, value_eq,
};
use num_bigint::{BigInt, Sign};

fn binop(w: &mut OSWorker, op: BigintOp, a: Value, b: Value) -> Value {
    let (ah, ap) = value_to_parts(a);
    let (bh, bp) = value_to_parts(b);
    let mut out = Value::NULL;
    unsafe { baml_rt_bigint_binop(w, u32::from(op as u8), ah, ap, bh, bp, &raw mut out) };
    out
}

fn expected(op: BigintOp, a: &BigInt, b: &BigInt) -> Option<BigInt> {
    let zero = BigInt::from(0);
    Some(match op {
        BigintOp::Add => a + b,
        BigintOp::Sub => a - b,
        BigintOp::Mul => a * b,
        BigintOp::Div if *b == zero => return None,
        BigintOp::Div => a / b,
        BigintOp::Mod if *b == zero => return None,
        BigintOp::Mod => a % b,
        BigintOp::BitAnd => a & b,
        BigintOp::BitOr => a | b,
        BigintOp::BitXor => a ^ b,
        BigintOp::Shl | BigintOp::Shr if b.sign() == Sign::Minus => return None,
        BigintOp::Shl => {
            a << u64::try_from(b)
                .ok()
                .filter(|sh| a.bits().saturating_add(*sh) <= 1 << 28)?
        }
        BigintOp::Shr => match u64::try_from(b) {
            Ok(sh) if sh < a.bits() => a >> sh,
            _ => BigInt::from(-i32::from(a.sign() == Sign::Minus)),
        },
    })
}

#[test]
fn operators_match_num_bigint_at_limb_boundaries() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 32 * 1024);
    let mut values = vec![];
    for bits in [
        0u32, 1, 6, 7, 62, 63, 64, 65, 126, 127, 128, 129, 191, 192, 300,
    ] {
        for near in -1..=1 {
            let v: BigInt = (BigInt::from(1) << bits) + near;
            values.push(-&v);
            values.push(v);
        }
    }
    let mark = w.root_mark();
    for a in &values {
        for b in &values {
            for raw in 0u8..32 {
                let Some(op) = BigintOp::from_u8(raw) else {
                    continue;
                };
                if matches!(op, BigintOp::Shl) && b.bits() > 12 && b.bits() < 29 {
                    continue;
                }
                let va = alloc_num_bigint(&mut w, a);
                let ra = w.push_root(va);
                let vb = alloc_num_bigint(&mut w, b);
                let va = w.get_root(ra);
                let out = binop(&mut w, op, va, vb);
                match expected(op, a, b) {
                    Some(want) => {
                        assert!(w.take_exception().is_none(), "{op:?} {a} {b}");
                        assert_eq!(unsafe { bigint_to_num(out) }, want, "{op:?} {a} {b}");
                        let ro = w.push_root(out);
                        let vw = alloc_num_bigint(&mut w, &want);
                        let out = w.get_root(ro);
                        assert!(unsafe { value_eq(&mut w, out, vw) });
                    }
                    None => assert!(w.take_exception().is_some(), "{op:?} {a} {b}"),
                }
                w.pop_roots_to(mark);
            }
            let va = alloc_num_bigint(&mut w, a);
            let ra = w.push_root(va);
            let vb = alloc_num_bigint(&mut w, b);
            let (ah, ap) = value_to_parts(w.get_root(ra));
            let (bh, bp) = value_to_parts(vb);
            assert_eq!(baml_rt_bigint_cmp(ah, ap, bh, bp), a.cmp(b) as i64);
            w.pop_roots_to(mark);
        }
        let (h, p) = value_to_parts(alloc_num_bigint(&mut w, a));
        let mut out = Value::NULL;
        unsafe { baml_rt_bigint_neg(w.as_mut(), h, p, &raw mut out) };
        assert_eq!(unsafe { bigint_to_num(out) }, -a);
        let mut bytes = a.to_signed_bytes_le();
        for _ in 0..3 {
            unsafe {
                baml_rt_bigint_from_le_bytes(w.as_mut(), bytes.as_ptr(), bytes.len(), &raw mut out);
            }
            assert_eq!(unsafe { bigint_to_num(out) }, *a);
            bytes.push(if a.sign() == Sign::Minus { 0xff } else { 0 });
        }
    }
}

#[test]
fn addition_past_the_size_cap_panics() {
    let mut w = OSWorker::with_initial_heap_size(0, StackMaps::empty(), ptr::null(), 32 * 1024);
    let max: BigInt = BigInt::from(1) << (baml_type::MAX_BIGINT_BITS - 1);
    let v = alloc_num_bigint(&mut w, &max);
    let out = binop(&mut w, BigintOp::Add, v, v);
    assert!(w.take_exception().is_some());
    assert!(out.is_null());
}
