//! Salsa-free whole-program bytecode emission directly from
//! [`baml_mir_linker::LinkedMirProgram`].
//!
//! Zero Salsa `db`, zero `baml_compiler2_hir*`, and zero `baml_linker` touch
//! this module. 100% of bytecode instruction selection, stackification,
//! superinstruction fusion, switch lowering, exception/shield tables, debug
//! metadata, and MIR/emit invariant verification are shared with `emit_package`
//! via [`crate::emit::EmitTarget`] and [`crate::emit::compile_mir_function_with`].

use std::collections::{HashSet, VecDeque};

use baml_base::{FileId, LangPackage, Name, Span};
use baml_bcu::{
    BcuSpan, FuncId, FuncKey, GlobalId, LocalClassDecl, LocalEnumDecl, LocalInterfaceDecl,
    LocalTypeDecl, TypeDefId,
    mir::{
        BuiltinKind, ImplKey, InlineCallee, InlineScope, MirFunction, MirFunctionBody,
        MirFunctionKind, Place, RealizedTy, RuntimeInterface, RuntimeInterfaceBound,
        RuntimeSignature, RuntimeTy, SwitchKey as MirSwitchKey, SyntheticKind, TyTemplate,
    },
};
use baml_compiler2_mir::escape::{self, EscapeOracle};
use baml_mir_linker::{LinkedMirProgram, PackageIdx, PackageKind};
use baml_type::{PathName, Ty, TyRenderStrategy, typetag::TypeTag, wire::EdgePath};
use bex_vm_types::{
    BodyKey, Class, ClassField, ClassMethodDef, ConstValue, DeclPath, Enum, EnumVariant, FnPath,
    Function, FunctionMeta, FunctionOrigin, GlobalIndex, HeapPtr, ImplBodyCoherence, ImplBodyKey,
    InterfaceBound, InterfaceKey, Object, ObjectIndex, ObjectPool, Program, SpelledBound, TagEntry,
    TypeHead,
    bytecode::{SwitchDispatch, SwitchKey},
    head_walk::visit_object_heads_mut,
    identity::{CompilationUnitHasher, PackageInterfaceHash, PackageMetadata},
    relink::{IndexOperand, visit_object_operands},
    types::{
        EdgeKind, FunctionIdentity, InterfaceDef, InterfaceFieldDef, InterfaceMethodDef, LocalName,
        PackageKind as VmPackageKind, ProgramEdge, ProgramImplRule, ProgramMethodImpl,
        ProgramPackage, StructuralDefault, SyntheticKind as VmSyntheticKind, SyntheticParent,
        TypeAliasDef,
    },
};
use indexmap::IndexMap;
use rayon::prelude::*;

use crate::{
    GenericFunctionInterner, LambdaCaptureInfo, LoweringError, OptLevel, builtin_emit_function,
    collect_lambda_capture_infos,
    emit::{EmitBuffers, EmitTarget, InlineFrameInfo, compile_mir_function_with},
};

