//! Startup materialization of Borsh-encoded [`StaticProgramMetadata`] into a
//! contiguous [`PackageArena`] of live `baml_heap2_types` heap objects.

use std::{
    collections::HashMap,
    mem::{needs_drop, transmute},
    ptr::NonNull,
};

use baml_heap2_types::{
    ArenaList, ArenaMap, CalleeLayout, ClassAttributes, ClassField, ClassFieldAttributes,
    ClassHooks, ClassKind, ClassObject, CleanupFn, EntryPoint, EnumAttributes, EnumObject,
    EnumVariantAttributes, EnumVariantObject, EqFn, FromJsonFn, FunctionIdentity, ImplRuleObject,
    InterfaceMethod, InterfaceObject, LocalName, MethodImpl, Object, PackageArena, PackageObject,
    RawFunctionObject, RustPayloadKind, SharedStr, SlotIndex, StaticClassHooks,
    StaticProgramMetadata, StaticRuntimeTables, StaticTypeDesc, StringObject, ThinPtr, ToJsonFn,
    ToStringFn, TypeHead, TypeObject, TypeTag,
};
use baml_type::{Freshness, Literal, Name, Package, QualifiedTypeName, RealizedTy, TyTemplate};

use crate::{PackageArenaBuilder, PackageArenaSizer};

/// Live materialized static program objects anchored in a single [`PackageArena`].
pub struct MaterializedProgram {
    arena: ThinPtr<PackageArena>,
    packages: Vec<ThinPtr<PackageObject>>,
    classes: Vec<ThinPtr<ClassObject>>,
    enums: Vec<ThinPtr<EnumObject>>,
    variants: Vec<ThinPtr<EnumVariantObject>>,
    interfaces: Vec<ThinPtr<InterfaceObject>>,
    types: Vec<ThinPtr<TypeObject>>,
    functions: Vec<ThinPtr<RawFunctionObject>>,
    strings: Vec<ThinPtr<StringObject>>,
    classes_by_name: HashMap<(String, String), ThinPtr<ClassObject>>,
    enums_by_name: HashMap<(String, String), ThinPtr<EnumObject>>,
}

impl MaterializedProgram {
    /// Returns the backing [`ThinPtr<PackageArena>`].
    pub const fn arena(&self) -> ThinPtr<PackageArena> {
        self.arena
    }

    /// Looks up a materialized [`ClassObject`] by `(package_name, dotted_name)`.
    pub fn lookup_class(&self, pkg_name: &str, dotted_name: &str) -> Option<ThinPtr<ClassObject>> {
        self.classes_by_name
            .get(&(pkg_name.to_owned(), dotted_name.to_owned()))
            .copied()
    }

    /// Looks up a materialized [`EnumObject`] by `(package_name, dotted_name)`.
    pub fn lookup_enum(&self, pkg_name: &str, dotted_name: &str) -> Option<ThinPtr<EnumObject>> {
        self.enums_by_name
            .get(&(pkg_name.to_owned(), dotted_name.to_owned()))
            .copied()
    }

    pub fn packages(&self) -> &[ThinPtr<PackageObject>] {
        &self.packages
    }

    pub fn classes(&self) -> &[ThinPtr<ClassObject>] {
        &self.classes
    }

    pub fn enums(&self) -> &[ThinPtr<EnumObject>] {
        &self.enums
    }

    pub fn variants(&self) -> &[ThinPtr<EnumVariantObject>] {
        &self.variants
    }

    pub fn interfaces(&self) -> &[ThinPtr<InterfaceObject>] {
        &self.interfaces
    }

    pub fn types(&self) -> &[ThinPtr<TypeObject>] {
        &self.types
    }

    pub fn functions(&self) -> &[ThinPtr<RawFunctionObject>] {
        &self.functions
    }

    pub fn strings(&self) -> &[ThinPtr<StringObject>] {
        &self.strings
    }

    /// Releases every object and list inside the backing [`PackageArena`] and
    /// frees the arena memory.
    ///
    /// # Safety
    ///
    /// No pointers into this program's arena may remain live or be dereferenced
    /// after calling `release`.
    #[expect(unsafe_code)]
    pub unsafe fn release(self) {
        // SAFETY: caller's contract.
        unsafe { PackageArena::release(self.arena) };
    }
}

fn dotted_name(namespace_path: Option<&str>, name: &str) -> String {
    match namespace_path {
        Some(ns) if !ns.is_empty() => format!("{ns}.{name}"),
        _ => name.to_owned(),
    }
}

fn split_namespace(namespace_path: Option<&str>) -> Vec<Name> {
    match namespace_path {
        Some(ns) if !ns.is_empty() => ns.split('.').map(Name::new).collect(),
        _ => Vec::new(),
    }
}

fn qualified_name(
    meta: &StaticProgramMetadata,
    pkg_idx: u32,
    namespace_path: Option<&str>,
    name: &str,
) -> QualifiedTypeName {
    let pkg = &meta.packages[pkg_idx as usize];
    QualifiedTypeName::qualified(
        Package::from_name(Name::new(&pkg.name)),
        split_namespace(namespace_path),
        Name::new(name),
    )
}

fn resolve_entry_point(fn_ptrs: &[*const u8], idx: u32) -> EntryPoint {
    let raw = fn_ptrs[idx as usize];
    let nn = NonNull::new(raw.cast_mut())
        .unwrap_or_else(|| panic!("static fn_ptrs[{idx}] must be non-null"));
    EntryPoint::from_ptr(nn)
}

#[expect(unsafe_code)]
unsafe fn resolve_class_hooks(fn_ptrs: &[*const u8], hooks: StaticClassHooks) -> ClassHooks {
    fn get_non_null(fn_ptrs: &[*const u8], idx: Option<u32>) -> Option<*const u8> {
        idx.map(|i| {
            let p = fn_ptrs[i as usize];
            assert!(!p.is_null(), "class hook fn_ptrs[{i}] must be non-null");
            p
        })
    }
    // SAFETY: Cranelift pairs each hook index in `StaticClassHooks` with a compiled
    // `extern "C"` function of the matching signature in `__baml_static_fn_ptrs`.
    unsafe {
        ClassHooks {
            from_json: get_non_null(fn_ptrs, hooks.from_json)
                .map(|p| transmute::<*const u8, FromJsonFn>(p)),
            to_json: get_non_null(fn_ptrs, hooks.to_json)
                .map(|p| transmute::<*const u8, ToJsonFn>(p)),
            eq: get_non_null(fn_ptrs, hooks.eq).map(|p| transmute::<*const u8, EqFn>(p)),
            to_string: get_non_null(fn_ptrs, hooks.to_string)
                .map(|p| transmute::<*const u8, ToStringFn>(p)),
            cleanup: get_non_null(fn_ptrs, hooks.cleanup)
                .map(|p| transmute::<*const u8, CleanupFn>(p)),
        }
    }
}

