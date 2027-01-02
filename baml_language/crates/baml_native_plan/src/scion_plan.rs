//! Shared dynamic-package (`Scion`) planning and declaration baking for both
//! WebAssembly (`baml_wasm`) and Native Cranelift (`baml_cranelift`).
//!
//! Given a [`LinkedDynamicProgram`] (one newly compiled package linked against
//! zero-body `PackageInterface` stubs) and each mounted package's dependency
//! origin ([`DynamicPackageOrigin`]), this module:
//!
//! 1. Builds the exact [`ImageDependency`] chain (`Direct` / `Transitive` /
//!    `Language`) so `bex2_runtime::graft::graft_scion` resolves every mounted
//!    package by live `PackageObject::dependencies` pointer identity.
//! 2. Resolves any foreign `TypeDefId`, `(TypeDefId, variant_idx)`, `FuncId`, or
//!    `GlobalId` into a [`HostSymbol::DependencyItem`].
//! 3. Bakes all own-package declarations (`PackageObject`, `ClassObject`,
//!    `EnumObject`, `EnumVariantObject`, `InterfaceObject`, `ImplRuleObject`,
//!    `TypeAliasObject`, `RawFunctionObject`, `TypeObject`, `StringObject`, and
//!    raw bytes) into an [`ArenaDefinition`] using `#[derive(Bake)]`.
//! 4. Provides lazy `data`-section patch slots for foreign pointers, foreign/own
//!    `TypeTag`s, foreign/own global slot indices, `OwnTypeIndex`es, and
//!    `OwnPackageId` so backend codegen (WASM or Native) emits clean, uniform,
//!    position-independent loads from its own `data` section.

use baml_base::LangPackage;
use baml_bcu::{
    FuncId, FuncKey, GlobalId, LocalClassDecl, LocalEnumDecl, LocalInterfaceDecl, LocalTypeDecl,
    LocalTypeDef, TypeDefId,
    mir::{FunctionOrigin, TyTemplate},
};
use baml_mir_linker::{
    DynamicPackageOrigin, LinkedDynamicProgram, LinkedMirProgram, PackageIdx, PackageKind,
};
use bex2_abi::{
    ArenaDefinition, DataContents, DependencyItemKind, HostSymbol, ImageDependency,
    ImageDependencyId,
};
use bex2_heap_types::{
    AssocBindingRecipe, AssocIndex, BakedGlobalSlotRecipe, BakedPtr, BakedTag, CalleeLayout,
    ClassFieldAttributesRecipe, ClassFieldRecipe, ClassKind, ClassObject, ClassObjectRecipe,
    DeclarationSymbol, Definition, EdgeKind, EdgeRecipe, EnumObject, EnumObjectRecipe,
    EnumVariantAttributesRecipe, EnumVariantObject, EnumVariantObjectRecipe, FixupValue,
    FunctionIdentityRecipe, FunctionParamDesc, FunctionSignatureMeta, FunctionSignatureMetaRecipe,
    IdIn, ImageTypeId, ImplRuleObject, ImplRuleObjectRecipe, InterfaceBoundRecipe,
    InterfaceMethodRecipe, InterfaceObject, InterfaceObjectRecipe, LangPackage as HeapLangPackage,
    LocalNameRecipe, MapEntryRecipe, MethodImplRecipe, OwnArena, PackageKindRecipe, PackageObject,
    PackageObjectRecipe, Place, Pointer, RawFunctionObject, RawFunctionObjectRecipe,
    RawFunctionTypeParamRecipe, RawFunctionValueParamRecipe, RustPayloadKind, SlotIndex,
    StringObject, StringObjectRecipe, Symbol, TagEntryRecipe, TypeAliasObject,
    TypeAliasObjectRecipe, TypeDesc, TypeHead, TypeObject, TypeObjectRecipe, closure_kind_to_u8,
    param_ownership_to_u8, section,
};
use rustc_hash::FxHashMap;

use crate::reach::{
    CompiledFuncId, HookKind, ReachableSet, TypeKey, interface_req_ty_to_type_key,
    template_to_type_key,
};

struct BakedFnSignature {
    docstring: Option<String>,
    value_args: Vec<RawFunctionValueParamRecipe<HostSymbol>>,
    signature: Option<BakedPtr<FunctionSignatureMeta, HostSymbol>>,
    closure_kind: u8,
    has_lends: bool,
}

pub struct DynamicPackagePlan<'a> {
    pub program: &'a LinkedMirProgram,
    pub dependencies: Vec<ImageDependency>,
    pub pkg_to_dep: FxHashMap<PackageIdx, ImageDependencyId>,
}

impl<'a> DynamicPackagePlan<'a> {
    /// Builds the [`ImageDependency`] table from `linked` and `origins`.
    ///
    /// `origins` must have one entry per mounted package (`0..linked.program.root_package`),
    /// in topological order so any `Transitive { parent, .. }` satisfies `parent < idx`.
    ///
    /// # Panics
    ///
    /// Panics if `origins.len()` does not match the number of mounted packages
    /// preceding `linked.program.root_package`, or if a `Transitive` parent index
    /// is out of order.
    pub fn new(linked: &'a LinkedDynamicProgram, origins: &[DynamicPackageOrigin]) -> Self {
        let root_raw = linked.program.root_package.raw() as usize;
        assert_eq!(
            origins.len(),
            root_raw,
            "origins length ({}) must equal mounted package count ({root_raw})",
            origins.len()
        );

        let mut dependencies = Vec::with_capacity(origins.len());
        let mut pkg_to_dep = FxHashMap::default();
        let mut origin_to_dep = Vec::with_capacity(origins.len());

        for (i, origin) in origins.iter().enumerate() {
            let dep_id = ImageDependencyId(
                u32::try_from(dependencies.len()).expect("dependency count fits u32"),
            );
            let dep = match origin {
                DynamicPackageOrigin::Direct { edge } => ImageDependency::Direct {
                    package: 0,
                    edge: edge.clone(),
                },
                DynamicPackageOrigin::Transitive { parent, edge } => {
                    let parent = parent.raw() as usize;
                    assert!(
                        parent < i,
                        "transitive dependency parent {parent} must precede child {i}"
                    );
                    ImageDependency::Transitive {
                        parent: origin_to_dep[parent],
                        edge: edge.clone(),
                    }
                }
                DynamicPackageOrigin::Language(lang) => {
                    ImageDependency::Language(to_heap_lang(*lang))
                }
            };
            dependencies.push(dep);
            origin_to_dep.push(dep_id);
            pkg_to_dep.insert(
                PackageIdx::new(u32::try_from(i).expect("package idx fits u32")),
                dep_id,
            );
        }

        Self {
            program: &linked.program,
            dependencies,
            pkg_to_dep,
        }
    }

    pub const fn root_package(&self) -> PackageIdx {
        self.program.root_package
    }

    pub fn is_local_pkg(&self, pkg: PackageIdx) -> bool {
        pkg == self.program.root_package
    }

    pub fn is_local_type(&self, tid: TypeDefId) -> bool {
        self.is_local_pkg(self.program.type_def(tid).0)
    }

    pub fn is_local_func(&self, fid: FuncId) -> bool {
        self.is_local_pkg(self.program.func(fid).0)
    }

    pub fn is_local_global(&self, gid: GlobalId) -> bool {
        self.is_local_pkg(self.program.global(gid).0)
    }

    pub fn package_dep(&self, pkg: PackageIdx) -> ImageDependencyId {
        *self
            .pkg_to_dep
            .get(&pkg)
            .unwrap_or_else(|| panic!("no ImageDependencyId for mounted package {pkg:?}"))
    }

    pub fn foreign_type_symbol<C>(
        &self,
        arena: &mut ArenaDefinition<C, HostSymbol>,
        tid: TypeDefId,
    ) -> HostSymbol {
        let (pkg_idx, td) = self.program.type_def(tid);
        let dep = self.package_dep(*pkg_idx);
        let kind = match &td.decl {
            LocalTypeDecl::Class(_) => DependencyItemKind::Class,
            LocalTypeDecl::Enum(_) => DependencyItemKind::Enum,
            LocalTypeDecl::Interface(_) => DependencyItemKind::Interface,
            LocalTypeDecl::RecursiveTypeAlias { .. } => DependencyItemKind::TypeAlias,
        };
        let ns = format_ns_joined(&td.namespace);
        let namespace = arena.text(&ns);
        let name = arena.text(td.name.as_str());
        HostSymbol::DependencyItem {
            dep,
            kind,
            namespace,
            name,
            member: None,
        }
    }

    pub fn foreign_type_tag_symbol<C>(
        &self,
        arena: &mut ArenaDefinition<C, HostSymbol>,
        tid: TypeDefId,
    ) -> HostSymbol {
        let (pkg_idx, td) = self.program.type_def(tid);
        let dep = self.package_dep(*pkg_idx);
        let kind = match &td.decl {
            LocalTypeDecl::Class(_) => DependencyItemKind::ClassTag,
            LocalTypeDecl::Enum(_) => DependencyItemKind::EnumTag,
            LocalTypeDecl::Interface(_) => DependencyItemKind::InterfaceTag,
            LocalTypeDecl::RecursiveTypeAlias { .. } => {
                // `graft.rs::resolve_target_tag` reads `TypeAliasObject::type_tag` from the address.
                DependencyItemKind::TypeAlias
            }
        };
        let ns = format_ns_joined(&td.namespace);
        let namespace = arena.text(&ns);
        let name = arena.text(td.name.as_str());
        HostSymbol::DependencyItem {
            dep,
            kind,
            namespace,
            name,
            member: None,
        }
    }

    pub fn foreign_enum_variant_symbol<C>(
        &self,
        arena: &mut ArenaDefinition<C, HostSymbol>,
        tid: TypeDefId,
        variant_idx: u32,
    ) -> HostSymbol {
        let (pkg_idx, td) = self.program.type_def(tid);
        let LocalTypeDecl::Enum(en) = &td.decl else {
            panic!("foreign_enum_variant_symbol called on non-enum {tid:?}");
        };
        let variant = en
            .variants
            .get(variant_idx as usize)
            .unwrap_or_else(|| panic!("variant index {variant_idx} out of range for {tid:?}"));
        let dep = self.package_dep(*pkg_idx);
        let ns = format_ns_joined(&td.namespace);
        let namespace = arena.text(&ns);
        let name = arena.text(td.name.as_str());
        let member = Some(arena.text(variant.name.as_str()));
        HostSymbol::DependencyItem {
            dep,
            kind: DependencyItemKind::EnumVariant,
            namespace,
            name,
            member,
        }
    }

