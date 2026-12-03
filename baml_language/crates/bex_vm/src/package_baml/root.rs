use std::collections::{HashMap, HashSet};

use bex_heap::TlabHolder;
use bex_vm_types::{
    Field, HeapPtr, InstanceRef, ObjectType, RootHaver, RootVisitor, ValueKind,
    types::{Array, Map, Object, Value},
};

use super::{
    BamlPackageBaml, Continuation, NativeCallResult, PackageBamlImpl,
    array::{
        NaturalDomain, compare_natural_values, is_primitive_array_values,
        validate_natural_order_with_vm,
    },
    make_to_string_callee,
};
use crate::{
    BexVm,
    errors::{VmBamlError, VmInternalError, VmRustFnError},
};

impl BamlPackageBaml for PackageBamlImpl {
    fn deep_copy(vm: &mut BexVm, value: &Value) -> Result<Value, VmRustFnError> {
        let mut copied_objects = HashMap::new();
        Ok(deep_copy_value_recursive(vm, *value, &mut copied_objects)?)
    }

    /// `baml._is_primitive_array(arr)` — `Sortable.sort`'s dispatch guard:
    /// whether the first element's runtime tag is a natural-sort primitive
    /// (int/bigint/string/float). Empty arrays report `true`.
    fn _is_primitive_array(vm: &BexVm, arr: &[Value]) -> bool {
        is_primitive_array_values(vm, arr)
    }

    /// `baml._rust_sort(arr)` — the primitive fast path of `Sortable.sort`.
    /// Stable natural-order sort of a homogeneous primitive array, in place
    /// (the receiver's backing `Vec` is sorted or replaced; the returned value
    /// IS the receiver). The comparator is pure Rust — no per-pair yield to
    /// BAML — and the float domain uses BAML's total float order, so no domain
    /// throws.
    /// The validation rejections are defensive only: the `_is_primitive_array`
    /// guard plus `T[]` homogeneity make them unreachable from `Sortable.sort`.
    fn _rust_sort(vm: &mut BexVm, arr: &Value) -> NativeCallResult {
        let domain = {
            let values = match vm.as_array(arr) {
                Ok(guard) => guard,
                Err(e) => return NativeCallResult::Error(e.into()),
            };
            if values.len() <= 1 {
                return NativeCallResult::Done(*arr);
            }
            match validate_natural_order_with_vm(vm, "sort", &values) {
                Ok(domain) => domain,
                Err(e) => return NativeCallResult::Error(e),
            }
        };
        if matches!(domain, NaturalDomain::Int) {
            // Int values are tag-only (no heap reads), so the comparator
            // needs no `&BexVm` and the backing Vec sorts truly in place.
            let mut values = match vm.as_array_mut(arr) {
                Ok(guard) => guard,
                Err(e) => return NativeCallResult::Error(e.into()),
            };
            values.sort_by(|left, right| {
                left.as_int()
                    .expect("validated int sort value should be int")
                    .cmp(
                        &right
                            .as_int()
                            .expect("validated int sort value should be int"),
                    )
            });
            return NativeCallResult::Done(*arr);
        }
        // Heap-read domains (float/bigint/string): the comparator needs
        // `&BexVm`, which conflicts with holding the array's mutable guard —
        // sort a snapshot of the backing Vec, then swap it back in. One Vec
        // (re)allocation; still no per-element BAML round trips or re-push.
        let mut values = match vm.as_array(arr) {
            Ok(guard) => guard.to_vec(),
            Err(e) => return NativeCallResult::Error(e.into()),
        };
        values.sort_by(|left, right| compare_natural_values(vm, domain, *left, *right));
        match vm.as_array_mut(arr) {
            Ok(mut guard) => *guard = values,
            Err(e) => return NativeCallResult::Error(e.into()),
        }
        NativeCallResult::Done(*arr)
    }

    /// `baml._to_string_default(value)` renders `value` for `string.from`,
    /// honoring `baml.ToString` overrides at every depth: `value`'s own override (if any) wins, and any *nested* value
    /// whose runtime class overrides `to_string` is rendered via that override
    /// rather than structurally. Everything else renders structurally (primitives
    /// naturally; containers/instances as `[a, b]` / `Class { f: v }`, with nested
    /// strings quoted). Total — `string.from` is `throws never`.
    ///
    /// `_to_string_default` is the `baml.ToString` interface's default body and
    /// the structural fallback: the walker already applies `value`'s own
    /// override when present, so an empty `implements baml.ToString {}` (whose
    /// runtime class carries no in-body override) still serializes
    /// structurally with nested overrides honored.
    fn _to_string_default(vm: &mut BexVm, value: &Value) -> NativeCallResult {
        render_to_string_honoring_overrides(vm, *value)
    }

    /// `baml._to_string_primitive(value)` renders an `int`, `float`, `bool` or
    /// `null` exactly as `_to_string_default` does. The compiler calls it only
    /// for those types; any other value still renders, structurally.
    fn _to_string_primitive(vm: &BexVm, value: &Value) -> bex_str::BexStr {
        if let Some(text) = primitive_text(vm, *value) {
            return text;
        }
        let mut state = StringRenderState::with_overrides(&[], &[]);
        let mut sink = StringRenderSink::default();
        let Ok(()) = render_to_sink(vm, *value, false, 0, &mut state, &mut sink);
        sink.0.into()
    }

    /// `baml._to_json_default(value)` renders
    /// `value` to a `json` value for `baml.json.from`, honoring `baml.ToJson`
    /// overrides at every depth. The json analog of `_to_string_default`;
    /// delegates to the override-honoring walker in `json.rs`. Unlike the string
    /// renderer, this can throw `SerializationError` for values with no json
    /// representation.
    fn _to_json_default(vm: &mut BexVm, value: &Value) -> NativeCallResult {
        super::json::render_to_json_honoring_overrides(vm, *value)
    }

    fn _from_json_structural_default(vm: &mut BexVm, j: &Value) -> NativeCallResult {
        super::json::json_to_structural_default(vm, *j)
    }

