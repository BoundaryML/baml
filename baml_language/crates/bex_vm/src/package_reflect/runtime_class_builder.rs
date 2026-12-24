//! BEP-066 recursive runtime-class builders.
//!
//! A builder's state is plain Rust data in a `rust class` instance, and a
//! pending type's op is a BAML enum variant. Every BAML heap value retained by
//! a builder or pending expression is stored in an ordinary instance/array
//! field, so existing GC tracing and relocation remain the single source of
//! truth for heap reachability.

use std::{
    collections::{HashSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use baml_compiler_diagnostics::{
    Diagnostic, DiagnosticId, DiagnosticPhase,
    runtime_type::{self, DuplicateMemberKind, InvalidIdentifierKind, SerializedKeyContainer},
};
use bex_heap::TlabHolder;
use bex_vm_types::{
    HeapPtr, MeteredGuard, MeteredMutex,
    class_builder::{BuilderField, BuilderState, JsonAttrs},
    types::{Class, ClassField, Object, TypeValue, Value},
};
use indexmap::IndexMap;

use super::{
    BamlClassClassBuilder, BamlClassClassPendingType, PackageReflectImpl, copy,
    type_kinds::{
        ReflectedTypeRow, WitnessField, alloc_compilation_error, alloc_with_meta,
        compiler_diagnostic, is_baml_identifier, prepare_class_witnesses, reflected_class_fields,
        reflected_type_row, register_class_witnesses, validate_class_witnesses, with_meta_row,
    },
};
use crate::{BexVm, errors::VmRustFnError};

const BUILDER: baml_base::LangItem = crate::lang_items::REFLECT_CLASS_BUILDER;
const PENDING: baml_base::LangItem = crate::lang_items::REFLECT_CLASS_PENDING_TYPE;
const PENDING_OP: baml_base::LangItem = crate::lang_items::REFLECT_CLASS_PENDING_OP;

static NEXT_BUILDER_ID: AtomicU64 = AtomicU64::new(1);

/// A builder's shared state, which its `_state` instance holds.
type BuilderHandle = bex_vm_types::payload::ClassBuilder;

/// How a pending type is built from its roots: a `reflect.class._PendingOp`,
/// whose variants are these, in this order.
#[derive(Clone, Copy, Debug)]
enum PendingOp {
    Direct,
    Array,
    Optional,
    Union,
}

impl PendingOp {
    /// Every op, in the order `_PendingOp` declares its variants.
    const ALL: [Self; 4] = [Self::Direct, Self::Array, Self::Optional, Self::Union];

    /// The `_PendingOp` variant this op is.
    fn value(self, vm: &mut BexVm) -> Value {
        let enm = vm.lang_object(PENDING_OP);
        debug_assert!(
            matches!(vm.get_object(enm), Object::Enum(def)
                if def.variants[self as usize].name.as_str() == format!("{self:?}")),
            "`_PendingOp` declares its variants in `PendingOp` order"
        );
        Value::object(vm.alloc_variant(enm, self as usize))
    }

    /// The op the `_PendingOp` variant `value` is.
    fn of(vm: &BexVm, value: Value) -> Result<Self, String> {
        let invalid = || "pending type has an invalid op".to_string();
        let ptr = value.as_object_ptr().ok_or_else(invalid)?;
        match vm.get_object(ptr) {
            Object::Variant(variant) if Some(variant.enm) == vm.lang_declaration(PENDING_OP) => {
                Self::ALL.get(variant.index).copied().ok_or_else(invalid)
            }
            _ => Err(invalid()),
        }
    }
}

/// A pending type's op, read out of its `_op` field.
#[derive(Clone, Copy)]
struct PendingHandle {
    op: PendingOp,
}

/// The schema metadata a field root carries, independent of how its type is
/// spelled. Empty for a bare `type` or a bare `PendingType`.
#[derive(Clone, Default)]
struct FieldMeta {
    alias: Option<String>,
    description: Option<String>,
    docstring: Option<String>,
    other: IndexMap<String, String>,
}

/// A field root that names a not-yet-frozen builder, bare or wrapped in
/// `reflect.WithMeta`.
struct PendingFieldRoot {
    pending: Value,
    meta: Option<FieldMeta>,
}

struct BuilderNode {
    value: Value,
    handle: BuilderHandle,
    id: u64,
    name: String,
    fields: Vec<BuilderField>,
    frozen: bool,
    roots: Vec<Value>,
}

struct ClassPlan {
    ptr: HeapPtr,
    ty: bex_vm_types::RealizedTy,
}

/// A group member's identity once its declaration exists: the type headed at
/// it, which is what every reference to the member resolves to.
struct ClassIdentityPlan {
    ty: bex_vm_types::RealizedTy,
}

enum PreparedFieldType {
    Concrete(Box<TypeValue>),
    Pending(Value),
}

struct PreparedField {
    name: String,
    field_type: PreparedFieldType,
    alias: Option<String>,
    description: Option<String>,
    docstring: Option<String>,
    other: IndexMap<String, String>,
    skip: bool,
    json: JsonAttrs,
    redact: bool,
    tag_root_pairs: Vec<(usize, usize)>,
}

type PreparedGroup = IndexMap<u64, Vec<PreparedField>>;
type BuilderDiagnostics = Vec<Diagnostic>;

/// Lock a builder's state, charging what it grew by since the last call to
/// the VM's allocation account.
fn lock_state<'a>(handle: &'a BuilderHandle, vm: &BexVm) -> MeteredGuard<'a, BuilderState> {
    handle.lock(vm.tlab.alloc_debt())
}