/// Emit a runnable [`bex_vm_types::Program`] directly from a linked (and
/// optionally optimized) [`LinkedMirProgram`], with zero Salsa database,
/// zero HIR/TIR queries, and zero `baml_linker` involvement.
///
/// # Errors
///
/// Returns [`LoweringError::Internal`] if a package's `.bmeta` interface blob
/// fails artifact encoding, and [`LoweringError::RustNeedsNative`] if a package
/// has Rust functions of its own.
pub fn emit_linked_program(
    linked: &LinkedMirProgram,
    opt: OptLevel,
) -> Result<Program, LoweringError> {
    for (package, function) in &linked.funcs {
        let package = &linked.packages[package.as_usize()];
        if matches!(package.kind, PackageKind::Ordinary)
            && matches!(
                function.body.kind,
                MirFunctionKind::Builtin { rust: Some(_), .. }
            )
        {
            let declared = package.meta.claimed.name.clone();
            let name = declared.unwrap_or_else(|| package.display_name.to_string());
            return Err(LoweringError::RustNeedsNative(Some(name)));
        }
    }
    let layout = LinkedEmitLayout::build(linked, opt);
    let num_types = linked.type_defs.len();

    // Phase 1: 100% lock-free parallel compilation of EVERY function across ALL
    // packages using `rayon`. Provisional type operands live in `[0..num_types)`
    // and fragment-local minted objects start at `objects_base = num_types`, so
    // the two index spaces are disjoint by construction.
    let mut compiled_funcs: Vec<Option<CompiledLinkedFunc>> = linked
        .funcs
        .par_iter()
        .enumerate()
        .map(|(idx, (pkg_idx, lf))| {
            let func_id = FuncId::new(u32::try_from(idx).expect("funcs fit u32"));
            compile_linked_func(linked, &layout, *pkg_idx, func_id, lf, num_types, opt)
        })
        .collect();

    // Phase 2: Deterministic package-by-package assembly in `PackageIdx(0..P)`
    // order. Each package's objects form one contiguous `Range<u32>` in
    // `program.objects`: its type declarations first, then its compiled
    // functions and their fragments.
    let mut program = Program::new();
    program.globals = vec![ConstValue::Null; layout.total_slots];

    let mut type_obj_map = vec![ObjectIndex::from_raw(0); num_types];
    let mut func_obj_map: Vec<Option<ObjectIndex>> = vec![None; linked.funcs.len()];
    let mut intern = GenericFunctionInterner::default();
    let mut func_relocations: Vec<FuncRelocation> = Vec::with_capacity(linked.funcs.len());

    let mut packages: Vec<ProgramPackage> = Vec::with_capacity(linked.packages.len());
    for (pkg_ordinal, pkg) in linked.packages.iter().enumerate() {
        let mut program_pkg = ProgramPackage {
            name: pkg.display_name.clone(),
            kind: match pkg.kind {
                PackageKind::Language(lang) => VmPackageKind::Language(lang),
                PackageKind::Ordinary => VmPackageKind::Ordinary,
            },
            edges: pkg
                .edges
                .iter()
                .map(|edge| ProgramEdge {
                    name: edge.name.clone(),
                    target: edge.target.raw(),
                    kind: EdgeKind::Dependency,
                })
                .collect(),
            slot_base: layout.pkg_slot_bases[pkg_ordinal],
            globals: layout.pkg_globals[pkg_ordinal].clone(),
            ..ProgramPackage::default()
        };

        let pkg_start = u32::try_from(program.objects.len()).expect("object pool fits u32");

        // 2a. Place this package's nominal type definitions.
        for td_raw in pkg.type_def_range.clone() {
            let td_idx = td_raw as usize;
            let (_, local_td) = &linked.type_defs[td_idx];
            let abs = program.objects.len();
            let obj_index = ObjectIndex::from_raw(abs);
            let type_tag = TypeTag::of_static_index(abs);
            let item_path = LocalName::new(local_td.namespace.clone(), local_td.name.clone());

            let object = match &local_td.decl {
                LocalTypeDecl::Class(cls) => {
                    program_pkg.classes.insert(item_path.clone(), obj_index);
                    Object::Class(Box::new(build_linked_class(item_path, cls, type_tag)))
                }
                LocalTypeDecl::Enum(enm) => {
                    program_pkg.enums.insert(item_path.clone(), obj_index);
                    Object::Enum(Box::new(build_linked_enum(item_path, enm, type_tag)))
                }
                LocalTypeDecl::Interface(iface) => {
                    program_pkg.interfaces.insert(item_path.clone(), obj_index);
                    Object::Interface(Box::new(build_linked_interface(item_path, iface, type_tag)))
                }
                LocalTypeDecl::RecursiveTypeAlias { definition } => {
                    program_pkg
                        .type_aliases
                        .insert(item_path.clone(), obj_index);
                    Object::TypeAlias(Box::new(TypeAliasDef {
                        path: item_path,
                        type_tag,
                        definition: anchor_provisional_realized(definition),
                        owner: HeapPtr::null(),
                    }))
                }
            };
            type_obj_map[td_idx] = obj_index;
            program.objects.push(object);
        }

        // 2b. Place this package's compiled functions and their fragments,
        // deduplicating `Object::GenericFunction` globally across the program.
        for fid_raw in pkg.func_range.clone() {
            let fid_idx = fid_raw as usize;
            let Some(CompiledLinkedFunc { function, fragment }) = compiled_funcs[fid_idx].take()
            else {
                continue;
            };

            let mut frag_index_map = Vec::with_capacity(fragment.len());
            let mut placed_frag_indices = Vec::with_capacity(fragment.len());
            for object in fragment {
                let abs = program.objects.len();
                if let Object::GenericFunction(generic) = &object
                    && let Some(existing) = intern.get_or_insert(generic, abs)
                {
                    frag_index_map.push(existing);
                    continue;
                }
                placed_frag_indices.push(abs);
                program.objects.push(object);
                frag_index_map.push(abs);
            }

            let fn_abs = program.objects.len();
            let fn_obj_index = ObjectIndex::from_raw(fn_abs);
            program.objects.push(Object::Function(Box::new(function)));
            func_obj_map[fid_idx] = Some(fn_obj_index);

            if let Some(slot) = layout.func_slots[fid_idx] {
                program.globals[slot.raw()] = ConstValue::Object(fn_obj_index);
            }

            func_relocations.push(FuncRelocation {
                fn_abs,
                placed_frag_indices,
                frag_index_map,
            });
        }

        let pkg_end = u32::try_from(program.objects.len()).expect("object pool fits u32");
        program_pkg.objects = pkg_start..pkg_end;
        if let Some(init_fid) = pkg.init_func {
            program_pkg.init = func_obj_map[init_fid.as_usize()];
        }
        packages.push(program_pkg);
    }

    // Phase 3: Rewrite provisional `ObjectIndex` operands and solve `SwitchTable`s
    // in every compiled function and its fragment objects (including nested lambdas).
    for reloc in &func_relocations {
        let remap_object = |index: &mut ObjectIndex| {
            let raw = index.raw();
            if raw < num_types {
                *index = type_obj_map[raw];
            } else {
                *index = ObjectIndex::from_raw(reloc.frag_index_map[raw - num_types]);
            }
        };
        for obj_abs in
            std::iter::once(reloc.fn_abs).chain(reloc.placed_frag_indices.iter().copied())
        {
            let object = &mut program.objects[ObjectIndex::from_raw(obj_abs)];
            visit_object_operands(object, |operand| {
                if let IndexOperand::Object(index) = operand {
                    remap_object(index);
                }
            });
            if let Object::Function(func) = object {
                for table in &mut func.bytecode.switch_tables {
                    let SwitchDispatch::Keys(keys) = &table.dispatch else {
                        unreachable!("unsolved switch table expected before finalization");
                    };
                    table.dispatch =
                        SwitchDispatch::solved(keys, |decl| TypeTag::of_static_index(decl.raw()));
                }
            }
        }
    }

    // Phase 4: Rewrite ALL provisional `TypeHead`s in ALL objects in parallel
    // to final `TypeHead::unresolved(TypeTag::of_static_index(abs))`.
    program.objects.0.par_iter_mut().for_each(|object| {
        let mut remap_head = |head: &mut TypeHead| {
            let td = head.operand().raw();
            *head = TypeHead::unresolved(TypeTag::of_static_index(type_obj_map[td].raw()));
        };
        visit_object_heads_mut(object, &mut remap_head);
    });

    // Phase 5: Backfill `Class::methods` + `cleanup` + `tags`, `Enum::tags`, and
    // `Interface::methods[].default` + `structural_default` using final `ObjectIndex`es.
    let build_tags = |bindings: &[baml_bcu::LocalTagEntry]| -> Vec<TagEntry> {
        bindings
            .iter()
            .filter_map(|binding| {
                let fn_obj = func_obj_map[binding.thunk.as_usize()]?;
                let tag_class = TypeHead::unresolved(TypeTag::of_static_index(
                    type_obj_map[binding.tag_class.as_usize()].raw(),
                ));
                Some(TagEntry {
                    tag_class,
                    builder: ClassMethodDef {
                        function: fn_obj,
                        function_ptr: HeapPtr::null(),
                    },
                })
            })
            .collect()
    };
    for (td_idx, (_, local_td)) in linked.type_defs.iter().enumerate() {
        match &local_td.decl {
            LocalTypeDecl::Class(cls) => {
                let Object::Class(class_obj) = &mut program.objects[type_obj_map[td_idx]] else {
                    unreachable!("class ObjectIndex must point to Object::Class");
                };
                for (method_name, method_fid) in &cls.methods {
                    let Some(fn_obj) = func_obj_map[method_fid.as_usize()] else {
                        continue;
                    };
                    class_obj.methods.insert(
                        method_name.clone(),
                        ClassMethodDef {
                            function: fn_obj,
                            function_ptr: HeapPtr::null(),
                        },
                    );
                }
                if let Some(cleanup_fid) = cls.cleanup
                    && let Some(fn_obj) = func_obj_map[cleanup_fid.as_usize()]
                {
                    class_obj.cleanup = Some(ClassMethodDef {
                        function: fn_obj,
                        function_ptr: HeapPtr::null(),
                    });
                }
                class_obj.tags = build_tags(&cls.tags);
                if let bex_vm_types::ClassBody::Fields(fields) = &mut class_obj.body {
                    for (decl_field, vm_field) in cls.fields.iter().zip(fields.iter_mut()) {
                        vm_field.tags = build_tags(&decl_field.tags);
                    }
                }
            }
            LocalTypeDecl::Enum(enm) => {
                let Object::Enum(enum_obj) = &mut program.objects[type_obj_map[td_idx]] else {
                    unreachable!("enum ObjectIndex must point to Object::Enum");
                };
                enum_obj.tags = build_tags(&enm.tags);
                for (decl_variant, vm_variant) in
                    enm.variants.iter().zip(enum_obj.variants.iter_mut())
                {
                    vm_variant.tags = build_tags(&decl_variant.tags);
                }
            }
            LocalTypeDecl::Interface(iface) => {
                let Object::Interface(iface_obj) = &mut program.objects[type_obj_map[td_idx]]
                else {
                    unreachable!("interface ObjectIndex must point to Object::Interface");
                };
                for (decl_method, obj_method) in
                    iface.methods.iter().zip(iface_obj.methods.iter_mut())
                {
                    obj_method.default = decl_method
                        .default
                        .and_then(|fid| func_obj_map[fid.as_usize()]);
                }
                if let Some((kind, methods)) = &iface.structural_default {
                    let emitted_methods: Vec<(baml_type::Name, ObjectIndex)> = methods
                        .iter()
                        .map(|(m, fid)| {
                            let fn_obj = func_obj_map[fid.as_usize()]
                                .expect("structural default native implementation was compiled");
                            (m.clone(), fn_obj)
                        })
                        .collect();
                    let method_ptrs = emitted_methods
                        .iter()
                        .map(|(m, _)| (m.clone(), HeapPtr::null()))
                        .collect();
                    iface_obj.structural_default = Some(StructuralDefault {
                        kind: *kind,
                        methods: emitted_methods,
                        method_ptrs,
                    });
                }
            }
            LocalTypeDecl::RecursiveTypeAlias { .. } => {}
        }
    }

    // Phase 6: Populate each package's `impl_rules` with final heads & object indices,
    // then canonicalize.
    let final_head = |id: &TypeDefId| {
        TypeHead::unresolved(TypeTag::of_static_index(type_obj_map[id.as_usize()].raw()))
    };
    for (owner_pkg, rule) in &linked.impl_rules {
        let interface_head = type_obj_map[rule.interface.as_usize()];
        let frame: Vec<bex_vm_types::TyTemplate> = (0..u32::try_from(rule.generic_arity)
            .expect("generic arity fits u32"))
            .map(bex_vm_types::TyTemplate::TypeArgRef)
            .collect();
        let mut methods = IndexMap::new();
        for (method_name, method_fid) in &rule.methods {
            let Some(fn_obj) = func_obj_map[method_fid.as_usize()] else {
                continue;
            };
            methods.insert(
                method_name.clone(),
                ProgramMethodImpl {
                    fqn: fn_obj,
                    frame: frame.clone(),
                },
            );
        }
        let for_ty_pattern = rule.for_ty_pattern.map_heads(&mut |id| final_head(id));
        let generic_param_bounds = rule
            .generic_param_bounds
            .iter()
            .map(|bounds| {
                bounds
                    .iter()
                    .map(|bound| anchor_final_bound(bound, &type_obj_map))
                    .collect()
            })
            .collect();
        let interface_args = rule
            .interface_args
            .iter()
            .map(|arg| arg.map_heads(&mut |id| final_head(id)))
            .collect();
        let interface_assoc = rule
            .interface_assoc
            .iter()
            .map(|(name, ty)| (name.clone(), ty.map_heads(&mut |id| final_head(id))))
            .collect();

        packages[owner_pkg.as_usize()]
            .impl_rules
            .entry(interface_head)
            .or_default()
            .push(ProgramImplRule {
                interface_head,
                for_ty_pattern,
                generic_param_bounds,
                interface_args,
                interface_assoc,
                methods,
                field_links: rule.field_links.clone(),
            });
    }
    for package in &mut packages {
        package.canonicalize_impl_rules();
    }

    // Phase 7: Populate `interface_blob` and BEP-085 `metadata` per package.
    //
    // `compilation_unit_hash` is derived strictly from this package's own
    // interface digest (which already commits to its claimed identity, compiler
    // version, and direct dependency interfaces), its claimed version and its own O0 `.bcu` module
    // payload digest (+ `opt`) — preserving BEP-085 per-package isolation with
    // zero whole-pool cloning.
    for (pkg, program_pkg) in linked.packages.iter().zip(packages.iter_mut()) {
        program_pkg.interface_blob = match pkg.kind {
            PackageKind::Language(_) => Vec::new(),
            PackageKind::Ordinary => pkg.meta.encode_artifact().map_err(|err| {
                LoweringError::Internal(format!(
                    "encoding interface blob for `{}`: {err}",
                    pkg.display_name
                ))
            })?,
        };

        let package_interface = PackageInterfaceHash(pkg.meta_digest);
        let mut hasher =
            CompilationUnitHasher::new(package_interface, pkg.claimed_version.as_deref());
        borsh::BorshSerialize::serialize(&(pkg.module_digest, opt.as_u8()), &mut hasher)
            .unwrap_or_else(|_| unreachable!("hashing package module digest cannot fail"));

        let mut dependencies = Vec::new();
        for edge in &pkg.edges {
            let reached = PackageInterfaceHash(linked.package(edge.target).meta_digest);
            if !dependencies.contains(&reached) {
                dependencies.push(reached);
            }
        }
        program_pkg.metadata = Some(PackageMetadata {
            compilation_unit_hash: hasher.finish(),
            package_interface,
            dependencies,
            claimed: baml_base::PackageClaim {
                identity: pkg.meta.claimed.clone(),
                version: pkg.claimed_version.clone(),
            },
            compiler_version: pkg.meta.compiler_version.clone(),
        });
    }

    program.packages = packages;
    program.init_order = linked.init_order.iter().map(|pkg| pkg.raw()).collect();
    program.root = linked.root_package.raw();

    if cfg!(any(debug_assertions, test))
        && let Err(err) = program.validate()
    {
        panic!("emit_linked_program produced invalid Program: {err}");
    }

    Ok(program)
}