    fn _equals_structural_default(vm: &mut BexVm, a: &Value, b: &Value) -> NativeCallResult {
        super::ops::equals_structural_default(vm, *a, *b)
    }

    fn _compare_structural_default(vm: &mut BexVm, a: &Value, b: &Value) -> NativeCallResult {
        super::ops::compare_structural_default(vm, *a, *b)
    }

    fn _hash_structural_default(vm: &mut BexVm, value: &Value, state: &Value) -> NativeCallResult {
        super::hashing::hash_structural_default(vm, *value, *state)
    }

    /// `baml._cleanup_begin(value)` — BEP-042 / BEP-093 `baml.Cleanup` run-once guard.
    ///
    /// Atomically test-and-sets `value`'s per-instance "cleaned" latch and
    /// returns `true` iff this is the first `cleanup` invocation on that
    /// instance (so the compiled guard runs the body); a later invocation —
    /// explicit, `defer`, or the GC finalizer — returns `false` and the body
    /// is skipped. The latch is set on entry: a `cleanup` that panics is still
    /// considered cleaned and will not be retried.
    ///
    /// The guard is only emitted for in-body `implements baml.Cleanup` methods,
    /// whose `self` is always an instance.
    fn _cleanup_begin(vm: &BexVm, value: &Value) -> bool {
        let subject = value
            .as_object_ptr()
            .and_then(|ptr| vm.cleanup_subject(ptr));
        debug_assert!(
            subject.is_some(),
            "the `cleanup` guard runs on an instance receiver"
        );
        subject.is_none_or(bex_vm_types::CleanupSubject::begin)
    }

    // ── Numeric-array reductions (formerly `baml.math.*`) ──────────────────────
    //
    // Private native backings for the `Summable` / `FloatStats` methods declared
    // in `containers.baml`. `expect_int` / `expect_float` are infallible reads:
    // the type system proves each element's tag before execution reaches here.

    /// `baml._sum_int(values)` — native backing for `int[].sum()`.
    ///
    /// Accumulates left-to-right from `0`, wrapping exactly like repeated `+`.
    /// The empty array sums to `0`.
    fn _sum_int(values: &[Value]) -> i64 {
        let mut acc: i64 = 0;
        for (index, value) in values.iter().enumerate() {
            acc = acc.wrapping_add(expect_int(*value, "_sum_int", index));
        }
        acc
    }

    /// `baml._sum_float(values)` — native backing for `float[].sum()`.
    ///
    /// Sums left-to-right from `0.0`; the empty array sums to `0.0`. Never throws.
    fn _sum_float(vm: &BexVm, values: &[Value]) -> f64 {
        values
            .iter()
            .enumerate()
            .map(|(index, value)| expect_float(vm, *value, "_sum_float", index))
            .sum()
    }

    /// `baml._median_float(values)` — native backing for `float[].median()`.
    ///
    /// Sorts a copy in BAML's total float order (matching `float[].sort()`) so
    /// the caller's array is left untouched. Throws `InvalidArgument` when
    /// `values` is empty.
    fn _median_float(vm: &BexVm, values: &[Value]) -> Result<f64, VmRustFnError> {
        if values.is_empty() {
            return Err(VmBamlError::InvalidArgument {
                message: "float[].median: cannot take the median of an empty array".to_string(),
            }
            .into());
        }
        let mut sorted: Vec<f64> = values
            .iter()
            .enumerate()
            .map(|(index, value)| expect_float(vm, *value, "_median_float", index))
            .collect();
        sorted.sort_by(|a, b| bex_vm_types::float_order::cmp(*a, *b));
        let mid = sorted.len() / 2;
        if sorted.len() % 2 == 1 {
            Ok(sorted[mid])
        } else {
            Ok(f64::midpoint(sorted[mid - 1], sorted[mid]))
        }
    }

    /// `baml._trunc_to_int(value)` — saturating truncation toward zero (formerly
    /// the public `baml.math.trunc`). Rust's `as` cast saturates to the `i64`
    /// range and maps NaN to `0`; never throws.
    #[allow(clippy::cast_possible_truncation)]
    fn _trunc_to_int(value: f64) -> i64 {
        value as i64
    }
}

/// Whether `value`'s runtime type carries a `baml.ToString` override.
/// Shares `make_to_string_callee`'s rule resolution (so the two agree on every
/// value kind) but allocates nothing on the VM heap, so it is safe to call
/// during the allocation-free pre-order collection pass. A resolver error
/// PROPAGATES (`shim_rule_method`'s own contract: never a silent structural
/// fallback) — swallowing it here would let the collection pass disagree
/// with the dispatch pass.
fn has_to_string_override(
    vm: &BexVm,
    value: Value,
) -> Result<bool, crate::errors::VmInternalError> {
    Ok(matches!(
        super::shim_rule_method(vm, value, crate::lang_items::BAML_TO_STRING, "to_string")?,
        Some(resolved) if !resolved.is_default
    ))
}

/// Pre-order DFS collecting, by heap pointer and in render order, every
/// sub-value of `value` whose runtime class overrides `baml.ToString`. An
/// override node is recorded and *not* descended into — its `to_string` owns its
/// whole subtree. Immutable and allocation-free so the garbage collector cannot
/// move objects mid-walk. Matches the traversal order of [`render_to_sink`] so
///
/// `S` is the sink the value is rendered into: a value the sink or the walk
/// renders whole is not descended into here either, since nothing inside it
/// is rendered.
pub(super) fn collect_to_string_overrides<S: StructuralRenderSink>(
    vm: &BexVm,
    value: Value,
    out: &mut Vec<HeapPtr>,
) -> Result<(), crate::errors::VmInternalError> {
    collect_to_string_overrides_within::<S>(vm, value, out, &mut HashSet::new())
}