    /// Resolves a foreign function (`Free`, `Method`, `InterfaceDefault`, or
    /// `ImplMethod`) to either its `RawFunctionObject` pointer (`entry == false`)
    /// or its uniform `TrampolineFn` entry address (`entry == true`).
    pub fn foreign_func_symbol<C>(
        &self,
        arena: &mut ArenaDefinition<C, HostSymbol>,
        fid: FuncId,
        entry: bool,
    ) -> HostSymbol {
        let (pkg_idx, lf) = self.program.func(fid);
        let dep = self.package_dep(*pkg_idx);
        match &lf.key {
            FuncKey::Free(wn) => {
                let ns = format_ns_joined(wn.namespace());
                let namespace = arena.text(&ns);
                let name = arena.text(wn.name().as_str());
                HostSymbol::DependencyItem {
                    dep,
                    kind: if entry {
                        DependencyItemKind::FunctionEntry
                    } else {
                        DependencyItemKind::Function
                    },
                    namespace,
                    name,
                    member: None,
                }
            }
            FuncKey::Method { class, name: mname } => {
                let (cls_pkg, td) = self.program.type_def(*class);
                let cls_dep = self.package_dep(*cls_pkg);
                let ns = format_ns_joined(&td.namespace);
                let namespace = arena.text(&ns);
                let name = arena.text(td.name.as_str());
                let member = Some(arena.text(mname.as_str()));
                HostSymbol::DependencyItem {
                    dep: cls_dep,
                    kind: if entry {
                        DependencyItemKind::ClassMethodEntry
                    } else {
                        DependencyItemKind::ClassMethod
                    },
                    namespace,
                    name,
                    member,
                }
            }
            FuncKey::InterfaceDefault {
                interface,
                name: mname,
            } => {
                let (iface_pkg, td) = self.program.type_def(*interface);
                let iface_dep = self.package_dep(*iface_pkg);
                let ns = format_ns_joined(&td.namespace);
                let namespace = arena.text(&ns);
                let name = arena.text(td.name.as_str());
                let member = Some(arena.text(mname.as_str()));
                HostSymbol::DependencyItem {
                    dep: iface_dep,
                    kind: if entry {
                        DependencyItemKind::InterfaceDefaultEntry
                    } else {
                        DependencyItemKind::InterfaceDefault
                    },
                    namespace,
                    name,
                    member,
                }
            }
            FuncKey::DefaultImplMethod {
                interface,
                name: mname,
            } => {
                let (iface_pkg, td) = self.program.type_def(*interface);
                let iface_dep = self.package_dep(*iface_pkg);
                let ns = format_ns_joined(&td.namespace);
                let namespace = arena.text(&ns);
                let name = arena.text(td.name.as_str());
                let member = Some(arena.text(mname.as_str()));
                HostSymbol::DependencyItem {
                    dep: iface_dep,
                    kind: if entry {
                        DependencyItemKind::DefaultImplMethodEntry
                    } else {
                        DependencyItemKind::DefaultImplMethod
                    },
                    namespace,
                    name,
                    member,
                }
            }
            FuncKey::ImplMethod {
                impl_key,
                name: mname,
                ..
            } => {
                let resolve_foreign_head = |arena: &mut ArenaDefinition<C, HostSymbol>,
                                            tid: TypeDefId|
                 -> DeclarationSymbol<HostSymbol> {
                    assert!(
                        !self.is_local_type(tid),
                        "foreign impl rule key cannot reference local type {tid:?}"
                    );
                    Symbol::External(self.foreign_type_symbol(arena, tid))
                };
                let mut rule_elems = Vec::with_capacity(1 + impl_key.interface_args.len());
                rule_elems.push(intern_type_key(
                    arena,
                    &template_to_type_key(&impl_key.for_ty_pattern),
                    &resolve_foreign_head,
                ));
                for arg in &impl_key.interface_args {
                    rule_elems.push(intern_type_key(
                        arena,
                        &template_to_type_key(arg),
                        &resolve_foreign_head,
                    ));
                }
                let rule_key = arena.type_desc(TypeDesc::Tuple(rule_elems));
                let (iface_pkg, td) = self.program.type_def(impl_key.interface);
                let iface_dep = self.package_dep(*iface_pkg);
                let ns = format_ns_joined(&td.namespace);
                let namespace = arena.text(&ns);
                let name = arena.text(td.name.as_str());
                let member = Some(arena.text(mname.as_str()));
                HostSymbol::DependencyItem {
                    dep,
                    kind: if entry {
                        DependencyItemKind::ImplMethodEntry {
                            iface_dep,
                            rule_key,
                        }
                    } else {
                        DependencyItemKind::ImplMethod {
                            iface_dep,
                            rule_key,
                        }
                    },
                    namespace,
                    name,
                    member,
                }
            }
            other => panic!("unsupported foreign FuncKey for {fid:?}: {other:?}"),
        }
    }

    pub fn foreign_global_symbol<C>(
        &self,
        arena: &mut ArenaDefinition<C, HostSymbol>,
        gid: GlobalId,
    ) -> HostSymbol {
        let (pkg_idx, lg) = self.program.global(gid);
        let dep = self.package_dep(*pkg_idx);
        let ns = format_ns_joined(&lg.namespace);
        let namespace = arena.text(&ns);
        let name = arena.text(lg.name.as_str());
        HostSymbol::DependencyItem {
            dep,
            kind: DependencyItemKind::GlobalSlot,
            namespace,
            name,
            member: None,
        }
    }
}

pub struct BakedScionArena {
    pub root_package: Pointer<PackageObject>,
    pub own_globals: u32,
    pub own_package_id_slot: IdIn<section::Data>,
    pub dep_package_id_slots: FxHashMap<PackageIdx, IdIn<section::Data>>,
    pub local_classes: FxHashMap<TypeDefId, Pointer<ClassObject>>,
    pub local_enums: FxHashMap<TypeDefId, Pointer<EnumObject>>,
    pub local_variants: FxHashMap<(TypeDefId, u32), Pointer<EnumVariantObject>>,
    pub local_interfaces: FxHashMap<TypeDefId, Pointer<InterfaceObject>>,
    pub local_type_aliases: FxHashMap<TypeDefId, Pointer<TypeAliasObject>>,
    pub local_functions: FxHashMap<FuncId, Pointer<RawFunctionObject>>,
    pub local_lambdas: FxHashMap<CompiledFuncId, Pointer<RawFunctionObject>>,
    pub local_type_tags: FxHashMap<TypeDefId, u32>,
    pub local_global_slots: FxHashMap<GlobalId, u32>,
    /// Per local interface that declares associated types or `requires`
    /// super-interfaces: `(iface_ptr, assoc_names, requires_type_ids)`.
    pub interface_meta: Vec<(Pointer<InterfaceObject>, Vec<String>, Vec<ImageTypeId>)>,
    pub types: Vec<Pointer<TypeObject>>,
    pub type_desc_ids: Vec<ImageTypeId>,
    /// 1-to-1 with `reach.strings` for strings longer than `SmallStringObject::MAX_LEN`
    /// (`None` for short strings baked as `SmallStringObject` in `small_strings`).
    pub strings: Vec<Option<Pointer<StringObject>>>,
    pub small_strings: FxHashMap<usize, IdIn<section::ReadOnly>>,
    pub raw_bytes: Vec<IdIn<section::ReadOnly>>,
    foreign_ptr_slots: FxHashMap<HostSymbol, IdIn<section::Data>>,
    foreign_tag_slots: FxHashMap<HostSymbol, IdIn<section::Data>>,
    foreign_global_slots: FxHashMap<HostSymbol, IdIn<section::Data>>,
    own_tag_slots: FxHashMap<u32, IdIn<section::Data>>,
    own_global_slots_data: FxHashMap<u32, IdIn<section::Data>>,
    own_type_index_slots: FxHashMap<ImageTypeId, IdIn<section::Data>>,
}

impl BakedScionArena {
    /// Interns an 8-byte `data` slot patched at graft time with the resolved
    /// address of `sym` (`ThinPtr<T>` or `TrampolineFn` / WASM table slot).
    pub fn intern_foreign_ptr<C>(
        &mut self,
        arena: &mut ArenaDefinition<C, HostSymbol>,
        sym: HostSymbol,
    ) -> IdIn<section::Data> {
        *self.foreign_ptr_slots.entry(sym).or_insert_with(|| {
            arena.data.push(Definition {
                align: 8,
                contents: DataContents::Bytes(vec![0u8; 8]),
                fixups: vec![(
                    0,
                    FixupValue::Address {
                        target: Symbol::External(sym),
                        addend: 0,
                    },
                )],
            })
        })
    }

    pub fn intern_foreign_tag<C>(
        &mut self,
        arena: &mut ArenaDefinition<C, HostSymbol>,
        sym: HostSymbol,
    ) -> IdIn<section::Data> {
        *self.foreign_tag_slots.entry(sym).or_insert_with(|| {
            arena.data.push(Definition {
                align: 8,
                contents: DataContents::Bytes(vec![0u8; 8]),
                fixups: vec![(0, FixupValue::ForeignTag(Symbol::External(sym)))],
            })
        })
    }

    pub fn intern_foreign_global<C>(
        &mut self,
        arena: &mut ArenaDefinition<C, HostSymbol>,
        sym: HostSymbol,
    ) -> IdIn<section::Data> {
        *self.foreign_global_slots.entry(sym).or_insert_with(|| {
            arena.data.push(Definition {
                align: 4,
                contents: DataContents::Bytes(vec![0u8; 4]),
                fixups: vec![(0, FixupValue::ForeignGlobal(Symbol::External(sym)))],
            })
        })
    }

    /// Interns an 8-byte `data` slot patched at graft time with an own `TypeTag` (`tag_base + offset`).
    pub fn intern_own_tag<C>(
        &mut self,
        arena: &mut ArenaDefinition<C, HostSymbol>,
        offset: u32,
    ) -> IdIn<section::Data> {
        *self.own_tag_slots.entry(offset).or_insert_with(|| {
            arena.data.push(Definition {
                align: 8,
                contents: DataContents::Bytes(vec![0u8; 8]),
                fixups: vec![(0, FixupValue::OwnTag { offset })],
            })
        })
    }