/// Whether `value` is an instance of the stdlib class `class` — by identity:
/// a class that merely renders under the same name is not it.
fn is_instance_of(vm: &BexVm, value: Value, class: baml_base::LangItem) -> bool {
    vm.as_instance(&value)
        .is_ok_and(|instance| vm.lang_declaration(class) == Some(instance.class()))
}

fn builder_parts(vm: &BexVm, value: Value) -> Result<(HeapPtr, BuilderHandle), String> {
    if !is_instance_of(vm, value, BUILDER) {
        return Err("expected a reflect.class.Builder value".into());
    }
    let ptr = value
        .as_object_ptr()
        .ok_or_else(|| "builder is not a heap value".to_string())?;
    let instance = vm
        .as_instance(&value)
        .map_err(|_| "builder is not an instance".to_string())?;
    let handle = match vm
        .as_rust_instance(&instance.load_value(0))
        .map(|state| &state.payload)
    {
        Ok(bex_vm_types::RustPayload::ClassBuilder(state)) => Arc::clone(state),
        _ => return Err("builder has invalid native state".to_string()),
    };
    Ok((ptr, handle))
}

fn pending_parts(vm: &BexVm, value: Value) -> Result<(HeapPtr, PendingHandle), String> {
    if !is_instance_of(vm, value, PENDING) {
        return Err("expected a reflect.class.PendingType value".into());
    }
    let ptr = value
        .as_object_ptr()
        .ok_or_else(|| "pending type is not a heap value".to_string())?;
    let instance = vm
        .as_instance(&value)
        .map_err(|_| "pending type is not an instance".to_string())?;
    let op = PendingOp::of(vm, instance.load_value(0))?;
    Ok((ptr, PendingHandle { op }))
}

/// Split a field root into the pending reference it names and the metadata
/// attached to it. `None` when the root is not a pending reference at all —
/// a `type` value or a `reflect.WithMeta<reflect.Type>` row, which the ordinary
/// resolved-field path reads.
fn pending_field_root(vm: &BexVm, root: Value) -> Option<Result<PendingFieldRoot, String>> {
    if is_instance_of(vm, root, PENDING) {
        return Some(Ok(PendingFieldRoot {
            pending: root,
            meta: None,
        }));
    }
    let row = match with_meta_row(vm, root)? {
        Ok(row) => row,
        Err(message) => return Some(Err(message)),
    };
    if !is_instance_of(vm, row.payload, PENDING) {
        return None;
    }
    Some(Ok(PendingFieldRoot {
        pending: row.payload,
        meta: Some(FieldMeta {
            alias: row.alias,
            description: row.description,
            docstring: row.docstring,
            other: row.other,
        }),
    }))
}

fn instance_array_field(vm: &BexVm, value: Value, index: usize) -> Result<Vec<Value>, String> {
    let instance = vm
        .as_instance(&value)
        .map_err(|_| "expected an instance".to_string())?;
    vm.as_array(&instance.load_value(index))
        .map(|array| array.to_vec())
        .map_err(|_| "native roots field is not an array".to_string())
}

fn instance_field(vm: &BexVm, value: Value, index: usize) -> Result<Value, String> {
    vm.as_instance(&value)
        .map(|instance| instance.load_value(index))
        .map_err(|_| "expected an instance".to_string())
}

fn store_instance_field(
    vm: &BexVm,
    value: Value,
    index: usize,
    field: Value,
) -> Result<(), String> {
    let instance = vm
        .as_instance(&value)
        .map_err(|_| "expected an instance".to_string())?;
    if index >= instance.field_len() {
        return Err("native instance field index is invalid".to_string());
    }
    instance
        .store(index, field)
        .map_err(|mismatch| format!("native instance field has the wrong kind: {mismatch:?}"))
}

fn replace_array_field(
    vm: &mut BexVm,
    value: Value,
    index: usize,
    values: Vec<Value>,
) -> Result<(), String> {
    let array = Value::object(
        vm.tlab
            .alloc_array(bex_vm_types::RealizedTy::unknown(), values),
    );
    store_instance_field(vm, value, index, array)
}

fn append_unique_neighbor(vm: &mut BexVm, builder: Value, neighbor: Value) -> Result<(), String> {
    let (_, neighbor_handle) = builder_parts(vm, neighbor)?;
    let neighbor_id = lock_state(&neighbor_handle, vm).id;
    let mut values = instance_array_field(vm, builder, 2)?;
    let already_present = values.iter().any(|value| {
        builder_parts(vm, *value)
            .map(|(_, handle)| lock_state(&handle, vm).id == neighbor_id)
            .unwrap_or(false)
    });
    if !already_present {
        values.push(neighbor);
        replace_array_field(vm, builder, 2, values)?;
    }
    Ok(())
}

fn alloc_pending(vm: &mut BexVm, op: PendingOp, roots: Vec<Value>) -> Value {
    let class = vm.lang_object(PENDING);
    let handle = op.value(vm);
    let roots = Value::object(
        vm.tlab
            .alloc_array(bex_vm_types::RealizedTy::unknown(), roots),
    );
    Value::object(vm.alloc_instance(class, vec![handle, roots, Value::NULL]))
}

