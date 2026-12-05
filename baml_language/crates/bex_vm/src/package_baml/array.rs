use std::{borrow::Cow, cmp::Ordering};

use bex_heap::TlabHolder;
use bex_vm_types::{Object, ObjectType, types::Value};
use num_bigint::BigInt;
use smallvec::SmallVec;

use super::{ArrayView, BamlClassArray, NativeCallResult, PackageBamlImpl};
use crate::{
    BexVm,
    array_index::{resolve_index, resolve_insert_index, resolve_slice_bound},
    errors::{VmBamlError, VmInternalError, VmRustFnError},
};

// ── Natural-order sort machinery (`baml._rust_sort` fast path) ───────────────
//
// `Sortable.sort` routes homogeneous primitive arrays (int/bigint/string/
// float) here via the `_is_primitive_array` guard; everything else goes
// through `sort_by` with an `a.cmp(b)` comparator. The float domain orders by
// `float_order::cmp` — BAML's total float order, which gives NaN a defined
// position — the same definition `baml.ops.Compare for float` and the
// comparison opcodes use, so the fast path and the comparator path can never
// disagree on an ordering.
// The mixed-domain / null / non-primitive rejections below are defensive:
// `_rust_sort` is only reached for arrays the type system already proved
// homogeneous primitive.

#[derive(Clone, Copy)]
pub(super) enum NaturalDomain {
    Int,
    Float,
    Bigint,
    String,
}

#[derive(Clone, Copy)]
enum NaturalKind {
    Int,
    Float,
    Bigint,
    String,
}

fn value_type_name(vm: &BexVm, value: Value) -> String {
    if value.is_null() {
        return "null".to_string();
    }
    if value.as_int().is_some() {
        return "int".to_string();
    }
    if value.as_bool().is_some() {
        return "bool".to_string();
    }
    if value.is_omitted() {
        return "omitted".to_string();
    }
    if value.is_inline_float() {
        return ObjectType::Float.to_string();
    }
    if let Some(ptr) = value.as_object_ptr() {
        return ObjectType::of(vm.get_object(ptr)).to_string();
    }
    "unknown".to_string()
}

/// A natural-order sort saw a value its domain cannot order.
///
/// `baml._rust_sort` declares `throws never`, and `Sortable.sort` only reaches
/// it behind the `_is_primitive_array` guard on a homogeneous `T[]`, so every
/// rejection here is a guard/element-type inconsistency rather than anything
/// user code can provoke.
fn invalid_sort(context: &str, message: impl Into<String>) -> VmRustFnError {
    VmInternalError::BridgeFailure {
        message: format!("{context}: {}", message.into()),
    }
    .into()
}

fn natural_kind(vm: &BexVm, context: &str, value: Value) -> Result<NaturalKind, VmRustFnError> {
    if value.is_null() {
        return Err(invalid_sort(
            context,
            "natural ordering does not support null",
        ));
    }
    if value.as_int().is_some() {
        return Ok(NaturalKind::Int);
    }
    if value.is_inline_float() {
        return Ok(NaturalKind::Float);
    }
    let Some(ptr) = value.as_object_ptr() else {
        return Err(invalid_sort(
            context,
            format!(
                "natural ordering does not support {}",
                value_type_name(vm, value)
            ),
        ));
    };
    match vm.get_object(ptr) {
        // NaN is *not* rejected: the float domain orders by BAML's total
        // float order, which gives NaN a defined position.
        Object::Float(_) => Ok(NaturalKind::Float),
        Object::Bigint(_) => Ok(NaturalKind::Bigint),
        Object::String(_) => Ok(NaturalKind::String),
        _ => Err(invalid_sort(
            context,
            format!(
                "natural ordering does not support {}",
                value_type_name(vm, value)
            ),
        )),
    }
}

pub(super) fn validate_natural_order_with_vm(
    vm: &BexVm,
    context: &str,
    values: &[Value],
) -> Result<NaturalDomain, VmRustFnError> {
    let mut has_int = false;
    let mut has_float = false;
    let mut has_bigint = false;
    let mut has_string = false;

    for value in values {
        match natural_kind(vm, context, *value)? {
            NaturalKind::Int => has_int = true,
            NaturalKind::Float => has_float = true,
            NaturalKind::Bigint => has_bigint = true,
            NaturalKind::String => has_string = true,
        }
    }

    let numeric_domains = usize::from(has_float) + usize::from(has_bigint);
    if has_string && (has_int || has_float || has_bigint) {
        return Err(invalid_sort(
            context,
            "natural ordering does not support mixing string with numeric values",
        ));
    }
    if has_float && has_bigint {
        return Err(invalid_sort(
            context,
            "natural ordering does not support mixing float and bigint values",
        ));
    }
    if has_string {
        Ok(NaturalDomain::String)
    } else if numeric_domains == 0 {
        Ok(NaturalDomain::Int)
    } else if has_float {
        Ok(NaturalDomain::Float)
    } else {
        Ok(NaturalDomain::Bigint)
    }
}