    pub fn intern_own_global<C>(
        &mut self,
        arena: &mut ArenaDefinition<C, HostSymbol>,
        offset: u32,
    ) -> IdIn<section::Data> {
        *self.own_global_slots_data.entry(offset).or_insert_with(|| {
            arena.data.push(Definition {
                align: 4,
                contents: DataContents::Bytes(vec![0u8; 4]),
                fixups: vec![(0, FixupValue::OwnGlobal { offset })],
            })
        })
    }

    /// Interns a 4-byte `data` slot patched at graft time with `type_base + id.0`
    /// for `baml_rt_eval_type_template`.
    pub fn intern_own_type_index<C>(
        &mut self,
        arena: &mut ArenaDefinition<C, HostSymbol>,
        id: ImageTypeId,
    ) -> IdIn<section::Data> {
        *self.own_type_index_slots.entry(id).or_insert_with(|| {
            arena.data.push(Definition {
                align: 4,
                contents: DataContents::Bytes(vec![0u8; 4]),
                fixups: vec![(0, FixupValue::OwnTypeIndex(id))],
            })
        })
    }
}

/// Bakes all own declarations, types, strings, and raw-byte constants of a
/// dynamically compiled package into `arena`.
///
/// - `entry_symbol` returns the `EntryPoint` target symbol (`Symbol::Defined` on
///   native Cranelift, or `Symbol::External(HostSymbol::WasmTableEntry(slot))` on
///   WebAssembly) for each local compiled function that has a trampoline.
/// - `class_hooks` maps local class `TypeDefId`s to `(hook_method_name, entry_symbol)`
///   for generated hook adapters (`$drop`, `$eq`, `$hash`, `$to_string`, etc.).
/// - `surface_bytes` is the new package's `BcuMeta::encode_artifact()` payload
///   baked into `PackageObject::surface` so downstream packages can mount it!
#[expect(clippy::too_many_lines)]
pub fn bake_dynamic_package_arena<C>(
    plan: &DynamicPackagePlan<'_>,
    reach: &ReachableSet,
    surface_bytes: Vec<u8>,
    arena: &mut ArenaDefinition<C, HostSymbol>,
    mut entry_symbol: impl FnMut(CompiledFuncId) -> Option<Symbol<HostSymbol>>,
    class_hooks: &FxHashMap<TypeDefId, Vec<(String, Symbol<HostSymbol>)>>,
) -> BakedScionArena {
    let program = plan.program;
    let root_pkg_idx = plan.root_package();
    let root_pkg = program.package(root_pkg_idx);

    let root_pkg_place: Place<PackageObject> = Place::new(arena);
    let root_pkg_ptr = root_pkg_place.pointer();
    arena.packages.push(root_pkg_ptr.allocation());

    let own_package_id_slot = arena.data.push(Definition {
        align: 4,
        contents: DataContents::Bytes(vec![0u8; 4]),
        fixups: vec![(0, FixupValue::OwnPackageId)],
    });
    let mut dep_entries: Vec<(PackageIdx, ImageDependencyId)> =
        plan.pkg_to_dep.iter().map(|(&p, &d)| (p, d)).collect();
    dep_entries.sort_unstable_by_key(|(p, _)| p.raw());
    let mut dep_package_id_slots: FxHashMap<PackageIdx, IdIn<section::Data>> = FxHashMap::default();
    for (pkg_idx, dep_id) in dep_entries {
        let slot = arena.data.push(Definition {
            align: 4,
            contents: DataContents::Bytes(vec![0u8; 4]),
            fixups: vec![(0, FixupValue::DependencyPackageId(dep_id.0))],
        });
        dep_package_id_slots.insert(pkg_idx, slot);
    }

    let mut next_tag_offset = 0u32;
    let mut alloc_tag = || -> u32 {
        let off = next_tag_offset;
        next_tag_offset = next_tag_offset
            .checked_add(1)
            .expect("own tag count fits u32");
        off
    };

    let mut local_type_tags: FxHashMap<TypeDefId, u32> = FxHashMap::default();
    let mut class_places: Vec<(TypeDefId, Place<ClassObject>)> = Vec::new();
    let mut local_classes: FxHashMap<TypeDefId, Pointer<ClassObject>> = FxHashMap::default();
    let mut enum_places: Vec<(TypeDefId, Place<EnumObject>)> = Vec::new();
    let mut local_enums: FxHashMap<TypeDefId, Pointer<EnumObject>> = FxHashMap::default();
    let mut variant_places: Vec<(TypeDefId, u32, Place<EnumVariantObject>)> = Vec::new();
    let mut local_variants: FxHashMap<(TypeDefId, u32), Pointer<EnumVariantObject>> =
        FxHashMap::default();
    let mut iface_places: Vec<(TypeDefId, Place<InterfaceObject>)> = Vec::new();
    let mut local_interfaces: FxHashMap<TypeDefId, Pointer<InterfaceObject>> = FxHashMap::default();
    let mut alias_places: Vec<(TypeDefId, Place<TypeAliasObject>)> = Vec::new();
    let mut local_type_aliases: FxHashMap<TypeDefId, Pointer<TypeAliasObject>> =
        FxHashMap::default();

    for raw_tid in root_pkg.type_def_range.clone() {
        let tid = TypeDefId::new(raw_tid);
        let (_, td) = program.type_def(tid);
        let tag_off = alloc_tag();
        local_type_tags.insert(tid, tag_off);
        match &td.decl {
            LocalTypeDecl::Class(_) => {
                let place = Place::new(arena);
                local_classes.insert(tid, place.pointer());
                class_places.push((tid, place));
            }
            LocalTypeDecl::Enum(en) => {
                let place = Place::new(arena);
                local_enums.insert(tid, place.pointer());
                enum_places.push((tid, place));
                for v_idx in 0..en.variants.len() {
                    let v_idx_u32 = u32::try_from(v_idx).expect("variant index fits u32");
                    let vplace = Place::new(arena);
                    local_variants.insert((tid, v_idx_u32), vplace.pointer());
                    variant_places.push((tid, v_idx_u32, vplace));
                }
            }
            LocalTypeDecl::Interface(_) => {
                let place = Place::new(arena);
                local_interfaces.insert(tid, place.pointer());
                iface_places.push((tid, place));
            }
            LocalTypeDecl::RecursiveTypeAlias { .. } => {
                let place = Place::new(arena);
                local_type_aliases.insert(tid, place.pointer());
                alias_places.push((tid, place));
            }
        }
    }

    let mut func_places: Vec<(
        FuncId,
        CompiledFuncId,
        Symbol<HostSymbol>,
        Place<RawFunctionObject>,
    )> = Vec::new();
    let mut local_functions: FxHashMap<FuncId, Pointer<RawFunctionObject>> = FxHashMap::default();
    for raw_fid in root_pkg.func_range.clone() {
        let fid = FuncId::new(raw_fid);
        let Some(cfid) = reach.compiled_func_id(fid) else {
            continue;
        };
        let Some(sym) = entry_symbol(cfid) else {
            continue;
        };
        let place = Place::new(arena);
        local_functions.insert(fid, place.pointer());
        func_places.push((fid, cfid, sym, place));
    }

    let mut lambda_places: Vec<(CompiledFuncId, Symbol<HostSymbol>, Place<RawFunctionObject>)> =
        Vec::new();
    let mut local_lambdas: FxHashMap<CompiledFuncId, Pointer<RawFunctionObject>> =
        FxHashMap::default();
    for spec in &reach.funcs {
        if !spec.is_closure() {
            continue;
        }
        if !plan.is_local_func(spec.key.root()) {
            continue;
        }
        let Some(sym) = entry_symbol(spec.id) else {
            continue;
        };
        let place = Place::new(arena);
        local_lambdas.insert(spec.id, place.pointer());
        lambda_places.push((spec.id, sym, place));
    }

    let mut local_global_slots: FxHashMap<GlobalId, u32> = FxHashMap::default();
    let mut own_globals = 0u32;
    for raw_gid in root_pkg.global_range.clone() {
        let gid = GlobalId::new(raw_gid);
        local_global_slots.insert(gid, own_globals);
        own_globals = own_globals
            .checked_add(1)
            .expect("own global count fits u32");
    }

    let resolve_decl_head = |arena: &mut ArenaDefinition<C, HostSymbol>,
                             tid: TypeDefId|
     -> DeclarationSymbol<HostSymbol> {
        if let Some(&ptr) = local_classes.get(&tid) {
            return Symbol::Defined(ptr.allocation());
        }
        if let Some(&ptr) = local_enums.get(&tid) {
            return Symbol::Defined(ptr.allocation());
        }
        if let Some(&ptr) = local_interfaces.get(&tid) {
            return Symbol::Defined(ptr.allocation());
        }
        if let Some(&ptr) = local_type_aliases.get(&tid) {
            return Symbol::Defined(ptr.allocation());
        }
        Symbol::External(plan.foreign_type_symbol(arena, tid))
    };

    let resolve_iface_ptr = |arena: &mut ArenaDefinition<C, HostSymbol>,
                             tid: TypeDefId|
     -> BakedPtr<InterfaceObject, HostSymbol> {
        if let Some(&ptr) = local_interfaces.get(&tid) {
            BakedPtr::Local(ptr)
        } else {
            BakedPtr::Outside(plan.foreign_type_symbol(arena, tid))
        }
    };

    let resolve_iface_tag =
        |arena: &mut ArenaDefinition<C, HostSymbol>, tid: TypeDefId| -> BakedTag<HostSymbol> {
            if let Some(&offset) = local_type_tags.get(&tid) {
                BakedTag::Own { offset }
            } else {
                BakedTag::Outside(plan.foreign_type_tag_symbol(arena, tid))
            }
        };

    let resolve_func_ptr = |arena: &mut ArenaDefinition<C, HostSymbol>,
                            fid: FuncId|
     -> Option<BakedPtr<RawFunctionObject, HostSymbol>> {
        if plan.is_local_func(fid) {
            local_functions.get(&fid).copied().map(BakedPtr::Local)
        } else {
            Some(BakedPtr::Outside(
                plan.foreign_func_symbol(arena, fid, false),
            ))
        }
    };

    let intern_template =
        |arena: &mut ArenaDefinition<C, HostSymbol>, tmpl: &TyTemplate| -> ImageTypeId {
            intern_type_key(arena, &template_to_type_key(tmpl), &resolve_decl_head)
        };

    let mut type_desc_ids = Vec::with_capacity(reach.static_types.len());
    let mut types = Vec::with_capacity(reach.static_types.len());
    for key in &*reach.static_types {
        let desc_id = intern_type_key(arena, key, &resolve_decl_head);
        type_desc_ids.push(desc_id);
        let place: Place<TypeObject> = Place::new(arena);
        let ptr = place.pointer();
        place.fill(
            TypeObjectRecipe {
                canonical_id: None,
                ty: desc_id,
            },
            arena,
        );
        types.push(ptr);
    }

    let mut strings = Vec::with_capacity(reach.strings.len());
    let mut small_strings = FxHashMap::default();
    for (idx, text) in reach.strings.iter().enumerate() {
        if text.len() <= bex2_heap_types::SmallStringObject::MAX_LEN {
            let mut buf = vec![0u8; bex2_abi::SMALL_STRING_SIZE];
            buf[bex2_abi::SMALL_STRING_HEADER_OFFSET] =
                bex2_heap_types::ObjectLayout::SmallString as u8;
            buf[bex2_abi::SMALL_STRING_LEN_OFFSET] =
                u8::try_from(text.len()).expect("small string len fits u8");
            buf[bex2_abi::SMALL_STRING_TEXT_OFFSET
                ..bex2_abi::SMALL_STRING_TEXT_OFFSET + text.len()]
                .copy_from_slice(text.as_bytes());
            let ro_id = arena.read_only.push(Definition {
                align: 16,
                contents: buf,
                fixups: Vec::new(),
            });
            small_strings.insert(idx, ro_id);
            strings.push(None);
        } else {
            let place: Place<StringObject> = Place::new(arena);
            let ptr = place.pointer();
            place.fill(
                StringObjectRecipe {
                    hash: fnv1a_32(text.as_bytes()),
                    byte_len: text.len() as u64,
                    char_len: text.chars().count() as u64,
                    text: Some(text.clone()),
                },
                arena,
            );
            strings.push(Some(ptr));
        }
    }

    let mut raw_bytes = Vec::with_capacity(reach.raw_bytes.len());
    for bytes in &*reach.raw_bytes {
        let id = arena.read_only.push(Definition {
            align: 1,
            contents: bytes.clone(),
            fixups: Vec::new(),
        });
        raw_bytes.push(id);
    }

    for (tid, v_idx, place) in variant_places {
        let (_, td) = program.type_def(tid);
        let LocalTypeDecl::Enum(en) = &td.decl else {
            unreachable!();
        };
        let var = &en.variants[v_idx as usize];
        let tag_off = local_type_tags[&tid];
        let owner = local_enums[&tid];
        let bake_tag_entries = |entries: &[baml_bcu::LocalTagEntry],
                                arena: &mut ArenaDefinition<C, HostSymbol>|
         -> Vec<TagEntryRecipe<HostSymbol>> {
            entries
                .iter()
                .filter_map(|entry| {
                    let tag_class = local_classes.get(&entry.tag_class).copied().map_or_else(
                        || BakedPtr::Outside(plan.foreign_type_symbol(arena, entry.tag_class)),
                        BakedPtr::Local,
                    );
                    let build = BakedPtr::Local(*local_functions.get(&entry.thunk)?);
                    Some(TagEntryRecipe { tag_class, build })
                })
                .collect()
        };
        let tags = bake_tag_entries(&var.tags, arena);
        place.fill(
            EnumVariantObjectRecipe {
                index: v_idx,
                type_tag: BakedTag::Own { offset: tag_off },
                owner: BakedPtr::Local(owner),
                name: var.name.as_str().to_owned(),
                docstring: var.docstring.clone(),
                attrs: EnumVariantAttributesRecipe {
                    alias: var.alias.clone(),
                    skip: var.skip,
                    json_rename: var.json_rename.clone(),
                },
                tags,
            },
            arena,
        );
    }

    for (tid, place) in enum_places {
        let (_, td) = program.type_def(tid);
        let LocalTypeDecl::Enum(en) = &td.decl else {
            unreachable!();
        };
        let enum_tags: Vec<TagEntryRecipe<HostSymbol>> = en
            .tags
            .iter()
            .filter_map(|entry| {
                let tag_class = local_classes.get(&entry.tag_class).copied().map_or_else(
                    || BakedPtr::Outside(plan.foreign_type_symbol(arena, entry.tag_class)),
                    BakedPtr::Local,
                );
                let build = BakedPtr::Local(*local_functions.get(&entry.thunk)?);
                Some(TagEntryRecipe { tag_class, build })
            })
            .collect();
        bake_enum(
            tid,
            td,
            en,
            local_type_tags[&tid],
            root_pkg_ptr,
            &local_variants,
            enum_tags,
            place,
            arena,
        );
    }

    for (tid, place) in alias_places {
        let (_, td) = program.type_def(tid);
        let LocalTypeDecl::RecursiveTypeAlias { definition } = &td.decl else {
            unreachable!();
        };
        let def_id = intern_template(arena, definition.as_ty_template());
        place.fill(
            TypeAliasObjectRecipe {
                type_tag: BakedTag::Own {
                    offset: local_type_tags[&tid],
                },
                name: td.name.as_str().to_owned(),
                package: Some(BakedPtr::Local(root_pkg_ptr)),
                namespace_path: format_ns_opt(&td.namespace),
                definition: def_id,
            },
            arena,
        );
    }

    let build_fn_signature_recipe = |body: &baml_bcu::mir::MirFunction,
                                     arena: &mut ArenaDefinition<C, HostSymbol>|
     -> BakedFnSignature {
        match &body.signature {
            Some(sig) => {
                let mut params = Vec::with_capacity(sig.param_names.len());
                for (i, pname) in sig.param_names.iter().enumerate() {
                    let is_kwarg = body.layout.0.get(i).map_or_else(
                        || sig.param_has_default.get(i).copied().unwrap_or(false),
                        Option::is_some,
                    );
                    let ownership = sig
                        .param_ownership
                        .get(i)
                        .copied()
                        .map_or(0, param_ownership_to_u8);
                    let ty = if let Some(t) = sig.param_types.get(i) {
                        intern_template(arena, t)
                    } else {
                        arena.type_desc(TypeDesc::Unknown)
                    };
                    params.push(RawFunctionValueParamRecipe {
                        name: pname.clone(),
                        is_kwarg,
                        ownership,
                        ty,
                    });
                }
                let ret_ty = intern_template(arena, &sig.return_type);
                let throws_ty = intern_template(arena, &sig.throws_type);
                let sig_place: Place<FunctionSignatureMeta> = Place::new(arena);
                let sig_ptr = sig_place.pointer();
                sig_place.fill(FunctionSignatureMetaRecipe { ret_ty, throws_ty }, arena);
                BakedFnSignature {
                    docstring: sig.docstring.clone(),
                    value_args: params,
                    signature: Some(BakedPtr::Local(sig_ptr)),
                    closure_kind: closure_kind_to_u8(sig.closure_kind),
                    has_lends: sig.has_lends,
                }
            }
            None => {
                let unknown = arena.type_desc(TypeDesc::Unknown);
                let params: Vec<RawFunctionValueParamRecipe<HostSymbol>> =
                    if body.layout.0.is_empty() {
                        (0..body.arity)
                            .map(|_| RawFunctionValueParamRecipe {
                                name: String::new(),
                                is_kwarg: false,
                                ownership: 0,
                                ty: unknown,
                            })
                            .collect()
                    } else {
                        body.layout
                            .0
                            .iter()
                            .map(|slot| RawFunctionValueParamRecipe {
                                name: slot
                                    .as_ref()
                                    .map_or_else(String::new, |n| n.as_str().to_owned()),
                                is_kwarg: slot.is_some(),
                                ownership: 0,
                                ty: unknown,
                            })
                            .collect()
                    };
                BakedFnSignature {
                    docstring: None,
                    value_args: params,
                    signature: None,
                    closure_kind: 0,
                    has_lends: false,
                }
            }
        }
    };

    for (fid, cfid, sym, place) in func_places {
        let (_, lf) = program.func(fid);
        let spec = &reach.funcs[cfid.as_usize()];
        let (identity, namespace) = match &lf.key {
            FuncKey::Free(wn) => (
                FunctionIdentityRecipe::Free(LocalNameRecipe {
                    namespace: format_ns_joined(wn.namespace()),
                    name: wn.name().as_str().to_owned(),
                }),
                format_ns_opt(wn.namespace()),
            ),
            FuncKey::Method { class, name } => {
                let cls_ptr = local_classes.get(class).copied().map_or_else(
                    || BakedPtr::Outside(plan.foreign_type_symbol(arena, *class)),
                    BakedPtr::Local,
                );
                (
                    FunctionIdentityRecipe::ClassMethod {
                        class: cls_ptr,
                        name: name.as_str().to_owned(),
                    },
                    None,
                )
            }
            FuncKey::InterfaceDefault { interface, name } => (
                FunctionIdentityRecipe::InterfaceDefaultMethod {
                    interface: resolve_iface_ptr(arena, *interface),
                    name: name.as_str().to_owned(),
                },
                None,
            ),
            FuncKey::DefaultImplMethod { interface, name } => (
                FunctionIdentityRecipe::InterfaceDefaultImplMethod {
                    interface: resolve_iface_ptr(arena, *interface),
                    name: name.as_str().to_owned(),
                },
                None,
            ),
            FuncKey::ImplMethod { name, .. } => (
                // Impl methods are always dispatched through `ImplRuleObject::methods`;
                // use Free-style local identity for debug/display.
                FunctionIdentityRecipe::Free(LocalNameRecipe {
                    namespace: String::new(),
                    name: name.as_str().to_owned(),
                }),
                None,
            ),
            _ => (
                FunctionIdentityRecipe::Free(LocalNameRecipe {
                    namespace: String::new(),
                    name: format!("fn_{}", fid.raw()),
                }),
                None,
            ),
        };

        let type_args = (0..spec.type_arity)
            .map(|i| RawFunctionTypeParamRecipe {
                name: format!("T{i}"),
                bounds: Vec::new(),
            })
            .collect();

        let BakedFnSignature {
            docstring,
            value_args,
            signature,
            closure_kind,
            has_lends,
        } = build_fn_signature_recipe(&lf.body, arena);

        let tags = lf
            .tags
            .iter()
            .filter_map(|entry| {
                let tag_class = local_classes.get(&entry.tag_class).copied().map_or_else(
                    || BakedPtr::Outside(plan.foreign_type_symbol(arena, entry.tag_class)),
                    BakedPtr::Local,
                );
                let build = BakedPtr::Local(*local_functions.get(&entry.thunk)?);
                Some(TagEntryRecipe { tag_class, build })
            })
            .collect();
        place.fill(
            RawFunctionObjectRecipe {
                layout: CalleeLayout::EMPTY,
                entry: sym,
                identity,
                owner: BakedPtr::Local(root_pkg_ptr),
                namespace,
                docstring,
                type_args,
                value_args,
                signature,
                tags,
                capture_count: 0,
                body_required_type_args: spec.body_required_type_args,
                is_macro: matches!(
                    lf.body.origin,
                    FunctionOrigin::Macro | FunctionOrigin::Internal
                ),
                closure_kind,
                has_lends,
            },
            arena,
        );
    }

    for (cfid, sym, place) in lambda_places {
        let spec = &reach.funcs[cfid.as_usize()];
        let mir_fn = spec.key.resolve(program);
        let capture_count = u32::try_from(spec.mir_body(program).captures.len())
            .expect("lambda capture_count fits u32");
        let type_args = (0..spec.type_arity)
            .map(|i| RawFunctionTypeParamRecipe {
                name: format!("T{i}"),
                bounds: Vec::new(),
            })
            .collect();
        let BakedFnSignature {
            docstring,
            value_args,
            signature,
            closure_kind,
            has_lends,
        } = build_fn_signature_recipe(mir_fn, arena);
        place.fill(
            RawFunctionObjectRecipe {
                layout: CalleeLayout::EMPTY,
                entry: sym,
                identity: FunctionIdentityRecipe::Free(LocalNameRecipe {
                    namespace: String::new(),
                    name: spec.display_name.clone(),
                }),
                owner: BakedPtr::Local(root_pkg_ptr),
                namespace: None,
                docstring,
                type_args,
                value_args,
                signature,
                tags: Vec::new(),
                capture_count,
                body_required_type_args: spec.body_required_type_args,
                is_macro: false,
                closure_kind,
                has_lends,
            },
            arena,
        );
    }

    for (tid, place) in class_places {
        let (_, td) = program.type_def(tid);
        let LocalTypeDecl::Class(cls) = &td.decl else {
            unreachable!();
        };
        let bake_entries = |entries: &[baml_bcu::LocalTagEntry],
                            arena: &mut ArenaDefinition<C, HostSymbol>|
         -> Vec<TagEntryRecipe<HostSymbol>> {
            entries
                .iter()
                .filter_map(|entry| {
                    let tag_class = local_classes.get(&entry.tag_class).copied().map_or_else(
                        || BakedPtr::Outside(plan.foreign_type_symbol(arena, entry.tag_class)),
                        BakedPtr::Local,
                    );
                    let build = BakedPtr::Local(*local_functions.get(&entry.thunk)?);
                    Some(TagEntryRecipe { tag_class, build })
                })
                .collect()
        };
        let class_tags = bake_entries(&cls.tags, arena);
        let field_tags: Vec<Vec<TagEntryRecipe<HostSymbol>>> = cls
            .fields
            .iter()
            .map(|f| bake_entries(&f.tags, arena))
            .collect();
        bake_class(
            tid,
            td,
            cls,
            local_type_tags[&tid],
            root_pkg_ptr,
            &local_functions,
            class_hooks.get(&tid).map(Vec::as_slice).unwrap_or(&[]),
            class_tags,
            field_tags,
            &intern_template,
            place,
            arena,
        );
    }

    // 7. Build `ImplRuleObjectRecipe`s owned by `root_pkg_idx`, partitioned into:
    //    - own-arena interfaces (baked into `InterfaceObject::static_rules`), and
    //    - foreign interfaces (baked into `PackageObject::impl_rules` so
    //      `register_scion` CAS-appends them onto `iface.dynamic_rules()`).
    let mut own_iface_rules: FxHashMap<TypeDefId, Vec<ImplRuleObjectRecipe<HostSymbol>>> =
        FxHashMap::default();
    let mut foreign_iface_order: Vec<TypeDefId> = Vec::new();
    let mut foreign_iface_rules: FxHashMap<TypeDefId, Vec<ImplRuleObjectRecipe<HostSymbol>>> =
        FxHashMap::default();

    for (owner, rule) in &program.impl_rules {
        if *owner != root_pkg_idx {
            continue;
        }
        let iface_tid = rule.interface;
        let LocalTypeDecl::Interface(iface_decl) = &program.type_def(iface_tid).1.decl else {
            continue;
        };

        let generic_count = if let TyTemplate::Class(cid, _) = &rule.for_ty_pattern
            && let LocalTypeDecl::Class(cls) = &program.type_def(*cid).1.decl
        {
            cls.generic_param_count
        } else {
            0
        };

        let for_ty_pattern = intern_template(arena, &rule.for_ty_pattern);
        let generic_param_bounds: Vec<
            Vec<InterfaceBoundRecipe<baml_type::TyTemplate<TypeHead>, HostSymbol>>,
        > = rule
            .generic_param_bounds
            .iter()
            .map(|bounds| {
                bounds
                    .iter()
                    .map(|b| {
                        let b_iface = resolve_iface_ptr(arena, b.interface);
                        let b_args = b.args.iter().map(|t| intern_template(arena, t)).collect();
                        let b_assoc = b
                            .assoc
                            .iter()
                            .map(|(m, t)| AssocBindingRecipe::<
                                baml_type::TyTemplate<TypeHead>,
                                HostSymbol,
                            > {
                                member: AssocIndex::new(lookup_assoc_idx(
                                    program,
                                    b.interface,
                                    m.as_str(),
                                )),
                                ty: intern_template(arena, t),
                            })
                            .collect();
                        InterfaceBoundRecipe {
                            interface: b_iface,
                            args: b_args,
                            assoc: b_assoc,
                        }
                    })
                    .collect()
            })
            .collect();

        let interface_args = rule
            .interface_args
            .iter()
            .map(|t| intern_template(arena, t))
            .collect();
        let interface_assoc = rule
            .interface_assoc
            .iter()
            .map(
                |(m, t)| AssocBindingRecipe::<baml_type::TyTemplate<TypeHead>, HostSymbol> {
                    member: AssocIndex::new(lookup_assoc_idx(program, iface_tid, m.as_str())),
                    ty: intern_template(arena, t),
                },
            )
            .collect();

        let rule_frame: Vec<ImageTypeId> = (0..rule.generic_arity)
            .map(|slot| {
                let s = u32::try_from(slot).expect("slot fits u32");
                arena.type_desc(TypeDesc::TypeArgRef(s))
            })
            .collect();

        let mut methods = Vec::with_capacity(iface_decl.methods.len());
        for iface_m in &iface_decl.methods {
            let entry = rule
                .methods
                .iter()
                .find(|(mname, _)| mname == &iface_m.name)
                .and_then(|&(_, impl_fid)| resolve_func_ptr(arena, impl_fid))
                .map(|function| MethodImplRecipe {
                    function,
                    frame: rule_frame.clone(),
                });
            methods.push(entry);
        }

        let field_links = rule
            .field_links
            .iter()
            .map(|&slot| SlotIndex::new(generic_count + slot))
            .collect();

        let recipe = ImplRuleObjectRecipe {
            interface_type_tag: resolve_iface_tag(arena, iface_tid),
            interface: resolve_iface_ptr(arena, iface_tid),
            owner: BakedPtr::Local(root_pkg_ptr),
            for_ty_pattern,
            generic_param_bounds,
            interface_args,
            interface_assoc,
            methods,
            field_links,
        };

        if local_interfaces.contains_key(&iface_tid) {
            own_iface_rules.entry(iface_tid).or_default().push(recipe);
        } else {
            if !foreign_iface_rules.contains_key(&iface_tid) {
                foreign_iface_order.push(iface_tid);
            }
            foreign_iface_rules
                .entry(iface_tid)
                .or_default()
                .push(recipe);
        }
    }

    let mut interface_meta: Vec<(Pointer<InterfaceObject>, Vec<String>, Vec<ImageTypeId>)> =
        Vec::new();
    for (tid, place) in iface_places {
        let iface_ptr = place.pointer();
        let (_, td) = program.type_def(tid);
        let LocalTypeDecl::Interface(iface) = &td.decl else {
            unreachable!();
        };
        let assoc_names: Vec<String> = iface
            .assoc
            .iter()
            .map(|(n, _)| n.as_str().to_owned())
            .collect();
        let requires: Vec<ImageTypeId> = iface
            .requires
            .iter()
            .map(|req| {
                let interface = resolve_decl_head(arena, req.name);
                let type_args = req
                    .generics
                    .iter()
                    .map(|ty| {
                        intern_type_key(
                            arena,
                            &interface_req_ty_to_type_key(tid, iface, ty),
                            &resolve_decl_head,
                        )
                    })
                    .collect();
                let assoc_bindings = req
                    .associated_types
                    .iter()
                    .map(|(m, ty)| {
                        (
                            m.as_str().to_owned(),
                            intern_type_key(
                                arena,
                                &interface_req_ty_to_type_key(tid, iface, ty),
                                &resolve_decl_head,
                            ),
                        )
                    })
                    .collect();
                arena.type_desc(TypeDesc::Interface {
                    interface,
                    type_args,
                    assoc_bindings,
                })
            })
            .collect();
        if !assoc_names.is_empty() || !requires.is_empty() {
            interface_meta.push((iface_ptr, assoc_names, requires));
        }
        let static_rules = own_iface_rules.remove(&tid).unwrap_or_default();
        let methods: Vec<InterfaceMethodRecipe<HostSymbol>> = iface
            .methods
            .iter()
            .map(|m| InterfaceMethodRecipe {
                name: m.name.as_str().to_owned(),
                default_fn: iface
                    .method_default(m)
                    .and_then(|fid| resolve_func_ptr(arena, fid)),
            })
            .collect();
        let (has_default_impl, default_impl_methods) = if iface.default_impl.is_some() {
            let fns = iface
                .methods
                .iter()
                .map(|m| {
                    iface
                        .default_impl_method(m)
                        .and_then(|fid| resolve_func_ptr(arena, fid))
                })
                .collect();
            (1u8, fns)
        } else {
            (0u8, Vec::new())
        };
        let method_count = u32::try_from(methods.len()).expect("method count fits u32");
        place.fill_tailed(
            InterfaceObjectRecipe {
                type_args: u16::try_from(iface.args.len()).expect("iface type_args fits u16"),
                field_count: u16::try_from(iface.fields.len()).expect("iface fields fits u16"),
                associated_types: u16::try_from(iface.assoc.len()).expect("iface assoc fits u16"),
                type_tag: BakedTag::Own {
                    offset: local_type_tags[&tid],
                },
                name: td.name.as_str().to_owned(),
                package: BakedPtr::Local(root_pkg_ptr),
                namespace_path: format_ns_opt(&td.namespace),
                static_rules,
                dynamic_rules: (),
                method_count,
                is_tuple_compare: u8::from(iface.tuple_compare_default.is_some()),
                has_default_impl,
                default_impl_methods,
                methods,
            },
            arena,
        );
    }

    let dependencies: Vec<EdgeRecipe<HostSymbol>> = root_pkg
        .edges
        .iter()
        .map(|edge| EdgeRecipe {
            name: edge.name.as_str().to_owned(),
            target: BakedPtr::Outside(HostSymbol::Dependency(plan.package_dep(edge.target))),
            kind: EdgeKind::Dependency,
        })
        .collect();

    let mut pkg_classes: Vec<((String, String), Pointer<ClassObject>)> = local_classes
        .iter()
        .map(|(&tid, &ptr)| {
            let td = &program.type_def(tid).1;
            (
                (format_ns_joined(&td.namespace), td.name.as_str().to_owned()),
                ptr,
            )
        })
        .collect();
    pkg_classes.sort_by(|a, b| a.0.cmp(&b.0));

    let mut pkg_enums: Vec<((String, String), Pointer<EnumObject>)> = local_enums
        .iter()
        .map(|(&tid, &ptr)| {
            let td = &program.type_def(tid).1;
            (
                (format_ns_joined(&td.namespace), td.name.as_str().to_owned()),
                ptr,
            )
        })
        .collect();
    pkg_enums.sort_by(|a, b| a.0.cmp(&b.0));

    let mut pkg_ifaces: Vec<((String, String), Pointer<InterfaceObject>)> = local_interfaces
        .iter()
        .map(|(&tid, &ptr)| {
            let td = &program.type_def(tid).1;
            (
                (format_ns_joined(&td.namespace), td.name.as_str().to_owned()),
                ptr,
            )
        })
        .collect();
    pkg_ifaces.sort_by(|a, b| a.0.cmp(&b.0));

    let mut pkg_aliases: Vec<((String, String), Pointer<TypeAliasObject>)> = local_type_aliases
        .iter()
        .map(|(&tid, &ptr)| {
            let td = &program.type_def(tid).1;
            (
                (format_ns_joined(&td.namespace), td.name.as_str().to_owned()),
                ptr,
            )
        })
        .collect();
    pkg_aliases.sort_by(|a, b| a.0.cmp(&b.0));

    let mut pkg_free_funcs: Vec<((String, String), Pointer<RawFunctionObject>)> = local_functions
        .iter()
        .filter_map(|(&fid, &ptr)| {
            let lf = &program.func(fid).1;
            if let FuncKey::Free(wn) = &lf.key
                && lf.body.origin.is_exported()
            {
                Some((
                    (
                        format_ns_joined(wn.namespace()),
                        wn.name().as_str().to_owned(),
                    ),
                    ptr,
                ))
            } else {
                None
            }
        })
        .collect();
    pkg_free_funcs.sort_by(|a, b| a.0.cmp(&b.0));

    let mut pkg_globals: Vec<((String, String), u32)> = local_global_slots
        .iter()
        .map(|(&gid, &offset)| {
            let lg = &program.global(gid).1;
            (
                (format_ns_joined(&lg.namespace), lg.name.as_str().to_owned()),
                offset,
            )
        })
        .collect();
    pkg_globals.sort_by(|a, b| a.0.cmp(&b.0));

    let pkg_impl_rules: Vec<
        MapEntryRecipe<
            bex2_heap_types::ThinPtr<InterfaceObject>,
            bex2_heap_types::ArenaList<ImplRuleObject>,
            HostSymbol,
        >,
    > = foreign_iface_order
        .into_iter()
        .map(|iface_tid| MapEntryRecipe {
            key: resolve_iface_ptr(arena, iface_tid),
            value: foreign_iface_rules.remove(&iface_tid).unwrap_or_default(),
        })
        .collect();

    let kind = match root_pkg.kind {
        PackageKind::Ordinary => PackageKindRecipe::Ordinary,
        PackageKind::Language(lang) => PackageKindRecipe::Language(to_heap_lang(lang)),
    };

    root_pkg_place.fill(
        PackageObjectRecipe {
            kind,
            claimed_name: root_pkg
                .meta
                .claimed
                .name
                .clone()
                .unwrap_or_else(|| root_pkg.display_name.as_str().to_owned()),
            claimed_version: String::new(),
            arena: OwnArena,
            dependencies,
            classes: pkg_classes
                .into_iter()
                .map(|((namespace, name), ptr)| MapEntryRecipe {
                    key: LocalNameRecipe { namespace, name },
                    value: BakedPtr::Local(ptr),
                })
                .collect(),
            enums: pkg_enums
                .into_iter()
                .map(|((namespace, name), ptr)| MapEntryRecipe {
                    key: LocalNameRecipe { namespace, name },
                    value: BakedPtr::Local(ptr),
                })
                .collect(),
            free_functions: pkg_free_funcs
                .into_iter()
                .map(|((namespace, name), ptr)| MapEntryRecipe {
                    key: LocalNameRecipe { namespace, name },
                    value: BakedPtr::Local(ptr),
                })
                .collect(),
            interfaces: pkg_ifaces
                .into_iter()
                .map(|((namespace, name), ptr)| MapEntryRecipe {
                    key: LocalNameRecipe { namespace, name },
                    value: BakedPtr::Local(ptr),
                })
                .collect(),
            impl_rules: pkg_impl_rules,
            type_aliases: pkg_aliases
                .into_iter()
                .map(|((namespace, name), ptr)| MapEntryRecipe {
                    key: LocalNameRecipe { namespace, name },
                    value: BakedPtr::Local(ptr),
                })
                .collect(),
            global_consts: Vec::new(),
            global_slots: pkg_globals
                .into_iter()
                .map(|((namespace, name), offset)| MapEntryRecipe {
                    key: LocalNameRecipe { namespace, name },
                    value: BakedGlobalSlotRecipe::Own { offset },
                })
                .collect(),
            surface: Some(surface_bytes),
            metadata: None,
        },
        arena,
    );

    BakedScionArena {
        root_package: root_pkg_ptr,
        own_globals,
        own_package_id_slot,
        dep_package_id_slots,
        local_classes,
        local_enums,
        local_variants,
        local_interfaces,
        local_type_aliases,
        local_functions,
        local_lambdas,
        local_type_tags,
        local_global_slots,
        interface_meta,
        types,
        type_desc_ids,
        strings,
        small_strings,
        raw_bytes,
        foreign_ptr_slots: FxHashMap::default(),
        foreign_tag_slots: FxHashMap::default(),
        foreign_global_slots: FxHashMap::default(),
        own_tag_slots: FxHashMap::default(),
        own_global_slots_data: FxHashMap::default(),
        own_type_index_slots: FxHashMap::default(),
    }
}

