//! Item builders shared by every emitter: the pooled object of a class, an
//! enum, an interface, or a recursive alias from its declaration; an
//! `implements` block's rule (MIR's `impl_rule`) at the lane's heads; and a
//! package's synthesized functions — a `let` initializer's helper, the
//! `$init` that runs them.
//!
//! None of them knows how the emitter lays a pool out. A builder answers with
//! the object; the caller pools it and resolves the identities a rule
//! carries through the package's local-or-import ordinals.

use std::collections::HashSet;

use baml_base::Name;
#[cfg(test)]
use baml_base::SourceRoot;
#[cfg(test)]
use baml_compiler2_hir::package::located_head;
use baml_compiler2_hir::{
    contributions::Definition,
    item_data::{
        ClassData, FieldData, class_data, enum_data, function_data, interface_data, type_alias_data,
    },
    loc::{ClassLoc, DeclRef, EnumLoc, FunctionLoc, LetLoc, TypeAliasLoc},
    package::owns_no_slot,
};
use baml_compiler2_hir_ty::{layout, lower::qualify_def};
use baml_compiler2_mir::{
    BcuLookup, BcuModule, FuncId, ImplRule, InlineCallee, MirFunctionKind, ResolvedFunc,
    RuntimeInterfaceBound, RuntimeLowering, tir2_to_template,
};
use baml_type::{DeclName, typetag::TypeTag};
#[cfg(test)]
use bex_vm_types::SpelledBound;
use bex_vm_types::{
    Class, ClassField, Enum, EnumVariant, Function, InterfaceBound, ObjectPool, TyTemplate,
    types::TypeAliasDef,
};

use crate::{
    ClassFieldSnapshot, LoweringError, MirCodegenContext, OptLevel, emit::compile_mir_function,
    refs::PackageRefs,
};

// ── Declarations → pooled objects ────────────────────────────────────────────

/// The class's runtime fields in slot order: its own declared fields, one
/// slot per name. Interface fields are typed views over class storage
/// (BEP-044) and never add slots. This is the order
/// [`layout::class_fields`] answers; [`build_class_object`] pins the two.
fn runtime_fields<'a>(class: &'a ClassData<'_>) -> Vec<(usize, &'a FieldData)> {
    let mut seen = HashSet::new();
    class
        .fields
        .iter()
        .enumerate()
        .filter(|(_, field)| seen.insert(field.name.as_str()))
        .collect()
}