fn value_as_float_for_sort(value: Value) -> f64 {
    if let Some(i) = value.as_int() {
        #[allow(clippy::cast_precision_loss)]
        return i as f64;
    }
    value
        .as_float()
        .expect("validated float sort value should be float or int")
}

fn value_as_bigint_cow_for_sort(vm: &BexVm, value: Value) -> Cow<'_, BigInt> {
    if let Some(i) = value.as_int() {
        return Cow::Owned(BigInt::from(i));
    }
    let ptr = value
        .as_object_ptr()
        .expect("validated bigint sort value should be object-backed");
    match vm.get_object(ptr) {
        Object::Bigint(arc) => Cow::Borrowed(arc.as_ref()),
        _ => unreachable!("validated bigint sort value should be bigint or int"),
    }
}

fn value_as_string_for_sort(vm: &BexVm, value: Value) -> &bex_str::BexStr {
    let ptr = value
        .as_object_ptr()
        .expect("validated string sort value should be object-backed");
    match vm.get_object(ptr) {
        Object::String(s) => s,
        _ => unreachable!("validated string sort value should be string"),
    }
}

pub(super) fn compare_natural_values(
    vm: &BexVm,
    domain: NaturalDomain,
    left: Value,
    right: Value,
) -> Ordering {
    match domain {
        NaturalDomain::Int => left
            .as_int()
            .expect("validated int sort value should be int")
            .cmp(
                &right
                    .as_int()
                    .expect("validated int sort value should be int"),
            ),
        NaturalDomain::Float => bex_vm_types::float_order::cmp(
            value_as_float_for_sort(left),
            value_as_float_for_sort(right),
        ),
        NaturalDomain::Bigint => {
            value_as_bigint_cow_for_sort(vm, left).cmp(&value_as_bigint_cow_for_sort(vm, right))
        }
        NaturalDomain::String => {
            value_as_string_for_sort(vm, left).cmp(value_as_string_for_sort(vm, right))
        }
    }
}

/// Whether the first element's runtime type tag puts `values` in one of the
/// natural-sort primitive domains. Decides `Sortable.sort`'s dispatch (see
/// `baml._is_primitive_array` in `comparable.baml`). Empty → `true`.
pub(super) fn is_primitive_array_values(vm: &BexVm, values: &[Value]) -> bool {
    match values.first() {
        None => true,
        Some(v) => {
            if v.as_int().is_some() || v.is_inline_float() {
                true
            } else if let Some(ptr) = v.as_object_ptr() {
                matches!(
                    vm.get_object(ptr),
                    Object::Float(_) | Object::Bigint(_) | Object::String(_)
                )
            } else {
                false
            }
        }
    }
}

impl BamlClassArray for PackageBamlImpl {
    #[allow(clippy::cast_possible_wrap)]
    fn length(array: ArrayView<'_>) -> i64 {
        array.len() as i64
    }

    #[allow(clippy::cast_possible_wrap)]
    fn push(vm: &mut BexVm, array: &Value, item: &Value) -> Result<i64, VmRustFnError> {
        let mut array = vm.as_array_mut(array)?;
        array.push(*item);
        Ok(array.len() as i64)
    }

    fn at(array: ArrayView<'_>, index: i64) -> Option<Value> {
        resolve_index(index, array.len()).map(|i| array[i])
    }

    /// Builds a new array of `length` elements, each equal to `value`.
    ///
    /// Static constructor for `baml.Array.filled`. A negative `length` clamps to
    /// an empty array. `Value` is `Copy`, so every slot shares the same `value`
    /// (for reference types, the same underlying object).
    ///
    /// The two non-positive cases are handled explicitly so they are not
    /// conflated:
    /// - A negative `length` clamps to an empty array, as documented.
    /// - A `length` that exceeds `usize::MAX` (only possible on 32-bit targets
    ///   such as `wasm32-unknown-unknown`) is requesting more elements than the
    ///   platform can address, so it saturates to `usize::MAX`. The subsequent
    ///   allocation then fails loudly rather than silently producing an empty
    ///   array.
    fn filled(length: i64, value: &Value) -> Vec<Value> {
        if length <= 0 {
            return Vec::new();
        }
        let count = usize::try_from(length).unwrap_or(usize::MAX);
        vec![*value; count]
    }

    fn concat(array: ArrayView<'_>, other: &[Value]) -> Vec<Value> {
        array.iter().chain(other.iter()).copied().collect()
    }