#[expect(clippy::too_many_arguments)]
fn bake_enum<C>(
    tid: TypeDefId,
    td: &LocalTypeDef,
    en: &LocalEnumDecl,
    tag_off: u32,
    root_pkg_ptr: Pointer<PackageObject>,
    local_variants: &FxHashMap<(TypeDefId, u32), Pointer<EnumVariantObject>>,
    tags: Vec<TagEntryRecipe<HostSymbol>>,
    place: Place<EnumObject>,
    arena: &mut ArenaDefinition<C, HostSymbol>,
) {
    let variants: Vec<BakedPtr<EnumVariantObject, HostSymbol>> = (0..en.variants.len())
        .map(|i| {
            let v_idx = u32::try_from(i).expect("variant index fits u32");
            BakedPtr::Local(local_variants[&(tid, v_idx)])
        })
        .collect();
    let count = u32::try_from(variants.len()).expect("enum variant count fits u32");
    place.fill_tailed(
        EnumObjectRecipe {
            count,
            type_tag: BakedTag::Own { offset: tag_off },
            name: td.name.as_str().to_owned(),
            package: Some(BakedPtr::Local(root_pkg_ptr)),
            namespace_path: format_ns_opt(&td.namespace),
            docstring: en.docstring.clone(),
            tags,
            variants,
        },
        arena,
    );
}

