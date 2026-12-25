//! BEP-066 reflection kind views over `Object::Type`.

use std::sync::Arc;

use baml_compiler_diagnostics::{
    Diagnostic, DiagnosticId, DiagnosticIdentifierKind, DiagnosticMessageKind, DiagnosticPhase,
    Severity,
    runtime_type::{self, DuplicateMemberKind, InvalidIdentifierKind, SerializedKeyContainer},
};
use bex_heap::TlabHolder;
use bex_vm_types::{
    InterfaceWitness,
    types::{
        Class, ClassField, Enum, EnumVariant, InterfaceDef, Object, RuntimeImplRule, TypeValue,
        Value,
    },
};
use indexmap::IndexMap;

use super::{
    BamlClassArray, BamlClassClass, BamlClassClassField, BamlClassEnum, BamlClassEnumValue,
    BamlClassEnumVariant, BamlClassFunction, BamlClassGenericClass, BamlClassGenericInterface,
    BamlClassInterface, BamlClassInterfaceImplementation, BamlClassLiteral, BamlClassMap,
    BamlClassPrimitive, BamlClassTuple, BamlClassTypeAlias, BamlClassUnion, BamlNamespaceClass,
    BamlNamespaceEnum, BamlNamespaceInterface, PackageReflectImpl, copy,
};
use crate::{BexVm, errors::VmRustFnError, package_load::StdlibClass};

