//! Native C-ABI implementations for `baml.Float`, `baml.Int`, `baml._trunc_to_int`,
//! and `baml._compare_structural_default`.

use std::{cmp::Ordering as StdOrdering, collections::HashSet, ffi::c_void, ptr::NonNull};

use baml_heap2_types::{CellObject, ThinPtr, TupleObject, Value, atomic_load_value_relaxed, tag};
use bex2_heap::OSWorker;

use super::{
    alloc_baml_enum, arg, read_bigint, read_bool, read_float, read_int, read_str_owned,
    start_ready_async, throw_baml_error, write_out,
};
use crate::ops::{MAX_RECURSION_DEPTH, read_bytes_slice, read_str};

// ============================================================================
// `baml.Float` Bare Scalar Math Methods
// ============================================================================

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_3_abs")]
pub extern "C" fn float_abs(x: f64) -> f64 {
    x.abs()
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_6_signum")]
pub extern "C" fn float_signum(x: f64) -> f64 {
    if x.is_nan() { 1.0 } else { x.signum() }
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_5_floor")]
pub extern "C" fn float_floor(x: f64) -> f64 {
    x.floor()
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_4_ceil")]
pub extern "C" fn float_ceil(x: f64) -> f64 {
    x.ceil()
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_5_round")]
pub extern "C" fn float_round(x: f64) -> f64 {
    x.round()
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_5_trunc")]
pub extern "C" fn float_trunc(x: f64) -> f64 {
    x.trunc()
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_4_sqrt")]
pub extern "C" fn float_sqrt(x: f64) -> f64 {
    x.sqrt()
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_3_pow")]
pub extern "C" fn float_pow(x: f64, exp: f64) -> f64 {
    x.powf(exp)
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_3_log")]
pub extern "C" fn float_log(x: f64, base: f64) -> f64 {
    x.log(base)
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_5_log10")]
pub extern "C" fn float_log10(x: f64) -> f64 {
    x.log10()
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_4_cbrt")]
pub extern "C" fn float_cbrt(x: f64) -> f64 {
    x.cbrt()
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_5_hypot")]
pub extern "C" fn float_hypot(x: f64, other: f64) -> f64 {
    x.hypot(other)
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_3_sin")]
pub extern "C" fn float_sin(x: f64) -> f64 {
    x.sin()
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_3_cos")]
pub extern "C" fn float_cos(x: f64) -> f64 {
    x.cos()
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_3_tan")]
pub extern "C" fn float_tan(x: f64) -> f64 {
    x.tan()
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_4_asin")]
pub extern "C" fn float_asin(x: f64) -> f64 {
    x.asin()
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_4_acos")]
pub extern "C" fn float_acos(x: f64) -> f64 {
    x.acos()
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_4_atan")]
pub extern "C" fn float_atan(x: f64) -> f64 {
    x.atan()
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_5_atan2")]
pub extern "C" fn float_atan2(x: f64, other: f64) -> f64 {
    x.atan2(other)
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_4_sinh")]
pub extern "C" fn float_sinh(x: f64) -> f64 {
    x.sinh()
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_4_cosh")]
pub extern "C" fn float_cosh(x: f64) -> f64 {
    x.cosh()
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_4_tanh")]
pub extern "C" fn float_tanh(x: f64) -> f64 {
    x.tanh()
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_5_asinh")]
pub extern "C" fn float_asinh(x: f64) -> f64 {
    x.asinh()
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_5_acosh")]
pub extern "C" fn float_acosh(x: f64) -> f64 {
    x.acosh()
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_5_atanh")]
pub extern "C" fn float_atanh(x: f64) -> f64 {
    x.atanh()
}

#[unsafe(export_name = "__baml_rust_F_4_baml_0_16__utrunc_uto_uint")]
#[allow(clippy::cast_possible_truncation)]
pub extern "C" fn trunc_to_int(x: f64) -> i64 {
    x as i64
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_5_Float_5_parse")]
pub unsafe extern "C" fn float_parse(worker: *mut OSWorker, argv: *const Value, out: *mut Value) {
    let s = unsafe { read_str_owned(arg(argv, 0)) };
    match s.parse::<f64>() {
        Ok(f) => unsafe { write_out(out, Value::float(f)) },
        Err(e) => {
            let w = unsafe { &mut *worker };
            throw_baml_error(
                w,
                "errors.ParseError",
                &format!("float.parse: cannot parse {s:?} as float: {e}"),
            );
            unsafe { write_out(out, Value::NULL) };
        }
    }
}

// ============================================================================
// `baml.Int` Bare Scalar Bit Ops & Parse
// ============================================================================

#[unsafe(export_name = "__baml_rust_M_4_baml_0_3_Int_14_leading_uzeros")]
pub extern "C" fn int_leading_zeros(x: i64) -> i64 {
    i64::from(x.leading_zeros())
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_3_Int_15_trailing_uzeros")]
pub extern "C" fn int_trailing_zeros(x: i64) -> i64 {
    i64::from(x.trailing_zeros())
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_3_Int_11_count_uones")]
pub extern "C" fn int_count_ones(x: i64) -> i64 {
    i64::from(x.count_ones())
}

#[unsafe(export_name = "__baml_rust_M_4_baml_0_3_Int_5_parse")]
pub unsafe extern "C" fn int_parse(worker: *mut OSWorker, argv: *const Value, out: *mut Value) {
    let s = unsafe { read_str_owned(arg(argv, 0)) };
    match s.parse::<i64>() {
        Ok(n) => unsafe { write_out(out, Value::int(n)) },
        Err(e) => {
            let w = unsafe { &mut *worker };
            throw_baml_error(
                w,
                "errors.ParseError",
                &format!("int.parse: cannot parse {s:?} as int: {e}"),
            );
            unsafe { write_out(out, Value::NULL) };
        }
    }
}

// ============================================================================
// `baml._compare_structural_default`
// ============================================================================

/// BAML's total float order: `-inf < ... < -0.0 == 0.0 < ... < +inf < NaN`, `NaN == NaN`.
#[inline]
fn cmp_float_total(a: f64, b: f64) -> StdOrdering {
    a.partial_cmp(&b)
        .unwrap_or_else(|| a.is_nan().cmp(&b.is_nan()))
}

fn resolve_cells(mut v: Value) -> Option<Value> {
    let mut steps = 0usize;
    while v.type_id() == tag::CELL {
        let ptr = v.as_ptr_unchecked().cast::<CellObject>();
        if ptr.is_null() || steps >= MAX_RECURSION_DEPTH {
            return None;
        }
        v = unsafe { (*ptr).value.get_relaxed() };
        steps += 1;
    }
    Some(v)
}

fn compare_structural(
    a: Value,
    b: Value,
    visited: &mut HashSet<(usize, usize)>,
    depth: usize,
) -> StdOrdering {
    if depth >= MAX_RECURSION_DEPTH {
        return StdOrdering::Equal;
    }
    let (Some(a), Some(b)) = (resolve_cells(a), resolve_cells(b)) else {
        return StdOrdering::Equal;
    };
    if a == b {
        return StdOrdering::Equal;
    }
    match (a.type_id(), b.type_id()) {
        (tag::INT, tag::INT) => read_int(a).cmp(&read_int(b)),
        (tag::BOOL, tag::BOOL) => read_bool(a).cmp(&read_bool(b)),
        (tag::FLOAT, tag::FLOAT) => cmp_float_total(read_float(a), read_float(b)),
        (ta, tb) if tag::is_string_tag(ta) && tag::is_string_tag(tb) => {
            let sa = unsafe { read_str(a) }.unwrap_or("");
            let sb = unsafe { read_str(b) }.unwrap_or("");
            sa.cmp(sb)
        }
        (tag::BIGINT, tag::BIGINT) => {
            let ba = unsafe { read_bigint(a) };
            let bb = unsafe { read_bigint(b) };
            ba.cmp(&bb)
        }
        (tag::BYTES, tag::BYTES) => {
            let ba = unsafe { read_bytes_slice(a) }.unwrap_or(&[]);
            let bb = unsafe { read_bytes_slice(b) }.unwrap_or(&[]);
            ba.cmp(bb)
        }
        (tag::TUPLE, tag::TUPLE) => {
            let pa = a.as_ptr_unchecked();
            let pb = b.as_ptr_unchecked();
            if pa.is_null() || pb.is_null() {
                return StdOrdering::Equal;
            }
            if !visited.insert((pa as usize, pb as usize)) {
                return StdOrdering::Equal;
            }
            let ta =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(pa.cast())) };
            let tb =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(pb.cast())) };
            let len_a = unsafe { *ta.as_ref().len() } as usize;
            let len_b = unsafe { *tb.as_ref().len() } as usize;
            let slots_a = unsafe { TupleObject::data_ptr_raw(pa) };
            let slots_b = unsafe { TupleObject::data_ptr_raw(pb) };
            let common = len_a.min(len_b);
            for i in 0..common {
                let ea = unsafe { atomic_load_value_relaxed(&raw const (*slots_a.add(i)).value) };
                let eb = unsafe { atomic_load_value_relaxed(&raw const (*slots_b.add(i)).value) };
                let ord = compare_structural(ea, eb, visited, depth + 1);
                if ord != StdOrdering::Equal {
                    return ord;
                }
            }
            len_a.cmp(&len_b)
        }
        _ => StdOrdering::Equal,
    }
}

#[unsafe(export_name = "__baml_rust_F_4_baml_0_30__ucompare_ustructural_udefault")]
pub unsafe extern "C" fn compare_structural_default(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    let a = unsafe { arg(argv, 0) };
    let b = unsafe { arg(argv, 1) };
    let mut visited = HashSet::new();
    let ord = compare_structural(a, b, &mut visited, 0);
    let discriminant = match ord {
        StdOrdering::Less => 0,
        StdOrdering::Equal => 1,
        StdOrdering::Greater => 2,
    };
    unsafe {
        start_ready_async(worker, move |_w| {
            Ok(alloc_baml_enum("ops.Ordering", discriminant))
        })
    }
}