#[expect(clippy::too_many_arguments)]
fn bake_class<C>(
    _tid: TypeDefId,
    td: &LocalTypeDef,
    cls: &LocalClassDecl,
    tag_off: u32,
    root_pkg_ptr: Pointer<PackageObject>,
    local_functions: &FxHashMap<FuncId, Pointer<RawFunctionObject>>,
    hooks: &[(String, Symbol<HostSymbol>)],
    class_tags: Vec<TagEntryRecipe<HostSymbol>>,
    field_tags: Vec<Vec<TagEntryRecipe<HostSymbol>>>,
    intern_template: &impl Fn(&mut ArenaDefinition<C, HostSymbol>, &TyTemplate) -> ImageTypeId,
    place: Place<ClassObject>,
    arena: &mut ArenaDefinition<C, HostSymbol>,
) {
    let mut kind = ClassKind::empty();
    if cls.rust.is_some()
        || cls.rust_type__vm_only.is_some()
        || cls.declared_crossing.runtime_owned()
    {
        kind |= ClassKind::RUST;
    }
    if cls.is_panic {
        kind |= ClassKind::PANIC;
    }

    let mut method_entries: Vec<(String, Pointer<RawFunctionObject>)> = Vec::new();
    for (hook_name, entry_sym) in hooks {
        let hook_place: Place<RawFunctionObject> = Place::new(arena);
        let hook_ptr = hook_place.pointer();
        hook_place.fill(
            RawFunctionObjectRecipe {
                layout: CalleeLayout::EMPTY,
                entry: *entry_sym,
                identity: FunctionIdentityRecipe::Free(LocalNameRecipe {
                    namespace: format_ns_joined(&td.namespace),
                    name: hook_name.clone(),
                }),
                owner: BakedPtr::Local(root_pkg_ptr),
                namespace: format_ns_opt(&td.namespace),
                docstring: None,
                type_args: Vec::new(),
                value_args: Vec::new(),
                signature: None,
                tags: Vec::new(),
                capture_count: 0,
                body_required_type_args: 0,
                is_macro: false,
                closure_kind: 0,
                has_lends: false,
            },
            arena,
        );
        method_entries.push((hook_name.clone(), hook_ptr));
    }
    if let Some(drop_fid) = cls.drop_hook
        && let Some(&fn_ptr) = local_functions.get(&drop_fid)
    {
        method_entries.push((bex2_abi::CLASS_HOOK_DROP_BAML.to_owned(), fn_ptr));
    }
    for (mname, mfid) in &cls.methods {
        if method_entries.iter().any(|(n, _)| n == mname.as_str()) {
            continue;
        }
        if let Some(&fn_ptr) = local_functions.get(mfid) {
            method_entries.push((mname.as_str().to_owned(), fn_ptr));
        }
    }
    method_entries.sort_by(|a, b| a.0.cmp(&b.0));

    let drop_hook = method_entries
        .iter()
        .position(|(name, _)| name == HookKind::Drop.method())
        .map(|i| u32::try_from(i).expect("method index fits u32"));

    let fields: Vec<ClassFieldRecipe<HostSymbol>> = cls
        .fields
        .iter()
        .zip(field_tags)
        .map(|(f, f_tags)| ClassFieldRecipe {
            name: f.name.as_str().to_owned(),
            ty: intern_template(arena, &f.template),
            docstring: f.docstring.clone(),
            attrs: ClassFieldAttributesRecipe {
                alias: f.alias.clone(),
                skip: f.skip,
                json_rename: f.json_rename.clone(),
                json_flatten: f.json_flatten,
                json_fallback: f.json_fallback,
                json_omit_null: f.json_omit_null,
            },
            tags: f_tags,
        })
        .collect();

    let field_count = u16::try_from(fields.len()).expect("class field count fits u16");
    place.fill_tailed(
        ClassObjectRecipe {
            field_count,
            type_args: u16::try_from(cls.generic_param_count)
                .expect("generic_param_count fits u16"),
            kind,
            type_tag: BakedTag::Own { offset: tag_off },
            name: td.name.as_str().to_owned(),
            package: Some(BakedPtr::Local(root_pkg_ptr)),
            namespace_path: format_ns_opt(&td.namespace),
            docstring: cls.docstring.clone(),
            methods: method_entries
                .into_iter()
                .map(|(key, ptr)| MapEntryRecipe {
                    key,
                    value: BakedPtr::Local(ptr),
                })
                .collect(),
            drop_hook,
            tags: class_tags,
            rust_payload: RustPayloadKind::None,
            fields,
        },
        arena,
    );
}