/// Whether the structural walk shows the instance of `class` as its class
/// alone. A `baml.media` value does: the fields that hold its content are the
/// standard library's own.
fn shows_no_fields(class: &bex_vm_types::Class) -> bool {
    class
        .media
        .and_then(baml_type::MediaKind::concrete)
        .is_some()
}

fn collect_to_string_overrides_within<S: StructuralRenderSink>(
    vm: &BexVm,
    value: Value,
    out: &mut Vec<HeapPtr>,
    active: &mut HashSet<HeapPtr>,
) -> Result<(), crate::errors::VmInternalError> {
    let ValueKind::Object(ptr) = value.kind() else {
        return Ok(());
    };
    if is_primitive_object(vm, ptr) {
        return Ok(());
    }
    if has_to_string_override(vm, value)? {
        out.push(ptr);
        return Ok(());
    }
    if S::is_special(vm, value)
        || vm
            .get_instance(ptr)
            .is_some_and(|instance| shows_no_fields(instance.class_object()))
    {
        return Ok(());
    }
    if !active.insert(ptr) {
        return Ok(());
    }
    // Snapshot children (owned), dropping the heap borrow / container lock before
    // recursing - same discipline as `render_to_sink`'s `DisplaySnap`. The
    // child order (array elements, map key/value pairs, instance fields) matches
    // the renderer so the two stay index-aligned.
    let children: Vec<Value> = match vm.get_object(ptr) {
        Object::Array(values) => values.to_vec(),
        Object::Tuple(tuple) => tuple.slot_values().collect(),
        Object::Map(map) => map
            .snapshot_entries()
            .into_iter()
            .flat_map(|(key, value)| [key, value])
            .collect(),
        Object::Instance => vm
            .get_instance(ptr)
            .into_iter()
            .flat_map(InstanceRef::fields)
            .filter_map(Field::as_value)
            .collect(),
        _ => Vec::new(),
    };
    for v in children {
        collect_to_string_overrides_within::<S>(vm, v, out, active)?;
    }
    active.remove(&ptr);
    Ok(())
}

/// Entry point for `_to_string_default`. Collects the
/// override-bearing sub-values (pass 1, sync), dispatches `to_string` on each in
/// order (pass 2, one `YieldToCall` per override via [`ToStringWalkContinuation`]),
/// then renders structurally splicing in the override results (pass 3). When the
/// value tree contains no overrides at all, renders fully structurally inline.
pub(crate) fn render_to_string_honoring_overrides(
    vm: &mut BexVm,
    value: Value,
) -> NativeCallResult {
    // A top-level string renders as itself, and strings are immutable, so the
    // value is its own rendering. A primitive needs neither the probe nor the
    // walker: no package can override how it renders (E0139).
    if let ValueKind::Object(ptr) = value.kind()
        && matches!(vm.get_object(ptr), Object::String(_))
    {
        return NativeCallResult::Done(value);
    }
    if let Some(text) = primitive_text(vm, value) {
        return NativeCallResult::Done(Value::object(vm.alloc_string(text)));
    }
    let mut pending: Vec<HeapPtr> = Vec::new();
    if let Err(e) = collect_to_string_overrides::<StringRenderSink>(vm, value, &mut pending) {
        return NativeCallResult::Error(e.into());
    }

    let Some(&first_ptr) = pending.first() else {
        return render_done(vm, value, &pending, &[]);
    };
    match make_to_string_callee(vm, Value::object(first_ptr)) {
        Err(e) => NativeCallResult::Error(e.into()),
        Ok(Some(callee)) => NativeCallResult::YieldToCall {
            callee,
            args: vec![],
            type_args: vec![],
            continuation: Box::new(ToStringWalkContinuation {
                root: value,
                pending,
                results: Vec::new(),
            }),
        },
        // Pass 1 collected `first_ptr` as an override; pass 2 must agree.
        Ok(None) => NativeCallResult::Error(
            crate::errors::VmInternalError::OverrideWalkSkew {
                interface: "ToString",
            }
            .into(),
        ),
    }
}

/// Pass 3: render `root` structurally, splicing the precomputed override
/// `results` in by their pre-order position in `pending`, and wrap as `Done`.
fn render_done(
    vm: &mut BexVm,
    root: Value,
    pending: &[HeapPtr],
    results: &[String],
) -> NativeCallResult {
    let mut state = StringRenderState::with_overrides(pending, results);
    let mut sink = StringRenderSink::default();
    let Ok(()) = render_to_sink(vm, root, false, 0, &mut state, &mut sink);
    NativeCallResult::Done(Value::object(vm.alloc_string(sink.0)))
}

/// Drives pass 2/3 of `render_to_string_honoring_overrides`: accumulates each
/// override's `to_string` result, dispatches the next, and on completion renders
/// the structural skeleton with the override results spliced in. The number of
/// results gathered so far IS the index of the next override to dispatch.
struct ToStringWalkContinuation {
    /// The value being rendered (its structural skeleton is walked in pass 3).
    root: Value,
    /// Override-bearing sub-values, in render order (pass-1 output).
    pending: Vec<HeapPtr>,
    /// Override results so far, as plain Rust strings (no heap roots to track).
    results: Vec<String>,
}

impl RootHaver for ToStringWalkContinuation {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        let Self {
            root,
            pending,
            results: _,
        } = self;
        root.visit_roots(visitor);
        pending.visit_roots(visitor);
    }
}

impl Continuation for ToStringWalkContinuation {
    fn call(mut self: Box<Self>, vm: &mut BexVm, value: Value) -> NativeCallResult {
        self.results.push(
            vm.as_string(&value)
                .map(|s| s.as_str().to_string())
                .unwrap_or_default(),
        );

        // Dispatch the next override, if any; otherwise render. Every pending
        // pointer was collected as an override by pass 1, so a pass-2 miss is
        // a skew between the two passes, not a fallback case.
        if let Some(&next_ptr) = self.pending.get(self.results.len()) {
            return match make_to_string_callee(vm, Value::object(next_ptr)) {
                Err(e) => NativeCallResult::Error(e.into()),
                Ok(Some(callee)) => NativeCallResult::YieldToCall {
                    callee,
                    args: vec![],
                    type_args: vec![],
                    continuation: self,
                },
                Ok(None) => NativeCallResult::Error(
                    crate::errors::VmInternalError::OverrideWalkSkew {
                        interface: "ToString",
                    }
                    .into(),
                ),
            };
        }
        render_done(vm, self.root, &self.pending, &self.results)
    }
}

