//! Everything after a package's code pass: the backfills that needed the
//! bodies pooled, the rules, the record, and the tail.

use std::collections::HashMap;

use baml_base::{SourceFile, SourceRoot, SourceRootKind};
use baml_compiler2_hir::{
    item_data::{class_data, file_classes, file_interfaces, function_data, interface_data},
    loc::{DeclRef, FunctionLoc},
    package::edge_table,
};
use baml_compiler2_hir_ty::{
    layout::class_cleanup_method,
    package_interface::{COMPILER_VERSION, dependencies_of, export_interface, interface_digest},
};
use baml_compiler2_mir::{BcuLookup, BcuModule, FuncId};
use baml_linker_types::{
    CompilationUnit, EmittedPackage, ExportTable, InitTail, LocalRef, PackageRecord,
    ProgramImplRuleFrag, ProgramMethodImplFrag,
};
use bex_vm_types::{
    ClassMethodDef, DeclPath, Function, GlobalIndex, Object, ObjectIndex, ObjectPool, TagEntry,
    TypeHead,
    identity::{
        CompilationUnitHasher, PackageInterfaceHash, PackageMetadata, normalize_for_unit_hash,
    },
};

use super::{
    TypePass,
    bodies::{BodyPass, RefTables},
};
use crate::{
    ClassFieldSnapshot, OptLevel,
    items::{anchor_impl_rule, compile_let_helper, compile_package_init},
    refs::{LocalTables, Own, PackageRefs},
};

/// Everything after the code pass: the backfills that needed the bodies
/// pooled, the rules, the record, the tail, and the tables.
pub(super) fn finish<'db>(
    db: &'db dyn crate::Db,
    resolver: &dyn BcuLookup<'db>,
    module: &BcuModule,
    class_fields: &ClassFieldSnapshot<'db>,
    types: TypePass<'db>,
    bodies: BodyPass<'db>,
    opt: OptLevel,
) -> EmittedPackage {
    let TypePass {
        root,
        files,
        tables,
        mut classes,
        mut enums,
        mut interfaces,
        aliases,
        mut exports,
        slotted,
    } = types;
    let BodyPass {
        code,
        offsets,
        tag_thunk_offsets,
        refs,
    } = bodies;
    let placed = CodeObjects {
        base: tables.code_base(),
        offsets: &offsets,
        tag_thunk_offsets: &tag_thunk_offsets,
    };

    export_functions(&mut exports, &slotted, &offsets);
    fill_interface_defaults(db, &files, &tables, &mut interfaces, &placed);
    fill_class_methods(db, &files, &tables, &mut classes, &placed);
    let mut refs = refs.attach(db, root, Own::Unit(&tables));
    fill_tags(
        resolver,
        module,
        &tables,
        &mut classes,
        &mut enums,
        &placed,
        &mut refs,
    );
    let impl_rules = bake_rules(resolver, module, &offsets, &mut refs);
    let tail = emit_tail(db, resolver, module, class_fields, root, opt)
        .map(|parts| seal_tail(db, (parts.tail, parts.refs)));

    let unit = CompilationUnit {
        dependencies: dependencies_of(db, &refs.deps),
        classes,
        enums,
        interfaces,
        type_alias_objects: aliases,
        code: code.into_iter().collect(),
        object_imports: refs.imports.objects.into_entries(),
        global_imports: refs.imports.globals.into_entries(),
        exports,
        impl_rules,
    }
    .in_deterministic_form();
    let record = package_record(db, root, &unit, tail.as_ref());

    EmittedPackage { unit, record, tail }
}

/// Where each compiled function sits in the unit's object space.
struct CodeObjects<'a, 'db> {
    base: u32,
    offsets: &'a HashMap<FunctionLoc<'db>, u32>,
    tag_thunk_offsets: &'a HashMap<FuncId, u32>,
}

impl<'db> CodeObjects<'_, 'db> {
    /// The unit-convention object index of `function`'s body, if this unit
    /// compiled one.
    fn get(&self, function: FunctionLoc<'db>) -> Option<ObjectIndex> {
        self.offsets
            .get(&function)
            .map(|&offset| ObjectIndex::from_raw((self.base + offset) as usize))
    }

    fn tag_thunk(&self, func_id: FuncId) -> Option<ObjectIndex> {
        self.tag_thunk_offsets
            .get(&func_id)
            .map(|&offset| ObjectIndex::from_raw((self.base + offset) as usize))
    }
}