// ============================================================================
// Layout & Symbol Precomputation
// ============================================================================

struct LinkedEmitLayout {
    total_slots: usize,
    pkg_slot_bases: Vec<GlobalIndex>,
    pkg_globals: Vec<IndexMap<DeclPath, u32>>,
    func_slots: Vec<Option<GlobalIndex>>,
    global_slots: Vec<GlobalIndex>,
    func_identities: Vec<FunctionIdentity>,
    func_display_names: Vec<String>,
    equals_driver: Option<FuncId>,
    deep_copy_func: Option<FuncId>,
    builtin_effects: Vec<Option<&'static escape::Effect>>,
    escape_summaries: Vec<Option<escape::Summary>>,
}

struct LinkedEscapeOracle<'a> {
    linked: &'a LinkedMirProgram,
    equals_driver: Option<FuncId>,
    builtin_effects: &'a [Option<&'static escape::Effect>],
}

impl EscapeOracle for LinkedEscapeOracle<'_> {
    fn class_may_finalize(&self, class: TypeDefId) -> bool {
        match &self.linked.type_def(class).1.decl {
            LocalTypeDecl::Class(cls) => cls.cleanup.is_some(),
            _ => true,
        }
    }

    fn field_is_immutable(&self, class: TypeDefId, field: usize) -> bool {
        match &self.linked.type_def(class).1.decl {
            LocalTypeDecl::Class(cls) => cls
                .fields
                .get(field)
                .is_some_and(|f| escape::field_ty_is_immutable(&f.ty)),
            _ => false,
        }
    }

    fn field_has_primitive_map_keys(&self, class: TypeDefId, field: usize) -> bool {
        match &self.linked.type_def(class).1.decl {
            LocalTypeDecl::Class(cls) => cls
                .fields
                .get(field)
                .is_some_and(|f| escape::field_ty_has_primitive_map_keys(&f.ty)),
            _ => false,
        }
    }

    fn builtin_effect(&self, func: FuncId) -> Option<&'static escape::Effect> {
        self.builtin_effects.get(func.as_usize()).copied().flatten()
    }

    fn is_equals_equals(&self, func: FuncId) -> bool {
        self.equals_driver == Some(func)
    }

    fn is_bytecode_function(&self, func: FuncId) -> bool {
        matches!(
            self.linked.func(func).1.body.kind,
            MirFunctionKind::Bytecode(_)
        )
    }
}