/// `T[].join(separator)`: every element rendered as `string.from` renders it,
/// with `separator` between them. One element at a time, as a loop of
/// `string.from` calls would: collect the element's overrides, dispatch each,
/// render it, then move to the next. A string is appended as is, and a
/// primitive never reaches the override probe.
pub(super) fn join_honoring_overrides(
    vm: &mut BexVm,
    elements: Vec<Value>,
    separator: String,
) -> NativeCallResult {
    let mut join = Box::new(JoinContinuation {
        elements,
        separator,
        index: 0,
        out: String::new(),
        pending: Vec::new(),
        results: Vec::new(),
    });
    if let Some(&first) = join.elements.first()
        && let Err(e) =
            collect_to_string_overrides::<StringRenderSink>(vm, first, &mut join.pending)
    {
        return NativeCallResult::Error(e.into());
    }
    join.step(vm)
}

/// The state of a [`join_honoring_overrides`] between override calls.
struct JoinContinuation {
    /// The elements, snapshotted before the first override runs.
    elements: Vec<Value>,
    separator: String,
    /// The element being rendered; every element before it is in `out`.
    index: usize,
    out: String,
    /// The current element's override-bearing sub-values, in render order.
    pending: Vec<HeapPtr>,
    /// Their `to_string` results so far.
    results: Vec<String>,
}

impl JoinContinuation {
    /// Dispatch the current element's next override, or render the element
    /// and move on; finish once every element is in `out`.
    fn step(mut self: Box<Self>, vm: &mut BexVm) -> NativeCallResult {
        while let Some(&element) = self.elements.get(self.index) {
            if let Some(&next_ptr) = self.pending.get(self.results.len()) {
                return match make_to_string_callee(vm, Value::object(next_ptr)) {
                    Err(e) => NativeCallResult::Error(e.into()),
                    Ok(Some(callee)) => NativeCallResult::YieldToCall {
                        callee,
                        args: vec![],
                        type_args: vec![],
                        continuation: self,
                    },
                    Ok(None) => NativeCallResult::Error(
                        crate::errors::VmInternalError::OverrideWalkSkew {
                            interface: "ToString",
                        }
                        .into(),
                    ),
                };
            }
            if self.index > 0 {
                self.out.push_str(&self.separator);
            }
            match element.as_object_ptr().map(|ptr| vm.get_object(ptr)) {
                Some(Object::String(s)) => self.out.push_str(s.as_str()),
                _ => {
                    let mut state = StringRenderState::with_overrides(&self.pending, &self.results);
                    let mut sink = StringRenderSink(std::mem::take(&mut self.out));
                    let Ok(()) = render_to_sink(vm, element, false, 0, &mut state, &mut sink);
                    self.out = sink.0;
                }
            }
            self.index += 1;
            self.pending.clear();
            self.results.clear();
            if let Some(&next) = self.elements.get(self.index)
                && let Err(e) =
                    collect_to_string_overrides::<StringRenderSink>(vm, next, &mut self.pending)
            {
                return NativeCallResult::Error(e.into());
            }
        }
        let out = std::mem::take(&mut self.out);
        NativeCallResult::Done(Value::object(vm.alloc_string(out)))
    }
}

impl RootHaver for JoinContinuation {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        let Self {
            elements,
            separator: _,
            index: _,
            out: _,
            pending,
            results: _,
        } = self;
        elements.visit_roots(visitor);
        pending.visit_roots(visitor);
    }
}

impl Continuation for JoinContinuation {
    fn call(mut self: Box<Self>, vm: &mut BexVm, value: Value) -> NativeCallResult {
        self.results.push(
            vm.as_string(&value)
                .map(|s| s.as_str().to_string())
                .unwrap_or_default(),
        );
        self.step(vm)
    }
}

/// Owned snapshot of a heap object, captured so the recursive walker never
/// holds a heap borrow or a container lock across a recursive call (mirrors the
/// snapshot-before-recurse discipline in `deep_copy_value_recursive`).
enum DisplaySnap {
    /// A finished leaf rendering (`5.0`, `null`, an enum variant name, ...).
    Leaf(String),
    /// A string's contents — quoted when nested, bare at top level.
    Str(String),
    /// An array — elements rendered as `[a, b, c]`, with at most one trailing
    /// ellipsis when diagnostic limits omit further siblings.
    Seq(Vec<Value>, bool),
    Tuple(Vec<Value>, bool),
    /// A map whose keys and values are rendered recursively.
    Entries(Vec<(Value, Value)>, bool),
    /// A class instance — `ClassName { field: value, ... }`.
    Instance(String, Vec<(String, Field)>, bool),
}

const DIAGNOSTIC_RENDER_MAX_DEPTH: usize = 32;
const DIAGNOSTIC_RENDER_MAX_NODES: usize = 256;
const TRUNCATED_RENDER: &str = "…";

/// Mutable traversal state for structural string rendering.
///
pub(super) struct StringRenderState<'a> {
    pending: &'a [HeapPtr],
    results: &'a [String],
    counter: usize,
    qualified_class_names: bool,
    remaining_nodes: Option<usize>,
    max_depth: Option<usize>,
    active_objects: HashSet<HeapPtr>,
}

impl<'a> StringRenderState<'a> {
    pub(super) fn with_overrides(pending: &'a [HeapPtr], results: &'a [String]) -> Self {
        Self {
            pending,
            results,
            counter: 0,
            qualified_class_names: false,
            remaining_nodes: None,
            max_depth: None,
            active_objects: HashSet::new(),
        }
    }