pub(crate) fn alloc_builder(vm: &mut BexVm, name: &str) -> Value {
    let class = vm.lang_object(BUILDER);
    let handle = copy::class::BuilderState {
        payload: Arc::new(MeteredMutex::new(BuilderState {
            id: NEXT_BUILDER_ID.fetch_add(1, Ordering::Relaxed),
            name: name.to_string(),
            fields: Vec::new(),
            frozen: false,
        })),
    }
    .to_value(vm);
    let roots = Value::object(
        vm.tlab
            .alloc_array(bex_vm_types::RealizedTy::unknown(), Vec::new()),
    );
    let neighbors = Value::object(
        vm.tlab
            .alloc_array(bex_vm_types::RealizedTy::unknown(), Vec::new()),
    );
    Value::object(vm.alloc_instance(class, vec![handle, roots, neighbors, Value::NULL]))
}

fn compilation_error(vm: &mut BexVm, id: DiagnosticId, message: String) -> VmRustFnError {
    VmRustFnError::thrown_fresh(alloc_compilation_error(
        vm,
        &[compiler_diagnostic(id, message)],
    ))
}

fn shared_compilation_error(vm: &mut BexVm, diagnostic: Diagnostic) -> VmRustFnError {
    VmRustFnError::thrown_fresh(alloc_compilation_error(vm, &[diagnostic]))
}

impl BamlClassClassBuilder for PackageReflectImpl {
    fn _field(
        vm: &mut BexVm,
        builder: &Value,
        name: &bex_str::BexStr,
        ty: &Value,
    ) -> Result<Value, VmRustFnError> {
        let (_, handle) = builder_parts(vm, *builder)
            .map_err(|message| compilation_error(vm, DiagnosticId::TypeMismatch, message))?;
        let builder_name = lock_state(&handle, vm).name.clone();
        {
            let state = lock_state(&handle, vm);
            if state.frozen {
                return Err(compilation_error(
                    vm,
                    DiagnosticId::TypeMismatch,
                    format!("class builder `{builder_name}` is frozen and cannot be mutated"),
                ));
            }
            if state.fields.iter().any(|field| field.name == name.as_str()) {
                return Err(shared_compilation_error(
                    vm,
                    runtime_type::duplicate_member(
                        DuplicateMemberKind::Field,
                        &builder_name,
                        name.as_str(),
                    ),
                ));
            }
        }

        let pending_root =
            match pending_field_root(vm, *ty) {
                Some(root) => Some(root.map_err(|message| {
                    compilation_error(vm, DiagnosticId::TypeMismatch, message)
                })?),
                None => None,
            };
        let (stored_type, pending_builders) = if let Some(root) = pending_root {
            match resolve_pending_if_ready(vm, root.pending, &[])
                .map_err(|message| compilation_error(vm, DiagnosticId::TypeMismatch, message))?
            {
                // The group this reference names is already frozen, so the
                // field stores an ordinary type — re-wrapped so metadata the
                // caller attached to the pending reference is not dropped.
                Some(resolved) => {
                    reflected_type_row(vm, resolved).map_err(|message| {
                        compilation_error(vm, DiagnosticId::TypeMismatch, message)
                    })?;
                    let stored = match &root.meta {
                        Some(meta) => alloc_with_meta(
                            vm,
                            resolved,
                            meta.alias.as_deref(),
                            meta.description.as_deref(),
                            meta.docstring.as_deref(),
                            &meta.other,
                        ),
                        None => resolved,
                    };
                    (stored, Vec::new())
                }
                // Still pending: store the root exactly as written (wrapper
                // included) and wire the builders into one recursive group.
                None => {
                    let builders = direct_builders(vm, root.pending).map_err(|message| {
                        compilation_error(vm, DiagnosticId::TypeMismatch, message)
                    })?;
                    let mut unfrozen = Vec::with_capacity(builders.len());
                    for target in builders {
                        let (_, target_handle) = builder_parts(vm, target).map_err(|message| {
                            compilation_error(vm, DiagnosticId::TypeMismatch, message)
                        })?;
                        if !lock_state(&target_handle, vm).frozen {
                            unfrozen.push(target);
                        }
                    }
                    (*ty, unfrozen)
                }
            }
        } else {
            reflected_type_row(vm, *ty)
                .map_err(|message| compilation_error(vm, DiagnosticId::TypeMismatch, message))?;
            (*ty, Vec::new())
        };

        let mut roots = instance_array_field(vm, *builder, 1)
            .map_err(|message| compilation_error(vm, DiagnosticId::TypeMismatch, message))?;
        let root_index = roots.len();
        roots.push(stored_type);
        replace_array_field(vm, *builder, 1, roots)
            .map_err(|message| compilation_error(vm, DiagnosticId::TypeMismatch, message))?;
        lock_state(&handle, vm).fields.push(BuilderField {
            name: name.to_string(),
            root_index,
            skip: false,
            json: JsonAttrs::default(),
            redact: false,
            tag_root_pairs: Vec::new(),
        });

        for target in pending_builders {
            append_unique_neighbor(vm, *builder, target)
                .map_err(|message| compilation_error(vm, DiagnosticId::TypeMismatch, message))?;
            append_unique_neighbor(vm, target, *builder)
                .map_err(|message| compilation_error(vm, DiagnosticId::TypeMismatch, message))?;
        }

        Ok(*builder)
    }