impl LinkedEmitLayout {
    fn build(linked: &LinkedMirProgram, opt: OptLevel) -> Self {
        // Precompute the P × P shortest edge-spelling matrix once (one BFS per
        // source package) and precompute every function's identity & display
        // name in parallel so no call site ever re-runs BFS or bound sorting.
        let edge_spellings = EdgeSpellingMatrix::build(linked);
        let (func_identities, func_display_names): (Vec<FunctionIdentity>, Vec<String>) = linked
            .funcs
            .par_iter()
            .map(|(owner, lf)| {
                let identity = linked_func_identity(linked, &edge_spellings, *owner, &lf.key);
                let pkg_name = &linked.package(*owner).display_name;
                let display = identity.render(Some(pkg_name));
                (identity, display)
            })
            .unzip();

        let mut total_slots = 0usize;
        let mut pkg_slot_bases = Vec::with_capacity(linked.packages.len());
        let mut pkg_globals = Vec::with_capacity(linked.packages.len());
        let mut func_slots = vec![None; linked.funcs.len()];
        let mut global_slots = vec![GlobalIndex::from_raw(0); linked.globals.len()];

        for pkg in &linked.packages {
            let slot_base = total_slots;
            pkg_slot_bases.push(GlobalIndex::from_raw(slot_base));
            let mut globals_map: IndexMap<DeclPath, u32> = IndexMap::new();

            // 1. Declared functions & interface bodies.
            for fid_raw in pkg.func_range.clone() {
                let fid_idx = fid_raw as usize;
                let (_, lf) = &linked.funcs[fid_idx];
                if !is_callable_mir_func(&lf.body) {
                    continue;
                }
                let Some(decl_path) = decl_path_from_identity(&func_identities[fid_idx]) else {
                    continue;
                };
                let slot = total_slots;
                total_slots += 1;
                func_slots[fid_idx] = Some(GlobalIndex::from_raw(slot));
                let ordinal = u32::try_from(slot - slot_base).expect("package slots fit u32");
                globals_map.insert(decl_path, ordinal);
            }

            // 2. Top-level `let`/`const` globals.
            for gid_raw in pkg.global_range.clone() {
                let gid_idx = gid_raw as usize;
                let (_, local_global) = &linked.globals[gid_idx];
                let slot = total_slots;
                total_slots += 1;
                global_slots[gid_idx] = GlobalIndex::from_raw(slot);
                let ordinal = u32::try_from(slot - slot_base).expect("package slots fit u32");
                let path = DeclPath::Let(LocalName::new(
                    local_global.namespace.clone(),
                    local_global.name.clone(),
                ));
                globals_map.insert(path, ordinal);
            }

            // 3. Tail slots: global initializer helpers, `$init`, and optional `test_init`.
            for &(init_fn_id, _) in &pkg.global_init_order {
                let slot = total_slots;
                total_slots += 1;
                func_slots[init_fn_id.as_usize()] = Some(GlobalIndex::from_raw(slot));
            }
            if let Some(init_fn_id) = pkg.init_func {
                let slot = total_slots;
                total_slots += 1;
                func_slots[init_fn_id.as_usize()] = Some(GlobalIndex::from_raw(slot));
            }
            if let Some(test_init_id) = pkg.test_init {
                let slot = total_slots;
                total_slots += 1;
                func_slots[test_init_id.as_usize()] = Some(GlobalIndex::from_raw(slot));
            }

            pkg_globals.push(globals_map);
        }

        // Locate well-known `baml` prelude functions once.
        let mut equals_driver = None;
        let mut deep_copy_func = None;
        if let Some(baml_pkg) = linked
            .packages
            .iter()
            .find(|p| p.kind == PackageKind::Language(LangPackage::Baml))
        {
            for fid_raw in baml_pkg.func_range.clone() {
                let (_, lf) = &linked.funcs[fid_raw as usize];
                if let FuncKey::Free(wire) = &lf.key {
                    let ns = wire.namespace();
                    let name = wire.name().as_str();
                    if ns.len() == 1 && ns[0].as_str() == "ops" && name == "equals_equals" {
                        equals_driver = Some(FuncId::new(fid_raw));
                    } else if ns.is_empty() && name == "deep_copy" {
                        deep_copy_func = Some(FuncId::new(fid_raw));
                    }
                }
            }
        }

        // Precompute Salsa-free interprocedural escape summaries once when
        // optimization is enabled (`opt != OptLevel::Zero`).
        let (builtin_effects, escape_summaries) = if opt == OptLevel::Zero {
            (Vec::new(), Vec::new())
        } else {
            let builtin_effects: Vec<Option<&'static escape::Effect>> = linked
                .funcs
                .iter()
                .map(|(_, lf)| match &lf.body.kind {
                    MirFunctionKind::Builtin {
                        kind: BuiltinKind::Vm,
                        native_key__vm_only: Some(key),
                        ..
                    } => escape::lookup_effect(key),
                    _ => None,
                })
                .collect();
            let oracle = LinkedEscapeOracle {
                linked,
                equals_driver,
                builtin_effects: &builtin_effects,
            };
            let summaries = escape::compute_linked_summaries(
                linked.funcs.len(),
                |fid| Some(&linked.func(fid).1.body),
                &oracle,
            );
            (builtin_effects, summaries)
        };

        Self {
            total_slots,
            pkg_slot_bases,
            pkg_globals,
            func_slots,
            global_slots,
            func_identities,
            func_display_names,
            equals_driver,
            deep_copy_func,
            builtin_effects,
            escape_summaries,
        }
    }
}

fn is_callable_mir_func(mir: &MirFunction) -> bool {
    match &mir.kind {
        MirFunctionKind::Bytecode(_) => true,
        MirFunctionKind::Builtin { kind, .. } => {
            matches!(kind, BuiltinKind::Io | BuiltinKind::Vm)
        }
    }
}

struct CompiledLinkedFunc {
    function: Function,
    fragment: ObjectPool,
}

struct FuncRelocation {
    fn_abs: usize,
    placed_frag_indices: Vec<usize>,
    frag_index_map: Vec<usize>,
}

// ============================================================================
// Per-Function Parallel Compilation
// ============================================================================

fn compile_linked_func(
    linked: &LinkedMirProgram,
    layout: &LinkedEmitLayout,
    pkg_idx: PackageIdx,
    func_id: FuncId,
    lf: &baml_bcu::LocalFunc,
    objects_base: usize,
    opt: OptLevel,
) -> Option<CompiledLinkedFunc> {
    let callee = InlineCallee::Func(func_id);
    let identity = layout.func_identities[func_id.as_usize()].clone();
    let source_file = lf
        .file
        .map(|fid| linked.file(fid).path.clone())
        .unwrap_or_default();

    let mut fragment = ObjectPool::default();
    let mut compiled = match &lf.body.kind {
        MirFunctionKind::Bytecode(body) => {
            let mut target = LinkedEmitTarget {
                linked,
                layout,
                pkg_idx,
            };
            let empty_spawn = HashSet::new();
            let lambda_info = compile_linked_lambdas(
                &mut target,
                &callee,
                &lf.body.lambdas,
                Some(body),
                &empty_spawn,
                &source_file,
                &mut fragment,
                objects_base,
                opt,
            );
            let lambda_object_indices: Vec<usize> =
                lambda_info.iter().map(|(idx, _)| *idx).collect();
            let lambda_names: Vec<String> =
                lambda_info.iter().map(|(_, name)| name.clone()).collect();
            let type_param_names: &[String] = lf
                .body
                .signature
                .as_ref()
                .map_or(&[], |sig| sig.type_param_names.as_slice());
            let buffers = EmitBuffers {
                objects: &mut fragment,
                objects_base,
                lambda_object_indices: &lambda_object_indices,
                lambda_names: &lambda_names,
                spawn_capture_indices: &empty_spawn,
                type_param_names,
            };
            let mut function = compile_mir_function_with(
                body,
                &lf.body.inline_scopes,
                lf.body.arity,
                identity,
                lf.body.span,
                &mut target,
                buffers,
                opt,
            );
            function.source_file = source_file;
            function
        }
        MirFunctionKind::Builtin {
            kind,
            native_key__vm_only: native_key,
            ..
        } => {
            let native_path = native_key.as_deref().unwrap_or("");
            builtin_emit_function(*kind, identity, native_path, lf.body.arity)?
        }
    };

    let is_stdlib = matches!(
        linked.packages[pkg_idx.as_usize()].kind,
        PackageKind::Language(_)
    );
    attach_linked_function_metadata(&lf.body, is_stdlib, &mut compiled);
    Some(CompiledLinkedFunc {
        function: compiled,
        fragment,
    })
}