fn build_ty_template_named(meta: &StaticProgramMetadata, ty_idx: u32) -> TyTemplate {
    match &meta.types[ty_idx as usize] {
        StaticTypeDesc::Null => TyTemplate::Null,
        StaticTypeDesc::Bool => TyTemplate::Bool,
        StaticTypeDesc::Int => TyTemplate::Int,
        StaticTypeDesc::Float => TyTemplate::Float,
        StaticTypeDesc::String => TyTemplate::String,
        StaticTypeDesc::Bytes => TyTemplate::Uint8Array,
        StaticTypeDesc::BigInt => TyTemplate::Bigint,
        StaticTypeDesc::Class(ci, args) => {
            let cls = &meta.classes[*ci as usize];
            let head = qualified_name(meta, cls.pkg_idx, cls.namespace_path.as_deref(), &cls.name);
            let args: Box<[TyTemplate]> = args
                .iter()
                .map(|&a| build_ty_template_named(meta, a))
                .collect();
            TyTemplate::Class(head, args)
        }
        StaticTypeDesc::Enum(ei) => {
            let en = &meta.enums[*ei as usize];
            let head = qualified_name(meta, en.pkg_idx, en.namespace_path.as_deref(), &en.name);
            TyTemplate::Enum(head)
        }
        StaticTypeDesc::Interface(ii, args) => {
            let iface = &meta.interfaces[*ii as usize];
            let head = qualified_name(
                meta,
                iface.pkg_idx,
                iface.namespace_path.as_deref(),
                &iface.name,
            );
            let args: Box<[TyTemplate]> = args
                .iter()
                .map(|&a| build_ty_template_named(meta, a))
                .collect();
            TyTemplate::Interface(head, args, Box::new([]))
        }
        StaticTypeDesc::Array(elem) => {
            TyTemplate::List(Box::new(build_ty_template_named(meta, *elem)))
        }
        StaticTypeDesc::Map(k, v) => TyTemplate::Map {
            key: Box::new(build_ty_template_named(meta, *k)),
            value: Box::new(build_ty_template_named(meta, *v)),
        },
        StaticTypeDesc::Tuple(elems) => TyTemplate::Tuple(
            elems
                .iter()
                .map(|&e| build_ty_template_named(meta, e))
                .collect(),
        ),
        StaticTypeDesc::Optional(inner) => TyTemplate::Union(Box::new([
            build_ty_template_named(meta, *inner),
            TyTemplate::Null,
        ])),
        StaticTypeDesc::Union(members) => TyTemplate::Union(
            members
                .iter()
                .map(|&m| build_ty_template_named(meta, m))
                .collect(),
        ),
        StaticTypeDesc::LiteralInt(n) => TyTemplate::Literal(Literal::Int(*n), Freshness::Regular),
        StaticTypeDesc::LiteralBool(b) => {
            TyTemplate::Literal(Literal::Bool(*b), Freshness::Regular)
        }
        StaticTypeDesc::LiteralString(s) => {
            TyTemplate::Literal(Literal::String(s.clone()), Freshness::Regular)
        }
        StaticTypeDesc::LiteralFloat(bits) => TyTemplate::Literal(
            Literal::Float(f64::from_bits(*bits).to_string()),
            Freshness::Regular,
        ),
        StaticTypeDesc::Function => TyTemplate::Function {
            params: Box::new([]),
            ret: Box::new(TyTemplate::Unknown),
            throws: Box::new(TyTemplate::Never),
        },
        StaticTypeDesc::Future => {
            TyTemplate::Future(Box::new(TyTemplate::Unknown), Box::new(TyTemplate::Never))
        }
        StaticTypeDesc::Unknown => TyTemplate::Unknown,
        StaticTypeDesc::Never => TyTemplate::Never,
        StaticTypeDesc::Type => TyTemplate::Type,
    }
}

#[expect(unsafe_code)]
fn class_type_head(
    meta: &StaticProgramMetadata,
    class_ptrs: &[ThinPtr<ClassObject>],
    ci: u32,
) -> TypeHead {
    let cls = &meta.classes[ci as usize];
    TypeHead {
        type_tag: TypeTag::from_raw(cls.type_tag),
        // SAFETY: `ClassObject` is a heap object layout.
        declaration: unsafe { class_ptrs[ci as usize].cast::<Object>() },
    }
}

#[expect(unsafe_code)]
fn enum_type_head(
    meta: &StaticProgramMetadata,
    enum_ptrs: &[ThinPtr<EnumObject>],
    ei: u32,
) -> TypeHead {
    let en = &meta.enums[ei as usize];
    TypeHead {
        type_tag: TypeTag::from_raw(en.type_tag),
        // SAFETY: `EnumObject` is a heap object layout.
        declaration: unsafe { enum_ptrs[ei as usize].cast::<Object>() },
    }
}

#[expect(unsafe_code)]
fn interface_type_head(
    meta: &StaticProgramMetadata,
    iface_ptrs: &[ThinPtr<InterfaceObject>],
    ii: u32,
) -> TypeHead {
    let iface = &meta.interfaces[ii as usize];
    TypeHead {
        type_tag: TypeTag::from_raw(iface.type_tag),
        // SAFETY: `InterfaceObject` is a heap object layout.
        declaration: unsafe { iface_ptrs[ii as usize].cast::<Object>() },
    }
}

fn build_realized_ty(
    meta: &StaticProgramMetadata,
    class_ptrs: &[ThinPtr<ClassObject>],
    enum_ptrs: &[ThinPtr<EnumObject>],
    iface_ptrs: &[ThinPtr<InterfaceObject>],
    ty_idx: u32,
) -> RealizedTy<TypeHead> {
    match &meta.types[ty_idx as usize] {
        StaticTypeDesc::Null => RealizedTy::Null,
        StaticTypeDesc::Bool => RealizedTy::Bool,
        StaticTypeDesc::Int => RealizedTy::Int,
        StaticTypeDesc::Float => RealizedTy::Float,
        StaticTypeDesc::String => RealizedTy::String,
        StaticTypeDesc::Bytes => RealizedTy::Uint8Array,
        StaticTypeDesc::BigInt => RealizedTy::Bigint,
        StaticTypeDesc::Class(ci, args) => {
            let head = class_type_head(meta, class_ptrs, *ci);
            let args: Box<[RealizedTy<TypeHead>]> = args
                .iter()
                .map(|&a| build_realized_ty(meta, class_ptrs, enum_ptrs, iface_ptrs, a))
                .collect();
            RealizedTy::Class(head, args)
        }
        StaticTypeDesc::Enum(ei) => RealizedTy::Enum(enum_type_head(meta, enum_ptrs, *ei)),
        StaticTypeDesc::Interface(ii, args) => {
            let head = interface_type_head(meta, iface_ptrs, *ii);
            let args: Box<[RealizedTy<TypeHead>]> = args
                .iter()
                .map(|&a| build_realized_ty(meta, class_ptrs, enum_ptrs, iface_ptrs, a))
                .collect();
            RealizedTy::Interface(head, args, Box::new([]))
        }
        StaticTypeDesc::Array(elem) => RealizedTy::List(Box::new(build_realized_ty(
            meta, class_ptrs, enum_ptrs, iface_ptrs, *elem,
        ))),
        StaticTypeDesc::Map(k, v) => RealizedTy::Map {
            key: Box::new(build_realized_ty(
                meta, class_ptrs, enum_ptrs, iface_ptrs, *k,
            )),
            value: Box::new(build_realized_ty(
                meta, class_ptrs, enum_ptrs, iface_ptrs, *v,
            )),
        },
        StaticTypeDesc::Tuple(elems) => RealizedTy::Tuple(
            elems
                .iter()
                .map(|&e| build_realized_ty(meta, class_ptrs, enum_ptrs, iface_ptrs, e))
                .collect(),
        ),
        StaticTypeDesc::Optional(inner) => RealizedTy::optional(build_realized_ty(
            meta, class_ptrs, enum_ptrs, iface_ptrs, *inner,
        )),
        StaticTypeDesc::Union(members) => RealizedTy::Union(
            members
                .iter()
                .map(|&m| build_realized_ty(meta, class_ptrs, enum_ptrs, iface_ptrs, m))
                .collect(),
        ),
        StaticTypeDesc::LiteralInt(n) => RealizedTy::Literal(Literal::Int(*n), Freshness::Regular),
        StaticTypeDesc::LiteralBool(b) => {
            RealizedTy::Literal(Literal::Bool(*b), Freshness::Regular)
        }
        StaticTypeDesc::LiteralString(s) => {
            RealizedTy::Literal(Literal::String(s.clone()), Freshness::Regular)
        }
        StaticTypeDesc::LiteralFloat(bits) => RealizedTy::Literal(
            Literal::Float(f64::from_bits(*bits).to_string()),
            Freshness::Regular,
        ),
        StaticTypeDesc::Function => RealizedTy::Function {
            params: Box::new([]),
            ret: Box::new(RealizedTy::Unknown),
            throws: Box::new(RealizedTy::Never),
        },
        StaticTypeDesc::Future => {
            RealizedTy::Future(Box::new(RealizedTy::Unknown), Box::new(RealizedTy::Never))
        }
        StaticTypeDesc::Unknown => RealizedTy::Unknown,
        StaticTypeDesc::Never => RealizedTy::Never,
        StaticTypeDesc::Type => RealizedTy::Type,
    }
}