    fn diagnostic() -> Self {
        Self {
            pending: &[],
            results: &[],
            counter: 0,
            qualified_class_names: true,
            remaining_nodes: Some(DIAGNOSTIC_RENDER_MAX_NODES),
            max_depth: Some(DIAGNOSTIC_RENDER_MAX_DEPTH),
            active_objects: HashSet::new(),
        }
    }

    fn consume_node(&mut self, depth: usize) -> bool {
        let has_budget = match &mut self.remaining_nodes {
            Some(remaining) if *remaining == 0 => false,
            Some(remaining) => {
                *remaining -= 1;
                true
            }
            None => true,
        };
        has_budget && self.max_depth.is_none_or(|max_depth| depth <= max_depth)
    }

    fn can_render_node(&self, depth: usize) -> bool {
        self.remaining_nodes.is_none_or(|remaining| remaining != 0)
            && self.max_depth.is_none_or(|max_depth| depth <= max_depth)
    }

    fn snapshot_child_limit(&self, child_count: usize) -> usize {
        self.remaining_nodes
            .map_or(child_count, |remaining| remaining.min(child_count))
    }

    fn consume_leaf_children(&mut self, count: usize) {
        if let Some(remaining) = &mut self.remaining_nodes {
            *remaining = remaining.saturating_sub(count);
        }
    }
}

pub(super) trait StructuralRenderSink {
    /// What rendering into this sink can fail with: nothing, for plain text.
    type Error;

    fn push_text(&mut self, text: &str);

    /// Whether `value` is this sink's own kind of part, which
    /// [`Self::try_push_special`] renders whole.
    fn is_special(_vm: &BexVm, _value: Value) -> bool {
        false
    }

    /// Render `value` as this sink's own kind of part, if it is one
    /// ([`Self::is_special`]); `false` leaves it to the structural walk.
    fn try_push_special(&mut self, _vm: &BexVm, _value: Value) -> Result<bool, Self::Error> {
        Ok(false)
    }
}

#[derive(Default)]
struct StringRenderSink(String);

impl StructuralRenderSink for StringRenderSink {
    type Error = std::convert::Infallible;

    fn push_text(&mut self, text: &str) {
        self.0.push_str(text);
    }
}

/// The text of an `int`, `float`, `bool` or `null`, top-level or nested; `None`
/// for any other value. The leaf rendering of [`render_to_sink`], and all of
/// `string.from` for these types.
///
/// An `int`, `bool` or `null` is formatted on the stack: its text always fits
/// in an inline string, so rendering one allocates nothing.
fn primitive_text(vm: &BexVm, value: Value) -> Option<bex_str::BexStr> {
    match value.kind() {
        ValueKind::Null => Some(bex_str::BexStr::from("null")),
        ValueKind::Int(i) => Some(bex_str::BexStr::from(itoa::Buffer::new().format(i))),
        ValueKind::Bool(b) => Some(bex_str::BexStr::from(if b { "true" } else { "false" })),
        ValueKind::Float(f) => Some(bex_vm_types::format_float(f).into()),
        ValueKind::Object(ptr) => match vm.get_object(ptr) {
            Object::Float(f) => Some(bex_vm_types::format_float(*f).into()),
            Object::Int(i) => Some(i.to_string().into()),
            _ => None,
        },
        ValueKind::OmittedArg => None,
    }
}

/// Whether `ptr` is a string, a float or an int, which no package can give a
/// `baml.ToString` override (E0139).
fn is_primitive_object(vm: &BexVm, ptr: HeapPtr) -> bool {
    matches!(
        vm.get_object(ptr),
        Object::String(_) | Object::Float(_) | Object::Int(_)
    )
}

/// A field of an instance being rendered: a raw float renders as a float
/// value would, against the same node budget.
fn render_field<S: StructuralRenderSink>(
    vm: &BexVm,
    field: Field,
    depth: usize,
    state: &mut StringRenderState<'_>,
    sink: &mut S,
) -> Result<(), S::Error> {
    match field {
        Field::Value(value) => render_to_sink(vm, value, true, depth, state, sink),
        Field::Float(_) if !state.consume_node(depth) => {
            sink.push_text(TRUNCATED_RENDER);
            Ok(())
        }
        Field::Float(float) => {
            sink.push_text(&bex_vm_types::format_float(float));
            Ok(())
        }
        Field::Int(_) if !state.consume_node(depth) => {
            sink.push_text(TRUNCATED_RENDER);
            Ok(())
        }
        Field::Int(int) => {
            sink.push_text(&int.to_string());
            Ok(())
        }
    }
}