#[expect(clippy::too_many_arguments)]
fn compile_linked_lambdas(
    target: &mut LinkedEmitTarget<'_>,
    parent_callee: &InlineCallee,
    lambdas: &[MirFunction],
    parent_body: Option<&MirFunctionBody>,
    parent_spawn_capture_indices: &HashSet<usize>,
    source_file: &str,
    objects: &mut ObjectPool,
    objects_base: usize,
    opt: OptLevel,
) -> Vec<(usize, String)> {
    let capture_infos = parent_body.map_or_else(
        || vec![LambdaCaptureInfo::default(); lambdas.len()],
        |body| collect_lambda_capture_infos(body, lambdas.len(), parent_spawn_capture_indices),
    );
    let mut result = Vec::with_capacity(lambdas.len());
    for (lambda_idx, lambda) in lambdas.iter().enumerate() {
        let capture_info = capture_infos.get(lambda_idx).cloned().unwrap_or_default();
        let (kind, ordinal) = lambda
            .synthetic
            .expect("lambda MirFunction carries synthetic identity metadata");
        let lambda_callee = InlineCallee::synthetic(parent_callee.clone(), kind, ordinal);
        let identity = linked_inline_callee_identity(target.linked, target.layout, &lambda_callee);
        let lambda_name = identity.render(None);
        let obj_idx = match &lambda.kind {
            MirFunctionKind::Bytecode(body) => {
                let nested_info = compile_linked_lambdas(
                    target,
                    &lambda_callee,
                    &lambda.lambdas,
                    Some(body),
                    &capture_info.spawn_capture_indices,
                    source_file,
                    objects,
                    objects_base,
                    opt,
                );
                let nested_obj_indices: Vec<usize> =
                    nested_info.iter().map(|(idx, _)| *idx).collect();
                let nested_names: Vec<String> =
                    nested_info.iter().map(|(_, name)| name.clone()).collect();
                let lambda_type_params: &[String] = lambda
                    .signature
                    .as_ref()
                    .map_or(&[], |sig| sig.type_param_names.as_slice());
                let buffers = EmitBuffers {
                    objects,
                    objects_base,
                    lambda_object_indices: &nested_obj_indices,
                    lambda_names: &nested_names,
                    spawn_capture_indices: &capture_info.spawn_capture_indices,
                    type_param_names: lambda_type_params,
                };
                let mut f = compile_mir_function_with(
                    body,
                    &lambda.inline_scopes,
                    lambda.arity,
                    identity,
                    lambda.span,
                    target,
                    buffers,
                    opt,
                );
                f.source_file = source_file.to_string();
                if let Some(sig) = &lambda.signature {
                    apply_linked_signature_metadata(&mut f, sig);
                }
                let idx = objects_base + objects.len();
                objects.push(Object::Function(Box::new(f)));
                idx
            }
            MirFunctionKind::Builtin { .. } => continue,
        };
        result.push((obj_idx, lambda_name));
    }
    result
}

// ============================================================================
// Salsa-Free `EmitTarget` Implementation
// ============================================================================

struct LinkedEmitTarget<'a> {
    linked: &'a LinkedMirProgram,
    layout: &'a LinkedEmitLayout,
    pkg_idx: PackageIdx,
}

impl LinkedEmitTarget<'_> {
    fn resolve_place_type(&self, body: &MirFunctionBody, place: &Place) -> Option<RuntimeTy> {
        match place {
            Place::Local(local) | Place::Deref(baml_bcu::mir::CellId::Local(local)) => {
                body.locals.get(local.0).map(|decl| decl.ty.clone())
            }
            Place::Capture(idx) | Place::Deref(baml_bcu::mir::CellId::Capture(idx)) => body
                .captures
                .get(*idx)
                .map(|ty| ty.clone().unwrap_or(RuntimeTy::Unknown)),
            Place::Field { base, field } => {
                let base_ty = self.resolve_place_type(body, base)?;
                match base_ty {
                    RuntimeTy::Class(td_id, _) => {
                        let (_, td) = self.linked.type_def(td_id);
                        match &td.decl {
                            LocalTypeDecl::Class(cls) => {
                                cls.fields.get(*field).map(|f| f.ty.clone())
                            }
                            _ => None,
                        }
                    }
                    RuntimeTy::Tuple(slots) => slots.get(*field).cloned(),
                    _ => None,
                }
            }
            Place::Index { base, .. } => {
                let base_ty = self.resolve_place_type(body, base)?;
                match base_ty {
                    RuntimeTy::List(inner) => Some(*inner),
                    RuntimeTy::Map { value, .. } => Some(*value),
                    _ => None,
                }
            }
        }
    }
}