fn intern_type_key<C>(
    arena: &mut ArenaDefinition<C, HostSymbol>,
    key: &TypeKey,
    resolve_head: &impl Fn(
        &mut ArenaDefinition<C, HostSymbol>,
        TypeDefId,
    ) -> DeclarationSymbol<HostSymbol>,
) -> ImageTypeId {
    let desc = match key {
        TypeKey::Null => TypeDesc::Null,
        TypeKey::Bool => TypeDesc::Bool,
        TypeKey::Int => TypeDesc::Int,
        TypeKey::Float => TypeDesc::Float,
        TypeKey::String => TypeDesc::String,
        TypeKey::Bytes => TypeDesc::Bytes,
        TypeKey::Bigint => TypeDesc::BigInt,
        TypeKey::Resource => TypeDesc::Resource,
        TypeKey::PromptAst => TypeDesc::PromptAst,
        TypeKey::Unknown => TypeDesc::Unknown,
        TypeKey::Never => TypeDesc::Never,
        TypeKey::Type => TypeDesc::Type,
        TypeKey::Class(tid, args) => {
            let class = resolve_head(arena, *tid);
            let type_args = args
                .iter()
                .map(|a| intern_type_key(arena, a, resolve_head))
                .collect();
            TypeDesc::Class { class, type_args }
        }
        TypeKey::Enum(tid) => TypeDesc::Enum(resolve_head(arena, *tid)),
        TypeKey::EnumVariant(tid, vname) => TypeDesc::EnumVariant {
            of: resolve_head(arena, *tid),
            name: vname.clone(),
        },
        TypeKey::Interface(tid, args, assoc) => {
            let interface = resolve_head(arena, *tid);
            let type_args = args
                .iter()
                .map(|a| intern_type_key(arena, a, resolve_head))
                .collect();
            let assoc_bindings = assoc
                .iter()
                .map(|(n, t)| (n.clone(), intern_type_key(arena, t, resolve_head)))
                .collect();
            TypeDesc::Interface {
                interface,
                type_args,
                assoc_bindings,
            }
        }
        TypeKey::TypeAlias(tid) => TypeDesc::TypeAlias(resolve_head(arena, *tid)),
        TypeKey::Array(elem) => TypeDesc::Array(intern_type_key(arena, elem, resolve_head)),
        TypeKey::Map(k, v) => {
            let key = intern_type_key(arena, k, resolve_head);
            let value = intern_type_key(arena, v, resolve_head);
            TypeDesc::Map { key, value }
        }
        TypeKey::Tuple(elems) => TypeDesc::Tuple(
            elems
                .iter()
                .map(|e| intern_type_key(arena, e, resolve_head))
                .collect(),
        ),
        TypeKey::Optional(inner) => TypeDesc::Optional(intern_type_key(arena, inner, resolve_head)),
        TypeKey::Union(members) => TypeDesc::Union(
            members
                .iter()
                .map(|m| intern_type_key(arena, m, resolve_head))
                .collect(),
        ),
        TypeKey::LiteralInt(v) => TypeDesc::LiteralInt(*v),
        TypeKey::LiteralBool(v) => TypeDesc::LiteralBool(*v),
        TypeKey::LiteralString(s) => TypeDesc::LiteralString(s.clone()),
        TypeKey::LiteralFloat(bits) => TypeDesc::LiteralFloat(*bits),
        TypeKey::LiteralBigint(s) => TypeDesc::LiteralBigInt(s.clone()),
        TypeKey::Function {
            kind,
            params,
            ret,
            throws,
            has_lends,
        } => {
            let params = params
                .iter()
                .map(|(name, ty, mode, ownership)| FunctionParamDesc {
                    name: name.clone(),
                    ty: intern_type_key(arena, ty, resolve_head),
                    mode: *mode,
                    ownership: param_ownership_to_u8(*ownership),
                })
                .collect();
            let ret = intern_type_key(arena, ret, resolve_head);
            let throws = intern_type_key(arena, throws, resolve_head);
            TypeDesc::Function {
                kind: closure_kind_to_u8(*kind),
                params,
                ret,
                throws,
                has_lends: *has_lends,
            }
        }
        TypeKey::Future(ok, throws) => {
            let ok = intern_type_key(arena, ok, resolve_head);
            let throws = intern_type_key(arena, throws, resolve_head);
            TypeDesc::Future { ok, throws }
        }
        TypeKey::TypeArgRef(slot) => TypeDesc::TypeArgRef(*slot),
        TypeKey::AssociatedTypeProjection {
            base,
            iface,
            iface_args,
            iface_assoc,
            member,
        } => {
            let base = intern_type_key(arena, base, resolve_head);
            let interface = resolve_head(arena, *iface);
            let interface_args = iface_args
                .iter()
                .map(|a| intern_type_key(arena, a, resolve_head))
                .collect();
            let interface_assoc = iface_assoc
                .iter()
                .map(|(n, t)| (n.clone(), intern_type_key(arena, t, resolve_head)))
                .collect();
            TypeDesc::AssociatedTypeProjection {
                base,
                interface,
                interface_args,
                interface_assoc,
                member: member.clone(),
            }
        }
    };
    arena.type_desc(desc)
}