/// Human-readable rendering used by `string.from` / the `baml.ToString` default.
/// Structural: every value type renders to *something* and nothing throws. A
/// node whose runtime class overrides `baml.ToString` (recorded
/// pre-order in `pending` by [`collect_to_string_overrides`]) is rendered via its
/// precomputed result (`results[state.counter]`, produced by pass 2), spliced in bare
/// regardless of nesting. Because collect and render share the same pre-order,
/// `pending[state.counter]` is exactly the next override node — so the check is a
/// pointer compare, not a per-node global lookup. With an empty `pending` this is
/// a pure structural walk.
pub(super) fn render_to_sink<S: StructuralRenderSink>(
    vm: &BexVm,
    value: Value,
    nested: bool,
    depth: usize,
    state: &mut StringRenderState<'_>,
    sink: &mut S,
) -> Result<(), S::Error> {
    if !state.consume_node(depth) {
        sink.push_text(TRUNCATED_RENDER);
        return Ok(());
    }

    if let Some(text) = primitive_text(vm, value) {
        sink.push_text(&text);
        return Ok(());
    }
    let ptr = match value.kind() {
        ValueKind::Object(ptr) => ptr,
        ValueKind::Null
        | ValueKind::Int(_)
        | ValueKind::Bool(_)
        | ValueKind::Float(_)
        | ValueKind::OmittedArg => return Ok(()),
    };

    // Override node: splice its precomputed `to_string` result in bare.
    if state.pending.get(state.counter) == Some(&ptr) {
        let rendered = state
            .results
            .get(state.counter)
            .cloned()
            .unwrap_or_default();
        state.counter += 1;
        sink.push_text(&rendered);
        return Ok(());
    }

    if sink.try_push_special(vm, value)? {
        return Ok(());
    }

    // Only an object currently on the recursion stack is a cycle. Shared DAG
    // children render normally after the first branch removes them on unwind.
    if !state.active_objects.insert(ptr) {
        sink.push_text(TRUNCATED_RENDER);
        return Ok(());
    }

    // Capture an owned snapshot, dropping the heap borrow / container lock
    // before recursing.
    let snap = match vm.get_object(ptr) {
        Object::String(s) => DisplaySnap::Str(s.as_str().to_string()),
        Object::Bigint(b) => DisplaySnap::Leaf(b.to_string()),
        Object::Array(values) => {
            let values = values.lock();
            let limit = state.snapshot_child_limit(values.len());
            DisplaySnap::Seq(
                values.iter().take(limit).copied().collect(),
                values.len() > limit,
            )
        }
        Object::Tuple(tuple) => {
            let limit = state.snapshot_child_limit(tuple.len());
            DisplaySnap::Tuple(
                tuple.slot_values().take(limit).collect(),
                tuple.len() > limit,
            )
        }
        Object::Uint8Array(bytes) => {
            let bytes = bytes.lock();
            let limit = state.snapshot_child_limit(bytes.len());
            let truncated = bytes.len() > limit;
            let mut rendered = bytes
                .iter()
                .take(limit)
                .map(u8::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            state.consume_leaf_children(limit);
            if truncated {
                if !rendered.is_empty() {
                    rendered.push_str(", ");
                }
                rendered.push_str(TRUNCATED_RENDER);
            }
            DisplaySnap::Leaf(format!("[{rendered}]"))
        }
        Object::Map(map) => {
            let map = map.lock();
            let limit = state.snapshot_child_limit(map.len());
            DisplaySnap::Entries(
                map.iter().take(limit).map(|(k, v)| (*k, *v)).collect(),
                map.len() > limit,
            )
        }
        Object::Instance => 'instance: {
            let inst = vm.get_instance(ptr).expect("an instance pointer");
            let class = inst.class_object();
            let limit = state.snapshot_child_limit(class.instance_fields().len());
            let class_name = if state.qualified_class_names {
                class.name().to_string()
            } else {
                class.path.name.to_string()
            };
            if shows_no_fields(class) {
                break 'instance DisplaySnap::Instance(class_name, Vec::new(), false);
            }
            let paired = class
                .instance_fields()
                .iter()
                .zip(inst.fields())
                .take(limit)
                .map(|(field, value)| (field.name.clone(), value))
                .collect();
            DisplaySnap::Instance(class_name, paired, class.instance_fields().len() > limit)
        }
        // Its class, with nothing inside: the state is not BAML data.
        Object::RustInstance(inst) => {
            let class_name = match vm.get_object(inst.class) {
                Object::Class(class) => {
                    if state.qualified_class_names {
                        class.name().to_string()
                    } else {
                        class.path.name.to_string()
                    }
                }
                _ => String::new(),
            };
            DisplaySnap::Instance(class_name, Vec::new(), false)
        }
        Object::Variant(var) => {
            let name = match vm.get_object(var.enm) {
                Object::Enum(enm) => enm
                    .variants
                    .get(var.index)
                    .map(|v| v.name.clone())
                    .unwrap_or_default(),
                _ => String::new(),
            };
            DisplaySnap::Leaf(name)
        }
        other => DisplaySnap::Leaf(other.to_string()),
    };

    match snap {
        DisplaySnap::Leaf(s) => sink.push_text(&s),
        DisplaySnap::Str(s) => {
            if nested {
                sink.push_text(&format!("{s:?}"));
            } else {
                sink.push_text(&s);
            }
        }
        DisplaySnap::Tuple(values, mut truncated) => {
            sink.push_text("(");
            let mut rendered_count = 0;
            for value in &values {
                if !state.can_render_node(depth + 1) {
                    truncated = true;
                    break;
                }
                if rendered_count != 0 {
                    sink.push_text(", ");
                }
                render_to_sink(vm, *value, true, depth + 1, state, sink)?;
                rendered_count += 1;
            }
            if truncated {
                if rendered_count != 0 {
                    sink.push_text(", ");
                }
                sink.push_text(TRUNCATED_RENDER);
            } else if rendered_count == 1 {
                sink.push_text(",");
            }
            sink.push_text(")");
        }
        DisplaySnap::Seq(values, mut truncated) => {
            sink.push_text("[");
            let mut rendered_count = 0;
            for value in &values {
                if !state.can_render_node(depth + 1) {
                    truncated = true;
                    break;
                }
                if rendered_count != 0 {
                    sink.push_text(", ");
                }
                render_to_sink(vm, *value, true, depth + 1, state, sink)?;
                rendered_count += 1;
            }
            if truncated {
                if rendered_count != 0 {
                    sink.push_text(", ");
                }
                sink.push_text(TRUNCATED_RENDER);
            }
            sink.push_text("]");
        }
        DisplaySnap::Entries(entries, mut truncated) => {
            sink.push_text("{");
            let mut rendered_count = 0;
            for (key, value) in &entries {
                if !state.can_render_node(depth + 1) {
                    truncated = true;
                    break;
                }
                if rendered_count != 0 {
                    sink.push_text(", ");
                }
                render_to_sink(vm, *key, true, depth + 1, state, sink)?;
                sink.push_text(": ");
                render_to_sink(vm, *value, true, depth + 1, state, sink)?;
                rendered_count += 1;
            }
            if truncated {
                if rendered_count != 0 {
                    sink.push_text(", ");
                }
                sink.push_text(TRUNCATED_RENDER);
            }
            sink.push_text("}");
        }
        DisplaySnap::Instance(class_name, paired, mut truncated) => {
            if paired.is_empty() {
                if truncated {
                    sink.push_text(&format!("{class_name} {{ {TRUNCATED_RENDER} }}"));
                } else {
                    sink.push_text(&class_name);
                }
            } else {
                sink.push_text(&class_name);
                sink.push_text(" { ");
                let mut rendered_count = 0;
                for (name, value) in &paired {
                    if !state.can_render_node(depth + 1) {
                        truncated = true;
                        break;
                    }
                    if rendered_count != 0 {
                        sink.push_text(", ");
                    }
                    sink.push_text(name);
                    sink.push_text(": ");
                    render_field(vm, *value, depth + 1, state, sink)?;
                    rendered_count += 1;
                }
                if truncated {
                    if rendered_count != 0 {
                        sink.push_text(", ");
                    }
                    sink.push_text(TRUNCATED_RENDER);
                }
                sink.push_text(" }");
            }
        }
    }
    state.active_objects.remove(&ptr);
    Ok(())
}