impl EmitTarget for LinkedEmitTarget<'_> {
    fn resolve_span(&self, span: BcuSpan) -> Option<Span> {
        Some(Span::new(
            FileId::new(span.file.raw()),
            text_size::TextRange::new(span.start.into(), span.end.into()),
        ))
    }

    fn line_starts_of(&self, span: Span) -> &[u32] {
        static EMPTY: [u32; 1] = [0];
        self.linked
            .files
            .get(span.file_id.as_u32() as usize)
            .map_or(&EMPTY, |f| f.line_starts.as_slice())
    }

    fn inline_frame_info(&mut self, scope: &InlineScope) -> InlineFrameInfo {
        let root_fid = scope.callee.root_func();
        let (callee_pkg, callee_lf) = self.linked.func(root_fid);
        let source_file = callee_lf
            .file
            .map(|fid| self.linked.file(fid).path.clone())
            .unwrap_or_default();
        let package = (*callee_pkg != self.pkg_idx)
            .then(|| self.linked.package(*callee_pkg).display_name.clone());
        let function = linked_inline_callee_identity(self.linked, self.layout, &scope.callee);
        InlineFrameInfo {
            function,
            package,
            source_file,
        }
    }

    fn anchor_template(&mut self, template: &TyTemplate) -> bex_vm_types::TyTemplate {
        anchor_provisional_template(template)
    }

    fn anchor_realized(&mut self, ty: &RealizedTy) -> bex_vm_types::RealizedTy {
        anchor_provisional_realized(ty)
    }

    fn spell_template(&self, template: &TyTemplate) -> String {
        let renderer = LinkedTyRenderer(self.linked);
        template.to_display_ty().render_with(&renderer)
    }

    fn spell_realized(&self, ty: &RealizedTy) -> String {
        let renderer = LinkedTyRenderer(self.linked);
        Ty::from(ty).render_with(&renderer)
    }

    fn class_object(&mut self, class: TypeDefId) -> (ObjectIndex, String) {
        (
            ObjectIndex::from_raw(class.as_usize()),
            linked_type_display_name(self.linked, class),
        )
    }

    fn class_type_test_object(&mut self, class: TypeDefId) -> (ObjectIndex, String) {
        self.class_object(class)
    }

    fn enum_object(&mut self, enum_id: TypeDefId) -> (ObjectIndex, String) {
        (
            ObjectIndex::from_raw(enum_id.as_usize()),
            linked_type_display_name(self.linked, enum_id),
        )
    }

    fn enum_type_test_object(&mut self, enum_id: TypeDefId) -> (ObjectIndex, String) {
        self.enum_object(enum_id)
    }

    fn enum_variant_name(&self, enum_id: TypeDefId, index: u32) -> String {
        let (_, td) = self.linked.type_def(enum_id);
        match &td.decl {
            LocalTypeDecl::Enum(enm) => enm
                .variants
                .get(usize::try_from(index).expect("u32 fits usize"))
                .map(|v| v.name.to_string())
                .unwrap_or_else(|| {
                    panic!(
                        "internal error: `{}` declares no variant #{index}",
                        linked_type_display_name(self.linked, enum_id)
                    )
                }),
            _ => unreachable!("TypeDefId({}) is not an enum", enum_id.raw()),
        }
    }

    fn class_field_name(&self, class: TypeDefId, field_idx: usize) -> Option<String> {
        let (_, td) = self.linked.type_def(class);
        match &td.decl {
            LocalTypeDecl::Class(cls) => cls.fields.get(field_idx).map(|f| f.name.to_string()),
            _ => None,
        }
    }

    fn resolve_place_field_name(
        &self,
        body: &MirFunctionBody,
        base: &Place,
        field_idx: usize,
    ) -> Option<String> {
        let RuntimeTy::Class(td_id, _) = self.resolve_place_type(body, base)? else {
            return None;
        };
        self.class_field_name(td_id, field_idx)
    }

    fn place_is_tuple(&self, body: &MirFunctionBody, place: &Place) -> bool {
        matches!(
            self.resolve_place_type(body, place),
            Some(RuntimeTy::Tuple(_))
        )
    }

    fn resolve_switch_key(&mut self, key: MirSwitchKey) -> SwitchKey {
        match key {
            MirSwitchKey::Int(value) => SwitchKey::Kind(value),
            MirSwitchKey::Class(class) => {
                SwitchKey::Declaration(ObjectIndex::from_raw(class.as_usize()))
            }
        }
    }

    fn global_slot(&mut self, global: GlobalId) -> (GlobalIndex, String) {
        (
            self.layout.global_slots[global.as_usize()],
            linked_global_display_name(self.linked, global),
        )
    }

    fn global_initializer_call(&mut self, init_id: FuncId) -> (GlobalIndex, String) {
        let slot = self.layout.func_slots[init_id.as_usize()].unwrap_or_else(|| {
            unreachable!("global initializer FuncId({}) not slotted", init_id.raw())
        });
        let (_, lf) = self.linked.func(init_id);
        let global_name = match lf.key {
            FuncKey::GlobalInit(gid) => linked_global_display_name(self.linked, gid),
            _ => unreachable!(
                "GlobalInitializer FuncId({}) is not a GlobalInit",
                init_id.raw()
            ),
        };
        (slot, bex_vm_types::init_let_helper_name(&global_name))
    }

    fn try_function_slot(&mut self, func: FuncId) -> Option<(GlobalIndex, String)> {
        let slot = self.layout.func_slots[func.as_usize()]?;
        Some((
            slot,
            self.layout.func_display_names[func.as_usize()].clone(),
        ))
    }

    fn function_slot(&mut self, func: FuncId, what: &str) -> (GlobalIndex, String) {
        self.try_function_slot(func).unwrap_or_else(|| {
            panic!(
                "{what}: {}",
                self.layout.func_display_names[func.as_usize()]
            )
        })
    }

    fn is_io_function(&self, func: FuncId) -> bool {
        matches!(
            self.linked.func(func).1.body.kind,
            MirFunctionKind::Builtin {
                kind: BuiltinKind::Io,
                ..
            }
        )
    }

    fn is_hooked_function(&self, func: FuncId) -> bool {
        self.linked.func(func).1.body.has_trace_hook
    }

    fn is_equals_driver(&self, func: FuncId) -> bool {
        self.layout.equals_driver == Some(func)
    }

    fn deep_copy_function(&mut self) -> (GlobalIndex, String) {
        let dc = self.layout.deep_copy_func.unwrap_or_else(|| {
            panic!("internal compiler error: the stdlib exports no `baml.deep_copy`")
        });
        self.function_slot(dc, "undefined function")
    }

    fn current_package_ordinal(&self) -> usize {
        self.pkg_idx.as_usize()
    }

    fn escape_facts(
        &self,
        body: &MirFunctionBody,
        arity: usize,
        opt: OptLevel,
    ) -> Option<escape::EscapeFacts> {
        if opt == OptLevel::Zero {
            return None;
        }
        let oracle = LinkedEscapeOracle {
            linked: self.linked,
            equals_driver: self.layout.equals_driver,
            builtin_effects: &self.layout.builtin_effects,
        };
        Some(escape::analyze_with_oracle(
            &oracle,
            &self.layout.escape_summaries,
            body,
            arity,
        ))
    }
}

// ============================================================================
// Provisional & Final Head Anchoring + Declaration Builders
// ============================================================================

fn provisional_head(id: TypeDefId) -> TypeHead {
    TypeHead::unresolved_operand(ObjectIndex::from_raw(id.as_usize()))
}

fn anchor_provisional_template(ty: &TyTemplate) -> bex_vm_types::TyTemplate {
    ty.map_heads(&mut |id: &TypeDefId| provisional_head(*id))
}

fn anchor_provisional_runtime_ty(ty: &RuntimeTy) -> bex_vm_types::RuntimeTy {
    ty.map_heads(&mut |id: &TypeDefId| provisional_head(*id))
}

fn anchor_provisional_realized(ty: &RealizedTy) -> bex_vm_types::RealizedTy {
    ty.map_heads(&mut |id: &TypeDefId| provisional_head(*id))
}

fn anchor_provisional_interface(iface: &RuntimeInterface) -> bex_vm_types::RuntimeInterface {
    iface.map_heads(&mut |id: &TypeDefId| provisional_head(*id))
}

fn anchor_provisional_bound(bound: &RuntimeInterfaceBound) -> InterfaceBound {
    InterfaceBound {
        interface: provisional_head(bound.interface),
        args: bound.args.iter().map(anchor_provisional_template).collect(),
        assoc: bound
            .assoc
            .iter()
            .map(|(name, ty)| (name.clone(), anchor_provisional_template(ty)))
            .collect(),
    }
}

fn anchor_final_bound(
    bound: &RuntimeInterfaceBound,
    type_obj_map: &[ObjectIndex],
) -> InterfaceBound {
    let final_head = |id: &TypeDefId| {
        TypeHead::unresolved(TypeTag::of_static_index(type_obj_map[id.as_usize()].raw()))
    };
    InterfaceBound {
        interface: final_head(&bound.interface),
        args: bound
            .args
            .iter()
            .map(|arg| arg.map_heads(&mut |id| final_head(id)))
            .collect(),
        assoc: bound
            .assoc
            .iter()
            .map(|(name, ty)| (name.clone(), ty.map_heads(&mut |id| final_head(id))))
            .collect(),
    }
}

fn build_linked_class(path: LocalName, cls: &LocalClassDecl, type_tag: TypeTag) -> Class {
    let fields = cls
        .fields
        .iter()
        .map(|f| ClassField {
            name: f.name.to_string(),
            field_type: anchor_provisional_runtime_ty(&f.ty),
            field_template: anchor_provisional_template(&f.template),
            description: f.description.clone(),
            alias: f.alias.clone(),
            docstring: f.docstring.clone(),
            other: IndexMap::new(),
            skip: f.skip,
            stream_done: f.stream_done,
            must_exist: f.must_exist,
            json_rename: f.json_rename.clone(),
            json_flatten: f.json_flatten,
            json_fallback: f.json_fallback,
            json_omit_null: f.json_omit_null,
            redact: f.redact,
            runtime_type: None,
            tags: Vec::new(),
        })
        .collect::<Vec<_>>();
    let body = match cls.rust_type__vm_only {
        Some(kind) => {
            debug_assert!(fields.is_empty(), "a rust class declared fields");
            bex_vm_types::ClassBody::RustType(kind)
        }
        None => bex_vm_types::ClassBody::Fields(fields),
    };
    Class {
        path,
        body,
        description: cls.description.clone(),
        alias: cls.alias.clone(),
        docstring: cls.docstring.clone(),
        other: IndexMap::new(),
        stream_done: cls.stream_done,
        redact: cls.redact,
        is_panic: cls.is_panic,
        declared_crossing: cls.declared_crossing,
        media: cls.media,
        type_tag,
        cleanup: None,
        methods: IndexMap::new(),
        generic_param_count: cls.generic_param_count as usize,
        owner: bex_vm_types::types::Owner::anonymous(),
        tags: Vec::new(),
        telemetry_definition: bex_vm_types::DefinitionCell::default(),
    }
}