fn lookup_assoc_idx(program: &LinkedMirProgram, iface_tid: TypeDefId, member: &str) -> u32 {
    let LocalTypeDecl::Interface(LocalInterfaceDecl { assoc, .. }) =
        &program.type_def(iface_tid).1.decl
    else {
        return 0;
    };
    assoc
        .iter()
        .position(|(n, _)| n.as_str() == member)
        .map_or(0, |i| u32::try_from(i).expect("assoc index fits u32"))
}

fn format_ns_joined(ns: &[baml_base::Name]) -> String {
    let mut out = String::new();
    for (i, seg) in ns.iter().enumerate() {
        if i > 0 {
            out.push('.');
        }
        out.push_str(seg.as_str());
    }
    out
}

fn format_ns_opt(ns: &[baml_base::Name]) -> Option<String> {
    if ns.is_empty() {
        None
    } else {
        Some(format_ns_joined(ns))
    }
}

fn to_heap_lang(lang: LangPackage) -> HeapLangPackage {
    match lang {
        LangPackage::Baml => HeapLangPackage::Baml,
        LangPackage::Reflect => HeapLangPackage::Reflect,
        LangPackage::Ai => HeapLangPackage::Ai,
        LangPackage::Log => HeapLangPackage::Log,
        LangPackage::Trace => HeapLangPackage::Trace,
        LangPackage::Testing => HeapLangPackage::Testing,
        LangPackage::Assert => HeapLangPackage::Assert,
        LangPackage::Openai => HeapLangPackage::Openai,
        LangPackage::Anthropic => HeapLangPackage::Anthropic,
        LangPackage::Typesafeai => HeapLangPackage::Typesafeai,
        LangPackage::Google => HeapLangPackage::Google,
        LangPackage::Aws => HeapLangPackage::Aws,
        LangPackage::Vercel => HeapLangPackage::Vercel,
        LangPackage::ClaudeCode => HeapLangPackage::ClaudeCode,
        LangPackage::Codex => HeapLangPackage::Codex,
        LangPackage::Sap => HeapLangPackage::Sap,
        LangPackage::Ast => HeapLangPackage::Ast,
    }
}