/// VM-heap-allocation-free structural rendering for diagnostics that already
/// execute inside a native call and therefore cannot yield to user `ToString`
/// overrides. The bounded traversal uses qualified class names consistently and
/// truncates on excessive depth, node count, or an object cycle.
pub(super) fn render_value_structural(vm: &BexVm, value: Value, nested: bool) -> String {
    let mut state = StringRenderState::diagnostic();
    let mut sink = StringRenderSink::default();
    let Ok(()) = render_to_sink(vm, value, nested, 0, &mut state, &mut sink);
    sink.0
}

fn deep_copy_value_recursive(
    vm: &mut BexVm,
    value: Value,
    copied_objects: &mut HashMap<HeapPtr, HeapPtr>,
) -> Result<Value, VmInternalError> {
    Ok(match value.kind() {
        ValueKind::OmittedArg
        | ValueKind::Null
        | ValueKind::Int(_)
        | ValueKind::Bool(_)
        | ValueKind::Float(_) => value,

        ValueKind::Object(ptr) => {
            if let Some(&new_ptr) = copied_objects.get(&ptr) {
                return Ok(Value::object(new_ptr));
            }

            // Futures are *handles*, not values: a `Future` is the user-
            // visible name for an entry the engine's `FutureManager` writes
            // terminal state into. Even after the future completes, its
            // on-heap representation remains shared mutable state from the
            // runtime's point of view — there is no notion of "the same
            // future, but a copy". Short-circuit before cloning the Object
            // (which would otherwise clone the `Future` struct uselessly).
            if matches!(vm.get_object(ptr), Object::Future(_)) {
                copied_objects.insert(ptr, ptr);
                return Ok(Value::object(ptr));
            }

            let object = vm.get_object(ptr).clone();

            let new_ptr = match object {
                Object::Float(f) => vm.tlab.alloc(Object::Float(f)),
                Object::Int(i) => vm.tlab.alloc(Object::Int(i)),
                Object::String(s) => vm.tlab.alloc(Object::String(s)),
                Object::Uint8Array(bytes) => vm.tlab.alloc(Object::Uint8Array(bytes)),

                Object::Array(values) => {
                    // A deep copy preserves the source array's element type.
                    let element_ty = values.element_ty.as_ref().clone();
                    let placeholder_ptr = vm
                        .tlab
                        .alloc(Object::Array(Array::new(element_ty, Vec::new())));
                    copied_objects.insert(ptr, placeholder_ptr);

                    // Snapshot under the source's lock; the recursive call
                    // re-enters the VM and may take other container locks.
                    let snapshot = values.to_vec();
                    let mut new_values = Vec::with_capacity(snapshot.len());
                    for value in snapshot {
                        new_values.push(deep_copy_value_recursive(vm, value, copied_objects)?);
                    }

                    let Object::Array(array) = vm.get_object(placeholder_ptr) else {
                        unreachable!("the placeholder was allocated as an array")
                    };
                    array.lock_mut(vm.tlab.alloc_debt()).extend(new_values);
                    placeholder_ptr
                }

                Object::Tuple(tuple) => {
                    let placeholder = bex_vm_types::Tuple::new(
                        tuple.element_tys.clone(),
                        std::iter::repeat_n(Value::NULL, tuple.len()),
                    )
                    .expect("one null per carried slot type");
                    let placeholder_ptr = vm.tlab.alloc_tuple(placeholder);
                    copied_objects.insert(ptr, placeholder_ptr);

                    for (slot, element) in tuple.slot_values().enumerate() {
                        let copied = deep_copy_value_recursive(vm, element, copied_objects)?;
                        // SAFETY: the destination tuple is private until copying completes.
                        #[allow(unsafe_code)]
                        let Object::Tuple(copy) = (unsafe { placeholder_ptr.get_mut() }) else {
                            unreachable!("the placeholder was allocated as a tuple")
                        };
                        copy.values_mut()[slot] = copied;
                    }
                    placeholder_ptr
                }

                Object::Map(map) => {
                    // A deep copy preserves the source map's key/value types.
                    let key_ty = map.key_ty.as_ref().clone();
                    let value_ty = map.value_ty.as_ref().clone();
                    let placeholder_ptr = vm.tlab.alloc(Object::Map(Map::new(
                        key_ty,
                        value_ty,
                        bex_vm_types::MapData::new(),
                    )));
                    copied_objects.insert(ptr, placeholder_ptr);

                    let snapshot: Vec<_> = map.lock().entries().map(|(_, entry)| *entry).collect();
                    let mut new_map = bex_vm_types::MapData::new();
                    for entry in snapshot {
                        let new_key = deep_copy_value_recursive(vm, entry.key, copied_objects)?;
                        let new_value = deep_copy_value_recursive(vm, entry.value, copied_objects)?;
                        new_map.insert_hashed(entry.hash, new_key, new_value);
                    }

                    let Object::Map(map) = vm.get_object(placeholder_ptr) else {
                        unreachable!("the placeholder was allocated as a map")
                    };
                    let mut entries = map.lock_mut(vm.tlab.alloc_debt());
                    **entries = new_map;
                    drop(entries);
                    placeholder_ptr
                }

                Object::Instance => {
                    let source = vm.get_instance(ptr).expect("an instance pointer");
                    let copy = vm
                        .tlab
                        .alloc_instance_zeroed(source.class(), source.type_args().into());
                    copied_objects.insert(ptr, vm.tlab.instance_ptr(copy));
                    for field in 0..source.field_len() {
                        let value = vm.load_field_value(source, field);
                        let copied = deep_copy_value_recursive(vm, value, copied_objects)?;
                        copy.store_relaxed(field, copied)
                            .map_err(|mismatch| vm.slot_kind_error(mismatch))?;
                    }
                    vm.tlab.instance_ptr(copy)
                }

                // Bigint is behind Arc — clone() is cheap (increments refcount).
                Object::Bigint(arc) => vm.tlab.alloc(Object::Bigint(std::sync::Arc::clone(&arc))),
                Object::Function(f) if f.telemetry_function_id.is_some() => {
                    vm.tlab.alloc_function(f)?
                }
                Object::Function(f) => vm.tlab.alloc(Object::Function(f)),
                Object::Interface(i) => vm.tlab.alloc(Object::Interface(i)),
                Object::Package(p) => vm.tlab.alloc(Object::Package(p)),
                Object::ImplRule(r) => vm.tlab.alloc(Object::ImplRule(r)),
                Object::Class(c) => vm.tlab.alloc(Object::Class(c)),
                Object::Enum(e) => vm.tlab.alloc(Object::Enum(e)),
                Object::TypeAlias(a) => vm.tlab.alloc(Object::TypeAlias(a)),
                Object::Variant(v) => vm.tlab.alloc(Object::Variant(v)),
                Object::RustInstance(instance) => {
                    // Cloning the object above cloned the payload, and a
                    // payload's clone is its copy: the VM's own state is
                    // copied, and shared or immutable state shares its `Arc`.
                    let payload = instance.payload;
                    vm.tlab
                        .alloc(Object::RustInstance(bex_vm_types::RustInstance::new(
                            instance.class,
                            instance.class_type_args,
                            payload,
                        )))
                }
                // `Object::Future(_)` is short-circuited above; it can't
                // reach this match arm.
                Object::Future(_) => unreachable!("Future short-circuited above"),
                // A deep copy denotes the same type: clone the `TypeValue`
                // whole, definition overlay and owner edge included.
                Object::Type(ty) => vm.tlab.alloc(Object::Type(ty)),
                // Closures, bound methods, and cells are shallow-copied: the captured
                // state is shared by design (mutation semantics).
                Object::Closure(c) => vm.tlab.alloc(Object::Closure(c)),
                Object::BoundMethod(bm) => vm.tlab.alloc(Object::BoundMethod(bm)),
                Object::GenericFunction(gf) => vm.tlab.alloc(Object::GenericFunction(gf)),
                // `HostClosure` is a value-type wrapper around an
                // `Arc<HostValueArc>`; cloning the Arc is cheap and matches
                // the closure semantics (shared handle).
                Object::HostClosure(hc) => vm.tlab.alloc(Object::HostClosure(hc)),
                Object::Cell(cell) => vm.tlab.alloc(Object::Cell(cell)),
                Object::Tombstone => Object::tombstone_reached(),
                #[cfg(feature = "heap_debug")]
                Object::Sentinel(kind) => vm.tlab.alloc(Object::Sentinel(kind)),
            };

            copied_objects.entry(ptr).or_insert(new_ptr);

            Value::object(new_ptr)
        }
    })
}