fn build_ty_template_head(
    meta: &StaticProgramMetadata,
    class_ptrs: &[ThinPtr<ClassObject>],
    enum_ptrs: &[ThinPtr<EnumObject>],
    iface_ptrs: &[ThinPtr<InterfaceObject>],
    ty_idx: u32,
) -> TyTemplate<TypeHead> {
    TyTemplate::from(build_realized_ty(
        meta, class_ptrs, enum_ptrs, iface_ptrs, ty_idx,
    ))
}

/// Computes the exact `PackageArena::data` byte size needed to materialize `meta`,
/// matching the exact allocation order of Pass 1 and Pass 2 in
/// [`materialize_static_metadata`].
fn compute_arena_bytes(meta: &StaticProgramMetadata) -> usize {
    use std::mem::{align_of, size_of};

    let mut sizer = PackageArenaSizer::new();

    // Pass 1: Object slots (no drops yet).
    for _ in &meta.packages {
        sizer.reserve_raw(size_of::<PackageObject>(), align_of::<PackageObject>());
    }
    for cls in &meta.classes {
        sizer.reserve_raw(ClassObject::alloc_size(cls.fields.len()), 16);
    }
    for en in &meta.enums {
        sizer.reserve_raw(EnumObject::alloc_size(en.variants.len()), 16);
        for _ in &en.variants {
            sizer.reserve_raw(
                size_of::<EnumVariantObject>(),
                align_of::<EnumVariantObject>(),
            );
        }
    }
    for iface in &meta.interfaces {
        sizer.reserve_raw(InterfaceObject::alloc_size(iface.method_names.len()), 16);
    }
    for _ in &meta.functions {
        sizer.reserve_raw(
            size_of::<RawFunctionObject>(),
            align_of::<RawFunctionObject>(),
        );
    }
    for _ in &meta.types {
        sizer.reserve_raw(size_of::<TypeObject>(), align_of::<TypeObject>());
    }
    for _ in &meta.strings {
        sizer.reserve_raw(size_of::<StringObject>(), align_of::<StringObject>());
    }

    // Pass 2a: Class drop nodes.
    if const { needs_drop::<ClassObject>() } {
        for _ in &meta.classes {
            sizer.reserve_drop();
        }
    }

    // Pass 2b: EnumVariant + Enum drop nodes.
    for en in &meta.enums {
        if const { needs_drop::<EnumVariantObject>() } {
            for _ in &en.variants {
                sizer.reserve_drop();
            }
        }
        if const { needs_drop::<EnumObject>() } {
            sizer.reserve_drop();
        }
    }

    // Pass 2c: Function drop nodes.
    if const { needs_drop::<RawFunctionObject>() } {
        for _ in &meta.functions {
            sizer.reserve_drop();
        }
    }

    // Pass 2d: Interface nested lists, static_rules, and drop node.
    for iface in &meta.interfaces {
        for rule in &iface.impl_rules {
            sizer.reserve_slice::<TyTemplate<TypeHead>>(rule.interface_args_ty_indices.len());
            sizer.reserve_slice::<Option<MethodImpl>>(rule.method_fn_indices.len());
            sizer.reserve_slice::<SlotIndex>(rule.field_links.len());
        }
        sizer.reserve_slice::<ImplRuleObject>(iface.impl_rules.len());
        if const { needs_drop::<InterfaceObject>() } {
            sizer.reserve_drop();
        }
    }

    // Pass 2e: Type drop nodes.
    if const { needs_drop::<TypeObject>() } {
        for _ in &meta.types {
            sizer.reserve_drop();
        }
    }

    // Pass 2f: String drop nodes.
    if const { needs_drop::<StringObject>() } {
        for _ in &meta.strings {
            sizer.reserve_drop();
        }
    }

    // Pass 2g: Package declaration ArenaMaps + Package drop node.
    let pkg_count = meta.packages.len();
    let mut pkg_class_counts = vec![0usize; pkg_count];
    let mut pkg_enum_counts = vec![0usize; pkg_count];
    let mut pkg_func_counts = vec![0usize; pkg_count];
    let mut pkg_iface_counts = vec![0usize; pkg_count];

    for cls in &meta.classes {
        pkg_class_counts[cls.pkg_idx as usize] += 1;
    }
    for en in &meta.enums {
        pkg_enum_counts[en.pkg_idx as usize] += 1;
    }
    for func in &meta.functions {
        pkg_func_counts[func.pkg_idx as usize] += 1;
    }
    for iface in &meta.interfaces {
        pkg_iface_counts[iface.pkg_idx as usize] += 1;
    }

    for pkg_idx in 0..pkg_count {
        sizer.reserve_map::<LocalName, ThinPtr<ClassObject>>(pkg_class_counts[pkg_idx]);
        sizer.reserve_map::<LocalName, ThinPtr<EnumObject>>(pkg_enum_counts[pkg_idx]);
        sizer.reserve_map::<LocalName, ThinPtr<RawFunctionObject>>(pkg_func_counts[pkg_idx]);
        sizer.reserve_map::<LocalName, ThinPtr<InterfaceObject>>(pkg_iface_counts[pkg_idx]);
        if const { needs_drop::<PackageObject>() } {
            sizer.reserve_drop();
        }
    }

    sizer.finish()
}

