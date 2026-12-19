use std::collections::{HashMap, HashSet};

use bex_heap::TlabHolder;
use bex_vm_types::{
    Field, HeapPtr, InstanceRef, RootHaver, RootVisitor, ValueKind,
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
    errors::{VmInternalError, VmRustFnError},
};

impl BamlPackageBaml for PackageBamlImpl {
    fn deep_copy(vm: &mut BexVm, value: &Value) -> Result<Value, VmRustFnError> {
        let mut copied_objects = HashMap::new();
        Ok(deep_copy_value_recursive(vm, *value, &mut copied_objects)?)
    }

    fn _is_primitive_array(vm: &mut BexVm, arr: &[Value]) -> Result<bool, VmRustFnError> {
        Ok(is_primitive_array_values(vm, arr))
    }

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

    fn _to_string_default(vm: &mut BexVm, value: &Value) -> NativeCallResult {
        render_to_string_honoring_overrides(vm, *value)
    }

    fn _to_string_primitive(
        vm: &mut BexVm,
        value: &Value,
    ) -> Result<bex_str::BexStr, VmRustFnError> {
        if let Some(text) = primitive_text(vm, *value) {
            return Ok(text);
        }
        let mut state = StringRenderState::with_overrides(&[], &[]);
        let mut sink = StringRenderSink::default();
        let Ok(()) = render_to_sink(vm, *value, false, 0, &mut state, &mut sink);
        Ok(sink.0.into())
    }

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

    fn _cleanup_begin(vm: &mut BexVm, value: &Value) -> Result<bool, VmRustFnError> {
        let subject = value
            .as_object_ptr()
            .and_then(|ptr| vm.cleanup_subject(ptr));
        debug_assert!(
            subject.is_some(),
            "the `cleanup` guard runs on an instance receiver"
        );
        Ok(subject.is_none_or(bex_vm_types::CleanupSubject::begin))
    }
}

fn has_to_string_override(
    vm: &BexVm,
    value: Value,
) -> Result<bool, crate::errors::VmInternalError> {
    Ok(matches!(
        super::shim_rule_method(vm, value, crate::lang_items::BAML_TO_STRING, "to_string")?,
        Some(resolved) if !resolved.is_default
    ))
}

pub(super) fn collect_to_string_overrides<S: StructuralRenderSink>(
    vm: &BexVm,
    value: Value,
    out: &mut Vec<HeapPtr>,
) -> Result<(), crate::errors::VmInternalError> {
    collect_to_string_overrides_within::<S>(vm, value, out, &mut HashSet::new())
}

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

pub(crate) fn render_to_string_honoring_overrides(
    vm: &mut BexVm,
    value: Value,
) -> NativeCallResult {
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
        Ok(None) => NativeCallResult::Error(
            crate::errors::VmInternalError::OverrideWalkSkew {
                interface: "ToString",
            }
            .into(),
        ),
    }
}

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

struct ToStringWalkContinuation {
    root: Value,
    pending: Vec<HeapPtr>,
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

struct JoinContinuation {
    elements: Vec<Value>,
    separator: String,
    index: usize,
    out: String,
    pending: Vec<HeapPtr>,
    results: Vec<String>,
}

impl JoinContinuation {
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

enum DisplaySnap {
    Leaf(String),
    Str(String),
    Seq(Vec<Value>, bool),
    Tuple(Vec<Value>, bool),
    Entries(Vec<(Value, Value)>, bool),
    Instance(String, Vec<(String, Field)>, bool),
}

const DIAGNOSTIC_RENDER_MAX_DEPTH: usize = 32;
const DIAGNOSTIC_RENDER_MAX_NODES: usize = 256;
const TRUNCATED_RENDER: &str = "…";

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
    type Error;

    fn push_text(&mut self, text: &str);

    fn is_special(_vm: &BexVm, _value: Value) -> bool {
        false
    }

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

fn is_primitive_object(vm: &BexVm, ptr: HeapPtr) -> bool {
    matches!(
        vm.get_object(ptr),
        Object::String(_) | Object::Float(_) | Object::Int(_)
    )
}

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

    if !state.active_objects.insert(ptr) {
        sink.push_text(TRUNCATED_RENDER);
        return Ok(());
    }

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
                    let element_ty = values.element_ty.as_ref().clone();
                    let placeholder_ptr = vm
                        .tlab
                        .alloc(Object::Array(Array::new(element_ty, Vec::new())));
                    copied_objects.insert(ptr, placeholder_ptr);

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
                        #[allow(unsafe_code)]
                        let Object::Tuple(copy) = (unsafe { placeholder_ptr.get_mut() }) else {
                            unreachable!("the placeholder was allocated as a tuple")
                        };
                        copy.values_mut()[slot] = copied;
                    }
                    placeholder_ptr
                }

                Object::Map(map) => {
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
                    let payload = instance.payload;
                    vm.tlab
                        .alloc(Object::RustInstance(bex_vm_types::RustInstance::new(
                            instance.class,
                            instance.class_type_args,
                            payload,
                        )))
                }
                Object::Future(_) => unreachable!("Future short-circuited above"),
                Object::Type(ty) => vm.tlab.alloc(Object::Type(ty)),
                Object::Closure(c) => vm.tlab.alloc(Object::Closure(c)),
                Object::BoundMethod(bm) => vm.tlab.alloc(Object::BoundMethod(bm)),
                Object::GenericFunction(gf) => vm.tlab.alloc(Object::GenericFunction(gf)),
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