// ── Helpers for the numeric-array reductions ──────────────────────────────────

/// Returns a human-readable runtime type name for the `unreachable!` diagnostics
/// in `expect_float` / `expect_int`.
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

/// Extracts a float from a validated `float[]` element. The `FloatStats` /
/// `Summable` methods are declared on `float[]`, so by the time execution reaches
/// the native path each element is a float; any other tag is an upstream
/// invariant violation.
fn expect_float(vm: &BexVm, value: Value, fn_name: &str, index: usize) -> f64 {
    value.as_float().unwrap_or_else(|| {
        unreachable!(
            "{fn_name}: expected float at index {index}, got {}",
            value_type_name(vm, value)
        )
    })
}

/// Extracts an `i64` from a validated `int[]` element. Ints are unboxed tagged
/// values, so no heap read is needed; a missing int tag is an upstream invariant
/// violation.
fn expect_int(value: Value, fn_name: &str, index: usize) -> i64 {
    value
        .as_int()
        .unwrap_or_else(|| unreachable!("{fn_name}: expected int at index {index}"))
}

#[cfg(test)]
mod trunc_to_int_tests {
    use super::{BamlPackageBaml, PackageBamlImpl};

    /// `_trunc_to_int` must preserve the old `baml.math.trunc` semantics exactly:
    /// truncate toward zero, saturate to the `i64` range, map NaN to `0`, and
    /// never throw.
    #[test]
    fn trunc_to_int_saturating_semantics() {
        assert_eq!(PackageBamlImpl::_trunc_to_int(3.7), 3);
        assert_eq!(PackageBamlImpl::_trunc_to_int(-3.7), -3);
        assert_eq!(PackageBamlImpl::_trunc_to_int(3.0), 3);
        assert_eq!(PackageBamlImpl::_trunc_to_int(0.0), 0);
        assert_eq!(PackageBamlImpl::_trunc_to_int(-0.0), 0);
        // NaN maps to 0; ±∞ saturate to the i64 bounds (Rust's `as` cast).
        assert_eq!(PackageBamlImpl::_trunc_to_int(f64::NAN), 0);
        assert_eq!(PackageBamlImpl::_trunc_to_int(f64::INFINITY), i64::MAX);
        assert_eq!(PackageBamlImpl::_trunc_to_int(f64::NEG_INFINITY), i64::MIN);
    }
}