/// One class's pooled `Object::Class` from its declaration: the runtime
/// field layout (typed both erased, for codegen, and as templates, for the
/// typed runtime walk) and under `type_tag` the declaration's own operand,
/// which the linker or grafter replaces with the tag it assigns. The inherent
/// method table — and with it the BEP-042 finalizer's position — is the
/// caller's to fill once the bodies are pooled.
pub(crate) fn build_class_object<'db>(
    db: &'db dyn baml_compiler2_mir::Db,
    class_loc: ClassLoc<'db>,
    cache: &RuntimeLowering<'_>,
    anchor: &mut PackageRefs<'_, '_>,
    type_tag: TypeTag,
) -> Class {
    let class = class_data(db, class_loc);
    let head = qualify_def(db, Definition::Class(class_loc), &class.name);
    // Class-level generic params, the binding context that resolves
    // `T`-references in field type expressions to `TyTemplate::TypeArgRef(N)`
    // (and to `TypeVar` rather than `Error` on the erased side). When empty,
    // `tir2_to_template` produces a `Concrete`-equivalent leaf for every leaf
    // and `field_template == Concrete(field_type)`.
    let class_generic_params = baml_compiler2_hir_ty::lower::class_generic_frame(db, class_loc);
    let runtime_fields = runtime_fields(class);
    // The slot order pooled here is the order MIR bakes field indices
    // against, read through `hir_ty::layout` — one declaration, one layout;
    // pinned where both are in hand.
    debug_assert!(
        runtime_fields
            .iter()
            .map(|(_, field)| field.name.as_str())
            .eq(layout::class_fields(db, DeclRef::Source(class_loc))
                .iter()
                .map(|(name, _)| name.as_str())),
        "emit's pooled field order for `{}` differs from the declaration's layout",
        cache.wire(&head)
    );
    // The checker's resolution of the fields, in the class's own frame AND
    // bounds: a field typed by a projection on a class parameter
    // (`class Proj<T extends HasOut> { v T.Out }`) resolves its declaring
    // interface from the bound, which a bare re-lowering here cannot.
    // It resolves every declared field in declaration order, so a runtime
    // field's declaration index is its position there.
    let resolved_fields = baml_compiler2_hir_ty::lower::resolve_class_fields(db, class_loc);
    let checked_tags = baml_compiler2_hir_ty::tags::checked_class_tags(db, class_loc);
    let class_st = baml_compiler2_hir_ty::tags::stdlib_class_tags(db, &checked_tags.class_tags);
    debug_assert_eq!(resolved_fields.len(), class.fields.len());
    let fields = runtime_fields
        .iter()
        .map(|&(index, field)| {
            let (_, tir_ty) = &resolved_fields[index];
            let field_st = checked_tags
                .field_tags
                .get(index)
                .map(|tags| baml_compiler2_hir_ty::tags::stdlib_field_tags(db, tags))
                .unwrap_or_default();
            let field_type = cache.convert(tir_ty);
            let field_template =
                anchor.anchor_template(&tir2_to_template(tir_ty, cache, &class_generic_params));
            ClassField {
                name: field.name.to_string(),
                field_type: anchor.anchor_runtime_ty(&field_type),
                field_template,
                description: field_st.description,
                alias: field_st.alias,
                docstring: field.docstring.clone(),
                other: indexmap::IndexMap::new(),
                skip: field_st.skip,
                stream_done: field_st.stream_done,
                must_exist: field_st.must_exist,
                json_rename: field_st.json_rename,
                json_flatten: field_st.json_flatten,
                json_fallback: field_st.json_fallback,
                json_omit_null: class_st.json_omit_nulls
                    && baml_compiler2_hir_ty::json_attrs::is_optional(db, tir_ty),
                redact: field_st.redact,
                runtime_type: None,
                tags: Vec::new(),
            }
        })
        .collect::<Vec<_>>();
    // A tagged class declares no fields (the checker refuses any), so its
    // body is its kind alone.
    let body = match class.rust_type {
        Some(kind) => {
            debug_assert!(fields.is_empty(), "a rust class declared fields");
            bex_vm_types::ClassBody::RustType(kind)
        }
        None => bex_vm_types::ClassBody::Fields(fields),
    };
    Class {
        path: crate::refs::item_path(&head),
        body,
        description: class_st.description,
        alias: class_st.alias,
        docstring: class.docstring.clone(),
        other: indexmap::IndexMap::new(),
        stream_done: class_st.stream_done,
        redact: class_st.redact,
        is_panic: layout::class_is_panic(db, DeclRef::Source(class_loc)),
        declared_crossing: layout::class_crossing(db, DeclRef::Source(class_loc)),
        media: layout::class_media(db, class_loc),
        type_tag,
        cleanup: None,
        methods: indexmap::IndexMap::new(),
        generic_param_count: class.generic_params.len(),
        owner: bex_vm_types::types::Owner::anonymous(),
        tags: Vec::new(),
        telemetry_definition: bex_vm_types::DefinitionCell::default(),
    }
}

/// One enum's pooled `Object::Enum` from its declaration, its variants in
/// declaration (= discriminant) order, under `type_tag`.
pub(crate) fn build_enum_object<'db>(
    db: &'db dyn baml_compiler2_mir::Db,
    enum_loc: EnumLoc<'db>,
    type_tag: TypeTag,
) -> Enum {
    let enm = enum_data(db, enum_loc);
    let checked_tags = baml_compiler2_hir_ty::tags::checked_enum_tags(db, enum_loc);
    let enum_st = baml_compiler2_hir_ty::tags::stdlib_enum_tags(db, &checked_tags.enum_tags);
    let variants = enm
        .variants
        .iter()
        .enumerate()
        .map(|(idx, variant)| {
            let var_st = checked_tags
                .variant_tags
                .get(idx)
                .map(|tags| baml_compiler2_hir_ty::tags::stdlib_variant_tags(db, tags))
                .unwrap_or_default();
            EnumVariant {
                name: variant.name.to_string(),
                description: var_st.description,
                alias: var_st.alias,
                docstring: variant.docstring.clone(),
                other: indexmap::IndexMap::new(),
                skip: var_st.skip,
                json_rename: var_st.json_rename,
                tags: Vec::new(),
            }
        })
        .collect();
    Enum {
        path: crate::refs::item_path(&qualify_def(db, Definition::Enum(enum_loc), &enm.name)),
        type_tag,
        variants,
        description: enum_st.description,
        alias: enum_st.alias,
        docstring: enm.docstring.clone(),
        other: indexmap::IndexMap::new(),
        tags: Vec::new(),
        owner: bex_vm_types::types::Owner::anonymous(),
        telemetry_definition: bex_vm_types::DefinitionCell::default(),
        shared_variants: Box::default(),
    }
}