/// Export every compiled function under its path.
fn export_functions<'db>(
    exports: &mut ExportTable,
    slotted: &[(FunctionLoc<'db>, DeclPath)],
    offsets: &HashMap<FunctionLoc<'db>, u32>,
) {
    for (function, path) in slotted {
        let offset = offsets
            .get(function)
            .copied()
            .unwrap_or_else(|| unreachable!("every slot-owning function was compiled"));
        exports.objects.push((path.clone(), LocalRef::Code(offset)));
    }
}

/// The interface objects were pooled before their default bodies were; fill
/// each default's operand now.
fn fill_interface_defaults<'db>(
    db: &'db dyn crate::Db,
    files: &[SourceFile],
    tables: &LocalTables<'db>,
    interfaces: &mut [Object],
    placed: &CodeObjects<'_, 'db>,
) {
    for &file in files {
        for &interface in file_interfaces(db, file) {
            let k = tables.interfaces[&interface] as usize;
            let Object::Interface(def) = &mut interfaces[k] else {
                unreachable!("the interface bucket holds interfaces")
            };
            for &body in &interface_data(db, interface).default_methods {
                let Some(object) = placed.get(body) else {
                    continue;
                };
                let name = &function_data(db, body).name;
                let method = def
                    .methods
                    .iter_mut()
                    .find(|method| method.name == *name)
                    .unwrap_or_else(|| {
                        unreachable!("interface `{}` declares no method `{name}`", def.path)
                    });
                method.default = Some(object);
            }
            let head = baml_compiler2_hir_ty::lower::interface_qualified_name(db, interface);
            if let Some(kind) = baml_compiler2_hir_ty::impls::structural_interface(db, &head) {
                let mut methods = Vec::with_capacity(kind.native_methods().len());
                let mut method_ptrs = Vec::with_capacity(kind.native_methods().len());
                for &(method_name, native_name) in kind.native_methods() {
                    let native = baml_compiler2_hir_ty::callable::lang_function(
                        db,
                        baml_base::LangPackage::Baml,
                        &[],
                        native_name,
                    )
                    .expect("a structural interface has its native implementation");
                    let baml_compiler2_hir::loc::DeclRef::Source(native) = native else {
                        unreachable!("a structural interface and its native body compile together");
                    };
                    let name = baml_type::Name::new(method_name);
                    methods.push((
                        name.clone(),
                        placed
                            .get(native)
                            .expect("the structural native implementation was compiled"),
                    ));
                    method_ptrs.push((name, bex_vm_types::HeapPtr::null()));
                }
                def.structural_default = Some(bex_vm_types::types::StructuralDefault {
                    kind,
                    methods,
                    method_ptrs,
                });
            }
        }
    }
}

/// Each class's inherent method table, over the bodies this unit compiled,
/// and its optional `baml.Cleanup.cleanup` finalizer (BEP-042 / BEP-093).
fn fill_class_methods<'db>(
    db: &'db dyn crate::Db,
    files: &[SourceFile],
    tables: &LocalTables<'db>,
    classes: &mut [Object],
    placed: &CodeObjects<'_, 'db>,
) {
    for &file in files {
        for &class in file_classes(db, file) {
            let k = tables.classes[&class] as usize;
            let Object::Class(object) = &mut classes[k] else {
                unreachable!("the class bucket holds classes")
            };
            for &method in &class_data(db, class).methods {
                let Some(function) = placed.get(method) else {
                    continue;
                };
                object.methods.insert(
                    function_data(db, method).name.clone(),
                    ClassMethodDef {
                        function,
                        function_ptr: bex_vm_types::HeapPtr::null(),
                    },
                );
            }
            if let Some(cleanup) = class_cleanup_method(db, class)
                && let Some(function) = placed.get(cleanup)
            {
                object.cleanup = Some(ClassMethodDef {
                    function,
                    function_ptr: bex_vm_types::HeapPtr::null(),
                });
            }
        }
    }
}