fn build_linked_enum(path: LocalName, enm: &LocalEnumDecl, type_tag: TypeTag) -> Enum {
    let variants = enm
        .variants
        .iter()
        .map(|v| EnumVariant {
            name: v.name.to_string(),
            description: v.description.clone(),
            alias: v.alias.clone(),
            docstring: v.docstring.clone(),
            other: IndexMap::new(),
            skip: v.skip,
            json_rename: v.json_rename.clone(),
            tags: Vec::new(),
        })
        .collect();
    Enum {
        path,
        type_tag,
        variants,
        description: enm.description.clone(),
        alias: enm.alias.clone(),
        docstring: enm.docstring.clone(),
        other: IndexMap::new(),
        tags: Vec::new(),
        owner: bex_vm_types::types::Owner::anonymous(),
        telemetry_definition: bex_vm_types::DefinitionCell::default(),
        shared_variants: Box::default(),
    }
}

fn build_linked_interface(
    path: LocalName,
    iface: &LocalInterfaceDecl,
    type_tag: TypeTag,
) -> InterfaceDef {
    InterfaceDef {
        type_tag,
        path,
        structural_default: None,
        in_class_only: iface.in_class_only,
        args: iface
            .args
            .iter()
            .map(|(name, bounds)| {
                (
                    name.clone(),
                    bounds.iter().map(anchor_provisional_interface).collect(),
                )
            })
            .collect(),
        requires: iface
            .requires
            .iter()
            .map(anchor_provisional_interface)
            .collect(),
        assoc: iface
            .assoc
            .iter()
            .filter_map(|(name, bound)| {
                bound
                    .as_ref()
                    .map(|b| (name.clone(), anchor_provisional_interface(b)))
            })
            .collect(),
        assoc_count: u16::try_from(iface.assoc.len()).expect("interface assoc count fits u16"),
        fields: iface
            .fields
            .iter()
            .map(|f| InterfaceFieldDef {
                name: f.name.clone(),
                ty: anchor_provisional_runtime_ty(&f.ty),
                docstring: f.docstring.clone(),
            })
            .collect(),
        methods: iface
            .methods
            .iter()
            .map(|m| InterfaceMethodDef {
                name: m.name.clone(),
                args: m.args.iter().map(anchor_provisional_runtime_ty).collect(),
                kwargs: m
                    .kwargs
                    .iter()
                    .map(|(name, ty)| (name.clone(), anchor_provisional_runtime_ty(ty)))
                    .collect(),
                returns: anchor_provisional_runtime_ty(&m.returns),
                errors: anchor_provisional_runtime_ty(&m.errors),
                default: None,
                default_fn: HeapPtr::null(),
            })
            .collect(),
        owner: HeapPtr::null(),
    }
}

fn apply_linked_signature_metadata(f: &mut Function, sig: &RuntimeSignature) {
    f.param_names.clone_from(&sig.param_names);
    f.param_types = sig
        .param_types
        .iter()
        .map(anchor_provisional_template)
        .collect();
    f.param_has_default.clone_from(&sig.param_has_default);
    f.return_type = anchor_provisional_template(&sig.return_type);
    f.throws_type = anchor_provisional_template(&sig.throws_type);
    f.docstring.clone_from(&sig.docstring);
    f.display_type_params.clone_from(&sig.display_type_params);
    f.type_param_names.clone_from(&sig.type_param_names);
    f.generic_param_bounds = sig
        .generic_param_bounds
        .iter()
        .map(|bounds| bounds.iter().map(anchor_provisional_bound).collect())
        .collect();
    f.display_param_types.clone_from(&sig.display_param_types);
    f.display_return_type.clone_from(&sig.display_return_type);
}

fn attach_linked_function_metadata(mir: &MirFunction, is_stdlib: bool, compiled_fn: &mut Function) {
    if let Some(sig) = &mir.signature {
        apply_linked_signature_metadata(compiled_fn, sig);
    }
    compiled_fn.trace_passthrough =
        mir.trace_passthrough || (is_stdlib && crate::is_heap_op_wrapper(mir));
    compiled_fn.origin = match mir.origin {
        baml_bcu::mir::FunctionOrigin::UserDefined => FunctionOrigin::UserDefined,
        baml_bcu::mir::FunctionOrigin::Companion => FunctionOrigin::Companion,
        baml_bcu::mir::FunctionOrigin::Internal => FunctionOrigin::Internal,
        baml_bcu::mir::FunctionOrigin::Builtin => FunctionOrigin::Builtin,
        baml_bcu::mir::FunctionOrigin::AutoDerive => FunctionOrigin::AutoDerive,
    };
    compiled_fn.body_meta = mir.body_meta.map(|meta| match meta {
        baml_bcu::mir::FunctionMeta::Llm => FunctionMeta::Llm,
        baml_bcu::mir::FunctionMeta::ModelInvoke => FunctionMeta::ModelInvoke,
    });
}

// ============================================================================
// Identities, DeclPaths, Edge Paths, and Display Renderers (100% Salsa-Free)
// ============================================================================

/// Precomputed `P × P` matrix of shortest edge paths between packages in
/// `linked.packages`, breaking ties by edge name — mirrors
/// `baml_compiler2_hir::package::edge_spelling` via one BFS per source package.
struct EdgeSpellingMatrix {
    num_packages: usize,
    paths: Vec<Option<EdgePath>>,
}

impl EdgeSpellingMatrix {
    fn build(linked: &LinkedMirProgram) -> Self {
        let n = linked.packages.len();
        let mut paths = vec![None; n * n];
        // Pre-sort each package's outgoing edges once.
        let sorted_edges: Vec<Vec<(Name, PackageIdx)>> = linked
            .packages
            .iter()
            .map(|pkg| {
                let mut edges: Vec<(Name, PackageIdx)> = pkg
                    .edges
                    .iter()
                    .map(|e| (e.name.clone(), e.target))
                    .collect();
                edges.sort_by(|left, right| left.0.as_str().cmp(right.0.as_str()));
                edges
            })
            .collect();

        let mut parents: Vec<Option<(usize, Name)>> = Vec::with_capacity(n);
        let mut queue: VecDeque<usize> = VecDeque::with_capacity(n);
        for owner in 0..n {
            paths[owner * n + owner] = Some(EdgePath::own());
            parents.clear();
            parents.resize(n, None);
            queue.clear();
            queue.push_back(owner);
            while let Some(current) = queue.pop_front() {
                for (edge_name, target_idx) in &sorted_edges[current] {
                    let target = target_idx.as_usize();
                    if target == owner || parents[target].is_some() {
                        continue;
                    }
                    parents[target] = Some((current, edge_name.clone()));
                    queue.push_back(target);
                }
            }
            for target in 0..n {
                if target == owner || parents[target].is_none() {
                    continue;
                }
                let mut hops = Vec::new();
                let mut child = target;
                while let Some((parent, edge_name)) = &parents[child] {
                    hops.push(edge_name.clone());
                    child = *parent;
                }
                debug_assert_eq!(child, owner);
                hops.reverse();
                paths[owner * n + target] = Some(EdgePath(hops));
            }
        }
        Self {
            num_packages: n,
            paths,
        }
    }