macro_rules! impl_as_type {
    ($kind:ident) => {
        fn _as_type(vm: &mut BexVm, r#type: &Value) -> Result<Value, VmRustFnError> {
            let instance = vm.as_instance(r#type)?;
            let r#type = super::view::$kind {
                instance: &instance,
            };
            check_kind_invariant(vm, r#type._ty(), baml_type::type_kind::TypeKind::$kind)
        }
    };
}

pub(super) struct WitnessField {
    pub(super) name: String,
    pub(super) ty: bex_vm_types::RealizedTy,
}

pub(super) struct ValidatedClassWitness {
    interface_ptr: bex_vm_types::HeapPtr,
    interface_args: Box<[bex_vm_types::RealizedTy]>,
    interface_assoc: Box<[(baml_type::Name, bex_vm_types::RealizedTy)]>,
    field_links: Vec<u32>,
}

/// The witness `value` holds. Only a `reflect.interface.Implementation`
/// holds one.
fn witness_state(vm: &BexVm, value: Value) -> Result<InterfaceWitness, String> {
    match vm
        .as_rust_instance(&value)
        .map(|instance| &instance.payload)
    {
        Ok(bex_vm_types::RustPayload::InterfaceWitness(witness)) => {
            Ok(InterfaceWitness::clone(witness))
        }
        _ => Err("implementations must contain reflect.interface.Implementation values".into()),
    }
}

pub(super) fn validate_class_witnesses(
    vm: &BexVm,
    class_fields: &[WitnessField],
    implementations: &[Value],
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<ValidatedClassWitness> {
    let witnesses = implementations
        .iter()
        .map(|implementation| witness_state(vm, *implementation))
        .collect();
    validate_witness_states(vm, class_fields, witnesses, diagnostics)
}

/// [`validate_class_witnesses`] over witnesses already read out of their
/// `reflect.interface.Implementation` values; an `Err` is a value that was
/// not one.
fn validate_witness_states(
    vm: &BexVm,
    class_fields: &[WitnessField],
    states: Vec<Result<InterfaceWitness, String>>,
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<ValidatedClassWitness> {
    let mut witnesses = Vec::with_capacity(states.len());
    for state in states {
        match state {
            Ok(witness) => witnesses.push(witness),
            Err(message) => {
                diagnostics.push(compiler_diagnostic(DiagnosticId::TypeMismatch, message));
            }
        }
    }

    // Shape and field checks happen before allocating the class/type value
    // (C-12, Fail-Before-Type). Coherence against the rules that already exist
    // needs the fresh class's identity and the whole proposed batch, so
    // `prepare_class_witnesses` checks it once the class is allocated and
    // before anything about it is published.
    let mut unique_witnesses = std::collections::HashSet::new();
    for witness in &witnesses {
        if !unique_witnesses.insert(witness.interface_ty.clone()) {
            diagnostics.push(compiler_diagnostic(
                DiagnosticId::OverlappingImplements,
                format!(
                    "duplicate structural witness for `{}`",
                    witness.interface_ty
                ),
            ));
        }
    }
    let mut validated = Vec::with_capacity(witnesses.len());
    for witness in &witnesses {
        let Object::Interface(interface) = vm.get_object(witness.interface_ptr) else {
            diagnostics.push(compiler_diagnostic(
                DiagnosticId::TypeMismatch,
                "witness interface is not loaded".into(),
            ));
            continue;
        };
        for required in &interface.requires {
            let present = witnesses.iter().any(|candidate| {
                matches!(
                    &candidate.interface_ty,
                    bex_vm_types::RealizedTy::Interface(name, _, _)
                        if name == &required.name
                )
            });
            if !present {
                diagnostics.push(compiler_diagnostic(
                    DiagnosticId::MissingRequiredInterface,
                    format!(
                        "interface witness for `{}` requires a witness for `{}`",
                        interface.name().display_name(),
                        baml_type::HeadDisplay::head_display_name(&required.name)
                    ),
                ));
            }
        }
        let mut physical_links = Vec::with_capacity(interface.fields.len());
        for required in &interface.fields {
            let Some(class_field_name) = witness.field_links.get(&required.name) else {
                diagnostics.push(compiler_diagnostic(
                    DiagnosticId::TypeMismatch,
                    format!(
                        "interface witness for `{}` is missing required field `{}`",
                        interface.name().display_name(),
                        required.name
                    ),
                ));
                continue;
            };
            let Some((slot, class_field)) = class_fields
                .iter()
                .enumerate()
                .find(|(_, field)| field.name == class_field_name.as_str())
            else {
                diagnostics.push(compiler_diagnostic(
                    DiagnosticId::TypeMismatch,
                    format!(
                        "interface field `{}.{}` links to missing class field `{}`",
                        interface.name().display_name(),
                        required.name,
                        class_field_name
                    ),
                ));
                continue;
            };
            let required_ty =
                match realize_witness_field_type(&required.ty, interface, &witness.interface_ty) {
                    Ok(ty) => ty,
                    Err(message) => {
                        diagnostics.push(compiler_diagnostic(
                            DiagnosticId::TypeMismatch,
                            format!(
                                "interface field `{}.{}` {message}",
                                interface.name().display_name(),
                                required.name
                            ),
                        ));
                        continue;
                    }
                };
            if class_field.ty != required_ty {
                diagnostics.push(compiler_diagnostic(
                    DiagnosticId::TypeMismatch,
                    format!(
                        "interface field `{}.{}` requires `{required_ty}`, but class field `{}` has `{}`",
                        interface.name().display_name(),
                        required.name,
                        class_field_name,
                        class_field.ty
                    ),
                ));
                continue;
            }
            physical_links.push(u32::try_from(slot).expect("class field count fits u32"));
        }
        let (interface_args, interface_assoc) = match &witness.interface_ty {
            bex_vm_types::RealizedTy::Interface(_, args, assoc) => (args.clone(), assoc.clone()),
            _ => unreachable!("implementation() only creates interface witnesses"),
        };
        validated.push(ValidatedClassWitness {
            interface_ptr: witness.interface_ptr,
            interface_args,
            interface_assoc,
            field_links: physical_links,
        });
    }
    validated
}

/// Turn the validated witnesses of the fresh class `ty` into impl rules and
/// check coherence for the whole batch against the rules that already exist,
/// without publishing anything: a witness the static world already covers
/// (`implements<T extends Gate> Pick for T` plus a `Gate` witness makes a
/// `Pick` witness an overlap) is rejected here, never silently shadowed.
pub(super) fn prepare_class_witnesses(
    vm: &BexVm,
    ty: &bex_vm_types::RealizedTy,
    witnesses: Vec<ValidatedClassWitness>,
) -> Result<Vec<RuntimeImplRule>, Diagnostic> {
    let goals: Vec<_> = witnesses
        .iter()
        .map(|witness| (witness.interface_ptr, witness.interface_args.clone()))
        .collect();
    let rules: Vec<_> = witnesses
        .into_iter()
        .map(|witness| RuntimeImplRule {
            interface_head: witness.interface_ptr,
            for_ty_pattern: bex_vm_types::TyTemplate::from(ty.clone()),
            generic_param_bounds: Vec::new(),
            interface_args: witness
                .interface_args
                .into_iter()
                .map(bex_vm_types::TyTemplate::from)
                .collect(),
            interface_assoc: witness
                .interface_assoc
                .into_iter()
                .map(|(name, ty)| (name, bex_vm_types::TyTemplate::from(ty)))
                .collect(),
            // A witness supplies fields only, so its method table is EMPTY:
            // every method is the interface's default body, adopted at
            // resolution (`ImplResolver::rule_method_impl` falls back to the
            // interface's bound `default_fn` with the `[Self, iface args..]`
            // frame). The required-method gate at witness construction (the
            // "cannot be witnessed structurally" rejection) already excluded
            // any interface with a bodyless required method.
            methods: IndexMap::new(),
            field_links: witness.field_links.into_boxed_slice(),
        })
        .collect();
    let resolver = crate::package_baml::resolve::ImplResolver::new(vm).with_staged_rules(&rules);
    for (interface, args) in goals {
        resolver
            .check_sole_implementation(ty, interface, &args)
            .map_err(|message| compiler_diagnostic(DiagnosticId::OverlappingImplements, message))?;
    }
    Ok(rules)
}

/// Publish prepared witness rules for `class_ptr`. Each rule becomes an
/// ordinary heap `Object::ImplRule` — the resolver borrows it exactly like a
/// package-owned rule and the collector keeps its `interface_head`/
/// `methods[].fqn` current — held by the class itself, as the witnesses of
/// its [`Owner::Anonymous`](bex_vm_types::types::Owner::Anonymous): a
/// declaration with no package holds what a package would hold for it. The
/// dynamic dispatch table then only *finds* the rules; it holds no strong
/// reference, and the rules live exactly as long as the class does —
/// including while only an instance still retains it.
pub(super) fn register_class_witnesses(
    vm: &mut BexVm,
    class_ptr: bex_vm_types::HeapPtr,
    rules: Vec<RuntimeImplRule>,
) {
    if rules.is_empty() {
        return;
    }
    let entries: Vec<_> = rules
        .into_iter()
        .map(|rule| {
            let interface = rule.interface_head;
            let rule = vm.tlab.alloc(Object::ImplRule(Box::new(rule)));
            (interface, rule)
        })
        .collect();
    let Object::Class(class) = vm.get_object(class_ptr) else {
        unreachable!("witnessed class placeholder changed variant")
    };
    class
        .owner
        .set_witnesses(entries.iter().map(|(_, rule)| *rule).collect());
    for (interface, rule) in entries {
        vm.dynamic_dispatch
            .register_rule(interface, class_ptr, rule);
    }
}

/// One field of a class about to be minted, or the diagnostic that rejects it.
type FieldRow = (String, Result<ReflectedTypeRow, Diagnostic>);

/// Mint a closed runtime class from its field rows and structural witnesses,
/// reporting every rejected field and witness together.
fn mint_class(
    vm: &mut BexVm,
    class_name: &str,
    fields: Vec<FieldRow>,
    witnesses: Vec<Result<InterfaceWitness, String>>,
) -> Result<Value, VmRustFnError> {
    let mut diagnostics = Vec::new();
    if !is_baml_identifier(class_name) {
        diagnostics.push(
            runtime_type::invalid_identifier(InvalidIdentifierKind::Class, class_name)
                .with_phase(DiagnosticPhase::Hir),
        );
    }

    let mut class_fields = Vec::with_capacity(fields.len());
    let mut witness_fields = Vec::with_capacity(fields.len());
    let mut seen_serialized_keys = std::collections::HashSet::new();
    for (field_name, row) in fields {
        if !is_baml_identifier(&field_name) {
            diagnostics.push(
                runtime_type::invalid_identifier(
                    InvalidIdentifierKind::Field,
                    &format!("{class_name}.{field_name}"),
                )
                .with_phase(DiagnosticPhase::Hir),
            );
        }
        let row = match row {
            Ok(row) => row,
            Err(diagnostic) => {
                diagnostics.push(diagnostic);
                continue;
            }
        };
        if !seen_serialized_keys.insert(field_name.clone()) {
            diagnostics.push(
                runtime_type::duplicate_serialized_key(&field_name, SerializedKeyContainer::Class)
                    .with_phase(DiagnosticPhase::Hir),
            );
        }
        witness_fields.push(WitnessField {
            name: field_name.clone(),
            ty: row.type_value.ty.clone(),
        });
        class_fields.push(ClassField {
            name: field_name,
            field_type: row.type_value.ty.clone().into(),
            field_template: bex_vm_types::TyTemplate::from(row.type_value.ty.clone()),
            description: None,
            alias: None,
            docstring: row.docstring,
            other: IndexMap::new(),
            skip: false,
            stream_done: false,
            must_exist: false,
            json_rename: None,
            json_flatten: false,
            json_fallback: false,
            json_omit_null: false,
            runtime_type: Some(row.type_value),
            tags: Vec::new(),
            redact: false,
        });
    }

    let witnesses = validate_witness_states(vm, &witness_fields, witnesses, &mut diagnostics);
    if !diagnostics.is_empty() {
        return Err(VmRustFnError::thrown_fresh(alloc_compilation_error(
            vm,
            &diagnostics,
        )));
    }

    let type_tag = baml_type::typetag::TypeTag::fresh_dynamic();
    let class_ptr = vm.tlab.alloc(Object::Class(Box::new(Class {
        path: bex_vm_types::types::LocalName::new(Vec::new(), baml_type::Name::new(class_name)),
        body: bex_vm_types::ClassBody::Fields(class_fields),
        description: None,
        alias: None,
        docstring: None,
        other: IndexMap::new(),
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
    // The head is built off the declaration that was just allocated, so the
    // type reaches it directly — there is no table to consult and no name
    // to re-resolve.
    let ty = bex_vm_types::RealizedTy::Class(
        bex_vm_types::TypeHead::new(class_ptr, type_tag),
        Box::new([]),
    );
    let rules = prepare_class_witnesses(vm, &ty, witnesses).map_err(|diagnostic| {
        VmRustFnError::thrown_fresh(alloc_compilation_error(vm, &[diagnostic]))
    })?;
    register_class_witnesses(vm, class_ptr, rules);
    let ty_value = Value::object(vm.tlab.alloc_type(TypeValue::new(ty)));
    Ok(alloc_kind_view(
        vm,
        baml_type::type_kind::TypeKind::Class,
        ty_value,
    ))
}

/// Why a structural witness cannot implement `interface`, if it cannot:
/// `//baml:in_class_only` interfaces are static-declaration-only, and a witness
/// supplies fields only, so every method needs a default body.
fn structural_witness_blocker(interface: &InterfaceDef) -> Option<String> {
    if interface.in_class_only {
        return Some(format!(
            "interface `{}` is marked `//baml:in_class_only` and cannot be implemented via runtime reflection; declare a class with an in-body `implements` block",
            interface.name().display_name(),
        ));
    }
    let required = interface
        .methods
        .iter()
        .find(|method| method.default.is_none())?;
    Some(format!(
        "interface `{}` cannot be witnessed structurally because required method `{}` has no default body; use `reflect.Package.compile` with an `implements` block",
        interface.name().display_name(),
        required.name
    ))
}

/// `interface` and every interface it requires, transitively, each realized
/// at the instantiation its requirer names. Base-first: a required interface
/// precedes the interface that requires it, required interfaces keep their
/// `requires` order, and an interface reached twice appears once, at its
/// first position.
fn required_interface_closure(
    vm: &BexVm,
    interface: bex_vm_types::RealizedTy,
) -> Result<Vec<bex_vm_types::RealizedTy>, String> {
    fn visit(
        vm: &BexVm,
        interface_ty: bex_vm_types::RealizedTy,
        seen: &mut std::collections::HashSet<bex_vm_types::RealizedTy>,
        closure: &mut Vec<bex_vm_types::RealizedTy>,
    ) -> Result<(), String> {
        if !seen.insert(interface_ty.clone()) {
            return Ok(());
        }
        let bex_vm_types::RealizedTy::Interface(head, args, assoc) = &interface_ty else {
            unreachable!("the closure walk visits only interfaces")
        };
        let Object::Interface(interface) = vm.get_object(head.ptr()) else {
            unreachable!("an interface type's head points at Object::Interface")
        };
        for required in &interface.requires {
            let required = realize_required_interface(vm, required, interface, args, assoc)?;
            visit(vm, required, seen, closure)?;
        }
        closure.push(interface_ty);
        Ok(())
    }

    let mut closure = Vec::new();
    visit(
        vm,
        interface,
        &mut std::collections::HashSet::new(),
        &mut closure,
    )?;
    Ok(closure)
}

/// Realize a `requires` target of `interface`, instantiated at `args` and
/// `assoc`. Every associated type of the target must be pinned: a runtime
/// class has no declaration to infer one from.
fn realize_required_interface(
    vm: &BexVm,
    required: &bex_vm_types::RuntimeInterface,
    interface: &InterfaceDef,
    args: &[bex_vm_types::RealizedTy],
    assoc: &[(baml_type::Name, bex_vm_types::RealizedTy)],
) -> Result<bex_vm_types::RealizedTy, String> {
    let Object::Interface(target) = vm.get_object(required.name.ptr()) else {
        unreachable!("a `requires` head points at Object::Interface")
    };
    let describe = || {
        format!(
            "interface `{}` requires `{}`, which",
            interface.name().display_name(),
            target.name().display_name()
        )
    };
    let realize = |ty: &bex_vm_types::RuntimeTy| {
        substitute_witness_field_type(ty, interface, args, assoc)
            .and_then(|ty| {
                bex_vm_types::RealizedTy::try_from(ty)
                    .map_err(|_| "depends on an unsupported open type".to_string())
            })
            .map_err(|message| format!("{} {message}", describe()))
    };
    let generics = required
        .generics
        .iter()
        .map(realize)
        .collect::<Result<Box<[_]>, _>>()?;
    let mut bindings = required
        .associated_types
        .iter()
        .map(|(name, ty)| Ok((name.clone(), realize(ty)?)))
        .collect::<Result<Vec<_>, String>>()?;
    if let Some((member, _)) = target
        .assoc
        .iter()
        .find(|(member, _)| !bindings.iter().any(|(name, _)| name == member))
    {
        return Err(format!(
            "{} leaves associated type `{member}` unbound",
            describe()
        ));
    }
    bindings.sort_by(|(left, _), (right, _)| left.cmp(right));
    Ok(bex_vm_types::RealizedTy::Interface(
        required.name,
        generics,
        bindings.into(),
    ))
}

/// What a class implementing every interface of a `requires` closure takes
/// from those interfaces.
struct InterfaceMembers {
    /// Each interface's fields in declaration order; a field two interfaces
    /// declare at one type appears once.
    rows: Vec<FieldRow>,
    /// Each inherited field's name, and the interface that declares it first.
    declared_by: IndexMap<String, String>,
    /// One witness per interface, linking each interface field to the class
    /// field of its name.
    witnesses: Vec<Result<InterfaceWitness, String>>,
}

/// Collect the [`InterfaceMembers`] of `closure`. `Err` when an interface
/// cannot be implemented structurally, one of its field types cannot be
/// realized, or two interfaces declare one field at different types.
fn interface_closure_members(
    vm: &BexVm,
    closure: Vec<bex_vm_types::RealizedTy>,
) -> Result<InterfaceMembers, String> {
    let mut rows = Vec::new();
    // Each field taken so far: its type and the interface it came from.
    let mut taken = IndexMap::<baml_type::Name, (bex_vm_types::RealizedTy, String)>::new();
    let mut witnesses = Vec::with_capacity(closure.len());
    for interface_ty in closure {
        let bex_vm_types::RealizedTy::Interface(head, _, _) = &interface_ty else {
            unreachable!("the closure holds only interfaces")
        };
        let interface_ptr = head.ptr();
        let Object::Interface(interface) = vm.get_object(interface_ptr) else {
            unreachable!("an interface type's head points at Object::Interface")
        };
        if let Some(message) = structural_witness_blocker(interface) {
            return Err(message);
        }
        let interface_name = interface.name().display_name().to_string();
        let mut field_links = IndexMap::with_capacity(interface.fields.len());
        for field in &interface.fields {
            let ty = realize_witness_field_type(&field.ty, interface, &interface_ty).map_err(
                |message| {
                    format!(
                        "interface field `{interface_name}.{}` {message}",
                        field.name
                    )
                },
            )?;
            field_links.insert(field.name.clone(), field.name.clone());
            match taken.get(&field.name) {
                None => {
                    rows.push((
                        field.name.to_string(),
                        Ok(ReflectedTypeRow {
                            type_value: TypeValue::new(ty.clone()),
                            docstring: field.docstring.clone(),
                        }),
                    ));
                    taken.insert(field.name.clone(), (ty, interface_name.clone()));
                }
                Some((first_ty, _)) if *first_ty == ty => {}
                Some((first_ty, first_interface)) => {
                    return Err(format!(
                        "interfaces `{first_interface}` and `{interface_name}` both declare field `{}`, with different types `{first_ty}` and `{ty}`",
                        field.name
                    ));
                }
            }
        }
        witnesses.push(Ok(InterfaceWitness {
            interface_ptr,
            interface_ty,
            field_links,
        }));
    }
    Ok(InterfaceMembers {
        rows,
        declared_by: taken
            .into_iter()
            .map(|(field, (_, interface))| (field.to_string(), interface))
            .collect(),
        witnesses,
    })
}

impl BamlClassClass for PackageReflectImpl {
    impl_as_type!(Class);

    fn _new(
        vm: &mut BexVm,
        name: &bex_str::BexStr,
        fields: &IndexMap<bex_str::BexStr, Value>,
        implementations: &[Value],
    ) -> Result<Value, VmRustFnError> {
        let rows = fields
            .iter()
            .map(|(field_name, value)| {
                let row = reflected_type_row(vm, *value)
                    .map_err(|message| compiler_diagnostic(DiagnosticId::TypeMismatch, message));
                (field_name.to_string(), row)
            })
            .collect();
        let witnesses = implementations
            .iter()
            .map(|implementation| witness_state(vm, *implementation))
            .collect();
        mint_class(vm, name.as_str(), rows, witnesses)
    }

    fn _extends(
        vm: &mut BexVm,
        name: &bex_str::BexStr,
        fields: &IndexMap<bex_str::BexStr, Value>,
    ) -> Result<Value, VmRustFnError> {
        let Some(interface_ty) = vm.current_call_type_args().first().cloned() else {
            unreachable!("extends<I> receives one runtime type argument")
        };
        let members = if matches!(interface_ty, bex_vm_types::RealizedTy::Interface(..)) {
            required_interface_closure(vm, interface_ty)
                .and_then(|closure| interface_closure_members(vm, closure))
        } else {
            Err(format!(
                "reflect.Class.extends expects an interface type, got `{interface_ty}`"
            ))
        };
        let InterfaceMembers {
            mut rows,
            declared_by,
            witnesses,
        } = members.map_err(|message| {
            VmRustFnError::thrown_fresh(alloc_compilation_error(
                vm,
                &[compiler_diagnostic(DiagnosticId::TypeMismatch, message)],
            ))
        })?;
        for (field_name, value) in fields {
            let row = if let Some(interface) = declared_by.get(field_name.as_str()) {
                Err(compiler_diagnostic(
                    DiagnosticId::DuplicateField,
                    format!(
                        "duplicate field `{name}.{field_name}`: interface `{interface}` already declares it"
                    ),
                ))
            } else {
                reflected_type_row(vm, *value)
                    .map_err(|message| compiler_diagnostic(DiagnosticId::TypeMismatch, message))
            };
            rows.push((field_name.to_string(), row));
        }
        mint_class(vm, name.as_str(), rows, witnesses)
    }

    fn builder(vm: &mut BexVm, name: &bex_str::BexStr) -> Result<Value, VmRustFnError> {
        Ok(super::runtime_class_builder::alloc_builder(
            vm,
            name.as_str(),
        ))
    }

    fn get_field(
        vm: &mut BexVm,
        value: &Value,
        name: &bex_str::BexStr,
    ) -> Result<Value, VmRustFnError> {
        let fail = |vm: &mut BexVm, message: String| {
            VmRustFnError::thrown_fresh(alloc_compilation_error(
                vm,
                &[compiler_diagnostic(DiagnosticId::TypeMismatch, message)],
            ))
        };
        let fail_non_instance = |vm: &mut BexVm| {
            let diagnostic = runtime_type::expected_class_instance(
                "reflect.Class.get_field",
                &vm.type_of(value).to_string(),
            )
            .with_phase(DiagnosticPhase::Hir);
            VmRustFnError::thrown_fresh(alloc_compilation_error(vm, &[diagnostic]))
        };
        let Some(instance_ptr) = value.as_object_ptr() else {
            return Err(fail_non_instance(vm));
        };
        let (field_value, class_name) = {
            // A `rust class` instance holds native state, not fields.
            if let Object::RustInstance(instance) = vm.get_object(instance_ptr) {
                let Object::Class(class) = vm.get_object(instance.class) else {
                    unreachable!("RustInstance.class must point to Object::Class")
                };
                let message = format!(
                    "class `{}` has no field `{name}`",
                    class.name().display_name()
                );
                return Err(fail(vm, message));
            }
            let Some(instance) = vm.get_instance(instance_ptr) else {
                return Err(fail_non_instance(vm));
            };
            let class = instance.class_object();
            let Some(index) = class
                .instance_fields()
                .iter()
                .position(|field| field.name == name.as_str())
            else {
                return Err(fail(
                    vm,
                    format!(
                        "class `{}` has no field `{name}`",
                        class.name().display_name()
                    ),
                ));
            };
            (
                vm.load_field_value(instance, index),
                class.name().display_name().to_string(),
            )
        };
        // The caller's `T`. Erasing a missing one to `unknown` would make the
        // membership test below vacuously true, admitting a field read at any
        // type; an absent type argument is a frame-seeding bug, not a value to
        // stand in for.
        let Some(expected) = vm.current_call_type_args().first().cloned() else {
            return Err(VmRustFnError::InternalError(
                bex_vm_types::errors::VmInternalError::MissingNativeFunction {
                    name: "reflect.Class.get_field: missing type argument".to_string(),
                },
            ));
        };
        let matches = crate::type_match::value_matches_template(
            vm,
            field_value,
            &bex_vm_types::TyTemplate::from(expected.clone()),
            &[],
        )
        .map_err(VmRustFnError::InternalError)?;
        if !matches {
            let got = vm.value_concrete_ty(field_value).map_or_else(
                || "unknown".to_string(),
                |ty| bex_vm_types::RealizedTy::from(ty).to_string(),
            );
            return Err(fail(
                vm,
                format!("field `{class_name}.{name}` has type `{got}`, expected `{expected}`"),
            ));
        }
        Ok(field_value)
    }

    fn instantiate(
        vm: &mut BexVm,
        fields: &IndexMap<bex_str::BexStr, Value>,
    ) -> Result<Value, VmRustFnError> {
        // The caller's `T`, as in `get_field`: a missing one is a
        // frame-seeding bug.
        let Some(class_ty) = vm.current_call_type_args().first().cloned() else {
            return Err(VmRustFnError::InternalError(
                bex_vm_types::errors::VmInternalError::MissingNativeFunction {
                    name: "reflect.Class.instantiate: missing type argument".to_string(),
                },
            ));
        };
        let bex_vm_types::RealizedTy::Class(head, type_args) = &class_ty else {
            return Err(invalid_argument(
                vm,
                format!("reflect.Class.instantiate expects a class type, got `{class_ty}`"),
            ));
        };
        debug_assert!(head.is_resolved());
        let class_ptr = head.ptr();
        let Object::Class(class) = vm.get_object(class_ptr) else {
            unreachable!("a class type's head points at Object::Class")
        };
        // Refuse what the compiler refuses for a class literal: a reflection
        // kind view, whose values only reflection creates, and (below) a
        // class whose state is the runtime's own.
        if baml_type::type_kind::TypeKind::ALL
            .iter()
            .any(|kind| vm.lang_declaration(kind.class()) == Some(class_ptr))
        {
            return Err(invalid_argument(
                vm,
                format!(
                    "reflect.Class.instantiate cannot build `{class_ty}`: reflection kinds are obtained from a type value"
                ),
            ));
        }
        // A `rust class`, whose instance is its payload, or a
        // capability whose fields are the runtime's own.
        let Ok(class_fields) = class.buildable_fields() else {
            return Err(invalid_argument(
                vm,
                format!(
                    "reflect.Class.instantiate cannot build `{class_ty}`: its state is the runtime's own, which only the class's own functions create"
                ),
            ));
        };
        let param_count = class.generic_param_count;
        if type_args.len() != param_count {
            return Err(invalid_argument(
                vm,
                format!(
                    "reflect.Class.instantiate expects {param_count} type arguments for `{class_ty}`, got {}",
                    type_args.len()
                ),
            ));
        }
        // Each declared field with its type realized against `T`'s arguments,
        // and whether a missing value may stand in as `null`.
        let program: &BexVm = vm;
        let declared: Vec<(String, bex_vm_types::RealizedTy, bool)> = class_fields
            .iter()
            .map(|field| {
                let ty = program.realize_field_ty(&field.field_template, type_args);
                let nullable = baml_type::accepts_null::accepts_null(ty.as_ty(), &|head| {
                    baml_type::normalize::TypeContext::alias_def(program, head)
                });
                (field.name.clone(), ty, nullable)
            })
            .collect();
        // Values are stored exactly as given: the membership test only, never
        // `call_any`'s int-to-float widening, which would allocate a new value.
        let mut values = Vec::with_capacity(declared.len());
        for (name, ty, nullable) in &declared {
            let value = match fields.get(name.as_str()) {
                Some(&value) if field_value_fits(vm, value, ty) => value,
                Some(&value) => {
                    let got = match vm.value_concrete_ty(value) {
                        Some(got) => {
                            let got = bex_vm_types::RealizedTy::from(got);
                            let hint = container_hint(vm, &got, ty);
                            format!("`{got}`{hint}")
                        }
                        None => "a value with no BAML type".to_string(),
                    };
                    return Err(invalid_argument(
                        vm,
                        format!(
                            "reflect.Class.instantiate: field `{class_ty}.{name}` expects `{ty}`, got {got}"
                        ),
                    ));
                }
                None if *nullable => Value::NULL,
                None => {
                    return Err(invalid_argument(
                        vm,
                        format!(
                            "reflect.Class.instantiate: missing field `{class_ty}.{name}` of type `{ty}`"
                        ),
                    ));
                }
            };
            values.push(value);
        }
        if let Some(key) = fields
            .keys()
            .find(|key| !declared.iter().any(|(name, ..)| name == key.as_str()))
        {
            return Err(invalid_argument(
                vm,
                format!("reflect.Class.instantiate: class `{class_ty}` has no field `{key}`"),
            ));
        }
        Ok(Value::object(vm.tlab.alloc_instance_with_type_args(
            class_ptr,
            type_args.clone(),
            values,
        )))
    }

    #[allow(clippy::used_underscore_items)]
    fn fields(vm: &mut BexVm, r#type: &Value) -> Result<Vec<Value>, VmRustFnError> {
        let owner_ty = {
            let instance = vm.as_instance(r#type)?;
            super::view::Class {
                instance: &instance,
            }
            ._ty()
        };
        Ok(reflected_class_fields(vm, *r#type)?
            .into_iter()
            .enumerate()
            .map(|(idx, (field, type_value))| {
                let name = Value::object(vm.alloc_string(field.name.as_str()));
                let r#type = Value::object(vm.tlab.alloc_type(type_value));
                copy::class::Field {
                    name,
                    r#type,
                    _owner: Value::NULL,
                    _owner_ty: owner_ty,
                    _index: i64::try_from(idx).unwrap_or(0),
                }
                .to_value(vm)
            })
            .collect())
    }

    fn docstring(vm: &mut BexVm, r#type: &Value) -> Result<Option<bex_str::BexStr>, VmRustFnError> {
        let (class, _) = reflected_class(vm, *r#type)?;
        Ok(class.docstring.as_deref().map(bex_str::BexStr::from))
    }

    fn has_tag(vm: &mut BexVm, r#type: &Value) -> Result<bool, VmRustFnError> {
        let Some(target) = tag_query_head(vm) else {
            return Ok(false);
        };
        let class = reflected_class_ref(vm, *r#type)?;
        Ok(class.tags.iter().any(|t| t.tag_class == target))
    }

    fn _tag_builder(vm: &mut BexVm, r#type: &Value) -> Result<Option<Value>, VmRustFnError> {
        let Some(target) = tag_query_head(vm) else {
            return Ok(None);
        };
        let class = reflected_class_ref(vm, *r#type)?;
        Ok(find_tag_builder(&class.tags, target))
    }

    fn _tag_builders(vm: &mut BexVm, r#type: &Value) -> Result<Vec<Value>, VmRustFnError> {
        let class = reflected_class_ref(vm, *r#type)?;
        Ok(all_tag_builders(&class.tags))
    }

    fn class_kind(vm: &mut BexVm, r#type: &Value) -> Result<Value, VmRustFnError> {
        let (class, _) = reflected_class(vm, *r#type)?;
        let is_rust = matches!(class.body, bex_vm_types::types::ClassBody::RustType(_));
        let variant_name = if is_rust { "Rust" } else { "Baml" };
        let enm = vm.lang_object(crate::lang_items::REFLECT_CLASS_KIND);
        let Object::Enum(def) = vm.get_object(enm) else {
            unreachable!("reflect.class.Kind must be an enum")
        };
        let index = def
            .variants
            .iter()
            .position(|v| v.name.as_str() == variant_name)
            .unwrap_or_else(|| panic!("reflect.class.Kind.{variant_name} missing"));
        Ok(Value::object(vm.alloc_variant(enm, index)))
    }

    fn type_args(vm: &mut BexVm, r#type: &Value) -> Result<Vec<Value>, VmRustFnError> {
        let ty = reflected_ty(vm, *r#type, baml_type::type_kind::TypeKind::Class)?;
        let bex_vm_types::RealizedTy::Class(_, args) = ty else {
            unreachable!("a Class-classified type is RealizedTy::Class")
        };
        Ok(args
            .into_iter()
            .map(|ty| Value::object(vm.alloc_type(bex_vm_types::types::TypeValue::new(ty))))
            .collect())
    }

    fn same_declaration(
        vm: &mut BexVm,
        r#type: &Value,
        other: &Value,
    ) -> Result<bool, VmRustFnError> {
        let self_ty = reflected_ty(vm, *r#type, baml_type::type_kind::TypeKind::Class)?;
        let other_ty = reflected_ty(vm, *other, baml_type::type_kind::TypeKind::Class)?;
        let (
            bex_vm_types::RealizedTy::Class(head_a, _),
            bex_vm_types::RealizedTy::Class(head_b, _),
        ) = (self_ty, other_ty)
        else {
            unreachable!("a Class-classified type is RealizedTy::Class")
        };
        Ok(head_a == head_b)
    }

    fn declaration_name(vm: &mut BexVm, r#type: &Value) -> Result<bex_str::BexStr, VmRustFnError> {
        let ty = reflected_ty(vm, *r#type, baml_type::type_kind::TypeKind::Class)?;
        let bex_vm_types::RealizedTy::Class(head, _) = ty else {
            unreachable!("a Class-classified type is RealizedTy::Class")
        };
        Ok(bex_str::BexStr::from(
            baml_type::HeadDisplay::head_display_name(&head),
        ))
    }
}

impl BamlClassGenericClass for PackageReflectImpl {
    impl_as_type!(GenericClass);

    fn declaration_name(vm: &mut BexVm, r#type: &Value) -> Result<bex_str::BexStr, VmRustFnError> {
        let ty = reflected_ty(vm, *r#type, baml_type::type_kind::TypeKind::GenericClass)?;
        let bex_vm_types::RealizedTy::Class(head, _) = ty else {
            unreachable!("a GenericClass-classified type is RealizedTy::Class")
        };
        Ok(bex_str::BexStr::from(
            baml_type::HeadDisplay::head_display_name(&head),
        ))
    }

    fn type_param_count(vm: &mut BexVm, r#type: &Value) -> Result<i64, VmRustFnError> {
        let class =
            reflected_class_ref_for(vm, *r#type, baml_type::type_kind::TypeKind::GenericClass)?;
        Ok(i64::try_from(class.generic_param_count).unwrap_or(i64::MAX))
    }

    fn class_kind(vm: &mut BexVm, r#type: &Value) -> Result<Value, VmRustFnError> {
        let is_rust = matches!(
            reflected_class_ref_for(vm, *r#type, baml_type::type_kind::TypeKind::GenericClass)?
                .body,
            bex_vm_types::types::ClassBody::RustType(_)
        );
        let variant_name = if is_rust { "Rust" } else { "Baml" };
        let enm = vm.lang_object(crate::lang_items::REFLECT_CLASS_KIND);
        let Object::Enum(def) = vm.get_object(enm) else {
            unreachable!("reflect.class.Kind must be an enum")
        };
        let index = def
            .variants
            .iter()
            .position(|v| v.name.as_str() == variant_name)
            .unwrap_or_else(|| panic!("reflect.class.Kind.{variant_name} missing"));
        Ok(Value::object(vm.alloc_variant(enm, index)))
    }

    fn docstring(vm: &mut BexVm, r#type: &Value) -> Result<Option<bex_str::BexStr>, VmRustFnError> {
        let class =
            reflected_class_ref_for(vm, *r#type, baml_type::type_kind::TypeKind::GenericClass)?;
        Ok(class.docstring.as_deref().map(bex_str::BexStr::from))
    }

    fn has_tag(vm: &mut BexVm, r#type: &Value) -> Result<bool, VmRustFnError> {
        let Some(target) = tag_query_head(vm) else {
            return Ok(false);
        };
        let class =
            reflected_class_ref_for(vm, *r#type, baml_type::type_kind::TypeKind::GenericClass)?;
        Ok(class.tags.iter().any(|t| t.tag_class == target))
    }

    fn _tag_builder(vm: &mut BexVm, r#type: &Value) -> Result<Option<Value>, VmRustFnError> {
        let Some(target) = tag_query_head(vm) else {
            return Ok(None);
        };
        let class =
            reflected_class_ref_for(vm, *r#type, baml_type::type_kind::TypeKind::GenericClass)?;
        Ok(find_tag_builder(&class.tags, target))
    }

    fn _tag_builders(vm: &mut BexVm, r#type: &Value) -> Result<Vec<Value>, VmRustFnError> {
        let class =
            reflected_class_ref_for(vm, *r#type, baml_type::type_kind::TypeKind::GenericClass)?;
        Ok(all_tag_builders(&class.tags))
    }

    fn same_declaration(
        vm: &mut BexVm,
        r#type: &Value,
        other: &Value,
    ) -> Result<bool, VmRustFnError> {
        let self_ty = reflected_ty(vm, *r#type, baml_type::type_kind::TypeKind::GenericClass)?;
        let other_ty = reflected_ty(vm, *other, baml_type::type_kind::TypeKind::GenericClass)?;
        let (
            bex_vm_types::RealizedTy::Class(head_a, _),
            bex_vm_types::RealizedTy::Class(head_b, _),
        ) = (self_ty, other_ty)
        else {
            unreachable!("a GenericClass-classified type is RealizedTy::Class")
        };
        Ok(head_a == head_b)
    }
}
impl BamlClassEnum for PackageReflectImpl {
    impl_as_type!(Enum);

    fn new(
        vm: &mut BexVm,
        name: &bex_str::BexStr,
        values: &[Value],
    ) -> Result<Value, VmRustFnError> {
        let enum_name = name.as_str();
        let mut diagnostics = Vec::new();
        if !is_baml_identifier(enum_name) {
            diagnostics.push(
                runtime_type::invalid_identifier(InvalidIdentifierKind::Enum, enum_name)
                    .with_phase(DiagnosticPhase::Hir),
            );
        }

        let mut variants = Vec::with_capacity(values.len());
        for value in values {
            match enum_row(vm, *value) {
                Ok(variant) => variants.push(variant),
                Err(message) => {
                    diagnostics.push(compiler_diagnostic(DiagnosticId::TypeMismatch, message));
                }
            }
        }

        for variant in &variants {
            if !is_baml_identifier(&variant.name) {
                diagnostics.push(
                    runtime_type::invalid_identifier(
                        InvalidIdentifierKind::EnumVariant,
                        &format!("{}.{}", enum_name, variant.name),
                    )
                    .with_phase(DiagnosticPhase::Hir),
                );
            }
        }

        let mut seen_names = std::collections::HashSet::new();
        for variant in &variants {
            if !seen_names.insert(variant.name.as_str()) {
                diagnostics.push(
                    runtime_type::duplicate_member(
                        DuplicateMemberKind::Variant,
                        enum_name,
                        &variant.name,
                    )
                    .with_phase(DiagnosticPhase::Hir),
                );
            }
        }

        let mut seen_keys = std::collections::HashSet::new();
        for variant in &variants {
            let key = variant.alias.as_deref().unwrap_or(&variant.name);
            if !seen_keys.insert(key) {
                diagnostics.push(
                    runtime_type::duplicate_serialized_key(key, SerializedKeyContainer::Enum)
                        .with_phase(DiagnosticPhase::Hir),
                );
            }
        }

        if !diagnostics.is_empty() {
            return Err(VmRustFnError::thrown_fresh(alloc_compilation_error(
                vm,
                &diagnostics,
            )));
        }

        let type_tag = baml_type::typetag::TypeTag::fresh_dynamic();
        let enum_ptr = vm.tlab.alloc(Object::Enum(Box::new(Enum {
            path: bex_vm_types::types::LocalName::new(Vec::new(), baml_type::Name::new(enum_name)),
            variants,
            description: None,
            alias: None,
            docstring: None,
            other: IndexMap::new(),
            type_tag,
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            tags: Vec::new(),
            shared_variants: Box::default(),
        })));
        let ty = bex_vm_types::RealizedTy::Enum(bex_vm_types::TypeHead::new(enum_ptr, type_tag));
        Ok({
            let ty_value = Value::object(vm.tlab.alloc_type(TypeValue::new(ty)));
            alloc_kind_view(vm, baml_type::type_kind::TypeKind::Enum, ty_value)
        })
    }

    fn get_value(vm: &mut BexVm, value: &Value) -> Result<bex_str::BexStr, VmRustFnError> {
        let Some(ptr) = value.as_object_ptr() else {
            return Err(invalid_enum_value(vm, *value));
        };
        let Object::Variant(variant) = vm.get_object(ptr) else {
            return Err(invalid_enum_value(vm, *value));
        };
        let Object::Enum(enm) = vm.get_object(variant.enm) else {
            unreachable!("Variant.enm must point to Object::Enum")
        };
        let name = enm
            .variants
            .get(variant.index)
            .unwrap_or_else(|| unreachable!("variant index validated at allocation"))
            .name
            .clone();
        Ok(bex_str::BexStr::from(name))
    }

    fn value_of(vm: &mut BexVm, name: &bex_str::BexStr) -> Result<Value, VmRustFnError> {
        let Some(enum_ty) = vm.current_call_type_args().first().cloned() else {
            return Err(VmRustFnError::InternalError(
                bex_vm_types::errors::VmInternalError::MissingNativeFunction {
                    name: "reflect.Enum.value_of: missing type argument".to_string(),
                },
            ));
        };
        // A single variant's type (`Team.Technical`) is a literal type, not an
        // enum, and is refused here like any other non-enum.
        let bex_vm_types::RealizedTy::Enum(head) = &enum_ty else {
            return Err(invalid_argument(
                vm,
                format!("reflect.Enum.value_of expects an enum type, got `{enum_ty}`"),
            ));
        };
        debug_assert!(head.is_resolved());
        let enum_ptr = head.ptr();
        let Object::Enum(enm) = vm.get_object(enum_ptr) else {
            unreachable!("an enum type's head points at Object::Enum")
        };
        if let Some(index) = enm
            .variants
            .iter()
            .position(|variant| variant.name == name.as_str())
        {
            return Ok(Value::object(vm.alloc_variant(enum_ptr, index)));
        }
        let message = match enm
            .variants
            .iter()
            .find(|variant| variant.alias.as_deref() == Some(name.as_str()))
        {
            Some(aliased) => format!(
                "reflect.Enum.value_of: enum `{enum_ty}` has no variant `{name}`; `{name}` is the alias of `{}`",
                aliased.name
            ),
            None => format!("reflect.Enum.value_of: enum `{enum_ty}` has no variant `{name}`"),
        };
        Err(invalid_argument(vm, message))
    }

    #[allow(clippy::used_underscore_items)]
    fn values(vm: &mut BexVm, r#type: &Value) -> Result<Vec<Value>, VmRustFnError> {
        let owner_ty = {
            let instance = vm.as_instance(r#type)?;
            super::view::Enum {
                instance: &instance,
            }
            ._ty()
        };
        let enm = reflected_enum(vm, *r#type)?;
        Ok(enm
            .variants
            .iter()
            .enumerate()
            .map(|(idx, variant)| {
                let name = Value::object(vm.alloc_string(variant.name.as_str()));
                copy::r#enum::Value {
                    name,
                    _owner_ty: owner_ty,
                    _index: i64::try_from(idx).unwrap_or(0),
                }
                .to_value(vm)
            })
            .collect())
    }

    fn docstring(vm: &mut BexVm, r#type: &Value) -> Result<Option<bex_str::BexStr>, VmRustFnError> {
        let enm = reflected_enum(vm, *r#type)?;
        Ok(enm.docstring.as_deref().map(bex_str::BexStr::from))
    }

    fn has_tag(vm: &mut BexVm, r#type: &Value) -> Result<bool, VmRustFnError> {
        let Some(target) = tag_query_head(vm) else {
            return Ok(false);
        };
        let enm = reflected_enum_ref(vm, *r#type)?;
        Ok(enm.tags.iter().any(|t| t.tag_class == target))
    }

    fn _tag_builder(vm: &mut BexVm, r#type: &Value) -> Result<Option<Value>, VmRustFnError> {
        let Some(target) = tag_query_head(vm) else {
            return Ok(None);
        };
        let enm = reflected_enum_ref(vm, *r#type)?;
        Ok(find_tag_builder(&enm.tags, target))
    }

    fn _tag_builders(vm: &mut BexVm, r#type: &Value) -> Result<Vec<Value>, VmRustFnError> {
        let enm = reflected_enum_ref(vm, *r#type)?;
        Ok(all_tag_builders(&enm.tags))
    }
}

impl BamlClassEnumVariant for PackageReflectImpl {
    impl_as_type!(EnumVariant);

    fn enum_type(vm: &mut BexVm, r#type: &Value) -> Result<Value, VmRustFnError> {
        let ty = reflected_ty(vm, *r#type, baml_type::type_kind::TypeKind::EnumVariant)?;
        let bex_vm_types::RealizedTy::EnumVariant(head, _) = ty else {
            unreachable!("an EnumVariant-classified type is RealizedTy::EnumVariant")
        };
        let ty_value = Value::object(vm.alloc_type(bex_vm_types::types::TypeValue::new(
            bex_vm_types::RealizedTy::Enum(head),
        )));
        Ok(alloc_kind_view(
            vm,
            baml_type::type_kind::TypeKind::Enum,
            ty_value,
        ))
    }

    #[allow(clippy::used_underscore_items)]
    fn value(vm: &mut BexVm, r#type: &Value) -> Result<Value, VmRustFnError> {
        let ty = reflected_ty(vm, *r#type, baml_type::type_kind::TypeKind::EnumVariant)?;
        let bex_vm_types::RealizedTy::EnumVariant(head, vname) = ty else {
            unreachable!("an EnumVariant-classified type is RealizedTy::EnumVariant")
        };
        let idx = {
            let Object::Enum(enm) = vm.get_object(head.ptr()) else {
                unreachable!("an enum variant type's head points at Object::Enum")
            };
            enm.variants
                .iter()
                .position(|variant| variant.name == vname)
                .expect("an enum variant type names a declared variant")
        };
        let name = Value::object(vm.alloc_string(vname.as_str()));
        let owner_ty = Value::object(vm.alloc_type(bex_vm_types::types::TypeValue::new(
            bex_vm_types::RealizedTy::Enum(head),
        )));
        Ok(copy::r#enum::Value {
            name,
            _owner_ty: owner_ty,
            _index: i64::try_from(idx).unwrap_or(0),
            _alias: Value::NULL,
            _description: Value::NULL,
            _docstring: Value::NULL,
            _other: Value::NULL,
        }
        .to_value(vm))
    }

    fn name(vm: &mut BexVm, r#type: &Value) -> Result<bex_str::BexStr, VmRustFnError> {
        let ty = reflected_ty(vm, *r#type, baml_type::type_kind::TypeKind::EnumVariant)?;
        let bex_vm_types::RealizedTy::EnumVariant(_, vname) = ty else {
            unreachable!("an EnumVariant-classified type is RealizedTy::EnumVariant")
        };
        Ok(bex_str::BexStr::from(vname.as_str()))
    }

    fn variant_value(vm: &mut BexVm, r#type: &Value) -> Result<Value, VmRustFnError> {
        let ty = reflected_ty(vm, *r#type, baml_type::type_kind::TypeKind::EnumVariant)?;
        let bex_vm_types::RealizedTy::EnumVariant(head, vname) = ty else {
            unreachable!("an EnumVariant-classified type is RealizedTy::EnumVariant")
        };
        let index = {
            let Object::Enum(enm) = vm.get_object(head.ptr()) else {
                unreachable!("an enum variant type's head points at Object::Enum")
            };
            enm.variants
                .iter()
                .position(|variant| variant.name == vname)
                .expect("an enum variant type names a declared variant")
        };
        Ok(Value::object(vm.alloc_variant(head.ptr(), index)))
    }
}
impl BamlClassClassField for PackageReflectImpl {
    #[allow(clippy::used_underscore_items)]
    fn docstring(vm: &mut BexVm, field: &Value) -> Result<Option<bex_str::BexStr>, VmRustFnError> {
        Ok(reflected_class_field(vm, *field)?
            .and_then(|f| f.docstring.as_deref())
            .map(bex_str::BexStr::from))
    }

    fn has_tag(vm: &mut BexVm, field: &Value) -> Result<bool, VmRustFnError> {
        let Some(target) = tag_query_head(vm) else {
            return Ok(false);
        };
        Ok(reflected_class_field(vm, *field)?
            .is_some_and(|f| f.tags.iter().any(|t| t.tag_class == target)))
    }

    fn _tag_builder(vm: &mut BexVm, field: &Value) -> Result<Option<Value>, VmRustFnError> {
        let Some(target) = tag_query_head(vm) else {
            return Ok(None);
        };
        Ok(reflected_class_field(vm, *field)?.and_then(|f| find_tag_builder(&f.tags, target)))
    }

    fn _tag_builders(vm: &mut BexVm, field: &Value) -> Result<Vec<Value>, VmRustFnError> {
        Ok(reflected_class_field(vm, *field)?
            .map(|f| all_tag_builders(&f.tags))
            .unwrap_or_default())
    }
}
impl BamlClassEnumValue for PackageReflectImpl {
    #[allow(clippy::used_underscore_items)]
    fn docstring(vm: &mut BexVm, value: &Value) -> Result<Option<bex_str::BexStr>, VmRustFnError> {
        Ok(reflected_enum_variant(vm, *value)?
            .and_then(|v| v.docstring.as_deref())
            .map(bex_str::BexStr::from))
    }

    fn has_tag(vm: &mut BexVm, value: &Value) -> Result<bool, VmRustFnError> {
        let Some(target) = tag_query_head(vm) else {
            return Ok(false);
        };
        Ok(reflected_enum_variant(vm, *value)?
            .is_some_and(|v| v.tags.iter().any(|t| t.tag_class == target)))
    }

    fn _tag_builder(vm: &mut BexVm, value: &Value) -> Result<Option<Value>, VmRustFnError> {
        let Some(target) = tag_query_head(vm) else {
            return Ok(None);
        };
        Ok(reflected_enum_variant(vm, *value)?.and_then(|v| find_tag_builder(&v.tags, target)))
    }

    fn _tag_builders(vm: &mut BexVm, value: &Value) -> Result<Vec<Value>, VmRustFnError> {
        Ok(reflected_enum_variant(vm, *value)?
            .map(|v| all_tag_builders(&v.tags))
            .unwrap_or_default())
    }
}

fn tag_query_head(vm: &BexVm) -> Option<bex_vm_types::TypeHead> {
    match vm.current_call_type_args().first()? {
        bex_vm_types::RealizedTy::Class(head, _) => Some(*head),
        _ => None,
    }
}

fn find_tag_builder(
    tags: &[bex_vm_types::TagEntry],
    target: bex_vm_types::TypeHead,
) -> Option<Value> {
    tags.iter()
        .find(|entry| entry.tag_class == target)
        .map(|entry| Value::object(entry.builder.function_ptr))
}

fn all_tag_builders(tags: &[bex_vm_types::TagEntry]) -> Vec<Value> {
    tags.iter()
        .map(|entry| Value::object(entry.builder.function_ptr))
        .collect()
}

#[allow(clippy::used_underscore_items)]
fn reflected_class_field(
    vm: &BexVm,
    field: Value,
) -> Result<Option<&bex_vm_types::ClassField>, VmRustFnError> {
    let (owner_ty, index) = {
        let instance = vm.as_instance(&field)?;
        let view = super::view::class::Field {
            instance: &instance,
        };
        (view._owner_ty(vm), view._index())
    };
    let Some(idx) = usize::try_from(index).ok() else {
        return Ok(None);
    };
    let Some(ptr) = owner_ty.and_then(|v| v.as_object_ptr()) else {
        return Ok(None);
    };
    let Object::Type(tv) = vm.get_object(ptr) else {
        return Ok(None);
    };
    let bex_vm_types::RealizedTy::Class(head, _) = &tv.ty else {
        return Ok(None);
    };
    let Object::Class(cls) = vm.get_object(head.ptr()) else {
        return Ok(None);
    };
    Ok(match &cls.body {
        bex_vm_types::ClassBody::Fields(fields) => fields.get(idx),
        bex_vm_types::ClassBody::RustType(_) => None,
    })
}

#[allow(clippy::used_underscore_items)]
fn reflected_enum_variant(
    vm: &BexVm,
    value: Value,
) -> Result<Option<&bex_vm_types::EnumVariant>, VmRustFnError> {
    let (owner_ty, index) = {
        let instance = vm.as_instance(&value)?;
        let view = super::view::r#enum::Value {
            instance: &instance,
        };
        (view._owner_ty(vm), view._index())
    };
    let Some(idx) = usize::try_from(index).ok() else {
        return Ok(None);
    };
    let Some(ptr) = owner_ty.and_then(|v| v.as_object_ptr()) else {
        return Ok(None);
    };
    let Object::Type(tv) = vm.get_object(ptr) else {
        return Ok(None);
    };
    let bex_vm_types::RealizedTy::Enum(head) = &tv.ty else {
        return Ok(None);
    };
    let Object::Enum(enm) = vm.get_object(head.ptr()) else {
        return Ok(None);
    };
    Ok(enm.variants.get(idx))
}
impl BamlNamespaceClass for PackageReflectImpl {}
impl BamlNamespaceEnum for PackageReflectImpl {}

impl BamlNamespaceInterface for PackageReflectImpl {}

impl BamlClassInterfaceImplementation for PackageReflectImpl {
    fn _field(
        vm: &mut BexVm,
        implementation: &Value,
        interface_field: &bex_str::BexStr,
        class_field: Option<&bex_str::BexStr>,
    ) -> Result<Value, VmRustFnError> {
        let mut witness = witness_state(vm, *implementation).map_err(|message| {
            VmRustFnError::thrown_fresh(alloc_compilation_error(
                vm,
                &[compiler_diagnostic(DiagnosticId::TypeMismatch, message)],
            ))
        })?;
        let Object::Interface(interface) = vm.get_object(witness.interface_ptr) else {
            unreachable!("implementation witness captures Object::Interface")
        };
        let field_name = baml_type::Name::new(interface_field.as_str());
        if !interface
            .fields
            .iter()
            .any(|field| field.name == field_name)
        {
            let interface_name = interface.name().display_name().to_string();
            return Err(VmRustFnError::thrown_fresh(alloc_compilation_error(
                vm,
                &[compiler_diagnostic(
                    DiagnosticId::NoSuchField,
                    format!("interface `{interface_name}` has no field `{interface_field}`"),
                )],
            )));
        }
        if witness.field_links.contains_key(&field_name) {
            let interface_name = interface.name().display_name().to_string();
            return Err(VmRustFnError::thrown_fresh(alloc_compilation_error(
                vm,
                &[compiler_diagnostic(
                    DiagnosticId::DuplicateField,
                    format!(
                        "interface witness for `{interface_name}` links field `{interface_field}` more than once"
                    ),
                )],
            )));
        }
        let class_field = baml_type::Name::new(
            class_field.map_or(interface_field.as_str(), bex_str::BexStr::as_str),
        );
        witness.field_links.insert(field_name, class_field);
        Ok(copy::interface::Implementation {
            payload: Box::new(witness),
        }
        .to_value(vm))
    }
}

impl BamlClassInterface for PackageReflectImpl {
    impl_as_type!(Interface);

    fn implementation(vm: &mut BexVm) -> Result<Value, VmRustFnError> {
        let Some(interface_ty) = vm.current_call_type_args().first().cloned() else {
            unreachable!("implementation<I> receives one runtime type argument")
        };
        let bex_vm_types::RealizedTy::Interface(interface_head, _, _) = &interface_ty else {
            return Err(VmRustFnError::thrown_fresh(alloc_compilation_error(
                vm,
                &[compiler_diagnostic(
                    DiagnosticId::TypeMismatch,
                    format!(
                        "reflect.Interface.implementation expects an interface type, got `{interface_ty}`"
                    ),
                )],
            )));
        };
        // The head is the canonical `Object::Interface` pointer, so there is
        // nothing to look up.
        debug_assert!(interface_head.is_resolved());
        let interface_ptr = interface_head.ptr();
        let Object::Interface(interface) = vm.get_object(interface_ptr) else {
            unreachable!("an interface type's head points at Object::Interface")
        };
        if let Some(message) = structural_witness_blocker(interface) {
            return Err(VmRustFnError::thrown_fresh(alloc_compilation_error(
                vm,
                &[compiler_diagnostic(DiagnosticId::TypeMismatch, message)],
            )));
        }
        Ok(copy::interface::Implementation {
            payload: Box::new(InterfaceWitness {
                interface_ptr,
                interface_ty,
                field_links: IndexMap::new(),
            }),
        }
        .to_value(vm))
    }

    fn declaration_name(vm: &mut BexVm, r#type: &Value) -> Result<bex_str::BexStr, VmRustFnError> {
        let ty = reflected_ty(vm, *r#type, baml_type::type_kind::TypeKind::Interface)?;
        let bex_vm_types::RealizedTy::Interface(head, _, _) = ty else {
            unreachable!("an Interface-classified type is RealizedTy::Interface")
        };
        Ok(bex_str::BexStr::from(
            baml_type::HeadDisplay::head_display_name(&head),
        ))
    }

    fn type_args(vm: &mut BexVm, r#type: &Value) -> Result<Vec<Value>, VmRustFnError> {
        let ty = reflected_ty(vm, *r#type, baml_type::type_kind::TypeKind::Interface)?;
        let bex_vm_types::RealizedTy::Interface(_, args, _) = ty else {
            unreachable!("an Interface-classified type is RealizedTy::Interface")
        };
        Ok(args
            .into_iter()
            .map(|ty| Value::object(vm.alloc_type(bex_vm_types::types::TypeValue::new(ty))))
            .collect())
    }

    fn same_declaration(
        vm: &mut BexVm,
        r#type: &Value,
        other: &Value,
    ) -> Result<bool, VmRustFnError> {
        let self_ty = reflected_ty(vm, *r#type, baml_type::type_kind::TypeKind::Interface)?;
        let other_ty = reflected_ty(vm, *other, baml_type::type_kind::TypeKind::Interface)?;
        let (
            bex_vm_types::RealizedTy::Interface(head_a, _, _),
            bex_vm_types::RealizedTy::Interface(head_b, _, _),
        ) = (self_ty, other_ty)
        else {
            unreachable!("an Interface-classified type is RealizedTy::Interface")
        };
        Ok(head_a == head_b)
    }
}

impl BamlClassGenericInterface for PackageReflectImpl {
    impl_as_type!(GenericInterface);

    fn declaration_name(vm: &mut BexVm, r#type: &Value) -> Result<bex_str::BexStr, VmRustFnError> {
        let ty = reflected_ty(
            vm,
            *r#type,
            baml_type::type_kind::TypeKind::GenericInterface,
        )?;
        let bex_vm_types::RealizedTy::Interface(head, _, _) = ty else {
            unreachable!("a GenericInterface-classified type is RealizedTy::Interface")
        };
        Ok(bex_str::BexStr::from(
            baml_type::HeadDisplay::head_display_name(&head),
        ))
    }

    fn type_param_count(vm: &mut BexVm, r#type: &Value) -> Result<i64, VmRustFnError> {
        let ty = reflected_ty(
            vm,
            *r#type,
            baml_type::type_kind::TypeKind::GenericInterface,
        )?;
        let bex_vm_types::RealizedTy::Interface(head, _, _) = ty else {
            unreachable!("a GenericInterface-classified type is RealizedTy::Interface")
        };
        let Object::Interface(interface) = vm.get_object(head.ptr()) else {
            unreachable!("an interface type's head points at Object::Interface")
        };
        Ok(i64::try_from(interface.args.len()).unwrap_or(i64::MAX))
    }

    fn same_declaration(
        vm: &mut BexVm,
        r#type: &Value,
        other: &Value,
    ) -> Result<bool, VmRustFnError> {
        let self_ty = reflected_ty(
            vm,
            *r#type,
            baml_type::type_kind::TypeKind::GenericInterface,
        )?;
        let other_ty = reflected_ty(vm, *other, baml_type::type_kind::TypeKind::GenericInterface)?;
        let (
            bex_vm_types::RealizedTy::Interface(head_a, _, _),
            bex_vm_types::RealizedTy::Interface(head_b, _, _),
        ) = (self_ty, other_ty)
        else {
            unreachable!("a GenericInterface-classified type is RealizedTy::Interface")
        };
        Ok(head_a == head_b)
    }
}
impl BamlClassLiteral for PackageReflectImpl {
    impl_as_type!(Literal);

    fn new(vm: &mut BexVm, value: &Value) -> Result<Value, VmRustFnError> {
        let literal = if let Some(value) = value.as_int() {
            baml_type::Literal::Int(value)
        } else if let Some(value) = value.as_bool() {
            baml_type::Literal::Bool(value)
        } else if let Ok(value) = vm.as_bigint(value) {
            baml_type::Literal::Bigint((**value).clone())
        } else if let Ok(value) = vm.as_string(value) {
            baml_type::Literal::String(value.to_string())
        } else {
            unreachable!("reflect.Literal.new argument checked by native glue")
        };
        Ok(alloc_runtime_composite(
            vm,
            baml_type::type_kind::TypeKind::Literal,
            bex_vm_types::RealizedTy::Literal(literal, baml_type::Freshness::Regular),
        ))
    }

    fn value(vm: &mut BexVm, r#type: &Value) -> Result<Value, VmRustFnError> {
        let ty = reflected_ty(vm, *r#type, baml_type::type_kind::TypeKind::Literal)?;
        match ty {
            bex_vm_types::RealizedTy::Literal(literal, _) => Ok(match literal {
                baml_type::Literal::String(s) => Value::object(vm.alloc_string(s)),
                baml_type::Literal::Int(n) => vm.int_value(n),
                baml_type::Literal::Bool(b) => Value::bool(b),
                baml_type::Literal::Bigint(n) => vm.try_alloc_bigint(Arc::new(n))?,
                baml_type::Literal::Float(s) => vm.float_value(
                    s.parse()
                        .expect("a float literal has a valid representation"),
                ),
            }),
            _ => unreachable!("a Literal-classified type is RealizedTy::Literal"),
        }
    }
}

impl BamlClassMap for PackageReflectImpl {
    impl_as_type!(Map);

    fn _new(vm: &mut BexVm, key: &Value, value: &Value) -> Result<Value, VmRustFnError> {
        let key = reflected_type_value(vm, *key);
        let value = reflected_type_value(vm, *value);
        Ok(alloc_runtime_composite(
            vm,
            baml_type::type_kind::TypeKind::Map,
            bex_vm_types::RealizedTy::Map {
                key: Box::new(key.ty),
                value: Box::new(value.ty),
            },
        ))
    }

    fn key_type(vm: &mut BexVm, r#type: &Value) -> Result<Value, VmRustFnError> {
        let ty = reflected_ty(vm, *r#type, baml_type::type_kind::TypeKind::Map)?;
        let bex_vm_types::RealizedTy::Map { key, .. } = ty else {
            unreachable!("a Map-classified type is RealizedTy::Map")
        };
        Ok(Value::object(
            vm.alloc_type(bex_vm_types::types::TypeValue::new(*key)),
        ))
    }

    fn value_type(vm: &mut BexVm, r#type: &Value) -> Result<Value, VmRustFnError> {
        let ty = reflected_ty(vm, *r#type, baml_type::type_kind::TypeKind::Map)?;
        let bex_vm_types::RealizedTy::Map { value, .. } = ty else {
            unreachable!("a Map-classified type is RealizedTy::Map")
        };
        Ok(Value::object(
            vm.alloc_type(bex_vm_types::types::TypeValue::new(*value)),
        ))
    }
}
impl BamlClassUnion for PackageReflectImpl {
    impl_as_type!(Union);

    fn _new(vm: &mut BexVm, types: &[Value]) -> Result<Value, VmRustFnError> {
        if types.is_empty() {
            let diagnostic = runtime_type::runtime_empty_union().with_phase(DiagnosticPhase::Hir);
            return Err(VmRustFnError::thrown_fresh(alloc_compilation_error(
                vm,
                &[diagnostic],
            )));
        }
        let members = types
            .iter()
            .map(|value| reflected_type_value(vm, *value).ty)
            .collect();
        Ok(alloc_runtime_composite(
            vm,
            baml_type::type_kind::TypeKind::Union,
            bex_vm_types::RealizedTy::Union(members),
        ))
    }

    fn member_types(vm: &mut BexVm, r#type: &Value) -> Result<Vec<Value>, VmRustFnError> {
        let ty = reflected_ty(vm, *r#type, baml_type::type_kind::TypeKind::Union)?;
        let bex_vm_types::RealizedTy::Union(members) = ty else {
            unreachable!("a Union-classified type is RealizedTy::Union")
        };
        Ok(members
            .into_iter()
            .map(|ty| Value::object(vm.alloc_type(bex_vm_types::types::TypeValue::new(ty))))
            .collect())
    }
}

fn reflected_ty(
    vm: &BexVm,
    view: Value,
    expected: baml_type::type_kind::TypeKind,
) -> Result<bex_vm_types::RealizedTy, VmRustFnError> {
    let ty_value = view_type_value(vm, view, expected)?;
    Ok(super::type_class::type_value_ty(vm, ty_value)
        .unwrap_or_else(|| unreachable!("view_type_value returns an Object::Type")))
}

/// Realize an interface field declaration against the exact interface
/// instantiation captured by a witness. Interface metadata deliberately keeps
/// generic parameters and `Self.Assoc` projections symbolic; construction is the
/// point where C-10 requires those positions to become invariant concrete types.
fn realize_witness_field_type(
    ty: &bex_vm_types::RuntimeTy,
    interface: &InterfaceDef,
    witnessed: &bex_vm_types::RealizedTy,
) -> Result<bex_vm_types::RealizedTy, String> {
    let bex_vm_types::RealizedTy::Interface(head, args, assoc) = witnessed else {
        unreachable!("implementation() only captures interface types")
    };
    if head.tag() != interface.type_tag {
        return Err("was captured for a different interface".into());
    }
    let substituted = substitute_witness_field_type(ty, interface, args, assoc)?;
    bex_vm_types::RealizedTy::try_from(substituted)
        .map_err(|_| "depends on an unsupported open type".into())
}

fn substitute_witness_field_type(
    ty: &bex_vm_types::RuntimeTy,
    interface: &InterfaceDef,
    args: &[bex_vm_types::RealizedTy],
    assoc: &[(baml_type::Name, bex_vm_types::RealizedTy)],
) -> Result<bex_vm_types::RuntimeTy, String> {
    use bex_vm_types::RuntimeTy;

    match ty {
        RuntimeTy::TypeVar(param) => {
            let Some((index, _)) = interface
                .args
                .iter()
                .enumerate()
                .find(|(_, (name, _))| name.as_str() == param.as_str())
            else {
                return Err(format!("references unbound type parameter `{param}`"));
            };
            args.get(index)
                .cloned()
                .map(RuntimeTy::from)
                .ok_or_else(|| format!("is missing interface type argument `{param}`"))
        }
        RuntimeTy::AssociatedTypeProjection {
            base,
            interface: projection_interface,
            member,
            ..
        } if matches!(&**base, RuntimeTy::TypeVar(param) if param.as_str() == "Self")
            && projection_interface.name.tag() == interface.type_tag =>
        {
            assoc
                .iter()
                .find(|(name, _)| name == member)
                .map(|(_, ty)| RuntimeTy::from(ty.clone()))
                .ok_or_else(|| format!("is missing associated binding `{member}`"))
        }
        RuntimeTy::List(inner) => Ok(RuntimeTy::List(Box::new(substitute_witness_field_type(
            inner, interface, args, assoc,
        )?))),
        RuntimeTy::Map { key, value } => Ok(RuntimeTy::Map {
            key: Box::new(substitute_witness_field_type(key, interface, args, assoc)?),
            value: Box::new(substitute_witness_field_type(
                value, interface, args, assoc,
            )?),
        }),
        RuntimeTy::Union(members) => Ok(RuntimeTy::Union(
            members
                .iter()
                .map(|member| substitute_witness_field_type(member, interface, args, assoc))
                .collect::<Result<Box<[_]>, _>>()?,
        )),
        RuntimeTy::Tuple(elements) => Ok(RuntimeTy::Tuple(
            elements
                .iter()
                .map(|element| substitute_witness_field_type(element, interface, args, assoc))
                .collect::<Result<Box<[_]>, _>>()?,
        )),
        RuntimeTy::Class(name, type_args) => Ok(RuntimeTy::Class(
            *name,
            type_args
                .iter()
                .map(|arg| substitute_witness_field_type(arg, interface, args, assoc))
                .collect::<Result<Box<[_]>, _>>()?,
        )),
        RuntimeTy::Interface(name, type_args, bindings) => Ok(RuntimeTy::Interface(
            *name,
            type_args
                .iter()
                .map(|arg| substitute_witness_field_type(arg, interface, args, assoc))
                .collect::<Result<Box<[_]>, _>>()?,
            bindings
                .iter()
                .map(|(name, ty)| {
                    Ok((
                        name.clone(),
                        substitute_witness_field_type(ty, interface, args, assoc)?,
                    ))
                })
                .collect::<Result<Box<[_]>, String>>()?,
        )),
        RuntimeTy::Function {
            params,
            ret,
            throws,
        } => Ok(RuntimeTy::Function {
            params: params
                .iter()
                .map(|param| {
                    Ok(baml_type::RuntimeFunctionParamTy {
                        name: param.name.clone(),
                        ty: substitute_witness_field_type(&param.ty, interface, args, assoc)?,
                        mode: param.mode,
                    })
                })
                .collect::<Result<Box<[_]>, String>>()?,
            ret: Box::new(substitute_witness_field_type(ret, interface, args, assoc)?),
            throws: Box::new(substitute_witness_field_type(
                throws, interface, args, assoc,
            )?),
        }),
        RuntimeTy::Future(value, error) => Ok(RuntimeTy::Future(
            Box::new(substitute_witness_field_type(
                value, interface, args, assoc,
            )?),
            Box::new(substitute_witness_field_type(
                error, interface, args, assoc,
            )?),
        )),
        RuntimeTy::AssociatedTypeProjection {
            base,
            interface: projection_interface,
            member,
        } => Ok(RuntimeTy::AssociatedTypeProjection {
            base: Box::new(substitute_witness_field_type(base, interface, args, assoc)?),
            interface: Box::new(bex_vm_types::RuntimeInterface::new(
                projection_interface.name,
                projection_interface
                    .generics
                    .iter()
                    .map(|ty| substitute_witness_field_type(ty, interface, args, assoc))
                    .collect::<Result<Box<[_]>, _>>()?,
                projection_interface
                    .associated_types
                    .iter()
                    .map(|(name, ty)| {
                        Ok((
                            name.clone(),
                            substitute_witness_field_type(ty, interface, args, assoc)?,
                        ))
                    })
                    .collect::<Result<Box<[_]>, String>>()?,
            )),
            member: member.clone(),
        }),
        // If the full subtree contains no symbolic positions, preserve it
        // exactly (including attributes) without rebuilding every realized leaf.
        other => bex_vm_types::RealizedTy::try_from(other.clone())
            .map(RuntimeTy::from)
            .map_err(|_| "depends on an unsupported open type".into()),
    }
}

pub(super) fn reflected_type_value(vm: &BexVm, value: Value) -> TypeValue {
    let ptr = value
        .as_object_ptr()
        .unwrap_or_else(|| unreachable!("type argument must be Object::Type"));
    let Object::Type(type_value) = vm.get_object(ptr) else {
        unreachable!("type argument must be Object::Type")
    };
    (**type_value).clone()
}

/// Allocate a runtime composite type and wrap it in `kind`'s view: the
/// composite constructors (`Literal.new`, `Map.new`, `Union.new`) declare the
/// kind views as their return types.
fn alloc_runtime_composite(
    vm: &mut BexVm,
    kind: baml_type::type_kind::TypeKind,
    ty: bex_vm_types::RealizedTy,
) -> Value {
    let ty_value = Value::object(vm.tlab.alloc_type(TypeValue::new(ty)));
    alloc_kind_view(vm, kind, ty_value)
}

pub(super) struct ReflectedTypeRow {
    pub(super) type_value: TypeValue,
    pub(super) docstring: Option<String>,
}

pub(super) fn reflected_type_row(vm: &BexVm, value: Value) -> Result<ReflectedTypeRow, String> {
    const EXPECTED: &str = "class fields must be type values";
    let Some(ptr) = value.as_object_ptr() else {
        return Err(EXPECTED.into());
    };
    let Object::Type(type_value) = vm.get_object(ptr) else {
        return Err(EXPECTED.into());
    };
    Ok(ReflectedTypeRow {
        type_value: (**type_value).clone(),
        docstring: None,
    })
}

/// Allocate an instance of `kind`'s view class wrapping `type_value` (an
/// `Object::Type`) in its `_ty` field.
pub(crate) fn alloc_kind_view(
    vm: &mut BexVm,
    kind: baml_type::type_kind::TypeKind,
    type_value: Value,
) -> Value {
    debug_assert!(matches!(
        type_value.as_object_ptr().map(|ptr| vm.get_object(ptr)),
        Some(Object::Type(_))
    ));
    let class = vm.lang_head(kind.class()).unwrap_or_else(|| {
        unreachable!(
            "reflection kind class `{}` is declared by the stdlib",
            kind.class()
        )
    });
    Value::object(vm.alloc_instance(class.ptr(), vec![type_value]))
}

/// Classify a VM realized type into its reflection kind, consulting the VM's
/// class/interface declarations to distinguish `Class` vs `GenericClass` and
/// `Interface` vs `GenericInterface`.
pub(crate) fn classify_vm_type(
    vm: &BexVm,
    ty: &bex_vm_types::RealizedTy,
) -> baml_type::type_kind::TypeKind {
    baml_type::type_kind::classify_type_with(
        ty,
        |head| match vm.get_object(head.ptr()) {
            Object::Class(class) => class.generic_param_count,
            _ => 0,
        },
        |head| match vm.get_object(head.ptr()) {
            Object::Interface(interface) => {
                (interface.args.len(), usize::from(interface.assoc_count))
            }
            _ => (0, 0),
        },
    )
}

/// Enforce a view's kind invariant on its `_ty` value: `_ty` is private by
/// invariant, so a held type that does not classify as `expected` means user
/// code overwrote the field — a BAML panic, never an answer computed from a
/// state the API rules out. Returns `ty_value` (an `Object::Type`) on success.
pub(crate) fn check_kind_invariant(
    vm: &BexVm,
    ty_value: Value,
    expected: baml_type::type_kind::TypeKind,
) -> Result<Value, VmRustFnError> {
    let invariant_panic = |actual: &str| {
        VmRustFnError::Panic(bex_vm_types::errors::VmPanic::UserPanic {
            message: format!(
                "{} `_ty` holds a {actual} type; the field is private to \
                 reflection and must keep its view's kind",
                expected.class(),
            ),
        })
    };
    let Some(ty_ptr) = ty_value.as_object_ptr() else {
        return Err(invariant_panic("non-`reflect.Type`"));
    };
    let Object::Type(type_value) = vm.get_object(ty_ptr) else {
        return Err(invariant_panic("non-`reflect.Type`"));
    };
    let actual = classify_vm_type(vm, &type_value.ty);
    if actual != expected {
        return Err(invariant_panic(&format!("{}-kind", actual.name())));
    }
    Ok(ty_value)
}

/// The `Object::Type` value a kind-view instance wraps (`_ty`, its sole
/// declared field), after enforcing the kind invariant.
pub(crate) fn view_type_value(
    vm: &BexVm,
    view: Value,
    expected: baml_type::type_kind::TypeKind,
) -> Result<Value, VmRustFnError> {
    // The receiver shape is guaranteed by static dispatch on the view class.
    let ptr = view
        .as_object_ptr()
        .unwrap_or_else(|| unreachable!("kind-view receiver must be an instance"));
    let Some(instance) = vm.get_instance(ptr) else {
        unreachable!("kind-view receiver must be an Object::Instance")
    };
    check_kind_invariant(vm, instance.load_value(0), expected)
}

fn reflected_class_ref(vm: &BexVm, view: Value) -> Result<&bex_vm_types::Class, VmRustFnError> {
    reflected_class_ref_for(vm, view, baml_type::type_kind::TypeKind::Class)
}

fn reflected_class_ref_for(
    vm: &BexVm,
    view: Value,
    expected: baml_type::type_kind::TypeKind,
) -> Result<&bex_vm_types::Class, VmRustFnError> {
    let ty_value = view_type_value(vm, view, expected)?;
    let ptr = ty_value
        .as_object_ptr()
        .unwrap_or_else(|| unreachable!("view_type_value returns an Object::Type"));
    let Object::Type(type_value) = vm.get_object(ptr) else {
        unreachable!("view_type_value returns an Object::Type")
    };
    let bex_vm_types::RealizedTy::Class(head, _) = &type_value.ty else {
        unreachable!("a Class/GenericClass-classified type is RealizedTy::Class")
    };
    debug_assert!(head.is_resolved());
    let Object::Class(class) = vm.get_object(head.ptr()) else {
        unreachable!("a class type's head points at Object::Class")
    };
    Ok(class)
}

fn reflected_enum_ref(vm: &BexVm, view: Value) -> Result<&bex_vm_types::Enum, VmRustFnError> {
    let ty_value = view_type_value(vm, view, baml_type::type_kind::TypeKind::Enum)?;
    let ptr = ty_value
        .as_object_ptr()
        .unwrap_or_else(|| unreachable!("view_type_value returns an Object::Type"));
    let Object::Type(type_value) = vm.get_object(ptr) else {
        unreachable!("view_type_value returns an Object::Type")
    };
    let bex_vm_types::RealizedTy::Enum(head) = &type_value.ty else {
        unreachable!("an Enum-classified type is RealizedTy::Enum")
    };
    debug_assert!(head.is_resolved());
    let Object::Enum(enm) = vm.get_object(head.ptr()) else {
        unreachable!("an enum type's head points at Object::Enum")
    };
    Ok(enm)
}

fn reflected_class(
    vm: &BexVm,
    view: Value,
) -> Result<(bex_vm_types::Class, Box<[bex_vm_types::RealizedTy]>), VmRustFnError> {
    let ty_value = view_type_value(vm, view, baml_type::type_kind::TypeKind::Class)?;
    let ptr = ty_value
        .as_object_ptr()
        .unwrap_or_else(|| unreachable!("view_type_value returns an Object::Type"));
    let Object::Type(type_value) = vm.get_object(ptr) else {
        unreachable!("view_type_value returns an Object::Type")
    };
    let bex_vm_types::RealizedTy::Class(head, args) = &type_value.ty else {
        unreachable!("a Class-classified type is RealizedTy::Class")
    };
    debug_assert!(head.is_resolved());
    let Object::Class(class) = vm.get_object(head.ptr()) else {
        unreachable!("a class type's head points at Object::Class")
    };
    Ok(((**class).clone(), args.clone()))
}

fn reflected_enum(vm: &BexVm, view: Value) -> Result<bex_vm_types::Enum, VmRustFnError> {
    let ty_value = view_type_value(vm, view, baml_type::type_kind::TypeKind::Enum)?;
    let ptr = ty_value
        .as_object_ptr()
        .unwrap_or_else(|| unreachable!("view_type_value returns an Object::Type"));
    let Object::Type(type_value) = vm.get_object(ptr) else {
        unreachable!("view_type_value returns an Object::Type")
    };
    let bex_vm_types::RealizedTy::Enum(head) = &type_value.ty else {
        unreachable!("an Enum-classified type is RealizedTy::Enum")
    };
    debug_assert!(head.is_resolved());
    let Object::Enum(enm) = vm.get_object(head.ptr()) else {
        unreachable!("an enum type's head points at Object::Enum")
    };
    Ok((**enm).clone())
}

fn opt_string(vm: &mut BexVm, value: Option<&str>) -> Value {
    value.map_or(Value::NULL, |s| Value::object(vm.alloc_string(s)))
}

pub(super) fn is_baml_identifier(value: &str) -> bool {
    runtime_type::is_baml_identifier(value)
}

pub(crate) fn compiler_diagnostic(id: DiagnosticId, message: String) -> Diagnostic {
    Diagnostic::error(id, message).with_phase(DiagnosticPhase::Hir)
}

pub(crate) fn alloc_compilation_error(vm: &mut BexVm, diagnostics: &[Diagnostic]) -> Value {
    alloc_compilation_error_with_span(vm, diagnostics, None)
}

fn alloc_compilation_error_with_span(
    vm: &mut BexVm,
    diagnostics: &[Diagnostic],
    span: Option<&(String, u32, u32)>,
) -> Value {
    let message = diagnostics
        .first()
        .map_or("runtime schema validation failed", |diagnostic| {
            diagnostic.message.as_str()
        });
    let values = diagnostics
        .iter()
        .map(|diagnostic| {
            let source_span = span.map(|(file, start, end)| bex_vm_types::RuntimeSourceSpan {
                file: file.clone(),
                start: usize::try_from(*start).expect("source offsets fit usize"),
                end: usize::try_from(*end).expect("source offsets fit usize"),
            });
            let highlights = diagnostic
                .message_highlights
                .iter()
                .map(|highlight| bex_vm_types::RuntimeDiagnosticHighlight {
                    start: highlight.start,
                    end: highlight.end,
                    kind: match highlight.kind {
                        DiagnosticMessageKind::Identifier(DiagnosticIdentifierKind::Type) => {
                            bex_vm_types::RuntimeDiagnosticHighlightKind::IdentifierType
                        }
                        DiagnosticMessageKind::Identifier(DiagnosticIdentifierKind::Function) => {
                            bex_vm_types::RuntimeDiagnosticHighlightKind::IdentifierFunction
                        }
                        DiagnosticMessageKind::Identifier(DiagnosticIdentifierKind::Field) => {
                            bex_vm_types::RuntimeDiagnosticHighlightKind::IdentifierField
                        }
                        DiagnosticMessageKind::Identifier(DiagnosticIdentifierKind::Variable) => {
                            bex_vm_types::RuntimeDiagnosticHighlightKind::IdentifierVariable
                        }
                        DiagnosticMessageKind::Identifier(
                            DiagnosticIdentifierKind::EnumVariant,
                        ) => bex_vm_types::RuntimeDiagnosticHighlightKind::IdentifierEnumVariant,
                        DiagnosticMessageKind::Identifier(DiagnosticIdentifierKind::Attribute) => {
                            bex_vm_types::RuntimeDiagnosticHighlightKind::IdentifierAttribute
                        }
                        DiagnosticMessageKind::TypeExpression => {
                            bex_vm_types::RuntimeDiagnosticHighlightKind::TypeExpression
                        }
                        DiagnosticMessageKind::Code => {
                            bex_vm_types::RuntimeDiagnosticHighlightKind::Code
                        }
                    },
                })
                .collect();
            let runtime = bex_vm_types::RuntimeCompileDiagnostic {
                code: diagnostic.code().to_string(),
                message: diagnostic.message_with_primary_label().into_owned(),
                severity: match diagnostic.severity {
                    Severity::Error => bex_vm_types::RuntimeDiagnosticSeverity::Error,
                    Severity::Warning => bex_vm_types::RuntimeDiagnosticSeverity::Warning,
                    Severity::Info => bex_vm_types::RuntimeDiagnosticSeverity::Info,
                },
                span: source_span,
                details: Some(Box::new(bex_vm_types::RuntimeDiagnosticDetails {
                    headline: diagnostic.message.clone(),
                    primary_label: diagnostic
                        .annotations
                        .iter()
                        .find(|annotation| annotation.is_primary)
                        .and_then(|annotation| annotation.message.clone()),
                    phase: match diagnostic.phase {
                        DiagnosticPhase::Parse => bex_vm_types::RuntimeDiagnosticPhase::Parse,
                        DiagnosticPhase::Hir => bex_vm_types::RuntimeDiagnosticPhase::Hir,
                        DiagnosticPhase::Validation => {
                            bex_vm_types::RuntimeDiagnosticPhase::Validation
                        }
                        DiagnosticPhase::Type => bex_vm_types::RuntimeDiagnosticPhase::Type,
                    },
                    message_highlights: highlights,
                    annotations: Vec::new(),
                    related_info: Vec::new(),
                })),
            };
            super::reflect::diagnostic_value(vm, &runtime)
        })
        .collect();
    let diagnostic_ty = bex_vm_types::RealizedTy::Class(
        vm.lang_head(crate::lang_items::REFLECT_DIAGNOSTIC)
            .unwrap_or_else(|| unreachable!("`reflect.Diagnostic` is declared by the stdlib")),
        Box::new([]),
    );
    let diagnostics = Value::object(vm.alloc_array(diagnostic_ty, values));
    let message = Value::object(vm.alloc_string(message));
    let class = vm.lang_object(crate::lang_items::REFLECT_ERRORS_COMPILATION_ERROR);
    Value::object(vm.alloc_instance(class, vec![message, diagnostics]))
}

fn enum_row(vm: &BexVm, value: Value) -> Result<EnumVariant, String> {
    let Some(ptr) = value.as_object_ptr() else {
        return Err("reflect.Enum.new values must be strings or reflect.enum.Value rows".into());
    };
    match vm.get_object(ptr) {
        Object::String(name) => Ok(EnumVariant {
            name: name.to_string(),
            description: None,
            alias: None,
            docstring: None,
            other: IndexMap::new(),
            skip: false,
            json_rename: None,
            tags: Vec::new(),
        }),
        Object::Instance => {
            let instance = vm.get_instance(ptr).expect("an instance pointer");
            let class = instance.class_object();
            if !vm
                .stdlib_heads()
                .is_class(StdlibClass::EnumValue, class.type_tag)
            {
                return Err(
                    "reflect.Enum.new values must be strings or reflect.enum.Value rows".into(),
                );
            }
            let name = vm
                .as_string(&instance.load_value(0))
                .map_err(|_| "reflect.enum.Value.name must be a string")?
                .to_string();
            // If this row came from `Enum.values()`, preserve the source variant's
            // metadata, skip flag, and compiled tags.
            let owner_ty = instance.load_value(1);
            let index = instance.load_value(2).as_int();
            if let (Some(idx), Some(ty_ptr)) = (
                index.and_then(|i| usize::try_from(i).ok()),
                owner_ty.as_object_ptr(),
            ) && let Object::Type(tv) = vm.get_object(ty_ptr)
                && let bex_vm_types::RealizedTy::Enum(head) = &tv.ty
                && let Object::Enum(enm) = vm.get_object(head.ptr())
                && let Some(source) = enm.variants.get(idx)
            {
                return Ok(EnumVariant {
                    name,
                    description: source.description.clone(),
                    alias: source.alias.clone(),
                    docstring: source.docstring.clone(),
                    other: source.other.clone(),
                    skip: source.skip,
                    json_rename: source.json_rename.clone(),
                    tags: source.tags.clone(),
                });
            }
            Ok(EnumVariant {
                name,
                alias: None,
                description: None,
                docstring: None,
                other: IndexMap::new(),
                skip: false,
                json_rename: None,
                tags: Vec::new(),
            })
        }
        _ => Err("reflect.Enum.new values must be strings or reflect.enum.Value rows".into()),
    }
}

fn invalid_enum_value(vm: &mut BexVm, value: Value) -> VmRustFnError {
    let message = format!(
        "reflect.Enum.get_value expects an enum value, got {}",
        vm.type_of(&value)
    );
    invalid_argument(vm, message)
}

/// Whether `value` fits the field type `expected` in
/// `reflect.Class.instantiate`: the membership test `call_any` uses, but
/// failing CLOSED where `call_any` fails open. A value with no BAML type, such
/// as an opaque native handle, fits only a field that accepts anything
/// (`unknown`). The instance outlives the call, so a handle let into a
/// `string` field would fail later, at a use no `catch` can see.
fn field_value_fits(vm: &BexVm, value: Value, expected: &bex_vm_types::RealizedTy) -> bool {
    let expected = expected.as_ty();
    crate::type_match::value_is_member(vm, value, expected).unwrap_or_else(|| {
        baml_type::normalize::TypeContext::is_subtype(vm, &bex_vm_types::Ty::Unknown, expected)
    })
}

fn container_hint(
    vm: &BexVm,
    got: &bex_vm_types::RealizedTy,
    expected: &bex_vm_types::RealizedTy,
) -> String {
    let (kind, rule) = match got {
        bex_vm_types::RealizedTy::List(_) => (
            ContainerKind::List,
            "a list keeps the element type it was built with",
        ),
        bex_vm_types::RealizedTy::Map { .. } => (
            ContainerKind::Map,
            "a map keeps the key and value types it was built with",
        ),
        bex_vm_types::RealizedTy::Tuple(slots) => (
            ContainerKind::Tuple(slots.len()),
            "a tuple keeps the slot types it was built with",
        ),
        _ => return String::new(),
    };
    let mut wanted = Vec::new();
    same_kind_containers(vm, expected.as_ty(), kind, &mut Vec::new(), &mut wanted);
    if wanted.is_empty() {
        return String::new();
    }
    let wanted = wanted
        .iter()
        .map(|ty| format!("`{ty}`"))
        .collect::<Vec<_>>()
        .join(" or ");
    format!(": {rule}; build it as {wanted} first")
}

#[derive(Clone, Copy)]
enum ContainerKind {
    List,
    Map,
    Tuple(usize),
}

/// type aliases not in `within`.
fn same_kind_containers(
    vm: &BexVm,
    ty: &bex_vm_types::Ty,
    kind: ContainerKind,
    within: &mut Vec<bex_vm_types::TypeHead>,
    out: &mut Vec<bex_vm_types::Ty>,
) {
    match (ty, kind) {
        (bex_vm_types::Ty::List(_), ContainerKind::List)
        | (bex_vm_types::Ty::Map { .. }, ContainerKind::Map) => out.push(ty.clone()),
        (bex_vm_types::Ty::Tuple(slots), ContainerKind::Tuple(arity)) if slots.len() == arity => {
            out.push(ty.clone());
        }
        (bex_vm_types::Ty::Union(members), _) => {
            for member in members {
                same_kind_containers(vm, member, kind, within, out);
            }
        }
        (bex_vm_types::Ty::TypeAlias(head), _) if !within.contains(head) => {
            within.push(*head);
            if let Some(definition) = baml_type::normalize::TypeContext::alias_def(vm, head) {
                same_kind_containers(vm, &definition, kind, within, out);
            }
        }
        _ => {}
    }
}

/// Throw `reflect.errors.InvalidArgument { message }`: how a reflection
/// native reports an argument or receiver it cannot accept. `reflect` does
/// not depend on `baml`, so its natives never throw a `baml.errors` value.
pub(super) fn invalid_argument(
    vm: &mut BexVm,
    message: impl Into<bex_str::BexStr>,
) -> VmRustFnError {
    let message = Value::object(vm.alloc_string(message));
    VmRustFnError::thrown_fresh(copy::errors::InvalidArgument { message }.to_value(vm))
}

/// A reflected class's fields in declaration order, each paired with its type
/// realized against the view's type arguments.
pub(super) fn reflected_class_fields(
    vm: &BexVm,
    view: Value,
) -> Result<Vec<(ClassField, TypeValue)>, VmRustFnError> {
    let (class, args) = reflected_class(vm, view)?;
    let fields = match class.body {
        bex_vm_types::ClassBody::Fields(fields) => fields,
        bex_vm_types::ClassBody::RustType(_) => Vec::new(),
    };
    Ok(fields
        .into_iter()
        .map(|field| {
            let type_value = if let Some(type_value) = &field.runtime_type {
                type_value.clone()
            } else {
                let ty = field
                    .field_template
                    .substitute(&args, vm)
                    .unwrap_or_else(|err| {
                        unreachable!("emitted class field template must realize: {err}")
                    });
                TypeValue::new(ty)
            };
            (field, type_value)
        })
        .collect())
}

impl BamlClassArray for PackageReflectImpl {
    impl_as_type!(Array);

    fn element_type(vm: &mut BexVm, r#type: &Value) -> Result<Value, VmRustFnError> {
        let ty = reflected_ty(vm, *r#type, baml_type::type_kind::TypeKind::Array)?;
        let bex_vm_types::RealizedTy::List(element) = ty else {
            unreachable!("an Array-classified type is RealizedTy::List")
        };
        Ok(Value::object(
            vm.alloc_type(bex_vm_types::types::TypeValue::new(*element)),
        ))
    }
}

impl BamlClassTuple for PackageReflectImpl {
    impl_as_type!(Tuple);

    fn _new(vm: &mut BexVm, element_types: &[Value]) -> Result<Value, VmRustFnError> {
        let elements = element_types
            .iter()
            .map(|value| reflected_type_value(vm, *value).ty)
            .collect();
        Ok(alloc_runtime_composite(
            vm,
            baml_type::type_kind::TypeKind::Tuple,
            bex_vm_types::RealizedTy::Tuple(elements),
        ))
    }

    fn instantiate(vm: &mut BexVm, values: &[Value]) -> Result<Value, VmRustFnError> {
        let Some(tuple_ty) = vm.current_call_type_args().first().cloned() else {
            return Err(VmRustFnError::InternalError(
                bex_vm_types::errors::VmInternalError::MissingNativeFunction {
                    name: "reflect.Tuple.instantiate: missing type argument".to_string(),
                },
            ));
        };
        let bex_vm_types::RealizedTy::Tuple(element_tys) = &tuple_ty else {
            return Err(invalid_argument(
                vm,
                format!("reflect.Tuple.instantiate expects a tuple type, got `{tuple_ty}`"),
            ));
        };
        if element_tys.len() != values.len() {
            return Err(invalid_argument(
                vm,
                format!(
                    "reflect.Tuple.instantiate: `{tuple_ty}` has {} slots, got {} values",
                    element_tys.len(),
                    values.len()
                ),
            ));
        }
        for (index, (value, ty)) in values.iter().zip(element_tys.iter()).enumerate() {
            if field_value_fits(vm, *value, ty) {
                continue;
            }
            let got = match vm.value_concrete_ty(*value) {
                Some(got) => {
                    let got = bex_vm_types::RealizedTy::from(got);
                    let hint = container_hint(vm, &got, ty);
                    format!("`{got}`{hint}")
                }
                None => "a value with no BAML type".to_string(),
            };
            return Err(invalid_argument(
                vm,
                format!(
                    "reflect.Tuple.instantiate: slot {index} of `{tuple_ty}` expects `{ty}`, got {got}"
                ),
            ));
        }
        let tuple = bex_vm_types::Tuple::new(element_tys.clone(), values.to_vec())
            .unwrap_or_else(|err| unreachable!("arity checked above: {err}"));
        Ok(Value::object(vm.tlab.alloc_tuple(tuple)))
    }

    fn get_element(vm: &mut BexVm, value: &Value, index: i64) -> Result<Value, VmRustFnError> {
        let result = value
            .as_object_ptr()
            .and_then(|ptr| match vm.get_object(ptr) {
                bex_vm_types::Object::Tuple(tuple) => Some((
                    usize::try_from(index)
                        .ok()
                        .and_then(|slot| tuple.try_load_slot(slot)),
                    tuple.len(),
                )),
                _ => None,
            });
        match result {
            Some((Some(value), _)) => Ok(value),
            Some((None, arity)) => Err(invalid_argument(
                vm,
                format!(
                    "reflect.Tuple.get_element: slot {index} is out of range for a tuple of {arity} slots"
                ),
            )),
            None => Err(invalid_argument(
                vm,
                "reflect.Tuple.get_element expects a tuple value".to_string(),
            )),
        }
    }

    fn element_types(vm: &mut BexVm, r#type: &Value) -> Result<Vec<Value>, VmRustFnError> {
        let ty = reflected_ty(vm, *r#type, baml_type::type_kind::TypeKind::Tuple)?;
        let bex_vm_types::RealizedTy::Tuple(elements) = ty else {
            unreachable!("a Tuple-classified type is RealizedTy::Tuple")
        };
        Ok(elements
            .into_iter()
            .map(|ty| Value::object(vm.alloc_type(bex_vm_types::types::TypeValue::new(ty))))
            .collect())
    }
}

impl BamlClassFunction for PackageReflectImpl {
    impl_as_type!(Function);

    fn params(vm: &mut BexVm, r#type: &Value) -> Result<Vec<Value>, VmRustFnError> {
        let ty = reflected_ty(vm, *r#type, baml_type::type_kind::TypeKind::Function)?;
        let bex_vm_types::RealizedTy::Function { params, .. } = ty else {
            unreachable!("a Function-classified type is RealizedTy::Function")
        };
        Ok(params
            .into_iter()
            .map(|param| {
                let name = opt_string(vm, param.name.as_ref().map(baml_type::Name::as_str));
                let optional = param.is_optional();
                let r#type =
                    Value::object(vm.alloc_type(bex_vm_types::types::TypeValue::new(param.ty)));
                copy::function::Parameter {
                    name,
                    r#type,
                    optional,
                }
                .to_value(vm)
            })
            .collect())
    }

    fn return_type(vm: &mut BexVm, r#type: &Value) -> Result<Value, VmRustFnError> {
        let ty = reflected_ty(vm, *r#type, baml_type::type_kind::TypeKind::Function)?;
        let bex_vm_types::RealizedTy::Function { ret, .. } = ty else {
            unreachable!("a Function-classified type is RealizedTy::Function")
        };
        Ok(Value::object(
            vm.alloc_type(bex_vm_types::types::TypeValue::new(*ret)),
        ))
    }

    fn throws_type(vm: &mut BexVm, r#type: &Value) -> Result<Value, VmRustFnError> {
        let ty = reflected_ty(vm, *r#type, baml_type::type_kind::TypeKind::Function)?;
        let bex_vm_types::RealizedTy::Function { throws, .. } = ty else {
            unreachable!("a Function-classified type is RealizedTy::Function")
        };
        Ok(Value::object(
            vm.alloc_type(bex_vm_types::types::TypeValue::new(*throws)),
        ))
    }
}

impl BamlClassPrimitive for PackageReflectImpl {
    impl_as_type!(Primitive);

    fn kind(vm: &mut BexVm, r#type: &Value) -> Result<Value, VmRustFnError> {
        let ty = reflected_ty(vm, *r#type, baml_type::type_kind::TypeKind::Primitive)?;
        let variant_name = match ty {
            bex_vm_types::RealizedTy::Int => "Int",
            bex_vm_types::RealizedTy::Bigint => "Bigint",
            bex_vm_types::RealizedTy::Float => "Float",
            bex_vm_types::RealizedTy::String => "String",
            bex_vm_types::RealizedTy::Bool => "Bool",
            bex_vm_types::RealizedTy::Null => "Null",
            bex_vm_types::RealizedTy::Never => "Never",
            bex_vm_types::RealizedTy::Unknown => "Unknown",
            bex_vm_types::RealizedTy::Uint8Array => "Uint8Array",
            bex_vm_types::RealizedTy::Type => "Type",
            bex_vm_types::RealizedTy::Future(..) => "Future",
            bex_vm_types::RealizedTy::Resource => "Resource",
            bex_vm_types::RealizedTy::PromptAst => "PromptAst",
            _ => unreachable!("a Primitive-classified type is a primitive RealizedTy"),
        };
        let enm = vm.lang_object(crate::lang_items::REFLECT_PRIMITIVE_KIND);
        let Object::Enum(def) = vm.get_object(enm) else {
            unreachable!("reflect.primitive.Kind must be an enum")
        };
        let index = def
            .variants
            .iter()
            .position(|v| v.name.as_str() == variant_name)
            .unwrap_or_else(|| panic!("reflect.primitive.Kind.{variant_name} missing"));
        Ok(Value::object(vm.alloc_variant(enm, index)))
    }
}

impl BamlClassTypeAlias for PackageReflectImpl {
    impl_as_type!(TypeAlias);

    fn target(vm: &mut BexVm, r#type: &Value) -> Result<Value, VmRustFnError> {
        let ty = reflected_ty(vm, *r#type, baml_type::type_kind::TypeKind::TypeAlias)?;
        let bex_vm_types::RealizedTy::TypeAlias(head) = ty else {
            unreachable!("a TypeAlias-classified type is RealizedTy::TypeAlias")
        };
        debug_assert!(head.is_resolved());
        let Object::TypeAlias(alias) = vm.get_object(head.ptr()) else {
            unreachable!("a type alias's head points at Object::TypeAlias")
        };
        let target = alias.definition.clone();
        Ok(Value::object(
            vm.alloc_type(bex_vm_types::types::TypeValue::new(target)),
        ))
    }

    fn same_declaration(
        vm: &mut BexVm,
        r#type: &Value,
        other: &Value,
    ) -> Result<bool, VmRustFnError> {
        let self_ty = reflected_ty(vm, *r#type, baml_type::type_kind::TypeKind::TypeAlias)?;
        let other_ty = reflected_ty(vm, *other, baml_type::type_kind::TypeKind::TypeAlias)?;
        let (
            bex_vm_types::RealizedTy::TypeAlias(head_a),
            bex_vm_types::RealizedTy::TypeAlias(head_b),
        ) = (self_ty, other_ty)
        else {
            unreachable!("a TypeAlias-classified type is RealizedTy::TypeAlias")
        };
        Ok(head_a == head_b)
    }
}

#[cfg(test)]
mod registration_tests {
    use std::sync::{Arc, atomic::AtomicBool};

    use bex_vm_types::{RealizedTy, RootHaverExt, TypeHead};

    use super::*;

    /// BAML observes that a witnessed class keeps working after
    /// `baml.sys.collect_garbage()`; only Rust can observe *how* — the rule
    /// is reachable from the class alone, with no root of its own. The blanket
    /// is real compiler output, not a mock rule.
    fn vm() -> BexVm {
        BexVm::from_program(
            baml_test_support::compile_source(
                r#"
interface Gate {}
interface Pick {}
implements<T extends Gate> Pick for T {}
class Fresh {}
"#,
            ),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap()
    }

    fn head(vm: &BexVm, name: &str) -> TypeHead {
        vm.declaration_head(&baml_type::TypeName::from_dotted_path(&format!(
            "user.{name}"
        )))
        .unwrap()
    }

    #[test]
    fn literal_value_supports_internal_float_literals() {
        let mut vm = vm();
        let literal = alloc_runtime_composite(
            &mut vm,
            baml_type::type_kind::TypeKind::Literal,
            RealizedTy::Literal(
                baml_type::Literal::Float("-1.25".into()),
                baml_type::Freshness::Regular,
            ),
        );
        let value = <PackageReflectImpl as BamlClassLiteral>::value(&mut vm, &literal)
            .expect("a literal view has a value");
        let value = value.as_float().expect("expected a float value");
        assert_eq!(value.to_bits(), (-1.25_f64).to_bits());
    }

    #[test]
    fn literal_value_rejects_a_view_with_the_wrong_kind() {
        let mut vm = vm();
        let forged = alloc_runtime_composite(
            &mut vm,
            baml_type::type_kind::TypeKind::Literal,
            RealizedTy::Int,
        );
        let error = <PackageReflectImpl as BamlClassLiteral>::value(&mut vm, &forged)
            .expect_err("the literal view must retain its kind invariant");
        assert!(matches!(error, VmRustFnError::Panic(_)));
    }

    /// A fresh anonymous class, as `reflect.Class.new` allocates one.
    fn fresh_class(vm: &mut BexVm) -> TypeHead {
        let Object::Class(class) = vm.get_object(head(vm, "Fresh").ptr()) else {
            unreachable!()
        };
        let mut class = (**class).clone();
        class.type_tag = baml_type::typetag::TypeTag::fresh_dynamic();
        // A minted class belongs to no package, so its name is its path alone.
        class.owner = bex_vm_types::types::Owner::anonymous();
        let tag = class.type_tag;
        TypeHead::new(vm.tlab.alloc(Object::Class(Box::new(class))), tag)
    }

    fn witness(vm: &BexVm, name: &str) -> ValidatedClassWitness {
        ValidatedClassWitness {
            interface_ptr: head(vm, name).ptr(),
            interface_args: Box::new([]),
            interface_assoc: Box::new([]),
            field_links: Vec::new(),
        }
    }

    fn class_ty(head: TypeHead) -> RealizedTy {
        RealizedTy::Class(head, Box::new([]))
    }

    #[test]
    #[expect(
        unsafe_code,
        reason = "standalone stop-the-world dynamic registration test"
    )]
    fn registered_rules_are_owned_by_the_class_without_extra_gc_roots() {
        let mut vm = vm();
        let class = fresh_class(&mut vm);
        let rules =
            prepare_class_witnesses(&vm, &class_ty(class), vec![witness(&vm, "Pick")]).unwrap();
        register_class_witnesses(&mut vm, class.ptr(), rules);
        let rule = vm.dynamic_dispatch.rules_for_class(class.ptr())[0];

        // Root only the class, as an instance would. A major collection moves
        // every survivor, so the rule appears in the forwarding map iff the
        // class kept it alive.
        let heap = Arc::clone(&vm.heap);
        let mut index = crate::package_load::DynDispatchRoot::new(Arc::clone(&vm.dynamic_dispatch));
        let (_, _, forwarding) = unsafe { heap.collect_garbage(&[class.ptr()]) };
        assert!(forwarding.get(rule).is_some(), "the class owns its rule");
        vm.forward_roots(&mut bex_vm_types::ForwardRoots::new(&forwarding, &*heap));
        index.forward_roots(&mut bex_vm_types::ForwardRoots::new(&forwarding, &*heap));
        assert_eq!(index.tables.rule_count(), 1);
        let moved = TypeHead::new(forwarding.get(class.ptr()).unwrap(), class.tag());
        assert!(
            crate::package_baml::resolve::ImplResolver::new(&vm).type_implements(
                &class_ty(moved),
                head(&vm, "Pick"),
                &[],
                &[]
            )
        );

        // Nothing reaches the class any more: the rule goes with it.
        drop(vm);
        let (_, _, forwarding) = unsafe { heap.collect_garbage(&[]) };
        index.forward_roots(&mut bex_vm_types::ForwardRoots::new(&forwarding, &*heap));
        assert_eq!(index.tables.rule_count(), 0);
    }
}