fn fnv1a_32(bytes: &[u8]) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for &b in bytes {
        hash ^= u32::from(b);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;

    use baml_base::Name;
    use baml_bcu::{
        ExportedClassBody, ExportedFunction, ExportedType, FuncId, FuncKey, LocalGlobal,
        mir::RuntimeTy,
    };
    use baml_mir_linker::{MountedPackageInput, PackageEdge, PackageKind, link_dynamic, testing};
    use baml_type::WireName;
    use bex2_abi::{ArenaDefinition, ArenaImage, HostSymbol, ImageDependency, ImageLayout};
    use bex2_heap_types::Symbol;
    use rustc_hash::FxHashMap;

    use super::*;
    use crate::{CompileRoots, reach::ReachOptions};

    #[test]
    fn bake_dynamic_package_with_foreign_dependency_and_lay_out() {
        let mut dep_meta = testing::meta("dep");
        dep_meta
            .rows
            .types
            .entry(vec![Name::new("sub")])
            .or_default()
            .insert(
                Name::new("Item"),
                ExportedType::Class {
                    qtn: WireName::own(vec![Name::new("sub")], Name::new("Item")),
                    docstring: None,
                    generic_params: Vec::new(),
                    generic_param_bounds: Vec::new(),
                    body: ExportedClassBody::Fields(vec![(
                        Name::new("x"),
                        baml_type::Ty::Int,
                        baml_bcu::ExportedFieldAttrs::default(),
                    )]),
                    methods: Vec::new(),
                    is_panic: false,
                    crossing: baml_type::ClassCrossing::Fields,
                    json_omit_nulls: false,
                },
            );
        dep_meta
            .rows
            .functions
            .entry(vec![Name::new("sub")])
            .or_default()
            .insert(
                Name::new("make"),
                ExportedFunction {
                    name: Name::new("make"),
                    docstring: None,
                    generic_params: Vec::new(),
                    generic_param_bounds: Vec::new(),
                    params: Vec::new(),
                    return_type: baml_type::Ty::Int,
                    lends: None,
                    callable_throws: baml_type::Ty::Never,
                    builtin_kind: None,
                    is_language_internal: false,
                    is_tagged_template_tag: false,
                    inline: None,
                    origin: baml_bcu::mir::FunctionOrigin::UserDefined,
                },
            );

        // Newly compiled package `app` with a local class `Local`, global `G`, and free function `main`,
        // which imports `dep.sub.make`.
        let mut app_meta = testing::meta("app");
        testing::direct(&mut app_meta.dependencies, "dep", &dep_meta);
        let mut root_module = testing::module(&app_meta, &["main.baml"]);
        let dep = testing::direct(&mut root_module.dependencies, "dep", &dep_meta);
        root_module.type_defs.push_local(testing::type_def(
            "Local",
            LocalTypeDecl::Class(testing::class_decl(vec![testing::class_field(
                "v",
                RuntimeTy::Int,
                TyTemplate::Int,
            )])),
        ));
        root_module.globals.push_local(LocalGlobal {
            namespace: Vec::new(),
            name: Name::new("G"),
            ty: RuntimeTy::Int,
            span: None,
        });
        root_module.funcs.push_local(testing::func(
            FuncKey::Free(WireName::own(Vec::new(), Name::new("main"))),
            testing::bytecode(
                0,
                testing::body(vec![testing::tmp(RuntimeTy::Null)], vec![testing::ret(0)]),
            ),
        ));
        let make = WireName::qualified(dep, vec![Name::new("sub")], Name::new("make"));
        root_module.funcs.push_import(FuncKey::Free(make));
        let root_module = root_module
            .finish()
            .expect("test root module is deterministic");

        let linked = link_dynamic(
            &[MountedPackageInput {
                display_name: Name::new("dep"),
                kind: PackageKind::Ordinary,
                meta: &dep_meta,
                edges: Vec::new(),
            }],
            Name::new("app"),
            vec![PackageEdge {
                name: Name::new("dep"),
                target: PackageIdx::new(0),
            }],
            &app_meta,
            &root_module,
        )
        .expect("link_dynamic succeeds");

        let roots = CompileRoots::root_package(&linked.program);
        let reach = crate::reach::analyze_with(
            &linked.program,
            &roots,
            ReachOptions {
                open_world: true,
                runtime_compile_natives: true,
            },
        );
        let plan = DynamicPackagePlan::new(
            &linked,
            &[DynamicPackageOrigin::Direct {
                edge: "dep".to_owned(),
            }],
        );

        let mut arena: ArenaDefinition<Infallible, HostSymbol> = ArenaDefinition::default();
        let mut baked = bake_dynamic_package_arena(
            &plan,
            &reach,
            b"fake-surface".to_vec(),
            &mut arena,
            |cfid| Some(Symbol::External(HostSymbol::WasmTableEntry(cfid.0 + 1))),
            &FxHashMap::default(),
        );

        let dep_item_tid = TypeDefId::new(0);
        let dep_make_fid = FuncId::new(0);
        assert_eq!(
            linked.program.func(dep_make_fid).1.key,
            FuncKey::Free(WireName::own(vec![Name::new("sub")], Name::new("make")))
        );
        let item_sym = plan.foreign_type_symbol(&mut arena, dep_item_tid);
        let make_sym = plan.foreign_func_symbol(&mut arena, dep_make_fid, true);
        let _item_slot = baked.intern_foreign_ptr(&mut arena, item_sym);
        let _make_slot = baked.intern_foreign_ptr(&mut arena, make_sym);

        assert_eq!(baked.own_globals, 1);
        assert_eq!(baked.local_classes.len(), 1);
        assert_eq!(baked.local_functions.len(), 1);

        let (contents, _layout) = ImageLayout::lay_out(arena).expect("lay_out succeeds");
        let image = ArenaImage {
            contents,
            dependencies: plan.dependencies,
        };
        assert_eq!(image.contents.packages.len(), 1);
        assert_eq!(image.contents.own_tags, 1);
        assert_eq!(
            image.dependencies,
            vec![ImageDependency::Direct {
                package: 0,
                edge: "dep".to_owned(),
            }]
        );
    }

    #[test]
    fn bake_dynamic_package_arena_preserves_lambda_signature() {
        use baml_bcu::mir::{
            BlockId, MirFunction, Place, RuntimeSignature, Rvalue, Statement, StatementKind,
            Terminator,
        };
        use baml_mir_linker::testing;
        use bex2_abi::image::{ImageAddress, ImageLayout, ImageTarget};
        use bex2_heap_types::{FixupValue, FunctionSignatureMeta, RawFunctionObject, TypeDesc};

        let app_meta = testing::meta("app");
        let mut root_module = testing::module(&app_meta, &["main.baml"]);

        let mut lambda_mir = testing::bytecode(
            1,
            testing::body(
                vec![
                    testing::tmp(RuntimeTy::String),
                    testing::tmp(RuntimeTy::Int),
                ],
                vec![testing::ret(0)],
            ),
        );
        lambda_mir.signature = Some(RuntimeSignature {
            docstring: Some("lambda doc".to_owned()),
            display_type_params: Vec::new(),
            type_param_names: Vec::new(),
            generic_param_bounds: Vec::new(),
            display_param_types: vec!["int".to_owned()],
            display_return_type: "string".to_owned(),
            param_names: vec!["x".to_owned()],
            param_has_default: vec![false],
            param_ownership: vec![baml_type::ParamOwnership::Look],
            closure_kind: baml_type::ClosureKind::Shared,
            has_lends: false,
            param_types: vec![TyTemplate::Int],
            return_type: TyTemplate::String,
            throws_type: TyTemplate::Bool,
        });

        let main_body = testing::body(
            vec![
                testing::tmp(RuntimeTy::Null),
                testing::tmp(RuntimeTy::Unknown),
            ],
            vec![baml_bcu::mir::BasicBlock {
                id: BlockId(0),
                statements: vec![Statement {
                    kind: StatementKind::Assign {
                        destination: Place::Local(baml_bcu::mir::Local(1)),
                        value: Rvalue::MakeClosure {
                            lambda_idx: 0,
                            captures: Vec::new(),
                            type_arg_templates: Vec::new(),
                        },
                    },
                    span: None,
                }],
                terminator: Some(Terminator::Return),
                terminator_span: None,
                unwind: None,
                handling: None,
                inline: None,
                landing: None,
                shielded: false,
            }],
        );
        let mut main_mir: MirFunction = testing::bytecode(0, main_body);
        main_mir.lambdas.push(lambda_mir);

        root_module.funcs.push_local(testing::func(
            FuncKey::Free(WireName::own(Vec::new(), Name::new("main"))),
            main_mir,
        ));
        let root_module = root_module.finish().expect("root module");

        let linked = link_dynamic(&[], Name::new("app"), Vec::new(), &app_meta, &root_module)
            .expect("link_dynamic succeeds");
        let roots = CompileRoots::root_package(&linked.program);
        let reach = crate::reach::analyze_with(
            &linked.program,
            &roots,
            ReachOptions {
                open_world: true,
                runtime_compile_natives: true,
            },
        );
        let plan = DynamicPackagePlan::new(&linked, &[]);
        let mut arena: ArenaDefinition<Infallible, HostSymbol> = ArenaDefinition::default();
        let baked = bake_dynamic_package_arena(
            &plan,
            &reach,
            b"fake-surface".to_vec(),
            &mut arena,
            |cfid| Some(Symbol::External(HostSymbol::WasmTableEntry(cfid.0 + 1))),
            &FxHashMap::default(),
        );
        assert_eq!(baked.local_lambdas.len(), 1);
        let &lam_ptr = baked.local_lambdas.values().next().unwrap();

        let (contents, layout) = ImageLayout::lay_out(arena).expect("lay_out succeeds");
        let lam_addr = layout
            .address(lam_ptr.allocation())
            .expect("lambda address");
        let sig_field_addr = ImageAddress {
            section: lam_addr.section,
            offset: lam_addr.offset
                + u64::try_from(core::mem::offset_of!(RawFunctionObject, signature)).unwrap(),
        };
        let sig_addr = contents
            .fixups
            .iter()
            .find_map(|f| match (f.at == sig_field_addr, f.value) {
                (
                    true,
                    FixupValue::Address {
                        target: ImageTarget::Image(addr),
                        addend: 0,
                    },
                ) => Some(addr),
                _ => None,
            })
            .expect("baked scion lambda must have FunctionSignatureMeta fixup");

        let ret_addr = ImageAddress {
            section: sig_addr.section,
            offset: sig_addr.offset
                + u64::try_from(core::mem::offset_of!(FunctionSignatureMeta, ret_ty)).unwrap(),
        };
        let throws_addr = ImageAddress {
            section: sig_addr.section,
            offset: sig_addr.offset
                + u64::try_from(core::mem::offset_of!(FunctionSignatureMeta, throws_ty)).unwrap(),
        };
        let template_at = |addr: ImageAddress| {
            let tid = contents
                .fixups
                .iter()
                .find_map(|f| match (f.at == addr, f.value) {
                    (true, FixupValue::Template(tid)) => Some(tid),
                    _ => None,
                })
                .expect("expected template fixup");
            &contents.types[tid.0 as usize]
        };
        assert_eq!(template_at(ret_addr), &TypeDesc::String);
        assert_eq!(template_at(throws_addr), &TypeDesc::Bool);
        assert!(contents.types.contains(&TypeDesc::Int));
        assert!(contents.texts.iter().any(|t| t == "x"));
        assert!(contents.texts.iter().any(|t| t == "lambda doc"));
    }
}