/// Populate compile-time typed tags on each local class, field, enum, and variant.
fn fill_tags<'db>(
    resolver: &dyn BcuLookup<'db>,
    module: &BcuModule,
    tables: &LocalTables<'db>,
    classes: &mut [Object],
    enums: &mut [Object],
    placed: &CodeObjects<'_, 'db>,
    refs: &mut PackageRefs<'_, 'db>,
) {
    let build_tags =
        |bindings: &[baml_bcu::LocalTagEntry], refs: &mut PackageRefs<'_, 'db>| -> Vec<TagEntry> {
            bindings
                .iter()
                .filter_map(|binding| {
                    let function = placed.tag_thunk(binding.thunk)?;
                    let tag_class_ref = resolver.resolve_class(binding.tag_class)?;
                    let tag_class = TypeHead::unresolved_operand(refs.class(tag_class_ref));
                    Some(TagEntry {
                        tag_class,
                        builder: ClassMethodDef {
                            function,
                            function_ptr: bex_vm_types::HeapPtr::null(),
                        },
                    })
                })
                .collect()
        };

    for (idx, local_td) in module.type_defs.locals().iter().enumerate() {
        let td_id = baml_bcu::TypeDefId::new(u32::try_from(idx).expect("type defs fit u32"));
        match &local_td.decl {
            baml_bcu::LocalTypeDecl::Class(cls) => {
                let Some(DeclRef::Source(class_loc)) = resolver.resolve_class(td_id) else {
                    continue;
                };
                let k = tables.classes[&class_loc] as usize;
                let Object::Class(class_obj) = &mut classes[k] else {
                    unreachable!("the class bucket holds classes")
                };
                class_obj.tags = build_tags(&cls.tags, refs);
                if let bex_vm_types::ClassBody::Fields(fields) = &mut class_obj.body {
                    for (decl_field, vm_field) in cls.fields.iter().zip(fields.iter_mut()) {
                        vm_field.tags = build_tags(&decl_field.tags, refs);
                    }
                }
            }
            baml_bcu::LocalTypeDecl::Enum(enm) => {
                let Some(DeclRef::Source(enum_loc)) = resolver.resolve_enum(td_id) else {
                    continue;
                };
                let k = tables.enums[&enum_loc] as usize;
                let Object::Enum(enum_obj) = &mut enums[k] else {
                    unreachable!("the enum bucket holds enums")
                };
                enum_obj.tags = build_tags(&enm.tags, refs);
                for (decl_variant, vm_variant) in
                    enm.variants.iter().zip(enum_obj.variants.iter_mut())
                {
                    vm_variant.tags = build_tags(&decl_variant.tags, refs);
                }
            }
            baml_bcu::LocalTypeDecl::Interface(_)
            | baml_bcu::LocalTypeDecl::RecursiveTypeAlias { .. } => {}
        }
    }
}

/// The `implements` rules, each against its interface's object — local or
/// imported — and its provided bodies' code offsets.
fn bake_rules<'db>(
    lookup: &dyn BcuLookup<'db>,
    module: &BcuModule,
    offsets: &HashMap<FunctionLoc<'db>, u32>,
    refs: &mut PackageRefs<'_, 'db>,
) -> Vec<ProgramImplRuleFrag> {
    let mut rules = Vec::new();
    for block_rule in &module.impl_rules {
        let rule = anchor_impl_rule(lookup, block_rule, refs);
        let interface = lookup
            .resolve_interface(block_rule.interface)
            .unwrap_or_else(|| {
                unreachable!(
                    "impl rule interface TypeDefId({}) must resolve",
                    block_rule.interface.raw()
                )
            });
        let interface_head = refs.interface(interface);
        let methods = rule
            .methods
            .iter()
            .map(|(name, body)| {
                let code_offset = offsets.get(body).copied().unwrap_or_else(|| {
                    unreachable!("impl method `{name}` has no pooled function object")
                });
                (
                    name.clone(),
                    ProgramMethodImplFrag {
                        code_offset,
                        frame: rule.frame.clone(),
                    },
                )
            })
            .collect();
        rules.push(ProgramImplRuleFrag {
            interface_head,
            for_ty_pattern: rule.for_ty_pattern,
            generic_param_bounds: rule.generic_param_bounds,
            interface_args: rule.interface_args,
            interface_assoc: rule.interface_assoc,
            methods,
            field_links: rule.field_links,
        });
    }
    rules
}

/// Give a tail its tables: the resolver's dependency and import tables.
fn seal_tail(db: &dyn crate::Db, (mut tail, tail_refs): (InitTail, RefTables)) -> InitTail {
    tail.dependencies = dependencies_of(db, &tail_refs.deps);
    tail.object_imports = tail_refs.imports.objects.into_entries();
    tail.global_imports = tail_refs.imports.globals.into_entries();
    tail.in_deterministic_form()
}

/// The whole-package product beside the unit: the interface a dependent
/// compiles against, and what the compile records about the package.
fn package_record(
    db: &dyn crate::Db,
    root: SourceRoot,
    unit: &CompilationUnit,
    tail: Option<&InitTail>,
) -> PackageRecord {
    // Runtime compilers already own the exact stdlib sources, so only
    // mountable packages need to carry a serialized compiler surface.
    let interface_blob = if root.kind(db) == SourceRootKind::Stdlib {
        Vec::new()
    } else {
        baml_artifact::encode(
            baml_artifact::ArtifactKind::PackageInterface,
            &export_interface(db, root),
        )
        .expect("PackageInterface artifact serialization into Vec is infallible")
    };
    PackageRecord {
        interface_blob,
        metadata: Some(package_metadata(db, root, unit, tail)),
    }
}