/// Decodes Borsh-serialized [`StaticProgramMetadata`], materializes all static
/// `baml_heap2_types` objects inside a single [`PackageArena`], populates every
/// pointer array in `tables`, and applies all `export_type_patches`.
///
/// # Safety
///
/// - Every non-zero count in `tables` must pair with a non-null, uniquely
///   writable pointer array of matching length (matching the corresponding
///   length in `meta_bytes`).
/// - Every `ExportTypePatch::target_slot` in `tables` must point to a valid,
///   uniquely writable `*const TypeObject` slot.
/// - Every function pointer index referenced in `meta_bytes` must be in bounds
///   of `fn_ptrs` and point to a compiled function of the expected ABI.
#[expect(unsafe_code)]
pub unsafe fn materialize_static_metadata(
    meta_bytes: &[u8],
    fn_ptrs: &[*const u8],
    tables: &StaticRuntimeTables,
) -> MaterializedProgram {
    let meta: StaticProgramMetadata =
        borsh::from_slice(meta_bytes).expect("failed to Borsh-decode StaticProgramMetadata");

    let data_bytes = compute_arena_bytes(&meta);
    let mut builder = PackageArenaBuilder::with_capacity(data_bytes);
    let arena_ptr = builder.arena_ptr();

    // Pass 1: Reserve addresses for all objects so cyclic/cross references can
    // point directly to their final `ThinPtr`s.
    let mut pkg_slots = Vec::with_capacity(meta.packages.len());
    let mut pkg_ptrs = Vec::with_capacity(meta.packages.len());
    for _ in &meta.packages {
        let slot = builder.reserve_slot::<PackageObject>();
        // SAFETY: slot will be initialized below before `arena` is exposed.
        pkg_ptrs.push(unsafe { ThinPtr::<PackageObject>::from_addr(slot.cast()) });
        pkg_slots.push(slot);
    }

    let mut class_slots = Vec::with_capacity(meta.classes.len());
    let mut class_ptrs = Vec::with_capacity(meta.classes.len());
    for cls in &meta.classes {
        let slot = builder.reserve_unsized_slot(ClassObject::alloc_size(cls.fields.len()));
        // SAFETY: slot will be initialized below before `arena` is exposed.
        class_ptrs.push(unsafe { ThinPtr::<ClassObject>::from_addr(slot.cast()) });
        class_slots.push(slot);
    }

    let mut enum_slots = Vec::with_capacity(meta.enums.len());
    let mut enum_ptrs = Vec::with_capacity(meta.enums.len());
    let total_variants: usize = meta.enums.iter().map(|e| e.variants.len()).sum();
    let mut variant_slots = Vec::with_capacity(total_variants);
    let mut variant_ptrs = Vec::with_capacity(total_variants);
    let mut enum_variant_ranges = Vec::with_capacity(meta.enums.len());
    for en in &meta.enums {
        let slot = builder.reserve_unsized_slot(EnumObject::alloc_size(en.variants.len()));
        // SAFETY: slot will be initialized below.
        enum_ptrs.push(unsafe { ThinPtr::<EnumObject>::from_addr(slot.cast()) });
        enum_slots.push(slot);
        let start = variant_ptrs.len();
        for _ in &en.variants {
            let vslot = builder.reserve_slot::<EnumVariantObject>();
            // SAFETY: slot will be initialized below.
            variant_ptrs.push(unsafe { ThinPtr::<EnumVariantObject>::from_addr(vslot.cast()) });
            variant_slots.push(vslot);
        }
        enum_variant_ranges.push(start..variant_ptrs.len());
    }

    let mut iface_slots = Vec::with_capacity(meta.interfaces.len());
    let mut iface_ptrs = Vec::with_capacity(meta.interfaces.len());
    for iface in &meta.interfaces {
        let slot =
            builder.reserve_unsized_slot(InterfaceObject::alloc_size(iface.method_names.len()));
        // SAFETY: slot will be initialized below.
        iface_ptrs.push(unsafe { ThinPtr::<InterfaceObject>::from_addr(slot.cast()) });
        iface_slots.push(slot);
    }

    let mut func_slots = Vec::with_capacity(meta.functions.len());
    let mut func_ptrs = Vec::with_capacity(meta.functions.len());
    for _ in &meta.functions {
        let slot = builder.reserve_slot::<RawFunctionObject>();
        // SAFETY: slot will be initialized below.
        func_ptrs.push(unsafe { ThinPtr::<RawFunctionObject>::from_addr(slot.cast()) });
        func_slots.push(slot);
    }

    let mut type_slots = Vec::with_capacity(meta.types.len());
    let mut type_ptrs = Vec::with_capacity(meta.types.len());
    for _ in &meta.types {
        let slot = builder.reserve_slot::<TypeObject>();
        // SAFETY: slot will be initialized below.
        type_ptrs.push(unsafe { ThinPtr::<TypeObject>::from_addr(slot.cast()) });
        type_slots.push(slot);
    }

    let mut string_slots = Vec::with_capacity(meta.strings.len());
    let mut string_ptrs = Vec::with_capacity(meta.strings.len());
    for _ in &meta.strings {
        let slot = builder.reserve_slot::<StringObject>();
        // SAFETY: slot will be initialized below.
        string_ptrs.push(unsafe { ThinPtr::<StringObject>::from_addr(slot.cast()) });
        string_slots.push(slot);
    }

    // Pass 2: Initialize every object in-place and register drops.
    let mut classes_by_name = HashMap::with_capacity(meta.classes.len());
    let mut enums_by_name = HashMap::with_capacity(meta.enums.len());

    // 2a. Classes
    for (idx, cls) in meta.classes.iter().enumerate() {
        let slot = class_slots[idx];
        let mut kind = ClassKind::empty();
        if cls.is_rust {
            kind |= ClassKind::RUST;
        }
        if cls.is_panic {
            kind |= ClassKind::PANIC;
        }
        let field_count = u16::try_from(cls.fields.len()).expect("class field count fits in u16");
        // SAFETY: hook indices are validated against `fn_ptrs` by caller's contract.
        let hooks = unsafe { resolve_class_hooks(fn_ptrs, cls.hooks) };
        let pkg_ptr = pkg_ptrs[cls.pkg_idx as usize];
        // SAFETY: `slot` was allocated with `ClassObject::alloc_size(cls.fields.len())`.
        unsafe {
            ClassObject::init_prefix(
                slot.as_ptr(),
                field_count,
                cls.type_args,
                kind,
                TypeTag::from_raw(cls.type_tag),
                SharedStr::from(cls.name.as_str()),
                Some(pkg_ptr),
                cls.namespace_path.as_deref().map(SharedStr::from),
                ArenaMap::empty(),
                None,
                ClassAttributes::default(),
                RustPayloadKind::None,
                hooks,
            );
            let fields_ptr = ClassObject::fields_ptr_raw(slot.as_ptr());
            for (fi, f) in cls.fields.iter().enumerate() {
                fields_ptr.add(fi).write(ClassField {
                    name: SharedStr::from(f.name.as_str()),
                    ty: build_ty_template_named(&meta, f.ty_idx),
                    docstring: None,
                    attrs: ClassFieldAttributes {
                        alias: f.alias.as_deref().map(SharedStr::from),
                        skip: f.skip,
                        json_rename: f.json_rename.as_deref().map(SharedStr::from),
                        json_omit_null: f.json_omit_null,
                        ..ClassFieldAttributes::default()
                    },
                });
            }
            if const { needs_drop::<ClassObject>() } {
                builder.register_object_drop(class_ptrs[idx].cast());
            }
        }
        let pkg_name = meta.packages[cls.pkg_idx as usize].name.clone();
        classes_by_name.insert(
            (
                pkg_name,
                dotted_name(cls.namespace_path.as_deref(), &cls.name),
            ),
            class_ptrs[idx],
        );
    }

    // 2b. Enums and EnumVariants
    for (ei, en) in meta.enums.iter().enumerate() {
        let slot = enum_slots[ei];
        let v_range = enum_variant_ranges[ei].clone();
        let owner_ptr = enum_ptrs[ei];
        let enum_tag = TypeTag::from_raw(en.type_tag);
        let pkg_ptr = pkg_ptrs[en.pkg_idx as usize];

        for (local_vi, v) in en.variants.iter().enumerate() {
            let global_vi = v_range.start + local_vi;
            let vslot = variant_slots[global_vi];
            // SAFETY: `vslot` is freshly reserved for `EnumVariantObject`.
            unsafe {
                vslot.write(EnumVariantObject::new(
                    v.index,
                    enum_tag,
                    owner_ptr,
                    SharedStr::from(v.name.as_str()),
                    None,
                    EnumVariantAttributes {
                        alias: v.alias.as_deref().map(SharedStr::from),
                        skip: v.skip,
                        json_rename: v.json_rename.as_deref().map(SharedStr::from),
                        ..EnumVariantAttributes::default()
                    },
                ));
                if const { needs_drop::<EnumVariantObject>() } {
                    builder.register_object_drop(variant_ptrs[global_vi].cast());
                }
            }
        }

        let count = u32::try_from(en.variants.len()).expect("enum variant count fits in u32");
        // SAFETY: `slot` was allocated with `EnumObject::alloc_size(en.variants.len())`.
        unsafe {
            EnumObject::init_prefix(
                slot.as_ptr(),
                count,
                enum_tag,
                SharedStr::from(en.name.as_str()),
                Some(pkg_ptr),
                en.namespace_path.as_deref().map(SharedStr::from),
                None,
                EnumAttributes::default(),
            );
            let out_variants = EnumObject::variants_ptr_raw(slot.as_ptr());
            for (local_vi, &vptr) in variant_ptrs[v_range].iter().enumerate() {
                out_variants.add(local_vi).write(vptr);
            }
            if const { needs_drop::<EnumObject>() } {
                builder.register_object_drop(owner_ptr.cast());
            }
        }
        let pkg_name = meta.packages[en.pkg_idx as usize].name.clone();
        enums_by_name.insert(
            (
                pkg_name,
                dotted_name(en.namespace_path.as_deref(), &en.name),
            ),
            owner_ptr,
        );
    }

    // 2c. Functions
    for (idx, func) in meta.functions.iter().enumerate() {
        let slot = func_slots[idx];
        let pkg_ptr = pkg_ptrs[func.pkg_idx as usize];
        let entry = resolve_entry_point(fn_ptrs, func.entry_fn_ptr_idx);
        let ns_str = SharedStr::from(func.namespace.as_deref().unwrap_or(""));
        let identity = FunctionIdentity::Free(LocalName {
            name: SharedStr::from(func.name.as_str()),
            namespace: ns_str,
        });
        // SAFETY: `slot` is freshly reserved for `RawFunctionObject`.
        unsafe {
            slot.write(RawFunctionObject::new(
                CalleeLayout::EMPTY,
                entry,
                identity,
                pkg_ptr,
                func.namespace.as_deref().map(SharedStr::from),
                None,
                ArenaList::empty(),
                ArenaList::empty(),
                func.capture_count,
            ));
            if const { needs_drop::<RawFunctionObject>() } {
                builder.register_object_drop(func_ptrs[idx].cast());
            }
        }
    }

    // 2d. Interfaces and their static ImplRuleObjects
    for (ii, iface) in meta.interfaces.iter().enumerate() {
        let slot = iface_slots[ii];
        let iface_ptr = iface_ptrs[ii];
        let iface_tag = TypeTag::from_raw(iface.type_tag);
        let pkg_ptr = pkg_ptrs[iface.pkg_idx as usize];

        let mut rules_vec = Vec::with_capacity(iface.impl_rules.len());
        for rule in &iface.impl_rules {
            let owner_ptr = pkg_ptrs[rule.owner_pkg_idx as usize];
            let for_ty_pattern = build_ty_template_head(
                &meta,
                &class_ptrs,
                &enum_ptrs,
                &iface_ptrs,
                rule.for_ty_idx,
            );
            let iface_args =
                builder.write_slice(rule.interface_args_ty_indices.iter().map(|&ti| {
                    build_ty_template_head(&meta, &class_ptrs, &enum_ptrs, &iface_ptrs, ti)
                }));
            let methods = builder.write_slice(rule.method_fn_indices.iter().map(|opt_fi| {
                opt_fi.map(|fi| MethodImpl {
                    function: func_ptrs[fi as usize],
                    frame: ArenaList::empty(),
                })
            }));
            let field_links =
                builder.write_slice(rule.field_links.iter().copied().map(SlotIndex::new));
            rules_vec.push(ImplRuleObject::new(
                iface_tag,
                iface_ptr,
                owner_ptr,
                for_ty_pattern,
                ArenaList::empty(),
                iface_args,
                ArenaList::empty(),
                methods,
                field_links,
            ));
        }
        let static_rules = builder.write_slice(rules_vec.into_iter());

        let method_count =
            u32::try_from(iface.method_names.len()).expect("interface method count fits in u32");
        // SAFETY: `slot` was allocated with `InterfaceObject::alloc_size(iface.method_names.len())`.
        unsafe {
            InterfaceObject::init_prefix(
                slot.as_ptr(),
                iface.type_args,
                0,
                0,
                iface_tag,
                SharedStr::from(iface.name.as_str()),
                pkg_ptr,
                iface.namespace_path.as_deref().map(SharedStr::from),
                static_rules,
                method_count,
            );
            let methods_ptr = InterfaceObject::methods_ptr_raw(slot.as_ptr());
            for (mi, name) in iface.method_names.iter().enumerate() {
                let default_fn = iface
                    .default_fn_indices
                    .get(mi)
                    .copied()
                    .flatten()
                    .map(|fi| func_ptrs[fi as usize]);
                methods_ptr.add(mi).write(InterfaceMethod {
                    name: SharedStr::from(name.as_str()),
                    default_fn,
                });
            }
            if const { needs_drop::<InterfaceObject>() } {
                builder.register_object_drop(iface_ptr.cast());
            }
        }
    }

    // 2e. Types
    for (ti, _) in meta.types.iter().enumerate() {
        let slot = type_slots[ti];
        let realized = build_realized_ty(
            &meta,
            &class_ptrs,
            &enum_ptrs,
            &iface_ptrs,
            u32::try_from(ti).expect("type index fits in u32"),
        );
        // SAFETY: `slot` is freshly reserved for `TypeObject`.
        unsafe {
            slot.write(TypeObject::new(None, realized));
            if const { needs_drop::<TypeObject>() } {
                builder.register_object_drop(type_ptrs[ti].cast());
            }
        }
    }

    // 2f. Long strings
    for (si, text) in meta.strings.iter().enumerate() {
        let slot = string_slots[si];
        // SAFETY: `slot` is freshly reserved for `StringObject`.
        unsafe {
            slot.write(StringObject::new(SharedStr::from(text.as_str())));
            if const { needs_drop::<StringObject>() } {
                builder.register_object_drop(string_ptrs[si].cast());
            }
        }
    }

    // 2g. Packages (with their declaration ArenaMaps)
    let pkg_count = meta.packages.len();
    let mut pkg_classes: Vec<Vec<(LocalName, ThinPtr<ClassObject>)>> =
        (0..pkg_count).map(|_| Vec::new()).collect();
    let mut pkg_enums: Vec<Vec<(LocalName, ThinPtr<EnumObject>)>> =
        (0..pkg_count).map(|_| Vec::new()).collect();
    let mut pkg_funcs: Vec<Vec<(LocalName, ThinPtr<RawFunctionObject>)>> =
        (0..pkg_count).map(|_| Vec::new()).collect();
    let mut pkg_ifaces: Vec<Vec<(LocalName, ThinPtr<InterfaceObject>)>> =
        (0..pkg_count).map(|_| Vec::new()).collect();

    for (ci, cls) in meta.classes.iter().enumerate() {
        pkg_classes[cls.pkg_idx as usize].push((
            LocalName {
                name: SharedStr::from(cls.name.as_str()),
                namespace: SharedStr::from(cls.namespace_path.as_deref().unwrap_or("")),
            },
            class_ptrs[ci],
        ));
    }
    for (ei, en) in meta.enums.iter().enumerate() {
        pkg_enums[en.pkg_idx as usize].push((
            LocalName {
                name: SharedStr::from(en.name.as_str()),
                namespace: SharedStr::from(en.namespace_path.as_deref().unwrap_or("")),
            },
            enum_ptrs[ei],
        ));
    }
    for (fi, func) in meta.functions.iter().enumerate() {
        pkg_funcs[func.pkg_idx as usize].push((
            LocalName {
                name: SharedStr::from(func.name.as_str()),
                namespace: SharedStr::from(func.namespace.as_deref().unwrap_or("")),
            },
            func_ptrs[fi],
        ));
    }
    for (ii, iface) in meta.interfaces.iter().enumerate() {
        pkg_ifaces[iface.pkg_idx as usize].push((
            LocalName {
                name: SharedStr::from(iface.name.as_str()),
                namespace: SharedStr::from(iface.namespace_path.as_deref().unwrap_or("")),
            },
            iface_ptrs[ii],
        ));
    }

    for (pi, pkg) in meta.packages.iter().enumerate() {
        let classes_map = builder.write_map(pkg_classes[pi].drain(..));
        let enums_map = builder.write_map(pkg_enums[pi].drain(..));
        let funcs_map = builder.write_map(pkg_funcs[pi].drain(..));
        let ifaces_map = builder.write_map(pkg_ifaces[pi].drain(..));
        let slot = pkg_slots[pi];
        // SAFETY: `slot` is freshly reserved for `PackageObject`.
        unsafe {
            slot.write(PackageObject::new(
                pkg.kind,
                SharedStr::from(pkg.name.as_str()),
                SharedStr::from(pkg.version.as_str()),
                arena_ptr,
                ArenaList::empty(),
                classes_map,
                enums_map,
                funcs_map,
                ifaces_map,
                ArenaMap::empty(),
                ArenaMap::empty(),
                ArenaMap::empty(),
            ));
            if const { needs_drop::<PackageObject>() } {
                builder.register_object_drop(pkg_ptrs[pi].cast());
            }
        }
    }

    debug_assert_eq!(
        builder.used_bytes(),
        data_bytes,
        "PackageArenaSizer and PackageArenaBuilder must match byte-for-byte"
    );
    let arena = builder.finish();

    // Pass 3: Populate writable runtime tables and apply export type patches.
    if tables.class_count > 0 {
        assert_eq!(tables.class_count, class_ptrs.len());
        assert!(!tables.classes_ptr.is_null());
        for (i, &ptr) in class_ptrs.iter().enumerate() {
            // SAFETY: caller guarantees `classes_ptr` has `class_count` writable slots.
            unsafe { tables.classes_ptr.add(i).write(Some(ptr)) };
        }
    }
    if tables.enum_count > 0 {
        assert_eq!(tables.enum_count, enum_ptrs.len());
        assert!(!tables.enums_ptr.is_null());
        for (i, &ptr) in enum_ptrs.iter().enumerate() {
            // SAFETY: caller guarantees `enums_ptr` has `enum_count` writable slots.
            unsafe { tables.enums_ptr.add(i).write(Some(ptr)) };
        }
    }
    if tables.variant_count > 0 {
        assert_eq!(tables.variant_count, variant_ptrs.len());
        assert!(!tables.variants_ptr.is_null());
        for (i, &ptr) in variant_ptrs.iter().enumerate() {
            let raw = ptr.addr().cast::<EnumVariantObject>().as_ptr().cast_const();
            // SAFETY: caller guarantees `variants_ptr` has `variant_count` writable slots.
            unsafe { tables.variants_ptr.add(i).write(raw) };
        }
    }
    if tables.interface_count > 0 {
        assert_eq!(tables.interface_count, iface_ptrs.len());
        assert!(!tables.interfaces_ptr.is_null());
        for (i, &ptr) in iface_ptrs.iter().enumerate() {
            // SAFETY: caller guarantees `interfaces_ptr` has `interface_count` writable slots.
            unsafe { tables.interfaces_ptr.add(i).write(Some(ptr)) };
        }
    }
    if tables.type_count > 0 {
        assert_eq!(tables.type_count, type_ptrs.len());
        assert!(!tables.types_ptr.is_null());
        for (i, &ptr) in type_ptrs.iter().enumerate() {
            let raw = ptr.addr().cast::<TypeObject>().as_ptr().cast_const();
            // SAFETY: caller guarantees `types_ptr` has `type_count` writable slots.
            unsafe { tables.types_ptr.add(i).write(raw) };
        }
    }
    if tables.func_count > 0 {
        assert_eq!(tables.func_count, func_ptrs.len());
        assert!(!tables.funcs_ptr.is_null());
        for (i, &ptr) in func_ptrs.iter().enumerate() {
            let raw = ptr.addr().cast::<RawFunctionObject>().as_ptr().cast_const();
            // SAFETY: caller guarantees `funcs_ptr` has `func_count` writable slots.
            unsafe { tables.funcs_ptr.add(i).write(raw) };
        }
    }
    if tables.string_count > 0 {
        assert_eq!(tables.string_count, string_ptrs.len());
        assert!(!tables.strings_ptr.is_null());
        for (i, &ptr) in string_ptrs.iter().enumerate() {
            let raw = ptr.addr().cast::<StringObject>().as_ptr().cast_const();
            // SAFETY: caller guarantees `strings_ptr` has `string_count` writable slots.
            unsafe { tables.strings_ptr.add(i).write(raw) };
        }
    }
    if tables.export_type_patch_count > 0 {
        assert!(!tables.export_type_patches_ptr.is_null());
        for i in 0..tables.export_type_patch_count {
            // SAFETY: caller guarantees `export_type_patches_ptr` has `export_type_patch_count` valid entries.
            let patch = unsafe { tables.export_type_patches_ptr.add(i).read() };
            assert!(!patch.target_slot.is_null());
            let ty_raw = type_ptrs[patch.type_idx as usize]
                .addr()
                .cast::<TypeObject>()
                .as_ptr()
                .cast_const();
            // SAFETY: caller guarantees `patch.target_slot` is a valid writable slot.
            unsafe { patch.target_slot.write(ty_raw) };
        }
    }

    MaterializedProgram {
        arena,
        packages: pkg_ptrs,
        classes: class_ptrs,
        enums: enum_ptrs,
        variants: variant_ptrs,
        interfaces: iface_ptrs,
        types: type_ptrs,
        functions: func_ptrs,
        strings: string_ptrs,
        classes_by_name,
        enums_by_name,
    }
}