/// One RECURSIVE alias's pooled `Object::TypeAlias`: its unfolded value as
/// the runtime carries it, under `type_tag`. Non-recursive aliases are
/// expanded at lowering and never pooled; the caller has already decided
/// this one survives.
///
/// # Errors
///
/// An alias body that lowered to a non-realized type: aliases have no
/// type-parameter list, so nothing is in scope for the right-hand side to
/// reference, and a type variable there is a compiler bug, not a program to
/// carry.
pub(crate) fn build_alias_object<'db>(
    db: &'db dyn baml_compiler2_mir::Db,
    alias_loc: TypeAliasLoc<'db>,
    cache: &RuntimeLowering<'_>,
    anchor: &mut PackageRefs<'_, '_>,
    type_tag: TypeTag,
) -> Result<TypeAliasDef, LoweringError> {
    let alias_data = type_alias_data(db, alias_loc);
    let head = qualify_def(db, Definition::TypeAlias(alias_loc), &alias_data.name);
    debug_assert!(
        cache.aliases.recursive.contains(&head),
        "only recursive aliases are pooled"
    );
    let value = cache.convert(&cache.aliases.aliases[&head]);
    let definition = baml_type::RealizedTy::<DeclName>::try_from(&value).map_err(|e| {
        LoweringError::Internal(format!(
            "type alias `{}` lowered to a non-realized type (`{}`); aliases cannot be \
             generic, so this is a compiler bug",
            cache.wire(&head).render_dotted(false),
            e.variant,
        ))
    })?;
    Ok(TypeAliasDef {
        path: crate::refs::item_path(&head),
        type_tag,
        definition: anchor.anchor_realized(&definition),
        owner: bex_vm_types::HeapPtr::null(),
    })
}