/// `root`'s metadata for this compile (BEP-085): the hash of the interface
/// its dependents bind, the hash of the output emitted here, the interfaces
/// it reaches, and its claim.
fn package_metadata(
    db: &dyn crate::Db,
    root: SourceRoot,
    unit: &CompilationUnit,
    tail: Option<&InitTail>,
) -> PackageMetadata {
    let package_interface = PackageInterfaceHash(interface_digest(db, root));
    // Hashed in a normalized form, which costs a copy of the output.
    let mut content = (unit.clone(), tail.cloned());
    for objects in [
        &mut content.0.classes,
        &mut content.0.enums,
        &mut content.0.interfaces,
        &mut content.0.type_alias_objects,
        &mut content.0.code,
    ] {
        normalize_for_unit_hash(objects);
    }
    if let Some(tail) = &mut content.1 {
        normalize_for_unit_hash(&mut tail.objects);
    }
    let claimed = root.claim(db);
    let mut hasher = CompilationUnitHasher::new(package_interface, claimed.version.as_deref());
    borsh::BorshSerialize::serialize(&content, &mut hasher)
        .unwrap_or_else(|_| unreachable!("hashing a compiled package cannot fail"));
    let mut dependencies = Vec::new();
    for &(_, dependency) in edge_table(db, root) {
        let reached = PackageInterfaceHash(interface_digest(db, dependency));
        if !dependencies.contains(&reached) {
            dependencies.push(reached);
        }
    }
    PackageMetadata {
        compilation_unit_hash: hasher.finish(),
        package_interface,
        dependencies,
        claimed,
        compiler_version: COMPILER_VERSION.to_owned(),
    }
}

/// A tail before its tables are sealed.
struct TailParts {
    tail: InitTail,
    refs: RefTables,
}

/// The package's `$init` tail, compiled against a resolver of
/// its own in which the package's declarations are imports at `SELF`.
/// `None` when the package has no `let`s.
fn emit_tail<'db>(
    db: &'db dyn crate::Db,
    lookup: &dyn BcuLookup<'db>,
    module: &BcuModule,
    class_fields: &ClassFieldSnapshot<'db>,
    root: SourceRoot,
    opt: OptLevel,
) -> Option<TailParts> {
    let mut refs = PackageRefs::new(db, root, Own::Tail);
    let mut objects = ObjectPool::default();
    let mut slot_objects: Vec<u32> = Vec::new();
    let pool = |objects: &mut ObjectPool, slot_objects: &mut Vec<u32>, function: Function| {
        let index = u32::try_from(objects.len()).expect("tail fits u32");
        objects.push(Object::Function(Box::new(function)));
        let slot = u32::try_from(slot_objects.len()).expect("tail slots fit u32");
        slot_objects.push(index);
        (index, slot)
    };

    // The init part: one helper per `let` in dependency order (see
    // `baml_compiler2_hir_ty::globals`), then `$init`, which calls them. A
    // cycle is a reported compile error; its members are still placed, so
    // emit never fails on one.
    for &(init_func_id, global_id) in &module.global_init_order {
        let Some(DeclRef::Source(binding)) = lookup.resolve_global(global_id) else {
            unreachable!(
                "local global init GlobalId({}) must resolve to a source let",
                global_id.raw()
            );
        };
        let helper = compile_let_helper(
            lookup,
            module,
            init_func_id,
            binding,
            &mut refs,
            class_fields,
            &mut objects,
            0,
            opt,
        );
        let (_, helper_slot) = pool(&mut objects, &mut slot_objects, helper);
        refs.initializers
            .insert(binding, GlobalIndex::from_raw(helper_slot as usize));
    }
    let init = compile_package_init(lookup, module, &mut refs, class_fields, &mut objects, opt)
        .map(|init| pool(&mut objects, &mut slot_objects, init).0);

    if objects.is_empty() {
        return None;
    }
    Some(TailParts {
        tail: InitTail {
            dependencies: baml_linker_types::Dependencies::default(),
            objects: objects.into_iter().collect(),
            object_imports: Vec::new(),
            global_imports: Vec::new(),
            slot_objects,
            init,
        },
        refs: RefTables::of(refs),
    })
}