#[cfg(test)]
mod tests {
    use core::{ffi::c_void, ptr};

    use baml_heap2_types::{
        ClassKind, ClassObject, EnumObject, EnumVariantObject, ExportTypePatch, InterfaceObject,
        LangPackage, Object, ObjectLayout, PackageKind, RawFunctionObject, StaticClassDesc,
        StaticClassHooks, StaticEnumDesc, StaticEnumVariantDesc, StaticFieldDesc, StaticFuncDesc,
        StaticImplRuleDesc, StaticInterfaceDesc, StaticPackageDesc, StaticProgramMetadata,
        StaticRuntimeTables, StaticTypeDesc, StringObject, ThinPtr, TypeObject, Value, fnv1a_32,
    };
    use baml_type::{Literal, RealizedTy, TyTemplate};

    use super::materialize_static_metadata;

    #[expect(unsafe_code)]
    unsafe extern "C" fn dummy_entry() {}
    #[expect(unsafe_code)]
    unsafe extern "C" fn dummy_from_json(
        _worker: *mut c_void,
        _hdr: usize,
        _pay: usize,
        _out: *mut Value,
    ) {
    }
    #[expect(unsafe_code)]
    unsafe extern "C" fn dummy_to_json(
        _worker: *mut c_void,
        _hdr: usize,
        _pay: usize,
        _out: *mut Value,
    ) {
    }
    #[expect(unsafe_code)]
    unsafe extern "C" fn dummy_cleanup(_worker: *mut c_void, _obj: *mut u8) {}