/// Build the runtime [`InterfaceDef`](bex_vm_types::types::InterfaceDef) signature
/// — generic-param bounds, `requires`, associated-type bounds, fields, and method
/// signatures — for one interface.
///
/// The declaration is described by what the checker resolved for it, not
/// lowered a second time here: method signatures come from
/// `function_signature`, fields from `resolve_interface_fields`, declared
/// parameter bounds from `interface_declared_param_bounds`, and associated
/// bounds from `interface_assoc_bound`. Only the direct `requires` targets
/// are lowered in place, in the interface's own scope: the checker has no
/// single lowered form of that list to read.
///
/// Each type is narrowed to a runtime type via [`baml_type::lower_to_runtime`]
/// — the faithful converter that preserves type vars for reflection, NOT the
/// value-erasing `convert_tir_ty_for_runtime`. Bound and `requires` targets
/// become [`baml_type::RuntimeInterface`] (via `RuntimeInterface::new`, which
/// canonicalizes associated-binding order).
pub(crate) fn build_interface_def(
    db: &dyn baml_compiler2_mir::Db,
    iface_loc: baml_compiler2_hir::loc::InterfaceLoc<'_>,
    iface_tn: &DeclName,
    // The declaration's own tag as the caller's lane states it.
    type_tag: TypeTag,
    resolved: &RuntimeLowering<'_>,
    anchor: &mut PackageRefs<'_, '_>,
) -> bex_vm_types::types::InterfaceDef {
    type RuntimeTy = baml_type::RuntimeTy<DeclName>;
    type RuntimeInterface = baml_type::RuntimeInterface<DeclName>;
    use bex_vm_types::types::{InterfaceDef, InterfaceFieldDef, InterfaceMethodDef};

    /// A method signature at the compiler's head, before anchoring.
    struct NamedMethod {
        name: Name,
        args: Vec<RuntimeTy>,
        kwargs: Vec<(Name, RuntimeTy)>,
        returns: RuntimeTy,
        errors: RuntimeTy,
    }

    let interface = interface_data(db, iface_loc);

    // Narrow a checked type to a runtime type. `lower_to_runtime` rejects
    // only the error-recovery sentinels, which a checked program cannot
    // contain (emit only runs on one), so a failure means a compiler bug and
    // must not be papered over by dropping the entry (that would renumber
    // positional arguments).
    let to_runtime = |ty: &baml_type::Ty| -> RuntimeTy {
        baml_type::lower_to_runtime(ty, resolved.aliases).unwrap_or_else(|e| {
            unreachable!(
                "interface `{}` declares a non-runtime type: {e:?}",
                resolved.wire(iface_tn)
            )
        })
    };
    let to_runtime_interface = |constraint: &baml_type::Interface| {
        RuntimeInterface::new(
            constraint.name.clone(),
            constraint.generics.iter().map(to_runtime).collect(),
            constraint
                .associated_types
                .iter()
                .map(|(name, ty)| (name.clone(), to_runtime(ty)))
                .collect(),
        )
    };

    // `T extends A & B` is a conjunction; every conjunct that resolves to an
    // interface is emitted so the runtime enforces all of them.
    let declared_params = baml_compiler2_hir_ty::lower::interface_declared_params(db, iface_loc);
    let param_bounds =
        baml_compiler2_hir_ty::interfaces::interface_declared_param_bounds(db, iface_loc);
    let args: Vec<(Name, Vec<RuntimeInterface>)> = interface
        .generic_params
        .iter()
        .zip(&declared_params)
        .map(|(declared, param)| {
            let bounds = param_bounds
                .get(param)
                .map(|bounds| bounds.iter().map(to_runtime_interface).collect())
                .unwrap_or_default();
            (declared.name.clone(), bounds)
        })
        .collect();
    // The `requires` targets are constraint heads: hir keeps written pins
    // only (no eager default realization — the default (existential) position
    // would fill unpinned associated types with Error sentinels and panic
    // `to_runtime`). A target that is not an interface was rejected upstream
    // (E0145 / E0133) and is skipped. Lowered in the interface scope's own
    // param env — `Self` (slot 0) bounded by the interface itself plus the
    // declared param bounds — the env every interface-scoped lowering shares.
    let requires_ctx = baml_compiler2_hir_ty::lower::lower_ctx_for_file(db, iface_loc.file(db))
        .with_frame(baml_compiler2_hir_ty::lower::interface_frame(db, iface_loc))
        .with_bounds(baml_compiler2_hir_ty::lower::interface_scope_bounds(
            db, iface_loc,
        ));
    let requires: Vec<RuntimeInterface> = interface
        .requires
        .iter()
        .filter_map(|&id| {
            baml_compiler2_hir_ty::lower::reject_holes(&requires_ctx.lower_type_ref_at(
                &interface.type_refs,
                id,
                baml_compiler2_hir_ty::lower::TypePosition::ConstraintHead,
            ))
            .as_interface()
            .map(|constraint| to_runtime_interface(&constraint))
        })
        .collect();
    let assoc: Vec<(Name, RuntimeInterface)> = interface
        .associated_types
        .iter()
        .filter_map(|at| {
            baml_compiler2_hir_ty::lower::interface_assoc_bound(db, iface_loc, at.name.clone())
                .0
                .as_ref()
                .and_then(baml_type::Ty::as_interface)
                .map(|bound| (at.name.clone(), to_runtime_interface(&bound)))
        })
        .collect();
    // This list is the interface's field *index space*: `RuntimeImplRule::field_links`
    // is baked parallel to it, so every declared field keeps its slot. The
    // resolved fields are parallel to the declared ones, which carry the docs.
    let fields: Vec<(Name, RuntimeTy, Option<String>)> =
        baml_compiler2_hir_ty::interfaces::resolve_interface_fields(db, iface_loc)
            .fields
            .iter()
            .zip(&interface.fields)
            .map(|((name, ty), declared)| {
                (name.clone(), to_runtime(ty), declared.docstring.clone())
            })
            .collect();
    // A method's runtime signature, read off `function_signature` — the one
    // signature road for required and default methods alike: required params
    // -> positional `args`, defaulted params -> `kwargs`; the `self` receiver
    // is dropped. Required methods come first, then defaults, each group in
    // declaration order.
    let build_method = |method: baml_compiler2_hir::loc::FunctionLoc<'_>| {
        let signature = baml_compiler2_hir_ty::lower::function_signature(db, method);
        let mut args = Vec::new();
        let mut kwargs = Vec::new();
        for param in &signature.params {
            if param.name.as_str() == "self" {
                continue;
            }
            let ty = to_runtime(&param.ty);
            if param.has_default {
                kwargs.push((param.name.clone(), ty));
            } else {
                args.push(ty);
            }
        }
        NamedMethod {
            name: function_data(db, method).name.clone(),
            args,
            kwargs,
            returns: to_runtime(&signature.ret),
            errors: to_runtime(&signature.throws),
        }
    };
    let (required, defaults): (Vec<_>, Vec<_>) =
        interface.methods.iter().copied().partition(|&method| {
            baml_compiler2_hir::item_data::is_required_interface_method(db, method)
        });
    let methods: Vec<NamedMethod> = required
        .into_iter()
        .chain(defaults)
        .map(build_method)
        .collect();

    // Everything lowered at the compiler's head; anchored once, here, through
    // the caller's lane.
    InterfaceDef {
        type_tag,
        path: crate::refs::item_path(iface_tn),
        structural_default: None,
        in_class_only: interface.in_class_only,
        args: args
            .into_iter()
            .map(|(name, bounds)| {
                let bounds = bounds
                    .iter()
                    .map(|bound| anchor.anchor_interface(bound))
                    .collect();
                (name, bounds)
            })
            .collect(),
        requires: requires
            .iter()
            .map(|bound| anchor.anchor_interface(bound))
            .collect(),
        assoc: assoc
            .into_iter()
            .map(|(name, bound)| (name, anchor.anchor_interface(&bound)))
            .collect(),
        assoc_count: u16::try_from(interface.associated_types.len())
            .expect("interface assoc count fits u16"),
        fields: fields
            .into_iter()
            .map(|(name, ty, docstring)| InterfaceFieldDef {
                name,
                ty: anchor.anchor_runtime_ty(&ty),
                docstring,
            })
            .collect(),
        methods: methods
            .into_iter()
            .map(|method| InterfaceMethodDef {
                name: method.name,
                args: method
                    .args
                    .iter()
                    .map(|ty| anchor.anchor_runtime_ty(ty))
                    .collect(),
                kwargs: method
                    .kwargs
                    .into_iter()
                    .map(|(name, ty)| (name, anchor.anchor_runtime_ty(&ty)))
                    .collect(),
                returns: anchor.anchor_runtime_ty(&method.returns),
                errors: anchor.anchor_runtime_ty(&method.errors),
                // Functions are pooled after interfaces, so the default's
                // object index is not known yet; the caller back-fills it once
                // the pool is complete.
                default: None,
                default_fn: bex_vm_types::HeapPtr::null(),
            })
            .collect(),
        // The loader assigns a static declaration's package.
        owner: bex_vm_types::HeapPtr::null(),
    }
}