    fn fields_from(
        vm: &mut BexVm,
        builder: &Value,
        some_class: &Value,
    ) -> Result<Value, VmRustFnError> {
        let (_, handle) = builder_parts(vm, *builder)
            .map_err(|message| compilation_error(vm, DiagnosticId::TypeMismatch, message))?;
        let copied = reflected_class_fields(vm, *some_class)?;
        let builder_name = lock_state(&handle, vm).name.clone();
        {
            let state = lock_state(&handle, vm);
            if state.frozen {
                return Err(compilation_error(
                    vm,
                    DiagnosticId::TypeMismatch,
                    format!("class builder `{builder_name}` is frozen and cannot be mutated"),
                ));
            }
            // Check every name before appending any, so a collision leaves the
            // builder as it was.
            if let Some((field, _)) = copied
                .iter()
                .find(|(field, _)| state.fields.iter().any(|f| f.name == field.name))
            {
                return Err(shared_compilation_error(
                    vm,
                    runtime_type::duplicate_member(
                        DuplicateMemberKind::Field,
                        &builder_name,
                        &field.name,
                    ),
                ));
            }
        }

        let mut roots = instance_array_field(vm, *builder, 1)
            .map_err(|message| compilation_error(vm, DiagnosticId::TypeMismatch, message))?;
        let mut fields = Vec::with_capacity(copied.len());
        for (field, type_value) in copied {
            let type_value = Value::object(vm.tlab.alloc_type(type_value));
            let root = alloc_with_meta(
                vm,
                type_value,
                field.alias.as_deref(),
                field.description.as_deref(),
                field.docstring.as_deref(),
                &field.other,
            );
            let root_index = roots.len();
            roots.push(root);
            let mut tag_root_pairs = Vec::with_capacity(field.tags.len());
            for tag in &field.tags {
                let class_ptr = tag.tag_class.ptr();
                let builder_ptr = tag.builder.function_ptr;
                if class_ptr.is_null() || builder_ptr.is_null() {
                    continue;
                }
                let class_idx = roots.len();
                roots.push(Value::object(class_ptr));
                let builder_idx = roots.len();
                roots.push(Value::object(builder_ptr));
                tag_root_pairs.push((class_idx, builder_idx));
            }
            fields.push(BuilderField {
                name: field.name,
                root_index,
                skip: field.skip,
                json: JsonAttrs {
                    rename: field.json_rename.clone(),
                    flatten: field.json_flatten,
                    fallback: field.json_fallback,
                    omit_null: field.json_omit_null,
                },
                redact: field.redact,
                tag_root_pairs,
            });
        }
        replace_array_field(vm, *builder, 1, roots)
            .map_err(|message| compilation_error(vm, DiagnosticId::TypeMismatch, message))?;
        lock_state(&handle, vm).fields.extend(fields);

        Ok(*builder)
    }

    fn type_(vm: &mut BexVm, builder: &Value) -> Result<Value, VmRustFnError> {
        Ok(alloc_pending(vm, PendingOp::Direct, vec![*builder]))
    }

    fn _build(
        vm: &mut BexVm,
        builder: &Value,
        implementations: &[Value],
    ) -> Result<Value, VmRustFnError> {
        let ty_value = build_group(vm, *builder, implementations)?;
        Ok(super::type_kinds::alloc_kind_view(
            vm,
            baml_type::type_kind::TypeKind::Class,
            ty_value,
        ))
    }
}

impl BamlClassClassPendingType for PackageReflectImpl {
    fn array(vm: &mut BexVm, pendingtype: &Value) -> Result<Value, VmRustFnError> {
        Ok(alloc_pending(vm, PendingOp::Array, vec![*pendingtype]))
    }

    fn optional(vm: &mut BexVm, pendingtype: &Value) -> Result<Value, VmRustFnError> {
        Ok(alloc_pending(vm, PendingOp::Optional, vec![*pendingtype]))
    }

    fn _union(
        vm: &mut BexVm,
        pendingtype: &Value,
        others: &[Value],
    ) -> Result<Value, VmRustFnError> {
        let mut roots = Vec::with_capacity(others.len() + 1);
        roots.push(*pendingtype);
        roots.extend_from_slice(others);
        Ok(alloc_pending(vm, PendingOp::Union, roots))
    }

    fn resolved(vm: &mut BexVm, pendingtype: &Value) -> Result<Option<Value>, VmRustFnError> {
        Ok(resolve_pending_if_ready(vm, *pendingtype, &[])
            .ok()
            .flatten())
    }
}

fn direct_builders(vm: &BexVm, pending: Value) -> Result<Vec<Value>, String> {
    fn walk(
        vm: &BexVm,
        pending: Value,
        seen_pending: &mut HashSet<HeapPtr>,
        seen_builders: &mut HashSet<u64>,
        builders: &mut Vec<Value>,
    ) -> Result<(), String> {
        let (ptr, handle) = pending_parts(vm, pending)?;
        if !seen_pending.insert(ptr) {
            return Ok(());
        }
        for root in instance_array_field(vm, pending, 1)? {
            match handle.op {
                PendingOp::Direct => {
                    let (_, builder_handle) = builder_parts(vm, root)?;
                    let id = lock_state(&builder_handle, vm).id;
                    if seen_builders.insert(id) {
                        builders.push(root);
                    }
                }
                PendingOp::Array | PendingOp::Optional | PendingOp::Union => {
                    if is_instance_of(vm, root, PENDING) {
                        walk(vm, root, seen_pending, seen_builders, builders)?;
                    }
                }
            }
        }
        Ok(())
    }

    let mut builders = Vec::new();
    walk(
        vm,
        pending,
        &mut HashSet::new(),
        &mut HashSet::new(),
        &mut builders,
    )?;
    Ok(builders)
}