    fn get(&self, linked: &LinkedMirProgram, owner: PackageIdx, target: PackageIdx) -> EdgePath {
        self.paths[owner.as_usize() * self.num_packages + target.as_usize()]
            .clone()
            .unwrap_or_else(|| {
                panic!(
                    "package `{}` names package `{}`, which no edge path from it reaches",
                    linked.package(owner).display_name,
                    linked.package(target).display_name,
                )
            })
    }
}

fn located_type_head(
    linked: &LinkedMirProgram,
    edge_spellings: &EdgeSpellingMatrix,
    owner: PackageIdx,
    id: TypeDefId,
) -> PathName {
    let (target_pkg, td) = linked.type_def(id);
    PathName::qualified(
        edge_spellings.get(linked, owner, *target_pkg),
        td.namespace.clone(),
        td.name.clone(),
    )
}

fn build_impl_body_key(
    linked: &LinkedMirProgram,
    edge_spellings: &EdgeSpellingMatrix,
    owner: PackageIdx,
    impl_key: &ImplKey,
    method: Name,
) -> ImplBodyKey {
    let (iface_pkg, iface_td) = linked.type_def(impl_key.interface);
    let mut locate = |id: &TypeDefId| located_type_head(linked, edge_spellings, owner, *id);

    let generic_param_bounds = impl_key
        .generic_param_bounds
        .iter()
        .map(|bounds| {
            let mut spelled: Vec<SpelledBound> = bounds
                .iter()
                .map(|b| SpelledBound {
                    interface: locate(&b.interface),
                    args: b
                        .args
                        .iter()
                        .map(|arg| arg.map_heads(&mut locate))
                        .collect(),
                    assoc: b
                        .assoc
                        .iter()
                        .map(|(name, ty)| (name.clone(), ty.map_heads(&mut locate)))
                        .collect(),
                })
                .collect();
            spelled.sort_by_cached_key(|b| format!("{b:?}"));
            spelled
        })
        .collect();

    ImplBodyKey {
        interface: InterfaceKey {
            package: edge_spellings.get(linked, owner, *iface_pkg),
            path: LocalName::new(iface_td.namespace.clone(), iface_td.name.clone()),
        },
        coherence: ImplBodyCoherence {
            for_ty_pattern: impl_key.for_ty_pattern.map_heads(&mut locate),
            interface_args: impl_key
                .interface_args
                .iter()
                .map(|arg| arg.map_heads(&mut locate))
                .collect(),
            generic_param_bounds,
        },
        method,
    }
}

fn decl_path_from_identity(identity: &FunctionIdentity) -> Option<DeclPath> {
    match identity {
        FunctionIdentity::Declared(fn_path) => Some(DeclPath::Function(fn_path.clone())),
        FunctionIdentity::InterfaceBody(body_key) => {
            Some(DeclPath::InterfaceBody(body_key.clone()))
        }
        FunctionIdentity::InitLet(_)
        | FunctionIdentity::Init
        | FunctionIdentity::Synthetic { .. }
        | FunctionIdentity::Entry(_) => None,
    }
}

fn linked_func_identity(
    linked: &LinkedMirProgram,
    edge_spellings: &EdgeSpellingMatrix,
    owner: PackageIdx,
    key: &FuncKey,
) -> FunctionIdentity {
    match key {
        FuncKey::Free(wire) => FunctionIdentity::Declared(FnPath::Free(LocalName::new(
            wire.namespace().clone(),
            wire.name().clone(),
        ))),
        FuncKey::Method { class, name } => {
            let (_, td) = linked.type_def(*class);
            FunctionIdentity::Declared(FnPath::Method {
                class: LocalName::new(td.namespace.clone(), td.name.clone()),
                name: name.clone(),
            })
        }
        FuncKey::InterfaceDefault { interface, name } => {
            let (_, td) = linked.type_def(*interface);
            FunctionIdentity::InterfaceBody(BodyKey::Default {
                interface: LocalName::new(td.namespace.clone(), td.name.clone()),
                method: name.clone(),
            })
        }
        FuncKey::ImplMethod { impl_key, name, .. } => {
            FunctionIdentity::InterfaceBody(BodyKey::ImplMethod(Box::new(build_impl_body_key(
                linked,
                edge_spellings,
                owner,
                impl_key,
                name.clone(),
            ))))
        }
        FuncKey::GlobalInit(gid) => {
            let (_, g) = linked.global(*gid);
            FunctionIdentity::InitLet(LocalName::new(g.namespace.clone(), g.name.clone()))
        }
        FuncKey::PackageInit | FuncKey::TestInit => FunctionIdentity::Init,
        FuncKey::TagThunk {
            owner,
            member,
            index,
        } => {
            let (_, td) = linked.type_def(*owner);
            let name = match member {
                Some(m) => format!("{}.$member_{m}.$tag_{index}", td.name),
                None => format!("{}.$tag_{index}", td.name),
            };
            FunctionIdentity::Declared(bex_vm_types::FnPath::Free(LocalName::new(
                td.namespace.clone(),
                Name::new(name),
            )))
        }
    }
}

fn linked_inline_callee_identity(
    linked: &LinkedMirProgram,
    layout: &LinkedEmitLayout,
    callee: &InlineCallee,
) -> FunctionIdentity {
    match callee {
        InlineCallee::Func(func_id) => layout.func_identities[func_id.as_usize()].clone(),
        InlineCallee::Synthetic {
            parent,
            kind,
            ordinal,
        } => {
            let syn_parent = match parent.as_ref() {
                InlineCallee::Func(func_id) => {
                    let (_, lf) = linked.func(*func_id);
                    if let FuncKey::GlobalInit(gid) = lf.key {
                        let (_, g) = linked.global(gid);
                        SyntheticParent::Let(LocalName::new(g.namespace.clone(), g.name.clone()))
                    } else {
                        SyntheticParent::Function(linked_inline_callee_identity(
                            linked, layout, parent,
                        ))
                    }
                }
                InlineCallee::Synthetic { .. } => {
                    SyntheticParent::Function(linked_inline_callee_identity(linked, layout, parent))
                }
            };
            let vm_kind = match kind {
                SyntheticKind::Lambda => VmSyntheticKind::Lambda,
                SyntheticKind::Tagged => VmSyntheticKind::Tagged,
            };
            FunctionIdentity::synthetic(syn_parent, vm_kind, *ordinal)
        }
    }
}

fn dotted_display_name(pkg: &Name, namespace: &[Name], tail: &[&str]) -> String {
    let mut out = String::from(pkg.as_str());
    for seg in namespace {
        out.push('.');
        out.push_str(seg.as_str());
    }
    for part in tail {
        out.push('.');
        out.push_str(part);
    }
    out
}

fn linked_type_display_name(linked: &LinkedMirProgram, id: TypeDefId) -> String {
    let (pkg_idx, td) = linked.type_def(id);
    dotted_display_name(
        &linked.package(*pkg_idx).display_name,
        &td.namespace,
        &[td.name.as_str()],
    )
}

fn linked_global_display_name(linked: &LinkedMirProgram, id: GlobalId) -> String {
    let (pkg_idx, g) = linked.global(id);
    dotted_display_name(
        &linked.package(*pkg_idx).display_name,
        &g.namespace,
        &[g.name.as_str()],
    )
}

struct LinkedTyRenderer<'a>(&'a LinkedMirProgram);

impl TyRenderStrategy<TypeDefId> for LinkedTyRenderer<'_> {
    fn qtn(&self, qtn: &TypeDefId) -> String {
        linked_type_display_name(self.0, *qtn)
    }

    fn type_var(&self, name: &Name) -> String {
        name.to_string()
    }
}