// ── `implements` blocks → rules ──────────────────────────────────────────────

/// One `implements` block's rule ([`impl_rule`]) at a lane's heads: the
/// runtime rule minus the two indices only a placement lane can answer — the
/// interface's pooled object (the caller has the interface from the rule)
/// and each provided method's body.
pub(crate) struct ImplRuleParts<'db> {
    pub(crate) for_ty_pattern: TyTemplate,
    pub(crate) generic_param_bounds: Vec<Vec<InterfaceBound>>,
    pub(crate) interface_args: Vec<TyTemplate>,
    /// Every declared associated member: the target's written pins, the
    /// block's `type X = ..` bindings, and the interface's defaults
    /// completed at this implementor.
    pub(crate) interface_assoc: Vec<(Name, TyTemplate)>,
    /// The owner frame every provided body is compiled against: the impl's
    /// declared generics, which for an in-class block ARE the class's.
    pub(crate) frame: Vec<TyTemplate>,
    /// The block's provided methods that have a compiled body, by name
    /// (a `builtin function` / `$await_any` body is never pooled and
    /// contributes no dispatch — see [`owns_no_slot`]).
    pub(crate) methods: Vec<(Name, FunctionLoc<'db>)>,
    /// Per declared interface field, in the interface's field order, the
    /// class slot it reads.
    pub(crate) field_links: Box<[u32]>,
}