    #[test]
    #[expect(unsafe_code)]
    fn roundtrip_borsh_materialize_inspect_and_release() {
        let long_str =
            "this string is definitely longer than twenty-nine bytes for StringObject testing";
        assert!(long_str.len() > 29);

        // Types:
        // 0: Int
        // 1: String
        // 2: Optional(1) -> String | null
        // 3: Class(0, [0]) -> Box<int>
        // 4: Enum(0) -> Status
        // 5: Array(3) -> Box<int>[]
        // 6: Map(1, 5) -> map<string, Box<int>[]>
        // 7: Interface(0, [0]) -> Printable<int>
        // 8: Tuple([0, 4])
        // 9: Union([0, 1, 10])
        // 10: LiteralString("ok")
        // 11: LiteralInt(7)
        // 12: LiteralBool(true)
        // 13: LiteralFloat(1.5)
        // 14: Bytes
        // 15: BigInt
        // 16: Function
        // 17: Future
        // 18: Unknown
        // 19: Never
        // 20: Type
        // 21: Null
        // 22: Bool
        // 23: Float
        let meta = StaticProgramMetadata {
            packages: vec![
                StaticPackageDesc {
                    kind: PackageKind::Language(LangPackage::Baml),
                    name: "baml".to_owned(),
                    version: "0.1.0".to_owned(),
                },
                StaticPackageDesc {
                    kind: PackageKind::Ordinary,
                    name: "app".to_owned(),
                    version: "1.0.0".to_owned(),
                },
            ],
            classes: vec![
                StaticClassDesc {
                    pkg_idx: 1,
                    name: "Box".to_owned(),
                    namespace_path: Some("data.containers".to_owned()),
                    type_tag: 100,
                    type_args: 1,
                    is_rust: false,
                    is_panic: false,
                    fields: vec![
                        StaticFieldDesc {
                            name: "value".to_owned(),
                            alias: Some("val".to_owned()),
                            json_rename: Some("v".to_owned()),
                            skip: false,
                            json_omit_null: true,
                            ty_idx: 2,
                        },
                        StaticFieldDesc {
                            name: "count".to_owned(),
                            alias: None,
                            json_rename: None,
                            skip: true,
                            json_omit_null: false,
                            ty_idx: 0,
                        },
                    ],
                    hooks: StaticClassHooks {
                        from_json: Some(1),
                        to_json: Some(2),
                        eq: None,
                        to_string: None,
                        cleanup: Some(3),
                    },
                },
                StaticClassDesc {
                    pkg_idx: 0,
                    name: "AllocFailure".to_owned(),
                    namespace_path: Some("panics".to_owned()),
                    type_tag: 101,
                    type_args: 0,
                    is_rust: true,
                    is_panic: true,
                    fields: vec![],
                    hooks: StaticClassHooks::default(),
                },
            ],
            enums: vec![StaticEnumDesc {
                pkg_idx: 1,
                name: "Status".to_owned(),
                namespace_path: None,
                type_tag: 200,
                variants: vec![
                    StaticEnumVariantDesc {
                        index: 0,
                        name: "Pending".to_owned(),
                        alias: Some("PENDING".to_owned()),
                        json_rename: Some("pending".to_owned()),
                        skip: false,
                    },
                    StaticEnumVariantDesc {
                        index: 1,
                        name: "Done".to_owned(),
                        alias: None,
                        json_rename: None,
                        skip: true,
                    },
                ],
            }],
            interfaces: vec![StaticInterfaceDesc {
                pkg_idx: 1,
                name: "Printable".to_owned(),
                namespace_path: Some("fmt".to_owned()),
                type_tag: 300,
                type_args: 1,
                method_names: vec!["format".to_owned(), "debug".to_owned()],
                default_fn_indices: vec![None, Some(0)],
                impl_rules: vec![StaticImplRuleDesc {
                    owner_pkg_idx: 1,
                    for_ty_idx: 3,
                    interface_args_ty_indices: vec![0],
                    method_fn_indices: vec![Some(0), None],
                    field_links: vec![1],
                }],
            }],
            types: vec![
                StaticTypeDesc::Int,
                StaticTypeDesc::String,
                StaticTypeDesc::Optional(1),
                StaticTypeDesc::Class(0, vec![0]),
                StaticTypeDesc::Enum(0),
                StaticTypeDesc::Array(3),
                StaticTypeDesc::Map(1, 5),
                StaticTypeDesc::Interface(0, vec![0]),
                StaticTypeDesc::Tuple(vec![0, 4]),
                StaticTypeDesc::Union(vec![0, 1, 10]),
                StaticTypeDesc::LiteralString("ok".to_owned()),
                StaticTypeDesc::LiteralInt(7),
                StaticTypeDesc::LiteralBool(true),
                StaticTypeDesc::LiteralFloat(1.5_f64.to_bits()),
                StaticTypeDesc::Bytes,
                StaticTypeDesc::BigInt,
                StaticTypeDesc::Function,
                StaticTypeDesc::Future,
                StaticTypeDesc::Unknown,
                StaticTypeDesc::Never,
                StaticTypeDesc::Type,
                StaticTypeDesc::Null,
                StaticTypeDesc::Bool,
                StaticTypeDesc::Float,
            ],
            functions: vec![StaticFuncDesc {
                pkg_idx: 1,
                name: "format_box".to_owned(),
                namespace: Some("fmt".to_owned()),
                entry_fn_ptr_idx: 0,
                capture_count: 2,
            }],
            strings: vec![long_str.to_owned()],
        };

        // Round-trip through Borsh.
        let encoded = borsh::to_vec(&meta).expect("borsh serialize");
        let decoded: StaticProgramMetadata =
            borsh::from_slice(&encoded).expect("borsh deserialize");
        assert_eq!(decoded, meta);

        let fn_ptrs: [*const u8; 4] = [
            dummy_entry as *const u8,
            dummy_from_json as *const u8,
            dummy_to_json as *const u8,
            dummy_cleanup as *const u8,
        ];

        let mut classes_tbl: [Option<ThinPtr<ClassObject>>; 2] = [None; 2];
        let mut enums_tbl: [Option<ThinPtr<EnumObject>>; 1] = [None; 1];
        let mut variants_tbl: [*const EnumVariantObject; 2] = [ptr::null(); 2];
        let mut ifaces_tbl: [Option<ThinPtr<InterfaceObject>>; 1] = [None; 1];
        let mut types_tbl: [*const TypeObject; 24] = [ptr::null(); 24];
        let mut funcs_tbl: [*const RawFunctionObject; 1] = [ptr::null(); 1];
        let mut strings_tbl: [*const StringObject; 1] = [ptr::null(); 1];

        let mut patched_export_ty: *const TypeObject = ptr::null();
        let patches = [ExportTypePatch {
            target_slot: &raw mut patched_export_ty,
            type_idx: 6,
            _pad: 0,
        }];

        let tables = StaticRuntimeTables {
            classes_ptr: classes_tbl.as_mut_ptr(),
            class_count: classes_tbl.len(),
            enums_ptr: enums_tbl.as_mut_ptr(),
            enum_count: enums_tbl.len(),
            variants_ptr: variants_tbl.as_mut_ptr(),
            variant_count: variants_tbl.len(),
            interfaces_ptr: ifaces_tbl.as_mut_ptr(),
            interface_count: ifaces_tbl.len(),
            types_ptr: types_tbl.as_mut_ptr(),
            type_count: types_tbl.len(),
            funcs_ptr: funcs_tbl.as_mut_ptr(),
            func_count: funcs_tbl.len(),
            strings_ptr: strings_tbl.as_mut_ptr(),
            string_count: strings_tbl.len(),
            export_type_patches_ptr: patches.as_ptr(),
            export_type_patch_count: patches.len(),
        };

        // SAFETY: all tables and patch slots above are valid and uniquely writable.
        let program = unsafe { materialize_static_metadata(&encoded, &fn_ptrs, &tables) };

        // SAFETY: arena is live and immutable until `program.release()` below.
        unsafe {
            let arena_ref = program.arena().as_ref().get();

            // Lookup checks
            let box_ptr = program
                .lookup_class("app", "data.containers.Box")
                .expect("Box class found");
            assert_eq!(classes_tbl[0], Some(box_ptr));
            let panic_ptr = program
                .lookup_class("baml", "panics.AllocFailure")
                .expect("AllocFailure class found");
            assert_eq!(classes_tbl[1], Some(panic_ptr));
            let status_ptr = program
                .lookup_enum("app", "Status")
                .expect("Status enum found");
            assert_eq!(enums_tbl[0], Some(status_ptr));

            // Class inspection + size_in_bytes
            let box_ref = box_ptr.as_ref();
            assert_eq!(box_ref.header().layout, ObjectLayout::Class);
            assert_eq!(&**box_ref.name(), "Box");
            assert_eq!(box_ref.namespace_path().as_deref(), Some("data.containers"));
            assert_eq!(box_ref.type_tag().raw(), 100);
            assert_eq!(*box_ref.type_args(), 1);
            assert_eq!(*box_ref.field_count(), 2);
            assert_eq!(box_ref.slot_count(), 3);
            assert!(box_ref.hooks().from_json.is_some());
            assert!(box_ref.hooks().to_json.is_some());
            assert!(box_ref.hooks().eq.is_none());
            assert!(box_ref.hooks().cleanup.is_some());
            assert_eq!(box_ref.fields().len(), 2);
            assert_eq!(&*box_ref.fields()[0].name, "value");
            assert_eq!(box_ref.fields()[0].attrs.json_rename.as_deref(), Some("v"));
            assert!(box_ref.fields()[0].attrs.json_omit_null);
            assert!(matches!(box_ref.fields()[0].ty, TyTemplate::Union(_)));
            assert_eq!(&*box_ref.fields()[1].name, "count");
            assert!(box_ref.fields()[1].attrs.skip);
            assert_eq!(
                box_ptr.cast::<Object>().as_ref().size_in_bytes(),
                ClassObject::alloc_size(2)
            );

            let panic_ref = panic_ptr.as_ref();
            assert!(
                panic_ref
                    .kind()
                    .contains(ClassKind::RUST | ClassKind::PANIC)
            );
            assert_eq!(
                panic_ptr.cast::<Object>().as_ref().size_in_bytes(),
                ClassObject::alloc_size(0)
            );

            // Enum + Variant inspection
            let status_ref = status_ptr.as_ref();
            assert_eq!(status_ref.header().layout, ObjectLayout::Enum);
            assert_eq!(&**status_ref.name(), "Status");
            assert_eq!(status_ref.variants().len(), 2);
            assert_eq!(
                status_ptr.cast::<Object>().as_ref().size_in_bytes(),
                EnumObject::alloc_size(2)
            );
            let v0 = &*variants_tbl[0];
            let v1 = &*variants_tbl[1];
            assert_eq!(v0.index, 0);
            assert_eq!(&*v0.name, "Pending");
            assert_eq!(v0.attrs.json_rename.as_deref(), Some("pending"));
            assert_eq!(v0.owner, status_ptr);
            assert_eq!(v1.index, 1);
            assert_eq!(&*v1.name, "Done");
            assert!(v1.attrs.skip);

            // Interface + static_rules via list_to_ref!
            let iface_ptr = ifaces_tbl[0].expect("interface populated");
            let iface_ref = iface_ptr.as_ref();
            assert_eq!(iface_ref.header().layout, ObjectLayout::Interface);
            assert_eq!(&**iface_ref.name(), "Printable");
            assert_eq!(iface_ref.methods().len(), 2);
            assert_eq!(&*iface_ref.methods()[0].name, "format");
            assert!(iface_ref.methods()[0].default_fn.is_none());
            assert_eq!(&*iface_ref.methods()[1].name, "debug");
            assert!(iface_ref.methods()[1].default_fn.is_some());
            assert_eq!(
                iface_ptr.cast::<Object>().as_ref().size_in_bytes(),
                InterfaceObject::alloc_size(2)
            );

            let rules = arena_ref
                .list_to_ref(iface_ref.static_rules())
                .expect("static_rules inside arena");
            assert_eq!(rules.len(), 1);
            assert_eq!(rules[0].interface_type_tag.raw(), 300);
            let rule_args = arena_ref
                .list_to_ref(&rules[0].interface_args)
                .expect("interface_args inside arena");
            assert_eq!(rule_args.len(), 1);
            assert_eq!(rule_args[0], TyTemplate::Int);
            let rule_methods = arena_ref
                .list_to_ref(&rules[0].methods)
                .expect("rule methods inside arena");
            assert_eq!(rule_methods.len(), 2);
            assert!(rule_methods[0].is_some());
            assert!(rule_methods[1].is_none());
            let rule_links = arena_ref
                .list_to_ref(&rules[0].field_links)
                .expect("field_links inside arena");
            assert_eq!(rule_links.len(), 1);
            assert_eq!(rule_links[0].raw(), 1);

            // Package declaration ArenaMaps via entries(arena)
            let app_pkg = program.packages()[1].as_ref();
            assert_eq!(&*app_pkg.claimed_name, "app");
            assert_eq!(&*app_pkg.claimed_version, "1.0.0");
            assert_eq!(app_pkg.arena(), program.arena());
            let pkg_classes = app_pkg
                .classes
                .entries(arena_ref)
                .expect("pkg.classes inside arena");
            assert_eq!(pkg_classes.len(), 1);
            assert_eq!(&*pkg_classes[0].0.name, "Box");
            assert_eq!(pkg_classes[0].1, box_ptr);
            let pkg_enums = app_pkg
                .enums
                .entries(arena_ref)
                .expect("pkg.enums inside arena");
            assert_eq!(pkg_enums.len(), 1);
            let pkg_funcs = app_pkg
                .free_functions
                .entries(arena_ref)
                .expect("pkg.free_functions inside arena");
            assert_eq!(pkg_funcs.len(), 1);
            let pkg_ifaces = app_pkg
                .interfaces
                .entries(arena_ref)
                .expect("pkg.interfaces inside arena");
            assert_eq!(pkg_ifaces.len(), 1);

            // Nested TypeObject inspection + export type patch
            assert_eq!(patched_export_ty, types_tbl[6]);
            let map_ty = &*patched_export_ty;
            match &map_ty.ty {
                RealizedTy::Map { key, value } => {
                    assert_eq!(**key, RealizedTy::String);
                    match &**value {
                        RealizedTy::List(elem) => match &**elem {
                            RealizedTy::Class(head, args) => {
                                assert_eq!(head.type_tag.raw(), 100);
                                assert_eq!(head.declaration, box_ptr.cast());
                                assert_eq!(args.len(), 1);
                                assert_eq!(args[0], RealizedTy::Int);
                            }
                            other => panic!("expected Class, got {other:?}"),
                        },
                        other => panic!("expected List, got {other:?}"),
                    }
                }
                other => panic!("expected Map, got {other:?}"),
            }

            // Literal TypeObjects
            assert!(matches!(
                (&*types_tbl[10]).ty,
                RealizedTy::Literal(Literal::String(ref s), _) if s == "ok"
            ));
            assert!(matches!(
                (&*types_tbl[11]).ty,
                RealizedTy::Literal(Literal::Int(7), _)
            ));

            // Function object
            let fn_obj = &*funcs_tbl[0];
            assert_eq!(fn_obj.entry.as_ptr(), dummy_entry as *const u8);
            assert_eq!(fn_obj.capture_count, 2);
            assert_eq!(fn_obj.namespace.as_deref(), Some("fmt"));

            // Long string object
            let str_obj = &*strings_tbl[0];
            assert_eq!(str_obj.as_str(), long_str);
            assert_eq!(str_obj.byte_len, long_str.len() as u64);
            assert_eq!(str_obj.char_len, long_str.chars().count() as u64);
            assert_eq!(str_obj.hash.get(), fnv1a_32(long_str.as_bytes()));
        }

        // Clean release of the entire arena (drops every object, list, map, and frees backing buffer).
        // SAFETY: all references above have gone out of scope.
        unsafe { program.release() };
    }

    #[test]
    #[expect(unsafe_code)]
    fn empty_metadata_materializes_and_releases_cleanly() {
        let meta = StaticProgramMetadata::default();
        let encoded = borsh::to_vec(&meta).expect("borsh serialize empty");
        let tables = StaticRuntimeTables {
            classes_ptr: ptr::null_mut(),
            class_count: 0,
            enums_ptr: ptr::null_mut(),
            enum_count: 0,
            variants_ptr: ptr::null_mut(),
            variant_count: 0,
            interfaces_ptr: ptr::null_mut(),
            interface_count: 0,
            types_ptr: ptr::null_mut(),
            type_count: 0,
            funcs_ptr: ptr::null_mut(),
            func_count: 0,
            strings_ptr: ptr::null_mut(),
            string_count: 0,
            export_type_patches_ptr: ptr::null(),
            export_type_patch_count: 0,
        };
        // SAFETY: all counts are zero.
        let program = unsafe { materialize_static_metadata(&encoded, &[], &tables) };
        assert!(program.packages().is_empty());
        assert!(program.lookup_class("app", "Missing").is_none());
        // SAFETY: no references remain into the arena.
        unsafe { program.release() };
    }
}