fn collect_group(vm: &BexVm, start: Value) -> Result<IndexMap<u64, BuilderNode>, String> {
    let mut group = IndexMap::new();
    let mut queue = VecDeque::from([start]);
    while let Some(value) = queue.pop_front() {
        let (_, handle) = builder_parts(vm, value)?;
        let state = lock_state(&handle, vm);
        let id = state.id;
        if group.contains_key(&id) {
            continue;
        }
        let node = BuilderNode {
            value,
            handle: handle.clone(),
            id,
            name: state.name.clone(),
            fields: state.fields.clone(),
            frozen: state.frozen,
            roots: instance_array_field(vm, value, 1)?,
        };
        drop(state);
        queue.extend(instance_array_field(vm, value, 2)?);
        group.insert(id, node);
    }
    Ok(group)
}

fn prepare_group(
    vm: &BexVm,
    group: &IndexMap<u64, BuilderNode>,
) -> Result<PreparedGroup, BuilderDiagnostics> {
    let mut diagnostics = Vec::new();
    let mut names = HashSet::new();
    let mut prepared = IndexMap::new();

    for node in group.values() {
        if !is_baml_identifier(&node.name) {
            diagnostics.push(
                runtime_type::invalid_identifier(InvalidIdentifierKind::Class, &node.name)
                    .with_phase(DiagnosticPhase::Hir),
            );
        }
        if !names.insert(node.name.clone()) {
            diagnostics.push(compiler_diagnostic(
                DiagnosticId::DuplicateName,
                format!(
                    "duplicate class name `{}` in recursive builder group",
                    node.name
                ),
            ));
        }

        let mut fields = Vec::with_capacity(node.fields.len());
        let mut serialized_keys = HashSet::new();
        for field in &node.fields {
            if !is_baml_identifier(&field.name) {
                diagnostics.push(
                    runtime_type::invalid_identifier(
                        InvalidIdentifierKind::Field,
                        &format!("{}.{}", node.name, field.name),
                    )
                    .with_phase(DiagnosticPhase::Hir),
                );
            }
            let Some(&root) = node.roots.get(field.root_index) else {
                diagnostics.push(compiler_diagnostic(
                    DiagnosticId::TypeMismatch,
                    format!(
                        "class builder `{}` has invalid native field state",
                        node.name
                    ),
                ));
                continue;
            };

            let pending_root = match pending_field_root(vm, root) {
                Some(Ok(root)) => Some(root),
                Some(Err(message)) => {
                    diagnostics.push(compiler_diagnostic(DiagnosticId::TypeMismatch, message));
                    continue;
                }
                None => None,
            };
            let row = if let Some(pending_root) = pending_root {
                match validate_pending(vm, pending_root.pending, group) {
                    Ok(()) => {
                        let meta = pending_root.meta.unwrap_or_default();
                        PreparedField {
                            name: field.name.clone(),
                            field_type: PreparedFieldType::Pending(pending_root.pending),
                            alias: meta.alias,
                            description: meta.description,
                            docstring: meta.docstring,
                            other: meta.other,
                            skip: field.skip,
                            json: field.json.clone(),
                            redact: field.redact,
                            tag_root_pairs: field.tag_root_pairs.clone(),
                        }
                    }
                    Err(message) => {
                        diagnostics.push(compiler_diagnostic(DiagnosticId::TypeMismatch, message));
                        continue;
                    }
                }
            } else {
                match reflected_type_row(vm, root) {
                    Ok(ReflectedTypeRow {
                        type_value,
                        alias,
                        description,
                        docstring,
                        other,
                    }) => PreparedField {
                        name: field.name.clone(),
                        field_type: PreparedFieldType::Concrete(Box::new(type_value)),
                        alias,
                        description,
                        docstring,
                        other,
                        skip: field.skip,
                        json: field.json.clone(),
                        redact: field.redact,
                        tag_root_pairs: field.tag_root_pairs.clone(),
                    },
                    Err(message) => {
                        diagnostics.push(compiler_diagnostic(DiagnosticId::TypeMismatch, message));
                        continue;
                    }
                }
            };
            let serialized = row.alias.as_deref().unwrap_or(&row.name);
            if !serialized_keys.insert(serialized.to_string()) {
                diagnostics.push(runtime_type::duplicate_serialized_key(
                    serialized,
                    SerializedKeyContainer::Class,
                ));
            }
            fields.push(row);
        }
        // Each attribute claims every key left over, so only one field may.
        if fields
            .iter()
            .filter(|field| field.json.flatten || field.json.fallback)
            .count()
            > 1
        {
            diagnostics.push(compiler_diagnostic(
                DiagnosticId::TypeMismatch,
                format!(
                    "class `{}` has more than one `@json.flatten` or `@json.fallback` field",
                    node.name
                ),
            ));
        }
        prepared.insert(node.id, fields);
    }

    if diagnostics.is_empty() {
        Ok(prepared)
    } else {
        Err(diagnostics)
    }
}