/// A rule's bound located from `body_root`: its wire-key form.
#[cfg(test)]
pub(crate) fn located_bound<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    body_root: SourceRoot,
    bound: &RuntimeInterfaceBound,
) -> SpelledBound {
    let db = lookup.db();
    let mut locate_id = |id: &baml_compiler2_mir::TypeDefId| {
        let decl = lookup
            .resolve_type_def(*id)
            .unwrap_or_else(|| unreachable!("unresolved TypeDefId({})", id.raw()));
        located_head(db, body_root, &decl)
    };
    SpelledBound {
        interface: locate_id(&bound.interface),
        args: bound
            .args
            .iter()
            .map(|arg| arg.map_heads(&mut locate_id))
            .collect(),
        assoc: bound
            .assoc
            .iter()
            .map(|(name, ty)| (name.clone(), ty.map_heads(&mut locate_id)))
            .collect(),
    }
}

/// One declared bound at a lane's head.
pub(crate) fn anchor_bound<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    anchor: &mut PackageRefs<'_, 'db>,
    bound: &RuntimeInterfaceBound,
) -> InterfaceBound {
    InterfaceBound {
        interface: anchor.head_id(lookup, bound.interface),
        args: bound
            .args
            .iter()
            .map(|arg| anchor.anchor_mir_template(lookup, arg))
            .collect(),
        assoc: bound
            .assoc
            .iter()
            .map(|(name, ty)| (name.clone(), anchor.anchor_mir_template(lookup, ty)))
            .collect(),
    }
}

/// One block's rule at the lane's heads.
pub(crate) fn anchor_impl_rule<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    rule: &ImplRule,
    anchor: &mut PackageRefs<'_, 'db>,
) -> ImplRuleParts<'db> {
    let db = lookup.db();
    let frame = (0..u32::try_from(rule.generic_arity).expect("generic arity fits u32"))
        .map(TyTemplate::TypeArgRef)
        .collect();
    let methods = rule
        .methods
        .iter()
        .filter_map(|(name, method_id)| {
            let Some(ResolvedFunc::Function(DeclRef::Source(method))) =
                lookup.resolve_func(*method_id)
            else {
                unreachable!("local impl method FuncId({}) must resolve", method_id.raw());
            };
            (!owns_no_slot(db, method)).then(|| (name.clone(), method))
        })
        .collect();
    ImplRuleParts {
        for_ty_pattern: anchor.anchor_mir_template(lookup, &rule.for_ty_pattern),
        generic_param_bounds: rule
            .generic_param_bounds
            .iter()
            .map(|bounds| {
                bounds
                    .iter()
                    .map(|bound| anchor_bound(lookup, anchor, bound))
                    .collect()
            })
            .collect(),
        interface_args: rule
            .interface_args
            .iter()
            .map(|arg| anchor.anchor_mir_template(lookup, arg))
            .collect(),
        interface_assoc: rule
            .interface_assoc
            .iter()
            .map(|(name, ty)| (name.clone(), anchor.anchor_mir_template(lookup, ty)))
            .collect(),
        frame,
        methods,
        field_links: rule.field_links.clone(),
    }
}

// ── Initializers and `$init` ─────────────────────────────────────────────────

/// The zero-arg helper `$init_let.<global>` that evaluates one top-level
/// `let`'s initializer: the MIR initializer compiled like any body,
/// its lambda children pooled into `objects` first. Its identity is the
/// binding it initializes, so a trace through a failing initializer names
/// the global, not a position. The helper itself is the caller's to pool
/// and slot.
#[expect(clippy::too_many_arguments)]
pub(crate) fn compile_let_helper<'db>(
    lookup: &dyn BcuLookup<'db>,
    module: &BcuModule,
    func_id: FuncId,
    binding: LetLoc<'db>,
    refs: &mut PackageRefs<'_, 'db>,
    class_fields: &ClassFieldSnapshot<'db>,
    objects: &mut ObjectPool,
    objects_base: usize,
    opt: OptLevel,
) -> Function {
    let db = lookup.db();
    let file = binding.file(db);
    let mir = &module
        .funcs
        .get_local(func_id)
        .unwrap_or_else(|| unreachable!("global initializer FuncId({}) missing", func_id.raw()))
        .body;
    let MirFunctionKind::Bytecode(mir_body) = &mir.kind else {
        unreachable!("an initializer has a body")
    };
    let callee = InlineCallee::Func(func_id);
    let identity = crate::refs::function_identity(lookup, &callee);
    let line_starts = crate::build_line_starts(file.text(db));
    let source_file = baml_compiler2_hir::file_package::artifact_source_path(db, file);
    let empty_spawn_capture_indices = HashSet::new();
    let lambda_info = crate::compile_lambdas(
        lookup,
        &callee,
        &mir.lambdas,
        Some(mir_body),
        &empty_spawn_capture_indices,
        &line_starts,
        &source_file,
        &mut *refs,
        class_fields,
        objects,
        objects_base,
        opt,
    );
    let lambda_object_indices: Vec<usize> = lambda_info.iter().map(|(idx, _)| *idx).collect();
    let lambda_names: Vec<String> = lambda_info.iter().map(|(_, name)| name.clone()).collect();
    let ctx = MirCodegenContext {
        lookup,
        refs,
        class_fields,
        objects,
        objects_base,
        lambda_object_indices: &lambda_object_indices,
        lambda_names: &lambda_names,
        spawn_capture_indices: &empty_spawn_capture_indices,
        type_param_names: &[],
    };
    let mut helper = compile_mir_function(
        mir_body,
        &mir.inline_scopes,
        0,
        identity,
        None,
        &line_starts,
        ctx,
        opt,
    );
    helper.source_file = source_file;
    helper.arity = 0;
    helper
}