    fn pop(vm: &mut BexVm, array: &Value) -> Result<Option<Value>, VmRustFnError> {
        Ok(vm.as_array_mut(array)?.pop())
    }

    fn remove_at(
        vm: &mut BexVm,
        array: &Value,
        index: i64,
    ) -> Result<Option<Value>, VmRustFnError> {
        let mut array = vm.as_array_mut(array)?;
        Ok(resolve_index(index, array.len()).map(|index| array.remove(index)))
    }

    fn reverse(array: ArrayView<'_>) -> Vec<Value> {
        let mut result = array.to_vec();
        result.reverse();
        result
    }

    fn slice(array: ArrayView<'_>, start: i64, end: i64) -> Vec<Value> {
        let start = resolve_slice_bound(start, array.len());
        // An `end` resolving before `start` yields an empty slice.
        let end = resolve_slice_bound(end, array.len()).max(start);
        array[start..end].to_vec()
    }

    fn clear(vm: &mut BexVm, array: &Value) -> Result<(), VmRustFnError> {
        vm.as_array_mut(array)?.clear();
        Ok(())
    }

    fn shift(vm: &mut BexVm, array: &Value) -> Result<Option<Value>, VmRustFnError> {
        let mut array = vm.as_array_mut(array)?;
        Ok(if array.is_empty() {
            None
        } else {
            Some(array.remove(0))
        })
    }

    #[allow(clippy::cast_possible_wrap)]
    fn unshift(vm: &mut BexVm, array: &Value, item: &Value) -> Result<i64, VmRustFnError> {
        let mut array = vm.as_array_mut(array)?;
        array.insert(0, *item);
        Ok(array.len() as i64)
    }

    #[allow(clippy::cast_possible_wrap)]
    fn insert(vm: &mut BexVm, array: &Value, item: &Value, idx: i64) -> Result<i64, VmRustFnError> {
        let mut array = vm.as_array_mut(array)?;
        let len = array.len();
        // A negative `idx` counts from the end; `[0, len]` is the valid range
        // (inserting at `len` appends).
        let Some(idx) = resolve_insert_index(idx, len) else {
            return Err(VmBamlError::InvalidArgument {
                message: format!("array.insert: idx ({idx}) is out of range for length {len}"),
            }
            .into());
        };
        array.insert(idx, *item);
        Ok(array.len() as i64)
    }

    fn splice(
        vm: &mut BexVm,
        array: &Value,
        start: i64,
        count: i64,
        replace: &[Value],
    ) -> Result<(), VmRustFnError> {
        let mut array = vm.as_array_mut(array)?;
        let len = array.len();
        // A negative `start` counts from the end; `[0, len]` is the valid range.
        let Some(start) = resolve_insert_index(start, len) else {
            return Err(VmBamlError::InvalidArgument {
                message: format!("array.splice: start ({start}) is out of range for length {len}"),
            }
            .into());
        };
        let Ok(count) = usize::try_from(count) else {
            return Err(VmBamlError::InvalidArgument {
                message: format!("array.splice: count ({count}) is negative"),
            }
            .into());
        };
        let end = start.saturating_add(count).min(len);
        array.splice(start..end, replace.iter().copied());
        Ok(())
    }

    fn join(vm: &mut BexVm, array: &Value, separator: &bex_str::BexStr) -> NativeCallResult {
        let joined = match vm.as_array(array) {
            Ok(elements) => {
                join_string_elements(vm, &elements, separator).ok_or_else(|| elements.to_vec())
            }
            Err(err) => return err.into(),
        };
        match joined {
            Ok(joined) => NativeCallResult::Done(Value::object(vm.alloc_string(joined))),
            Err(elements) => {
                super::root::join_honoring_overrides(vm, elements, separator.as_str().to_owned())
            }
        }
    }
}

/// `elements` joined by `separator` when every element is a string, the usual
/// case: a string renders as itself, so there is no `to_string` to dispatch,
/// and the parts are copied once into a buffer of the final size. `None` when
/// some element is not a string.
fn join_string_elements(
    vm: &BexVm,
    elements: &[Value],
    separator: &bex_str::BexStr,
) -> Option<bex_str::BexStr> {
    let mut parts: SmallVec<[&bex_str::BexStr; 32]> =
        SmallVec::with_capacity(elements.len().saturating_mul(2));
    for (index, element) in elements.iter().enumerate() {
        let Object::String(text) = vm.get_object(element.as_object_ptr()?) else {
            return None;
        };
        if index > 0 && !separator.is_empty() {
            parts.push(separator);
        }
        parts.push(text);
    }
    Some(bex_str::BexStr::concat_many(&parts))
}