fn validate_pending(
    vm: &BexVm,
    pending: Value,
    group: &IndexMap<u64, BuilderNode>,
) -> Result<(), String> {
    fn walk(
        vm: &BexVm,
        pending: Value,
        group: &IndexMap<u64, BuilderNode>,
        seen: &mut HashSet<HeapPtr>,
    ) -> Result<(), String> {
        let (ptr, handle) = pending_parts(vm, pending)?;
        if !seen.insert(ptr) {
            return Err("a pending type composite contains a cycle".into());
        }
        let roots = instance_array_field(vm, pending, 1)?;
        match handle.op {
            PendingOp::Direct => {
                if roots.len() != 1 {
                    return Err("a direct pending type has invalid native state".into());
                }
                let (_, builder) = builder_parts(vm, roots[0])?;
                let state = lock_state(&builder, vm);
                let resolved = instance_field(vm, roots[0], 3)?;
                if !group.contains_key(&state.id) && (!state.frozen || resolved.is_null()) {
                    return Err(format!(
                        "pending type references builder `{}` outside its connected group",
                        state.name
                    ));
                }
            }
            PendingOp::Array | PendingOp::Optional => {
                if roots.len() != 1 || !is_instance_of(vm, roots[0], PENDING) {
                    return Err("a pending type composite has invalid native state".into());
                }
                walk(vm, roots[0], group, seen)?;
            }
            PendingOp::Union => {
                if roots.is_empty() {
                    return Err("a pending union must contain at least one member".into());
                }
                for root in roots {
                    if is_instance_of(vm, root, PENDING) {
                        walk(vm, root, group, seen)?;
                    } else {
                        reflected_type_row(vm, root)?;
                    }
                }
            }
        }
        seen.remove(&ptr);
        Ok(())
    }

    walk(vm, pending, group, &mut HashSet::new())
}