/// A package's `$init`: the MIR `$init` compiled like any body. Each
/// initializer it calls must already be placed in `refs.initializers`.
/// `None` for a package without globals.
pub(crate) fn compile_package_init<'db>(
    lookup: &dyn BcuLookup<'db>,
    module: &BcuModule,
    refs: &mut PackageRefs<'_, 'db>,
    class_fields: &ClassFieldSnapshot<'db>,
    objects: &mut ObjectPool,
    opt: OptLevel,
) -> Option<Function> {
    let init_func_id = module.init_func?;
    let mir = &module
        .funcs
        .get_local(init_func_id)
        .unwrap_or_else(|| unreachable!("package `$init` FuncId({}) missing", init_func_id.raw()))
        .body;
    let MirFunctionKind::Bytecode(body) = &mir.kind else {
        unreachable!("a package's `$init` has a body")
    };
    let empty_spawn_capture_indices = HashSet::new();
    let ctx = MirCodegenContext {
        lookup,
        refs,
        class_fields,
        objects,
        objects_base: 0,
        lambda_object_indices: &[],
        lambda_names: &[],
        spawn_capture_indices: &empty_spawn_capture_indices,
        type_param_names: &[],
    };
    let callee = InlineCallee::Func(init_func_id);
    let identity = crate::refs::function_identity(lookup, &callee);
    Some(compile_mir_function(
        body,
        &mir.inline_scopes,
        0,
        identity,
        None,
        &[],
        ctx,
        opt,
    ))
}

#[cfg(test)]
mod tests {
    use baml_compiler2_mir::{BcuResolver, OptLevel, lower_package};

    use crate::tests::TestDb;

    /// MIR sorts a rule's bounds by the `Debug` rendering of its own copy of
    /// the located bound; the wire key is this crate's [`super::located_bound`].
    /// A field added to one and not the other would change the sort order
    /// silently, so the two renderings must stay identical.
    #[test]
    fn bound_sort_key_renders_the_wire_bound() {
        let mut db = TestDb::default();
        let file = db.add_file(
            "test.baml",
            concat!(
                "interface Pair<X> {\n",
                "  type Out\n",
                "  function get(self) -> int throws never\n",
                "}\n",
                "interface Named {\n",
                "  function name(self) -> string throws never\n",
                "}\n",
                "interface Shows {\n",
                "  function show(self) -> int throws never\n",
                "}\n",
                "class Holder<T> {\n",
                "  item T\n",
                "}\n",
                "implements<T extends Pair<int, Out = string> & Named> Shows for Holder<T> {\n",
                "  function show(self) -> int throws never { 1 }\n",
                "}\n",
            ),
        );
        let root = baml_compiler2_hir::file_package::file_package(&db, file).root;
        let module = lower_package(&db, root, OptLevel::Zero)
            .as_ref()
            .expect("package lowers");
        let resolver = BcuResolver::new(&db, root, module).expect("resolver binds");
        let rule = &module.impl_rules[0];
        let bounds: Vec<_> = rule.generic_param_bounds.iter().flatten().collect();
        assert_eq!(bounds.len(), 2, "{bounds:?}");
        for bound in bounds {
            assert_eq!(
                baml_compiler2_mir::bound_sort_key(&resolver, root, bound),
                format!("{:?}", super::located_bound(&resolver, root, bound)),
            );
        }
    }
}