fn planned_pending_type(
    vm: &BexVm,
    pending: Value,
    plans: &IndexMap<u64, ClassIdentityPlan>,
) -> Result<bex_vm_types::RealizedTy, String> {
    let prior = instance_field(vm, pending, 2)?;
    if !prior.is_null() {
        return cloned_type_value(vm, prior)
            .map(|value| value.ty)
            .ok_or_else(|| "pending type resolved to a non-type value".to_string());
    }

    let (_, handle) = pending_parts(vm, pending)?;
    let roots = instance_array_field(vm, pending, 1)?;
    match handle.op {
        PendingOp::Direct => {
            if roots.len() != 1 {
                return Err("a direct pending type has invalid native state".into());
            }
            let (_, builder) = builder_parts(vm, roots[0])?;
            let id = lock_state(&builder, vm).id;
            if let Some(plan) = plans.get(&id) {
                return Ok(plan.ty.clone());
            }
            let resolved = instance_field(vm, roots[0], 3)?;
            if resolved.is_null() {
                return Err("pending type references a builder outside its planned group".into());
            }
            cloned_type_value(vm, resolved)
                .map(|value| value.ty)
                .ok_or_else(|| "class builder resolved to a non-type value".to_string())
        }
        PendingOp::Array => {
            if roots.len() != 1 || !is_instance_of(vm, roots[0], PENDING) {
                return Err("a pending type composite has invalid native state".into());
            }
            Ok(bex_vm_types::RealizedTy::List(Box::new(
                planned_pending_type(vm, roots[0], plans)?,
            )))
        }
        PendingOp::Optional => {
            if roots.len() != 1 || !is_instance_of(vm, roots[0], PENDING) {
                return Err("a pending type composite has invalid native state".into());
            }
            let base = planned_pending_type(vm, roots[0], plans)?;
            let mut members = match base {
                bex_vm_types::RealizedTy::Union(members) => members.into_vec(),
                other => vec![other],
            };
            if !members.iter().any(bex_vm_types::RealizedTy::is_null) {
                members.push(bex_vm_types::RealizedTy::null());
            }
            Ok(bex_vm_types::RealizedTy::Union(members.into()))
        }
        PendingOp::Union => {
            if roots.is_empty() {
                return Err("a pending union must contain at least one member".into());
            }
            let members = roots
                .into_iter()
                .map(|root| {
                    if is_instance_of(vm, root, PENDING) {
                        planned_pending_type(vm, root, plans)
                    } else {
                        reflected_type_row(vm, root).map(|row| row.type_value.ty)
                    }
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(bex_vm_types::RealizedTy::Union(members.into()))
        }
    }
}

fn planned_witness_fields(
    vm: &BexVm,
    fields: &[PreparedField],
    plans: &IndexMap<u64, ClassIdentityPlan>,
) -> Result<Vec<WitnessField>, String> {
    fields
        .iter()
        .map(|field| {
            let ty = match &field.field_type {
                PreparedFieldType::Concrete(value) => value.ty.clone(),
                PreparedFieldType::Pending(value) => planned_pending_type(vm, *value, plans)?,
            };
            Ok(WitnessField {
                name: field.name.clone(),
                ty,
            })
        })
        .collect()
}

fn build_group(
    vm: &mut BexVm,
    start: Value,
    implementations: &[Value],
) -> Result<Value, VmRustFnError> {
    let group = collect_group(vm, start)
        .map_err(|message| compilation_error(vm, DiagnosticId::TypeMismatch, message))?;
    let (_, start_handle) = builder_parts(vm, start)
        .map_err(|message| compilation_error(vm, DiagnosticId::TypeMismatch, message))?;
    let start_id = lock_state(&start_handle, vm).id;

    if group.values().all(|node| node.frozen) {
        let resolved = instance_field(vm, start, 3)
            .map_err(|message| compilation_error(vm, DiagnosticId::TypeMismatch, message))?;
        if !resolved.is_null() {
            return Ok(resolved);
        }
    }
    if group.values().any(|node| node.frozen) {
        return Err(compilation_error(
            vm,
            DiagnosticId::TypeMismatch,
            "recursive builder group is only partially frozen".into(),
        ));
    }

    let prepared = match prepare_group(vm, &group) {
        Ok(prepared) => prepared,
        Err(diagnostics) => {
            return Err(VmRustFnError::thrown_fresh(alloc_compilation_error(
                vm,
                &diagnostics,
            )));
        }
    };
    // A class's type is headed at its own declaration, so the declarations come
    // first — as field-less placeholders. A recursive group needs that order
    // anyway: members name each other, and only a pointer can be handed out
    // before the thing it points at is complete.
    let mut plans = IndexMap::new();
    let mut identities = IndexMap::new();
    for node in group.values() {
        // Counter tag: runtime-created declarations are identified by their
        // heap object, and by this tag across a serialization boundary; the
        // item name is display data only.
        let type_tag = baml_type::typetag::TypeTag::fresh_dynamic();
        let ptr = vm.tlab.alloc(Object::Class(Box::new(Class {
            path: bex_vm_types::types::LocalName::new(
                Vec::new(),
                baml_type::Name::new(node.name.as_str()),
            ),
            body: bex_vm_types::ClassBody::Fields(Vec::new()),
            description: None,
            alias: None,
            docstring: None,
            other: IndexMap::new(),
            // A runtime-built class cannot declare streaming behaviour yet:
            // the builder's metadata surface has no slot for it.
            stream_done: false,
            declared_crossing: baml_type::ClassCrossing::Fields,
            media: None,
            type_tag,
            cleanup: None,
            methods: IndexMap::new(),
            generic_param_count: 0,
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            tags: Vec::new(),
            redact: false,
            is_panic: false,
        })));
        let ty = bex_vm_types::RealizedTy::Class(
            bex_vm_types::TypeHead::new(ptr, type_tag),
            Box::new([]),
        );
        identities.insert(node.id, ClassIdentityPlan { ty: ty.clone() });
        plans.insert(node.id, ClassPlan { ptr, ty });
    }

    let witness_fields = planned_witness_fields(vm, &prepared[&start_id], &identities)
        .map_err(|message| compilation_error(vm, DiagnosticId::TypeMismatch, message))?;
    let mut witness_diagnostics = Vec::new();
    let witnesses = validate_class_witnesses(
        vm,
        &witness_fields,
        implementations,
        &mut witness_diagnostics,
    );
    if !witness_diagnostics.is_empty() {
        return Err(VmRustFnError::thrown_fresh(alloc_compilation_error(
            vm,
            &witness_diagnostics,
        )));
    }
    // Reject the whole registration before any builder learns its resolved
    // type: a failed attempt must leave the group retryable.
    let rules =
        prepare_class_witnesses(vm, &plans[&start_id].ty, witnesses).map_err(|diagnostic| {
            VmRustFnError::thrown_fresh(alloc_compilation_error(vm, &[diagnostic]))
        })?;
    let unpublished: Vec<(Value, Value)> = group
        .values()
        .map(|node| {
            let ty = TypeValue::new(plans[&node.id].ty.clone());
            (node.value, Value::object(vm.tlab.alloc_type(ty)))
        })
        .collect();

    for node in group.values() {
        let mut class_fields = Vec::new();
        for field in &prepared[&node.id] {
            let type_value = match &field.field_type {
                PreparedFieldType::Concrete(value) => (**value).clone(),
                PreparedFieldType::Pending(value) => {
                    let resolved = resolve_pending_if_ready(vm, *value, &unpublished)
                        .map_err(|message| {
                            compilation_error(vm, DiagnosticId::TypeMismatch, message)
                        })?
                        .unwrap_or_else(|| {
                            unreachable!("all builders are resolved before pending composites")
                        });
                    cloned_type_value(vm, resolved).unwrap_or_else(|| {
                        unreachable!("pending resolution must produce Object::Type")
                    })
                }
            };
            let tags = if !field.tag_root_pairs.is_empty() {
                let mut copied_tags = Vec::with_capacity(field.tag_root_pairs.len());
                for &(class_idx, builder_idx) in &field.tag_root_pairs {
                    let Some(class_ptr) = node.roots.get(class_idx).and_then(Value::as_object_ptr)
                    else {
                        continue;
                    };
                    let Some(builder_ptr) =
                        node.roots.get(builder_idx).and_then(Value::as_object_ptr)
                    else {
                        continue;
                    };
                    let Object::Class(tag_cls) = vm.get_object(class_ptr) else {
                        continue;
                    };
                    copied_tags.push(bex_vm_types::TagEntry {
                        tag_class: bex_vm_types::TypeHead::new(class_ptr, tag_cls.type_tag),
                        builder: bex_vm_types::ClassMethodDef {
                            function: bex_vm_types::ObjectIndex::from_raw(0),
                            function_ptr: builder_ptr,
                        },
                    });
                }
                copied_tags
            } else {
                super::type_kinds::synthesize_sap_metadata_tags(
                    vm,
                    field.alias.as_deref(),
                    field.description.as_deref(),
                    field.skip,
                )
            };
            class_fields.push(ClassField {
                name: field.name.clone(),
                field_type: type_value.ty.clone().into(),
                field_template: bex_vm_types::TyTemplate::from(type_value.ty.clone()),
                description: field.description.clone(),
                alias: field.alias.clone(),
                docstring: field.docstring.clone(),
                other: field.other.clone(),
                skip: field.skip,
                stream_done: false,
                must_exist: false,
                json_rename: field.json.rename.clone(),
                json_flatten: field.json.flatten,
                json_fallback: field.json.fallback,
                json_omit_null: field.json.omit_null,
                runtime_type: Some(type_value),
                tags,
                redact: field.redact,
            });
        }
        let plan = &plans[&node.id];
        // SAFETY: the group's classes belong to this builder until it freezes
        // them, and nothing else can name one: its type is published below,
        // once the class is complete.
        #[expect(unsafe_code, reason = "fill a class the builder still owns")]
        let mut metered = unsafe { vm.get_object_mut(plan.ptr) };
        let Object::Class(class) = &mut *metered else {
            unreachable!("builder class placeholder changed variant")
        };
        class.body = bex_vm_types::ClassBody::Fields(class_fields);
    }
    vm.dynamic_dispatch.bump_generation();

    register_class_witnesses(vm, plans[&start_id].ptr, rules);

    for (builder, ty) in unpublished {
        store_instance_field(vm, builder, 3, ty)
            .map_err(|message| compilation_error(vm, DiagnosticId::TypeMismatch, message))?;
    }

    for node in group.values() {
        lock_state(&node.handle, vm).frozen = true;
    }
    let start_value = instance_field(vm, group[&start_id].value, 3)
        .map_err(|message| compilation_error(vm, DiagnosticId::TypeMismatch, message))?;
    Ok(start_value)
}

fn cloned_type_value(vm: &BexVm, value: Value) -> Option<TypeValue> {
    let ptr = value.as_object_ptr()?;
    let Object::Type(value) = vm.get_object(ptr) else {
        return None;
    };
    Some((**value).clone())
}

/// `unpublished` maps the builders of a group being frozen to their types,
/// which those builders do not hold yet; a type resolved through one is not
/// cached on its pending value, so nothing BAML can reach names it early.
fn resolve_pending_if_ready(
    vm: &mut BexVm,
    pending: Value,
    unpublished: &[(Value, Value)],
) -> Result<Option<Value>, String> {
    let (_, handle) = pending_parts(vm, pending)?;
    let prior = instance_field(vm, pending, 2)?;
    if !prior.is_null() {
        return Ok(Some(prior));
    }
    let roots = instance_array_field(vm, pending, 1)?;

    let mut resolved_roots = Vec::with_capacity(roots.len());
    for root in roots {
        if is_instance_of(vm, root, PENDING) {
            let Some(value) = resolve_pending_if_ready(vm, root, unpublished)? else {
                return Ok(None);
            };
            resolved_roots.push(value);
        } else if is_instance_of(vm, root, BUILDER) {
            let value = match unpublished.iter().find(|(builder, _)| *builder == root) {
                Some(&(_, ty)) => ty,
                None => instance_field(vm, root, 3)?,
            };
            if value.is_null() {
                return Ok(None);
            }
            resolved_roots.push(value);
        } else {
            resolved_roots.push(root);
        }
    }

    let resolved = match handle.op {
        PendingOp::Direct => resolved_roots
            .first()
            .copied()
            .ok_or_else(|| "a direct pending type has invalid native state".to_string())?,
        PendingOp::Array | PendingOp::Optional | PendingOp::Union => {
            let mut values = Vec::with_capacity(resolved_roots.len());
            for root in resolved_roots {
                values.push(reflected_type_row(vm, root)?.type_value.ty);
            }
            let ty = match handle.op {
                PendingOp::Array => bex_vm_types::RealizedTy::List(Box::new(
                    values
                        .into_iter()
                        .next()
                        .ok_or_else(|| "a pending array has no element".to_string())?,
                )),
                PendingOp::Optional => {
                    let value = values
                        .into_iter()
                        .next()
                        .ok_or_else(|| "a pending optional has no base".to_string())?;
                    let mut members = match value {
                        bex_vm_types::RealizedTy::Union(members) => members.into_vec(),
                        other => vec![other],
                    };
                    if !members.iter().any(bex_vm_types::RealizedTy::is_null) {
                        members.push(bex_vm_types::RealizedTy::null());
                    }
                    bex_vm_types::RealizedTy::Union(members.into())
                }
                PendingOp::Union => bex_vm_types::RealizedTy::Union(values.into()),
                PendingOp::Direct => unreachable!(),
            };
            Value::object(vm.tlab.alloc_type(TypeValue::new(ty)))
        }
    };
    if unpublished.is_empty() {
        store_instance_field(vm, pending, 2, resolved)?;
    }
    Ok(Some(resolved))
}
