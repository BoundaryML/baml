//! Startup materialization of Borsh-encoded [`StaticProgramMetadata`] into a
//! contiguous [`PackageArena`] of live `bex2_heap_types` heap objects.

use std::{
    mem::{align_of, needs_drop, size_of},
    ptr::{self, NonNull},
};

use baml_type::{
    Freshness, Literal, Name, RealizedFunctionParamTy, RealizedTy, TyTemplate,
    TyTemplateFunctionParamTy, TyTemplateInterface,
};
use bex2_abi::{
    CLASS_HOOK_EQ, CLASS_HOOK_FROM_JSON, CLASS_HOOK_HASH, CLASS_HOOK_TO_JSON, CLASS_HOOK_TO_STRING,
    STATIC_WELL_KNOWN_NONE, StaticProgramMetadata, StaticRuntimeTables, StaticTypeDesc,
    WellKnownClass, fnv1a_32,
};
use bex2_heap::{
    ArenaAlloc, ArenaCapacity, PackageArenaBuilder, PackageArenaSizer, class_alloc_size,
    enum_alloc_size, interface_alloc_size,
};
use bex2_heap_types::{
    AbiPtr, ArenaList, ArenaMap, ArenaOption, AssocBinding, AssocIndex, AtomicOptionThinPtr,
    CalleeLayout, ClassField, ClassFieldAttributes, ClassKind, ClassObject, Edge, EdgeKind,
    EntryPoint, EnumObject, EnumVariantAttributes, EnumVariantObject, FunctionIdentity,
    FunctionSignatureMeta, ImplRuleObject, InterfaceBound, InterfaceMethod, InterfaceObject,
    LangPackage, LocalName, MapEntry, MethodImpl, Object, ObjectLayout, PackageArena, PackageKind,
    PackageObject, PackageSurface, RawFunctionObject, RawFunctionTypeParam, RawFunctionValueParam,
    RustPayloadKind, SharedStr, SlotIndex, StringHash, StringObject, TagEntry, ThinPtr,
    TombstoneObject, TypeAliasObject, TypeHead, TypeObject, TypeTag, usize_from_u64, write_header,
};

/// Parses an ASCII base-10 integer into a `num_bigint::BigInt` via a tiny
/// base-10 limb loop rather than `str::parse`, avoiding pulling Karatsuba /
/// Toom-Cook multiplication (`num_bigint::biguint::multiplication::mac3`,
/// ~11 KiB) into every wasm32 binary.
pub(crate) fn parse_decimal_bigint_lean(raw: &str) -> Option<num_bigint::BigInt> {
    let (neg, digits) = match raw.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, raw.strip_prefix('+').unwrap_or(raw)),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut limbs: Vec<u32> = Vec::new();
    for b in digits.bytes() {
        let mut carry = u64::from(b - b'0');
        for limb in &mut limbs {
            let v = u64::from(*limb) * 10 + carry;
            #[allow(clippy::cast_possible_truncation)]
            {
                *limb = v as u32;
            }
            carry = v >> 32;
        }
        if carry != 0 {
            #[allow(clippy::cast_possible_truncation)]
            limbs.push(carry as u32);
        }
    }
    let sign = if limbs.is_empty() {
        num_bigint::Sign::NoSign
    } else if neg {
        num_bigint::Sign::Minus
    } else {
        num_bigint::Sign::Plus
    };
    Some(num_bigint::BigInt::from_slice(sign, &limbs))
}

/// Well-known builtin descriptors materialized directly from `StaticProgramMetadata::well_known`.
#[derive(Clone, Copy)]
pub struct MaterializedWellKnown {
    pub classes: [Option<ThinPtr<ClassObject>>; WellKnownClass::COUNT],
    pub ordering_enum: Option<ThinPtr<EnumObject>>,
    /// Immutable arena-backed `TypeObject` for the `baml.json.json` type alias,
    /// used as element/value type for dynamic `json[]` and `map<string, json>`.
    pub json_alias_type: Option<ThinPtr<TypeObject>>,
    /// Immutable arena-backed `TypeObject` for the `baml.toml.Item` type alias,
    /// used as element/value type for dynamic `baml.toml.Item[]` and
    /// `map<string, baml.toml.Item>`.
    pub toml_item_alias_type: Option<ThinPtr<TypeObject>>,
}

impl Default for MaterializedWellKnown {
    fn default() -> Self {
        Self {
            classes: [None; WellKnownClass::COUNT],
            ordering_enum: None,
            json_alias_type: None,
            toml_item_alias_type: None,
        }
    }
}

/// Pre-indexed C-ABI hook entry points for a [`ClassObject`], avoiding
/// per-call linear string scans of `ClassObject::methods`.
#[derive(Clone, Copy, Default)]
pub struct ClassHooks {
    pub eq: Option<*const u8>,
    pub hash: Option<*const u8>,
    pub to_string: Option<*const u8>,
    pub to_json: Option<*const u8>,
    pub from_json: Option<*const u8>,
}

// SAFETY: Hook entry pointers are immutable JIT/AOT code addresses for the
// lifetime of the materialized program.
unsafe impl Send for ClassHooks {}
unsafe impl Sync for ClassHooks {}

/// Selector for [`ClassHooks`] lookup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookKind {
    Eq,
    Hash,
    ToString,
    ToJson,
    FromJson,
}

impl ClassHooks {
    #[inline]
    pub const fn get(self, kind: HookKind) -> Option<*const u8> {
        match kind {
            HookKind::Eq => self.eq,
            HookKind::Hash => self.hash,
            HookKind::ToString => self.to_string,
            HookKind::ToJson => self.to_json,
            HookKind::FromJson => self.from_json,
        }
    }

    #[inline]
    pub(crate) const fn is_empty(self) -> bool {
        self.eq.is_none()
            && self.hash.is_none()
            && self.to_string.is_none()
            && self.to_json.is_none()
            && self.from_json.is_none()
    }

    pub(crate) fn from_class(cls: bex2_heap_types::Ref<'_, ClassObject>) -> Self {
        let mut hooks = Self::default();
        let methods = unsafe { cls.methods().as_slice_unchecked() };
        for MapEntry {
            key: mname,
            value: fn_ptr,
        } in methods
        {
            let entry = Some(unsafe { fn_ptr.as_ref().entry.as_ptr().as_ptr().cast_const() });
            match &**mname {
                CLASS_HOOK_EQ => hooks.eq = entry,
                CLASS_HOOK_HASH => hooks.hash = entry,
                CLASS_HOOK_TO_STRING => hooks.to_string = entry,
                CLASS_HOOK_TO_JSON => hooks.to_json = entry,
                CLASS_HOOK_FROM_JSON => hooks.from_json = entry,
                _ => {}
            }
        }
        hooks
    }
}

enum ClassHooksIndex {
    Empty,
    Dense {
        base: u64,
        entries: Box<[ClassHooks]>,
    },
    Sparse(Box<[(u64, ClassHooks)]>),
}

impl ClassHooksIndex {
    fn build(class_ptrs: &[ThinPtr<ClassObject>]) -> Self {
        if class_ptrs.is_empty() {
            return Self::Empty;
        }
        let mut min_tag = u64::MAX;
        let mut max_tag = 0u64;
        let mut entries: Vec<(u64, ClassHooks)> = Vec::with_capacity(class_ptrs.len());
        for &cls_ptr in class_ptrs {
            let cls_ref = unsafe { cls_ptr.as_ref() };
            let tag = cls_ref.type_tag().raw();
            min_tag = min_tag.min(tag);
            max_tag = max_tag.max(tag);
            entries.push((tag, ClassHooks::from_class(cls_ref)));
        }
        if entries.iter().all(|(_, h)| h.is_empty()) {
            return Self::Empty;
        }
        if let Some(span) = max_tag.checked_sub(min_tag)
            && span < (class_ptrs.len() as u64).saturating_mul(4)
            && let Ok(len) = usize::try_from(span + 1)
        {
            let mut dense = vec![ClassHooks::default(); len].into_boxed_slice();
            for (tag, hooks) in entries {
                #[allow(clippy::cast_possible_truncation)]
                let idx = (tag - min_tag) as usize;
                dense[idx] = hooks;
            }
            return Self::Dense {
                base: min_tag,
                entries: dense,
            };
        }
        entries.retain(|(_, h)| !h.is_empty());
        if entries.is_empty() {
            return Self::Empty;
        }
        entries.sort_unstable_by_key(|(tag, _)| *tag);
        Self::Sparse(entries.into_boxed_slice())
    }

    #[inline]
    fn get(&self, tag: TypeTag) -> ClassHooks {
        let raw = tag.raw();
        match self {
            Self::Empty => ClassHooks::default(),
            Self::Dense { base, entries } => raw
                .checked_sub(*base)
                .and_then(|off| usize::try_from(off).ok())
                .and_then(|idx| entries.get(idx).copied())
                .unwrap_or_default(),
            Self::Sparse(entries) => entries
                .binary_search_by_key(&raw, |(k, _)| *k)
                .map(|idx| entries[idx].1)
                .unwrap_or_default(),
        }
    }
}

/// Live materialized static program objects anchored in a single [`PackageArena`].
pub struct MaterializedProgram {
    arena: ThinPtr<PackageArena>,
    root_package_idx: usize,
    reflect_package: Option<ThinPtr<PackageObject>>,
    packages: Vec<ThinPtr<PackageObject>>,
    classes: Vec<ThinPtr<ClassObject>>,
    class_hooks: ClassHooksIndex,
    /// Pre-indexed `(InterfaceObject, method_idx)` for the five structural hooks
    /// (`Eq`, `Hash`, `ToString`, `ToJson`, `FromJson`), used for O(1) runtime
    /// type-aware dispatch of specialized/conditional generic impls.
    structural_ifaces: [Option<(ThinPtr<InterfaceObject>, usize)>; 5],
    enums: Vec<ThinPtr<EnumObject>>,
    variants: Vec<ThinPtr<EnumVariantObject>>,
    interfaces: Vec<ThinPtr<InterfaceObject>>,
    /// Sorted by `iface_ptr.addr() as usize` for O(log N) lock-free lookup of
    /// associated type names (indexed by [`AssocIndex`]).
    interface_assoc_names: Vec<(usize, Box<[baml_type::Name]>)>,
    /// Sorted by `iface_ptr.addr() as usize` for O(log N) lock-free lookup of
    /// direct super-interface requirements (`requires`).
    interface_requires: Vec<(usize, Box<[TyTemplateInterface<TypeHead>]>)>,
    type_aliases: Vec<ThinPtr<TypeAliasObject>>,
    types: Vec<ThinPtr<TypeObject>>,
    /// Non-ground `TyTemplate<TypeHead>`s parallel to [`Self::types`] (`Some`
    /// only when the template contains `TypeArgRef` or `AssociatedTypeProjection`),
    /// enabling `baml_rt_eval_type_template` to instantiate compound generic types
    /// via `baml_type::TyTemplate::substitute`.
    type_templates: Vec<Option<TyTemplate<TypeHead>>>,
    functions: Vec<ThinPtr<RawFunctionObject>>,
    strings: Vec<ThinPtr<StringObject>>,
    well_known: MaterializedWellKnown,
    /// Packages loaded at run time. Used only on the host program, the one
    /// the runtime's `static_program` points at.
    pub(crate) dynamic: crate::dynamic::Registry,
    /// The package a dynamically loaded module defines, which need not be at
    /// `root_package_idx`.
    root_override: Option<ThinPtr<PackageObject>>,
}

impl MaterializedProgram {
    /// Returns the backing [`ThinPtr<PackageArena>`].
    pub const fn arena(&self) -> ThinPtr<PackageArena> {
        self.arena
    }

    /// Returns well-known builtin class/enum descriptors found in the `baml` package.
    pub const fn well_known(&self) -> MaterializedWellKnown {
        self.well_known
    }

    /// O(1) lookup of the well-known `baml` structural `(InterfaceObject, method_idx)`
    /// backing `kind` (`Eq`, `Hash`, `ToString`, `ToJson`, `FromJson`).
    #[inline]
    pub const fn structural_iface(
        &self,
        kind: HookKind,
    ) -> Option<(ThinPtr<InterfaceObject>, usize)> {
        self.structural_ifaces[kind as usize]
    }

    /// Returns the root user [`PackageObject`], if present.
    pub fn root_package(&self) -> Option<ThinPtr<PackageObject>> {
        if let Some(pkg) = self.root_override {
            return Some(pkg);
        }
        self.packages.get(self.root_package_idx).copied()
    }

    /// Returns the `reflect` language [`PackageObject`], if materialized.
    pub const fn reflect_package(&self) -> Option<ThinPtr<PackageObject>> {
        self.reflect_package
    }

    /// Returns the built-in language [`PackageObject`] for `lang`, if materialized.
    pub fn lang_package(&self, lang: LangPackage) -> Option<ThinPtr<PackageObject>> {
        self.packages
            .iter()
            .copied()
            .find(|&pkg| unsafe { pkg.as_ref().kind } == PackageKind::Language(lang))
    }

    /// Looks up a class declared in built-in language package `lang` by `(namespace, name)`.
    pub fn find_lang_class(
        &self,
        lang: LangPackage,
        namespace: &str,
        name: &str,
    ) -> Option<ThinPtr<ClassObject>> {
        let pkg = unsafe { self.lang_package(lang)?.as_ref() };
        let entries = unsafe { pkg.classes.as_slice_unchecked() };
        entries
            .iter()
            .find(|MapEntry { key: local, .. }| {
                &*local.namespace == namespace && &*local.name == name
            })
            .map(|MapEntry { value: cls, .. }| *cls)
    }

    /// Looks up an enum declared in built-in language package `lang` by `(namespace, name)`.
    pub fn find_lang_enum(
        &self,
        lang: LangPackage,
        namespace: &str,
        name: &str,
    ) -> Option<ThinPtr<EnumObject>> {
        let pkg = unsafe { self.lang_package(lang)?.as_ref() };
        let entries = unsafe { pkg.enums.as_slice_unchecked() };
        entries
            .iter()
            .find(|MapEntry { key: local, .. }| {
                &*local.namespace == namespace && &*local.name == name
            })
            .map(|MapEntry { value: enm, .. }| *enm)
    }

    /// Looks up a class declared in the `reflect` language package by `(namespace, name)`.
    pub fn find_reflect_class(&self, namespace: &str, name: &str) -> Option<ThinPtr<ClassObject>> {
        let pkg = unsafe { self.reflect_package?.as_ref() };
        let entries = unsafe { pkg.classes.as_slice_unchecked() };
        entries
            .iter()
            .find(|MapEntry { key: local, .. }| {
                &*local.namespace == namespace && &*local.name == name
            })
            .map(|MapEntry { value: cls, .. }| *cls)
    }

    /// Looks up an enum declared in the `reflect` language package by `(namespace, name)`.
    pub fn find_reflect_enum(&self, namespace: &str, name: &str) -> Option<ThinPtr<EnumObject>> {
        let pkg = unsafe { self.reflect_package?.as_ref() };
        let entries = unsafe { pkg.enums.as_slice_unchecked() };
        entries
            .iter()
            .find(|MapEntry { key: local, .. }| {
                &*local.namespace == namespace && &*local.name == name
            })
            .map(|MapEntry { value: enm, .. }| *enm)
    }

    /// Looks up an interface declared in the `reflect` language package by `(namespace, name)`.
    pub fn find_reflect_interface(
        &self,
        namespace: &str,
        name: &str,
    ) -> Option<ThinPtr<InterfaceObject>> {
        let pkg = unsafe { self.reflect_package?.as_ref() };
        let entries = unsafe { pkg.interfaces.as_slice_unchecked() };
        entries
            .iter()
            .find(|MapEntry { key: local, .. }| {
                &*local.namespace == namespace && &*local.name == name
            })
            .map(|MapEntry { value: iface, .. }| *iface)
    }

    /// Returns the declared associated-type names of `iface` (indexed by `AssocIndex`).
    pub fn interface_assoc_names(&self, iface: ThinPtr<InterfaceObject>) -> &[baml_type::Name] {
        let key = iface.addr().as_ptr() as usize;
        match self
            .interface_assoc_names
            .binary_search_by_key(&key, |(k, _)| *k)
        {
            Ok(i) => &self.interface_assoc_names[i].1,
            Err(_) => self.dynamic.interface_assoc_names(iface).unwrap_or(&[]),
        }
    }

    /// Returns the direct `requires` super-interface edges recorded directly in
    /// this module (without searching dynamic packages).
    pub(crate) fn interface_requires_local(
        &self,
        iface: ThinPtr<InterfaceObject>,
    ) -> &[TyTemplateInterface<TypeHead>] {
        let key = iface.addr().as_ptr() as usize;
        match self
            .interface_requires
            .binary_search_by_key(&key, |(k, _)| *k)
        {
            Ok(i) => &self.interface_requires[i].1,
            Err(_) => &[],
        }
    }

    /// Returns the direct `requires` super-interface edges of `iface`, falling
    /// back to dynamically loaded packages.
    pub fn interface_requires(
        &self,
        iface: ThinPtr<InterfaceObject>,
    ) -> &[TyTemplateInterface<TypeHead>] {
        let local = self.interface_requires_local(iface);
        if !local.is_empty() {
            return local;
        }
        self.dynamic.interface_requires(iface).unwrap_or(&[])
    }

    /// Returns the non-ground `TyTemplate<TypeHead>` at `ty_idx`, if any.
    /// Indices past this program's types are looked up in dynamically loaded modules.
    pub fn type_template(&self, ty_idx: usize) -> Option<&TyTemplate<TypeHead>> {
        if ty_idx >= self.type_templates.len() {
            return self.dynamic.type_template(ty_idx);
        }
        self.type_templates.get(ty_idx).and_then(Option::as_ref)
    }

    /// Returns the static `TypeObject` at `ty_idx`, if any. Indices past this
    /// program's types are looked up in dynamically loaded modules.
    pub fn type_object(&self, ty_idx: usize) -> Option<ThinPtr<TypeObject>> {
        match self.types.get(ty_idx) {
            Some(ty) => Some(*ty),
            None => self.dynamic.type_object(ty_idx),
        }
    }

    pub fn packages(&self) -> &[ThinPtr<PackageObject>] {
        &self.packages
    }

    /// The package with runtime id `id`: a package of this program (honoring
    /// explicit host link-key runtime ids when configured, otherwise its index)
    /// or one registered at run time (including a staged package executing
    /// `$init` for lexical `reflect.Package.current()`).
    pub fn package_by_runtime_id(&self, id: u32) -> Option<ThinPtr<PackageObject>> {
        self.dynamic.package_by_runtime_id(id, &self.packages)
    }

    /// Inverse of [`Self::package_by_runtime_id`]: returns the runtime id of a
    /// live `PackageObject` (static host or dynamically grafted).
    pub fn runtime_id_of_package(&self, pkg: ThinPtr<PackageObject>) -> Option<u32> {
        self.dynamic.runtime_id_of_package(pkg, &self.packages)
    }

    /// The registry of packages loaded at run time.
    pub fn dynamic_packages(&self) -> &crate::dynamic::Registry {
        &self.dynamic
    }

    pub(crate) const fn set_root_package(&mut self, package: ThinPtr<PackageObject>) {
        self.root_override = Some(package);
    }

    pub fn classes(&self) -> &[ThinPtr<ClassObject>] {
        &self.classes
    }

    /// O(1) (dense) or O(log K) (sparse) lookup of compiled C-ABI hooks for a static class tag.
    #[inline]
    pub fn class_hooks(&self, tag: TypeTag) -> ClassHooks {
        let hooks = self.class_hooks.get(tag);
        if hooks.is_empty() {
            return self.dynamic.class_hooks(tag).unwrap_or(hooks);
        }
        hooks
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

    pub fn type_aliases(&self) -> &[ThinPtr<TypeAliasObject>] {
        &self.type_aliases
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
    pub unsafe fn release(self) {
        unsafe {
            self.dynamic.release();
            PackageArena::release(self.arena);
        }
    }

    pub(crate) unsafe fn release_boxed(self: Box<Self>) {
        unsafe { (*self).release() };
    }
}

fn resolve_entry_point(fn_ptrs: &[*const u8], idx: u32) -> EntryPoint {
    let raw = fn_ptrs[idx as usize];
    let nn = NonNull::new(raw.cast_mut())
        .unwrap_or_else(|| panic!("static fn_ptrs[{idx}] must be non-null"));
    unsafe { EntryPoint::from_ptr(nn) }
}

struct MaterializeCtx<'a> {
    meta: &'a StaticProgramMetadata,
    class_ptrs: &'a [ThinPtr<ClassObject>],
    enum_ptrs: &'a [ThinPtr<EnumObject>],
    iface_ptrs: &'a [ThinPtr<InterfaceObject>],
    alias_ptrs: &'a [ThinPtr<TypeAliasObject>],
}

impl MaterializeCtx<'_> {
    fn class_head(&self, ci: u32) -> TypeHead {
        let cls = &self.meta.classes[ci as usize];
        unsafe {
            TypeHead::new(
                TypeTag::from_raw(cls.type_tag),
                self.class_ptrs[ci as usize].cast::<Object>(),
            )
        }
    }

    fn enum_head(&self, ei: u32) -> TypeHead {
        let en = &self.meta.enums[ei as usize];
        unsafe {
            TypeHead::new(
                TypeTag::from_raw(en.type_tag),
                self.enum_ptrs[ei as usize].cast::<Object>(),
            )
        }
    }

    fn interface_head(&self, ii: u32) -> TypeHead {
        let iface = &self.meta.interfaces[ii as usize];
        unsafe {
            TypeHead::new(
                TypeTag::from_raw(iface.type_tag),
                self.iface_ptrs[ii as usize].cast::<Object>(),
            )
        }
    }

    fn alias_head(&self, ai: u32) -> TypeHead {
        let alias = &self.meta.type_aliases[ai as usize];
        unsafe {
            TypeHead::new(
                TypeTag::from_raw(alias.type_tag),
                self.alias_ptrs[ai as usize].cast::<Object>(),
            )
        }
    }

    fn build_realized_ty(&self, ty_idx: u32) -> RealizedTy<TypeHead> {
        match &self.meta.types[ty_idx as usize] {
            StaticTypeDesc::Null => RealizedTy::Null,
            StaticTypeDesc::Bool => RealizedTy::Bool,
            StaticTypeDesc::Int => RealizedTy::Int,
            StaticTypeDesc::Float => RealizedTy::Float,
            StaticTypeDesc::String => RealizedTy::String,
            StaticTypeDesc::Bytes => RealizedTy::Uint8Array,
            StaticTypeDesc::BigInt => RealizedTy::Bigint,
            StaticTypeDesc::Class(ci, args) => {
                let head = self.class_head(*ci);
                let args: Box<[RealizedTy<TypeHead>]> =
                    args.iter().map(|&a| self.build_realized_ty(a)).collect();
                RealizedTy::Class(head, args)
            }
            StaticTypeDesc::Enum(ei) => RealizedTy::Enum(self.enum_head(*ei)),
            StaticTypeDesc::EnumVariant(ei, vname) => {
                RealizedTy::EnumVariant(self.enum_head(*ei), Name::new(vname))
            }
            StaticTypeDesc::Interface(ii, args, assoc) => {
                let head = self.interface_head(*ii);
                let args: Box<[RealizedTy<TypeHead>]> =
                    args.iter().map(|&a| self.build_realized_ty(a)).collect();
                let assoc: Box<[(Name, RealizedTy<TypeHead>)]> = assoc
                    .iter()
                    .map(|(n, t)| (Name::new(n), self.build_realized_ty(*t)))
                    .collect();
                RealizedTy::Interface(head, args, assoc)
            }
            StaticTypeDesc::TypeAlias(ai) => RealizedTy::TypeAlias(self.alias_head(*ai)),
            StaticTypeDesc::Array(elem) => {
                RealizedTy::List(Box::new(self.build_realized_ty(*elem)))
            }
            StaticTypeDesc::Map(k, v) => RealizedTy::Map {
                key: Box::new(self.build_realized_ty(*k)),
                value: Box::new(self.build_realized_ty(*v)),
            },
            StaticTypeDesc::Tuple(elems) => {
                RealizedTy::Tuple(elems.iter().map(|&e| self.build_realized_ty(e)).collect())
            }
            StaticTypeDesc::Optional(inner) => RealizedTy::optional(self.build_realized_ty(*inner)),
            StaticTypeDesc::Union(members) => {
                RealizedTy::Union(members.iter().map(|&m| self.build_realized_ty(m)).collect())
            }
            StaticTypeDesc::LiteralInt(n) => {
                RealizedTy::Literal(Literal::Int(*n), Freshness::Regular)
            }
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
            StaticTypeDesc::LiteralBigInt(s) => parse_decimal_bigint_lean(s)
                .map_or(RealizedTy::Bigint, |bi| {
                    RealizedTy::Literal(Literal::Bigint(bi), Freshness::Regular)
                }),
            StaticTypeDesc::Function {
                params,
                ret,
                throws,
            } => RealizedTy::Function {
                params: params
                    .iter()
                    .map(|p| RealizedFunctionParamTy {
                        name: p.name.as_deref().map(Name::new),
                        ty: self.build_realized_ty(p.ty_idx),
                        mode: p.mode,
                    })
                    .collect(),
                ret: Box::new(self.build_realized_ty(*ret)),
                throws: Box::new(self.build_realized_ty(*throws)),
            },
            StaticTypeDesc::Future(ok, err) => RealizedTy::Future(
                Box::new(self.build_realized_ty(*ok)),
                Box::new(self.build_realized_ty(*err)),
            ),
            StaticTypeDesc::Resource => RealizedTy::Resource,
            StaticTypeDesc::PromptAst => RealizedTy::PromptAst,
            StaticTypeDesc::Unknown
            | StaticTypeDesc::TypeArgRef(_)
            | StaticTypeDesc::AssociatedTypeProjection { .. } => RealizedTy::Unknown,
            StaticTypeDesc::Never => RealizedTy::Never,
            StaticTypeDesc::Type => RealizedTy::Type,
        }
    }

    fn build_ty_template_head(&self, ty_idx: u32) -> TyTemplate<TypeHead> {
        match &self.meta.types[ty_idx as usize] {
            StaticTypeDesc::Null => TyTemplate::Null,
            StaticTypeDesc::Bool => TyTemplate::Bool,
            StaticTypeDesc::Int => TyTemplate::Int,
            StaticTypeDesc::Float => TyTemplate::Float,
            StaticTypeDesc::String => TyTemplate::String,
            StaticTypeDesc::Bytes => TyTemplate::Uint8Array,
            StaticTypeDesc::BigInt => TyTemplate::Bigint,
            StaticTypeDesc::Class(ci, args) => {
                let head = self.class_head(*ci);
                let args: Box<[TyTemplate<TypeHead>]> = args
                    .iter()
                    .map(|&a| self.build_ty_template_head(a))
                    .collect();
                TyTemplate::Class(head, args)
            }
            StaticTypeDesc::Enum(ei) => TyTemplate::Enum(self.enum_head(*ei)),
            StaticTypeDesc::EnumVariant(ei, vname) => {
                TyTemplate::EnumVariant(self.enum_head(*ei), Name::new(vname))
            }
            StaticTypeDesc::Interface(ii, args, assoc) => {
                let head = self.interface_head(*ii);
                let args: Box<[TyTemplate<TypeHead>]> = args
                    .iter()
                    .map(|&a| self.build_ty_template_head(a))
                    .collect();
                let assoc: Box<[(Name, TyTemplate<TypeHead>)]> = assoc
                    .iter()
                    .map(|(n, t)| (Name::new(n), self.build_ty_template_head(*t)))
                    .collect();
                TyTemplate::Interface(head, args, assoc)
            }
            StaticTypeDesc::TypeAlias(ai) => TyTemplate::TypeAlias(self.alias_head(*ai)),
            StaticTypeDesc::Array(elem) => {
                TyTemplate::List(Box::new(self.build_ty_template_head(*elem)))
            }
            StaticTypeDesc::Map(k, v) => TyTemplate::Map {
                key: Box::new(self.build_ty_template_head(*k)),
                value: Box::new(self.build_ty_template_head(*v)),
            },
            StaticTypeDesc::Tuple(elems) => TyTemplate::Tuple(
                elems
                    .iter()
                    .map(|&e| self.build_ty_template_head(e))
                    .collect(),
            ),
            StaticTypeDesc::Optional(inner) => TyTemplate::Union(Box::new([
                self.build_ty_template_head(*inner),
                TyTemplate::Null,
            ])),
            StaticTypeDesc::Union(members) => TyTemplate::Union(
                members
                    .iter()
                    .map(|&m| self.build_ty_template_head(m))
                    .collect(),
            ),
            StaticTypeDesc::LiteralInt(n) => {
                TyTemplate::Literal(Literal::Int(*n), Freshness::Regular)
            }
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
            StaticTypeDesc::LiteralBigInt(s) => parse_decimal_bigint_lean(s)
                .map_or(TyTemplate::Bigint, |bi| {
                    TyTemplate::Literal(Literal::Bigint(bi), Freshness::Regular)
                }),
            StaticTypeDesc::Function {
                params,
                ret,
                throws,
            } => TyTemplate::Function {
                params: params
                    .iter()
                    .map(|p| TyTemplateFunctionParamTy {
                        name: p.name.as_deref().map(Name::new),
                        ty: self.build_ty_template_head(p.ty_idx),
                        mode: p.mode,
                    })
                    .collect(),
                ret: Box::new(self.build_ty_template_head(*ret)),
                throws: Box::new(self.build_ty_template_head(*throws)),
            },
            StaticTypeDesc::Future(ok, err) => TyTemplate::Future(
                Box::new(self.build_ty_template_head(*ok)),
                Box::new(self.build_ty_template_head(*err)),
            ),
            StaticTypeDesc::Resource => TyTemplate::Resource,
            StaticTypeDesc::PromptAst => TyTemplate::PromptAst,
            StaticTypeDesc::Unknown => TyTemplate::Unknown,
            StaticTypeDesc::Never => TyTemplate::Never,
            StaticTypeDesc::Type => TyTemplate::Type,
            StaticTypeDesc::TypeArgRef(slot) => TyTemplate::TypeArgRef(*slot),
            StaticTypeDesc::AssociatedTypeProjection {
                base,
                iface_idx,
                iface_args,
                iface_assoc,
                member,
            } => TyTemplate::AssociatedTypeProjection {
                base: Box::new(self.build_ty_template_head(*base)),
                interface: Box::new(TyTemplateInterface {
                    name: self.interface_head(*iface_idx),
                    generics: iface_args
                        .iter()
                        .map(|&a| self.build_ty_template_head(a))
                        .collect(),
                    associated_types: iface_assoc
                        .iter()
                        .map(|(n, t)| (Name::new(n), self.build_ty_template_head(*t)))
                        .collect(),
                }),
                member: Name::new(member),
            },
        }
    }
}

fn find_baml_alias_and_type(
    meta: &StaticProgramMetadata,
    namespace: &str,
    name: &str,
) -> (Option<usize>, Option<usize>) {
    let alias_idx = meta.type_aliases.iter().position(|a| {
        meta.packages
            .get(a.pkg_idx as usize)
            .is_some_and(|p| p.name == "baml")
            && a.namespace_path.as_deref() == Some(namespace)
            && a.name == name
    });
    let existing_type_idx = alias_idx.and_then(|ai| {
        meta.types
            .iter()
            .position(|t| matches!(t, StaticTypeDesc::TypeAlias(idx) if *idx as usize == ai))
    });
    (alias_idx, existing_type_idx)
}

fn compute_arena_capacity(meta: &StaticProgramMetadata, binding: &Binding) -> ArenaCapacity {
    let mut sizer = PackageArenaSizer::new();
    let (json_alias_idx, existing_json_type_idx) = find_baml_alias_and_type(meta, "json", "json");
    let needs_extra_json_type = json_alias_idx.is_some() && existing_json_type_idx.is_none();
    let (toml_item_alias_idx, existing_toml_item_type_idx) =
        find_baml_alias_and_type(meta, "toml", "Item");
    let needs_extra_toml_item_type =
        toml_item_alias_idx.is_some() && existing_toml_item_type_idx.is_none();

    // Pass 1: Object slots (no drops yet).
    for bound in &binding.packages {
        if bound.is_none() {
            sizer.alloc_data(size_of::<PackageObject>(), align_of::<PackageObject>());
        }
    }
    for (ci, cls) in meta.classes.iter().enumerate() {
        if binding.classes[ci].is_none() {
            sizer.alloc_data(class_alloc_size(cls.fields.len()), 16);
        }
    }
    for (ei, en) in meta.enums.iter().enumerate() {
        if binding.enums[ei].is_some() {
            continue;
        }
        sizer.alloc_data(enum_alloc_size(en.variants.len()), 16);
        for _ in &en.variants {
            sizer.alloc_data(
                size_of::<EnumVariantObject>(),
                align_of::<EnumVariantObject>(),
            );
        }
    }
    for (ii, iface) in meta.interfaces.iter().enumerate() {
        if binding.interfaces[ii].is_none() {
            sizer.alloc_data(interface_alloc_size(iface.method_names.len()), 16);
        }
    }
    for bound in &binding.aliases {
        if bound.is_none() {
            sizer.alloc_data(size_of::<TypeAliasObject>(), align_of::<TypeAliasObject>());
        }
    }
    for bound in &binding.functions {
        if bound.is_none() {
            sizer.alloc_data(
                size_of::<RawFunctionObject>(),
                align_of::<RawFunctionObject>(),
            );
        }
    }
    for _ in &meta.types {
        sizer.alloc_data(size_of::<TypeObject>(), align_of::<TypeObject>());
    }
    if needs_extra_json_type {
        sizer.alloc_data(size_of::<TypeObject>(), align_of::<TypeObject>());
    }
    if needs_extra_toml_item_type {
        sizer.alloc_data(size_of::<TypeObject>(), align_of::<TypeObject>());
    }
    for _ in &meta.strings {
        sizer.alloc_data(size_of::<StringObject>(), align_of::<StringObject>());
    }

    // Pass 2a: Class methods maps + tag slices + drop nodes.
    for (ci, cls) in meta.classes.iter().enumerate() {
        if binding.classes[ci].is_some() {
            continue;
        }
        sizer.alloc_slice::<MapEntry<SharedStr, ThinPtr<RawFunctionObject>>>(cls.methods.len());
        sizer.alloc_slice::<TagEntry>(cls.tags.len());
        for f in &cls.fields {
            sizer.alloc_slice::<TagEntry>(f.tags.len());
        }
        if const { needs_drop::<ClassObject>() } {
            sizer.alloc_drop_node();
        }
    }

    // Pass 2b: EnumVariant + Enum tag slices + drop nodes.
    for (ei, en) in meta.enums.iter().enumerate() {
        if binding.enums[ei].is_some() {
            continue;
        }
        sizer.alloc_slice::<TagEntry>(en.tags.len());
        for v in &en.variants {
            sizer.alloc_slice::<TagEntry>(v.tags.len());
        }
        if const { needs_drop::<EnumVariantObject>() } {
            for _ in &en.variants {
                sizer.alloc_drop_node();
            }
        }
        if const { needs_drop::<EnumObject>() } {
            sizer.alloc_drop_node();
        }
    }

    // Pass 2b2: TypeAlias drop nodes.
    if const { needs_drop::<TypeAliasObject>() } {
        for bound in &binding.aliases {
            if bound.is_none() {
                sizer.alloc_drop_node();
            }
        }
    }

    // Pass 2c: Function type_args, value_args, optional FunctionSignatureMeta + drop nodes.
    for (fi, func) in meta.functions.iter().enumerate() {
        if binding.functions[fi].is_some() {
            continue;
        }
        sizer.alloc_slice::<RawFunctionTypeParam>(func.type_arg_count as usize);
        sizer.alloc_slice::<RawFunctionValueParam>(func.params.len());
        if func.ret_ty_idx.is_some() && func.throws_ty_idx.is_some() {
            sizer.alloc_value::<FunctionSignatureMeta>();
        }
        if const { needs_drop::<RawFunctionObject>() } {
            sizer.alloc_drop_node();
        }
    }

    // Pass 2d: Interface nested lists, static_rules, and drop node.
    for (ii, iface) in meta.interfaces.iter().enumerate() {
        let mut new_rules = 0usize;
        for (ri, rule) in iface.impl_rules.iter().enumerate() {
            if !binding.new_rules[ii][ri] {
                continue;
            }
            new_rules += 1;
            for bounds in &rule.generic_param_bounds {
                for b in bounds {
                    sizer.alloc_slice::<TyTemplate<TypeHead>>(b.args_ty_indices.len());
                    sizer.alloc_slice::<AssocBinding<TyTemplate<TypeHead>>>(b.assoc_bindings.len());
                }
                sizer.alloc_slice::<InterfaceBound>(bounds.len());
            }
            sizer.alloc_slice::<ArenaList<InterfaceBound>>(rule.generic_param_bounds.len());
            sizer.alloc_slice::<TyTemplate<TypeHead>>(rule.interface_args_ty_indices.len());
            sizer.alloc_slice::<AssocBinding<TyTemplate<TypeHead>>>(rule.interface_assoc.len());
            for (mi, opt_fi) in rule.method_fn_indices.iter().enumerate() {
                if opt_fi.is_some() {
                    let frame_len = rule.method_frames.get(mi).map_or(0, Vec::len);
                    sizer.alloc_slice::<TyTemplate<TypeHead>>(frame_len);
                }
            }
            sizer.alloc_slice::<ArenaOption<MethodImpl>>(rule.method_fn_indices.len());
            sizer.alloc_slice::<SlotIndex>(rule.field_links.len());
        }
        if binding.interfaces[ii].is_some() {
            if new_rules > 0 {
                sizer.alloc_slice::<ImplRuleObject>(new_rules);
            }
            continue;
        }
        sizer.alloc_slice::<ImplRuleObject>(new_rules);
        if let Some(indices) = &iface.default_impl_fn_indices {
            sizer.alloc_slice::<Option<ThinPtr<RawFunctionObject>>>(indices.len());
        }
        if const { needs_drop::<InterfaceObject>() } {
            sizer.alloc_drop_node();
        }
    }

    // Pass 2e: Type drop nodes.
    if const { needs_drop::<TypeObject>() } {
        for _ in &meta.types {
            sizer.alloc_drop_node();
        }
        if needs_extra_json_type {
            sizer.alloc_drop_node();
        }
        if needs_extra_toml_item_type {
            sizer.alloc_drop_node();
        }
    }

    // Pass 2f: String drop nodes.
    if const { needs_drop::<StringObject>() } {
        for _ in &meta.strings {
            sizer.alloc_drop_node();
        }
    }

    // Pass 2g: Package declaration ArenaMaps + Package drop node.
    let pkg_count = meta.packages.len();
    let mut pkg_class_counts = vec![0usize; pkg_count];
    let mut pkg_enum_counts = vec![0usize; pkg_count];
    let mut pkg_func_counts = vec![0usize; pkg_count];
    let mut pkg_iface_counts = vec![0usize; pkg_count];
    let mut pkg_alias_counts = vec![0usize; pkg_count];
    let mut pkg_global_counts = vec![0usize; pkg_count];

    for (ci, cls) in meta.classes.iter().enumerate() {
        if binding.lists_class(ci, cls.pkg_idx) {
            pkg_class_counts[cls.pkg_idx as usize] += 1;
        }
    }
    for (ei, en) in meta.enums.iter().enumerate() {
        if binding.lists_enum(ei, en.pkg_idx) {
            pkg_enum_counts[en.pkg_idx as usize] += 1;
        }
    }
    for (fi, func) in meta.functions.iter().enumerate() {
        if func.is_free_export && binding.lists_function(fi, func.pkg_idx) {
            pkg_func_counts[func.pkg_idx as usize] += 1;
        }
    }
    for (ii, iface) in meta.interfaces.iter().enumerate() {
        if binding.lists_interface(ii, iface.pkg_idx) {
            pkg_iface_counts[iface.pkg_idx as usize] += 1;
        }
    }
    for (ai, alias) in meta.type_aliases.iter().enumerate() {
        if binding.lists_alias(ai, alias.pkg_idx) {
            pkg_alias_counts[alias.pkg_idx as usize] += 1;
        }
    }
    for g in &meta.globals {
        if binding.creates_package(g.pkg_idx) {
            pkg_global_counts[g.pkg_idx as usize] += 1;
        }
    }

    for (pkg_idx, pkg) in meta.packages.iter().enumerate() {
        if binding.packages[pkg_idx].is_some() {
            continue;
        }
        sizer.alloc_slice::<Edge>(pkg.edges.len());
        if let Some(surface_bytes) = &pkg.surface {
            sizer.alloc_slice::<u8>(surface_bytes.len());
        }
        sizer.alloc_slice::<MapEntry<LocalName, ThinPtr<ClassObject>>>(pkg_class_counts[pkg_idx]);
        sizer.alloc_slice::<MapEntry<LocalName, ThinPtr<EnumObject>>>(pkg_enum_counts[pkg_idx]);
        sizer.alloc_slice::<MapEntry<LocalName, ThinPtr<RawFunctionObject>>>(
            pkg_func_counts[pkg_idx],
        );
        sizer.alloc_slice::<MapEntry<LocalName, ThinPtr<InterfaceObject>>>(
            pkg_iface_counts[pkg_idx],
        );
        sizer.alloc_slice::<MapEntry<LocalName, ThinPtr<TypeAliasObject>>>(
            pkg_alias_counts[pkg_idx],
        );
        sizer.alloc_slice::<MapEntry<LocalName, u32>>(pkg_global_counts[pkg_idx]);
        if const { needs_drop::<PackageObject>() } {
            sizer.alloc_drop_node();
        }
    }

    sizer.capacity()
}

/// Decodes Borsh-serialized [`StaticProgramMetadata`], materializes all static
/// `bex2_heap_types` objects inside a single [`PackageArena`], populates every
/// pointer array in `tables`, and applies all `export_type_patches`.
pub unsafe fn materialize_static_metadata(
    meta_bytes: &[u8],
    fn_ptrs: &[*const u8],
    tables: &StaticRuntimeTables,
) -> MaterializedProgram {
    let meta: StaticProgramMetadata =
        borsh::from_slice(meta_bytes).expect("failed to Borsh-decode StaticProgramMetadata");
    let binding = Binding::none(&meta);
    unsafe { materialize_bound(&meta, fn_ptrs, tables, &binding) }.program
}

/// Which entries of a module's metadata denote objects that already exist in
/// the running program (merge mode, see [`crate::dynamic`]). `None` entries
/// are created; `Some` entries are used as they are and never written.
pub(crate) struct Binding {
    pub(crate) packages: Vec<Option<ThinPtr<PackageObject>>>,
    pub(crate) classes: Vec<Option<ThinPtr<ClassObject>>>,
    pub(crate) enums: Vec<Option<ThinPtr<EnumObject>>>,
    pub(crate) interfaces: Vec<Option<ThinPtr<InterfaceObject>>>,
    pub(crate) aliases: Vec<Option<ThinPtr<TypeAliasObject>>>,
    pub(crate) functions: Vec<Option<ThinPtr<RawFunctionObject>>>,
    /// Per interface, per impl rule: whether the rule is new.
    pub(crate) new_rules: Vec<Vec<bool>>,
    /// Install this module's well-known descriptors (static programs only).
    pub(crate) well_known: bool,
}

impl Binding {
    /// Every entry is created: a static program.
    pub(crate) fn none(meta: &StaticProgramMetadata) -> Self {
        Self {
            packages: vec![None; meta.packages.len()],
            classes: vec![None; meta.classes.len()],
            enums: vec![None; meta.enums.len()],
            interfaces: vec![None; meta.interfaces.len()],
            aliases: vec![None; meta.type_aliases.len()],
            functions: vec![None; meta.functions.len()],
            new_rules: meta
                .interfaces
                .iter()
                .map(|i| vec![true; i.impl_rules.len()])
                .collect(),
            well_known: true,
        }
    }

    fn creates_package(&self, pkg_idx: u32) -> bool {
        self.packages[pkg_idx as usize].is_none()
    }

    fn lists_class(&self, ci: usize, pkg_idx: u32) -> bool {
        self.creates_package(pkg_idx) && self.classes[ci].is_none()
    }

    fn lists_enum(&self, ei: usize, pkg_idx: u32) -> bool {
        self.creates_package(pkg_idx) && self.enums[ei].is_none()
    }

    fn lists_function(&self, fi: usize, pkg_idx: u32) -> bool {
        self.creates_package(pkg_idx) && self.functions[fi].is_none()
    }

    fn lists_interface(&self, ii: usize, pkg_idx: u32) -> bool {
        self.creates_package(pkg_idx) && self.interfaces[ii].is_none()
    }

    fn lists_alias(&self, ai: usize, pkg_idx: u32) -> bool {
        self.creates_package(pkg_idx) && self.aliases[ai].is_none()
    }
}

/// The result of [`materialize_bound`].
pub(crate) struct BoundMaterialization {
    pub(crate) program: MaterializedProgram,
    /// New impl rules of bound interfaces, to append to their dynamic rules.
    pub(crate) appended_rules: Vec<(ThinPtr<InterfaceObject>, Vec<ThinPtr<ImplRuleObject>>)>,
}

/// Materializes `meta` with the objects `binding` names reused, and fills
/// `tables` with the final pointer of every entry, bound or created.
#[allow(clippy::too_many_lines)]
pub(crate) unsafe fn materialize_bound(
    meta: &StaticProgramMetadata,
    fn_ptrs: &[*const u8],
    tables: &StaticRuntimeTables,
    binding: &Binding,
) -> BoundMaterialization {
    let mut builder = PackageArenaBuilder::new(compute_arena_capacity(meta, binding));
    let arena_ptr = builder.arena_ptr();

    // Pass 1: Reserve addresses for all objects so cyclic/cross references can
    // point directly to their final `ThinPtr`s.
    let mut pkg_slots = Vec::with_capacity(meta.packages.len());
    let mut pkg_ptrs = Vec::with_capacity(meta.packages.len());
    for bound in &binding.packages {
        if let Some(bound) = *bound {
            pkg_ptrs.push(bound);
            pkg_slots.push(None);
            continue;
        }
        let slot = builder.reserve_slot::<PackageObject>();
        pkg_ptrs.push(unsafe { ThinPtr::<PackageObject>::from_addr(slot.cast()) });
        pkg_slots.push(Some(slot));
    }

    let mut class_slots = Vec::with_capacity(meta.classes.len());
    let mut class_ptrs = Vec::with_capacity(meta.classes.len());
    for (ci, cls) in meta.classes.iter().enumerate() {
        if let Some(bound) = binding.classes[ci] {
            class_ptrs.push(bound);
            class_slots.push(None);
            continue;
        }
        let slot = builder.reserve_unsized_slot(class_alloc_size(cls.fields.len()));
        class_ptrs.push(unsafe { ThinPtr::<ClassObject>::from_addr(slot.cast()) });
        class_slots.push(Some(slot));
    }

    let mut enum_slots = Vec::with_capacity(meta.enums.len());
    let mut enum_ptrs = Vec::with_capacity(meta.enums.len());
    let total_variants: usize = meta.enums.iter().map(|e| e.variants.len()).sum();
    let mut variant_slots = Vec::with_capacity(total_variants);
    let mut variant_ptrs = Vec::with_capacity(total_variants);
    let mut enum_variant_ranges = Vec::with_capacity(meta.enums.len());
    for (ei, en) in meta.enums.iter().enumerate() {
        let start = variant_ptrs.len();
        if let Some(bound) = binding.enums[ei] {
            enum_ptrs.push(bound);
            enum_slots.push(None);
            let existing = unsafe { bound.as_ref() }.variants();
            for &variant in existing.iter().take(en.variants.len()) {
                variant_ptrs.push(variant);
                variant_slots.push(None);
            }
            enum_variant_ranges.push(start..variant_ptrs.len());
            continue;
        }
        let slot = builder.reserve_unsized_slot(enum_alloc_size(en.variants.len()));
        enum_ptrs.push(unsafe { ThinPtr::<EnumObject>::from_addr(slot.cast()) });
        enum_slots.push(Some(slot));
        for _ in &en.variants {
            let vslot = builder.reserve_slot::<EnumVariantObject>();
            variant_ptrs.push(unsafe { ThinPtr::<EnumVariantObject>::from_addr(vslot.cast()) });
            variant_slots.push(Some(vslot));
        }
        enum_variant_ranges.push(start..variant_ptrs.len());
    }

    let mut iface_slots = Vec::with_capacity(meta.interfaces.len());
    let mut iface_ptrs = Vec::with_capacity(meta.interfaces.len());
    for (ii, iface) in meta.interfaces.iter().enumerate() {
        if let Some(bound) = binding.interfaces[ii] {
            iface_ptrs.push(bound);
            iface_slots.push(None);
            continue;
        }
        let slot = builder.reserve_unsized_slot(interface_alloc_size(iface.method_names.len()));
        iface_ptrs.push(unsafe { ThinPtr::<InterfaceObject>::from_addr(slot.cast()) });
        iface_slots.push(Some(slot));
    }

    let mut alias_slots = Vec::with_capacity(meta.type_aliases.len());
    let mut alias_ptrs = Vec::with_capacity(meta.type_aliases.len());
    for bound in &binding.aliases {
        if let Some(bound) = *bound {
            alias_ptrs.push(bound);
            alias_slots.push(None);
            continue;
        }
        let slot = builder.reserve_slot::<TypeAliasObject>();
        alias_ptrs.push(unsafe { ThinPtr::<TypeAliasObject>::from_addr(slot.cast()) });
        alias_slots.push(Some(slot));
    }

    let mut func_slots = Vec::with_capacity(meta.functions.len());
    let mut func_ptrs = Vec::with_capacity(meta.functions.len());
    for bound in &binding.functions {
        if let Some(bound) = *bound {
            func_ptrs.push(bound);
            func_slots.push(None);
            continue;
        }
        let slot = builder.reserve_slot::<RawFunctionObject>();
        func_ptrs.push(unsafe { ThinPtr::<RawFunctionObject>::from_addr(slot.cast()) });
        func_slots.push(Some(slot));
    }

    let (json_alias_idx, existing_json_type_idx) = find_baml_alias_and_type(meta, "json", "json");
    let (toml_item_alias_idx, existing_toml_item_type_idx) =
        find_baml_alias_and_type(meta, "toml", "Item");
    let mut type_slots = Vec::with_capacity(meta.types.len());
    let mut type_ptrs = Vec::with_capacity(meta.types.len());
    for _ in &meta.types {
        let slot = builder.reserve_slot::<TypeObject>();
        type_ptrs.push(unsafe { ThinPtr::<TypeObject>::from_addr(slot.cast()) });
        type_slots.push(slot);
    }
    let extra_json_type_slot = if json_alias_idx.is_some() && existing_json_type_idx.is_none() {
        let slot = builder.reserve_slot::<TypeObject>();
        Some((slot, unsafe {
            ThinPtr::<TypeObject>::from_addr(slot.cast())
        }))
    } else {
        None
    };
    let extra_toml_item_type_slot =
        if toml_item_alias_idx.is_some() && existing_toml_item_type_idx.is_none() {
            let slot = builder.reserve_slot::<TypeObject>();
            Some((slot, unsafe {
                ThinPtr::<TypeObject>::from_addr(slot.cast())
            }))
        } else {
            None
        };

    let mut string_slots = Vec::with_capacity(meta.strings.len());
    let mut string_ptrs = Vec::with_capacity(meta.strings.len());
    for _ in &meta.strings {
        let slot = builder.reserve_slot::<StringObject>();
        string_ptrs.push(unsafe { ThinPtr::<StringObject>::from_addr(slot.cast()) });
        string_slots.push(slot);
    }

    let ctx = MaterializeCtx {
        meta,
        class_ptrs: &class_ptrs,
        enum_ptrs: &enum_ptrs,
        iface_ptrs: &iface_ptrs,
        alias_ptrs: &alias_ptrs,
    };

    // Pass 2: Initialize every object in-place and register drops.
    let mut well_known = MaterializedWellKnown::default();
    for wk in WellKnownClass::ALL {
        if !binding.well_known {
            break;
        }
        let ci = meta.well_known.classes[wk.index()];
        if ci != STATIC_WELL_KNOWN_NONE {
            well_known.classes[wk.index()] = class_ptrs.get(ci as usize).copied();
        }
    }
    if let Some(ei) = meta.well_known.ordering_enum {
        well_known.ordering_enum = enum_ptrs.get(ei as usize).copied();
    }
    if let Some(ti) = existing_json_type_idx {
        well_known.json_alias_type = type_ptrs.get(ti).copied();
    } else if let Some((_, ptr)) = extra_json_type_slot {
        well_known.json_alias_type = Some(ptr);
    }
    if let Some(ti) = existing_toml_item_type_idx {
        well_known.toml_item_alias_type = type_ptrs.get(ti).copied();
    } else if let Some((_, ptr)) = extra_toml_item_type_slot {
        well_known.toml_item_alias_type = Some(ptr);
    }

    // 2a. Classes
    for (idx, cls) in meta.classes.iter().enumerate() {
        let Some(slot) = class_slots[idx] else {
            continue;
        };
        let mut kind = ClassKind::empty();
        if cls.is_rust {
            kind |= ClassKind::RUST;
        }
        if cls.is_panic {
            kind |= ClassKind::PANIC;
        }
        let field_count = u16::try_from(cls.fields.len()).expect("class field count fits in u16");
        let pkg_ptr = pkg_ptrs[cls.pkg_idx as usize];
        let methods_map = builder.write_map(
            cls.methods
                .iter()
                .map(|(mname, fi)| (SharedStr::from(mname.as_str()), func_ptrs[*fi as usize])),
        );
        let cleanup_slot = cls.cleanup.and_then(|_| {
            unsafe { methods_map.as_slice_unchecked() }
                .iter()
                .position(|entry| &*entry.key == bex2_abi::CLASS_HOOK_CLEANUP)
                .map(|idx| u32::try_from(idx).expect("class method index fits in u32"))
        });
        let class_tags = builder.write_slice(cls.tags.iter().map(|t| TagEntry {
            tag_class: class_ptrs[t.tag_class_idx as usize],
            build: func_ptrs[t.build_func_idx as usize],
        }));
        let field_tag_lists: Vec<_> = cls
            .fields
            .iter()
            .map(|f| {
                builder.write_slice(f.tags.iter().map(|t| TagEntry {
                    tag_class: class_ptrs[t.tag_class_idx as usize],
                    build: func_ptrs[t.build_func_idx as usize],
                }))
            })
            .collect();
        #[allow(clippy::ptr_as_ptr)]
        let prefix = ptr::slice_from_raw_parts_mut(slot.as_ptr().cast::<TombstoneObject>(), 0)
            as *mut ClassObject;
        unsafe {
            write_header(slot.as_ptr(), ObjectLayout::Class);
            (&raw mut (*prefix).field_count).write(field_count);
            (&raw mut (*prefix).type_args).write(cls.type_args);
            (&raw mut (*prefix).kind).write(kind);
            (&raw mut (*prefix).type_tag).write(TypeTag::from_raw(cls.type_tag));
            (&raw mut (*prefix).name).write(SharedStr::from(cls.name.as_str()));
            (&raw mut (*prefix).package).write(Some(pkg_ptr));
            (&raw mut (*prefix).namespace_path)
                .write(cls.namespace_path.as_deref().map(SharedStr::from));
            (&raw mut (*prefix).docstring).write(cls.docstring.as_deref().map(SharedStr::from));
            (&raw mut (*prefix).methods).write(methods_map);
            (&raw mut (*prefix).cleanup).write(cleanup_slot.into());
            (&raw mut (*prefix).tags).write(class_tags);
            (&raw mut (*prefix).rust_payload).write(RustPayloadKind::None);
            let fields_ptr = (&raw mut (*prefix).fields).cast::<ClassField>();
            for (fi, (f, f_tags)) in cls.fields.iter().zip(field_tag_lists).enumerate() {
                fields_ptr.add(fi).write(ClassField {
                    name: SharedStr::from(f.name.as_str()),
                    ty: ctx.build_ty_template_head(f.ty_idx),
                    docstring: f.docstring.as_deref().map(SharedStr::from),
                    attrs: ClassFieldAttributes {
                        alias: f.alias.as_deref().map(SharedStr::from),
                        skip: f.skip,
                        json_rename: f.json_rename.as_deref().map(SharedStr::from),
                        json_flatten: f.json_flatten,
                        json_fallback: f.json_fallback,
                        json_omit_null: f.json_omit_null,
                    },
                    tags: f_tags,
                });
            }
            if const { needs_drop::<ClassObject>() } {
                builder.register_object_drop(class_ptrs[idx].cast());
            }
        }
    }

    // 2b. Enums and EnumVariants
    for (ei, en) in meta.enums.iter().enumerate() {
        let Some(slot) = enum_slots[ei] else {
            continue;
        };
        let v_range = enum_variant_ranges[ei].clone();
        let owner_ptr = enum_ptrs[ei];
        let enum_tag = TypeTag::from_raw(en.type_tag);
        let pkg_ptr = pkg_ptrs[en.pkg_idx as usize];

        for (local_vi, v) in en.variants.iter().enumerate() {
            let global_vi = v_range.start + local_vi;
            let vslot = variant_slots[global_vi].expect("created enum has created variants");
            let v_tags = builder.write_slice(v.tags.iter().map(|t| TagEntry {
                tag_class: class_ptrs[t.tag_class_idx as usize],
                build: func_ptrs[t.build_func_idx as usize],
            }));
            unsafe {
                vslot.write(EnumVariantObject::new(
                    v.index,
                    enum_tag,
                    owner_ptr,
                    SharedStr::from(v.name.as_str()),
                    v.docstring.as_deref().map(SharedStr::from),
                    EnumVariantAttributes {
                        alias: v.alias.as_deref().map(SharedStr::from),
                        skip: v.skip,
                        json_rename: v.json_rename.as_deref().map(SharedStr::from),
                    },
                    v_tags,
                ));
                if const { needs_drop::<EnumVariantObject>() } {
                    builder.register_object_drop(variant_ptrs[global_vi].cast());
                }
            }
        }

        let en_tags = builder.write_slice(en.tags.iter().map(|t| TagEntry {
            tag_class: class_ptrs[t.tag_class_idx as usize],
            build: func_ptrs[t.build_func_idx as usize],
        }));
        let count = u32::try_from(en.variants.len()).expect("enum variant count fits in u32");
        #[allow(clippy::ptr_as_ptr)]
        let prefix = ptr::slice_from_raw_parts_mut(slot.as_ptr().cast::<TombstoneObject>(), 0)
            as *mut EnumObject;
        unsafe {
            write_header(slot.as_ptr(), ObjectLayout::Enum);
            (&raw mut (*prefix).count).write(count);
            (&raw mut (*prefix).type_tag).write(enum_tag);
            (&raw mut (*prefix).name).write(SharedStr::from(en.name.as_str()));
            (&raw mut (*prefix).package).write(Some(pkg_ptr));
            (&raw mut (*prefix).namespace_path)
                .write(en.namespace_path.as_deref().map(SharedStr::from));
            (&raw mut (*prefix).docstring).write(en.docstring.as_deref().map(SharedStr::from));
            (&raw mut (*prefix).tags).write(en_tags);
            let out_variants = (&raw mut (*prefix).variants).cast::<ThinPtr<EnumVariantObject>>();
            for (local_vi, &vptr) in variant_ptrs[v_range].iter().enumerate() {
                out_variants.add(local_vi).write(vptr);
            }
            if const { needs_drop::<EnumObject>() } {
                builder.register_object_drop(owner_ptr.cast());
            }
        }
    }

    // 2b2. Recursive TypeAliases
    for (ai, alias) in meta.type_aliases.iter().enumerate() {
        let Some(slot) = alias_slots[ai] else {
            continue;
        };
        let pkg_ptr = pkg_ptrs[alias.pkg_idx as usize];
        let def = ctx.build_realized_ty(alias.def_ty_idx);
        unsafe {
            slot.write(TypeAliasObject::new(
                TypeTag::from_raw(alias.type_tag),
                SharedStr::from(alias.name.as_str()),
                Some(pkg_ptr),
                alias.namespace_path.as_deref().map(SharedStr::from),
                def,
            ));
            if const { needs_drop::<TypeAliasObject>() } {
                builder.register_object_drop(alias_ptrs[ai].cast());
            }
        }
    }

    // 2c. Functions
    for (idx, func) in meta.functions.iter().enumerate() {
        let Some(slot) = func_slots[idx] else {
            continue;
        };
        let pkg_ptr = pkg_ptrs[func.pkg_idx as usize];
        let entry = resolve_entry_point(fn_ptrs, func.entry_fn_ptr_idx);
        let ns_str = SharedStr::from(func.namespace.as_deref().unwrap_or(""));
        let identity = FunctionIdentity::Free(LocalName {
            name: SharedStr::from(func.name.as_str()),
            namespace: ns_str,
        });
        let type_args =
            builder.write_slice((0..func.type_arg_count).map(|i| RawFunctionTypeParam {
                name: SharedStr::from(format!("T{i}").as_str()),
                bounds: ArenaList::empty(),
            }));
        let value_args = builder.write_slice(func.params.iter().map(|p| RawFunctionValueParam {
            name: SharedStr::from(p.name.as_str()),
            is_kwarg: p.is_kwarg,
            ty: ctx.build_ty_template_head(p.ty_idx),
        }));
        let signature = match (func.ret_ty_idx, func.throws_ty_idx) {
            (Some(ret_idx), Some(throws_idx)) => Some(builder.write_value(FunctionSignatureMeta {
                ret_ty: ctx.build_ty_template_head(ret_idx),
                throws_ty: ctx.build_ty_template_head(throws_idx),
            })),
            _ => None,
        };
        unsafe {
            slot.write(RawFunctionObject::new(
                CalleeLayout::EMPTY,
                entry,
                identity,
                pkg_ptr,
                func.namespace.as_deref().map(SharedStr::from),
                func.docstring.as_deref().map(SharedStr::from),
                type_args,
                value_args,
                signature,
                func.capture_count,
                func.body_required_type_args,
                func.is_macro,
            ));
            if const { needs_drop::<RawFunctionObject>() } {
                builder.register_object_drop(func_ptrs[idx].cast());
            }
        }
    }

    // 2d. Interfaces and their static ImplRuleObjects
    let mut appended_rules = Vec::new();
    for (ii, iface) in meta.interfaces.iter().enumerate() {
        let iface_ptr = iface_ptrs[ii];
        let iface_tag = TypeTag::from_raw(iface.type_tag);
        let pkg_ptr = pkg_ptrs[iface.pkg_idx as usize];

        let mut rules_vec = Vec::with_capacity(iface.impl_rules.len());
        for (ri, rule) in iface.impl_rules.iter().enumerate() {
            if !binding.new_rules[ii][ri] {
                continue;
            }
            let owner_ptr = pkg_ptrs[rule.owner_pkg_idx as usize];
            let for_ty_pattern = ctx.build_ty_template_head(rule.for_ty_idx);

            let mut param_bounds_lists = Vec::with_capacity(rule.generic_param_bounds.len());
            for bounds in &rule.generic_param_bounds {
                let mut bound_objs = Vec::with_capacity(bounds.len());
                for b in bounds {
                    let b_args = builder.write_slice(
                        b.args_ty_indices
                            .iter()
                            .map(|&ti| ctx.build_ty_template_head(ti)),
                    );
                    let b_assoc = builder.write_slice(b.assoc_bindings.iter().map(|&(ai, ti)| {
                        AssocBinding {
                            member: AssocIndex::new(ai),
                            ty: ctx.build_ty_template_head(ti),
                        }
                    }));
                    bound_objs.push(InterfaceBound {
                        interface: iface_ptrs[b.iface_idx as usize],
                        args: b_args,
                        assoc: b_assoc,
                    });
                }
                param_bounds_lists.push(builder.write_slice(bound_objs.into_iter()));
            }
            let generic_param_bounds = builder.write_slice(param_bounds_lists.into_iter());

            let iface_args = builder.write_slice(
                rule.interface_args_ty_indices
                    .iter()
                    .map(|&ti| ctx.build_ty_template_head(ti)),
            );
            let iface_assoc =
                builder.write_slice(rule.interface_assoc.iter().map(|&(ai, ti)| AssocBinding {
                    member: AssocIndex::new(ai),
                    ty: ctx.build_ty_template_head(ti),
                }));
            let mut method_impls = Vec::with_capacity(rule.method_fn_indices.len());
            for (mi, opt_fi) in rule.method_fn_indices.iter().enumerate() {
                let entry = opt_fi.map(|fi| {
                    let frame = rule
                        .method_frames
                        .get(mi)
                        .map_or(ArenaList::empty(), |indices| {
                            builder.write_slice(
                                indices.iter().map(|&ti| ctx.build_ty_template_head(ti)),
                            )
                        });
                    MethodImpl {
                        function: func_ptrs[fi as usize],
                        frame,
                    }
                });
                method_impls.push(ArenaOption::from(entry));
            }
            let methods = builder.write_slice(method_impls.into_iter());
            let field_links =
                builder.write_slice(rule.field_links.iter().copied().map(SlotIndex::new));
            rules_vec.push(ImplRuleObject::new(
                iface_tag,
                iface_ptr,
                owner_ptr,
                for_ty_pattern,
                generic_param_bounds,
                iface_args,
                iface_assoc,
                methods,
                field_links,
            ));
        }
        let Some(slot) = iface_slots[ii] else {
            if !rules_vec.is_empty() {
                let list = builder.write_slice(rules_vec.into_iter());
                let rules = unsafe { list.as_slice_unchecked() };
                let ptrs = rules
                    .iter()
                    .map(|rule| unsafe { ThinPtr::from_addr(NonNull::from(rule).cast()) })
                    .collect();
                appended_rules.push((iface_ptr, ptrs));
            }
            continue;
        };
        let static_rules = builder.write_slice(rules_vec.into_iter());
        let (has_default_impl, default_impl_methods) = match &iface.default_impl_fn_indices {
            Some(indices) => (
                1u8,
                builder.write_slice(
                    indices
                        .iter()
                        .map(|opt| opt.map(|fi| func_ptrs[fi as usize])),
                ),
            ),
            None => (0u8, builder.write_slice(std::iter::empty())),
        };

        let method_count =
            u32::try_from(iface.method_names.len()).expect("interface method count fits in u32");
        #[allow(clippy::ptr_as_ptr)]
        let prefix = ptr::slice_from_raw_parts_mut(slot.as_ptr().cast::<TombstoneObject>(), 0)
            as *mut InterfaceObject;
        unsafe {
            write_header(slot.as_ptr(), ObjectLayout::Interface);
            (&raw mut (*prefix).type_args).write(iface.type_args);
            (&raw mut (*prefix).field_count).write(iface.field_count);
            (&raw mut (*prefix).associated_types).write(iface.assoc_count);
            (&raw mut (*prefix).type_tag).write(iface_tag);
            (&raw mut (*prefix).name).write(SharedStr::from(iface.name.as_str()));
            (&raw mut (*prefix).package).write(pkg_ptr);
            (&raw mut (*prefix).namespace_path)
                .write(iface.namespace_path.as_deref().map(SharedStr::from));
            (&raw mut (*prefix).static_rules).write(static_rules);
            (&raw mut (*prefix).dynamic_rules).write(AtomicOptionThinPtr::none());
            (&raw mut (*prefix).method_count).write(method_count);
            (&raw mut (*prefix).is_tuple_compare).write(u8::from(iface.is_tuple_compare));
            (&raw mut (*prefix).has_default_impl).write(has_default_impl);
            (&raw mut (*prefix).default_impl_methods).write(default_impl_methods);
            let methods_ptr = (&raw mut (*prefix).methods).cast::<InterfaceMethod>();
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
        let realized = ctx.build_realized_ty(u32::try_from(ti).expect("type index fits in u32"));
        unsafe {
            slot.write(TypeObject::new(None, realized));
            if const { needs_drop::<TypeObject>() } {
                builder.register_object_drop(type_ptrs[ti].cast());
            }
        }
    }
    for (alias_idx, extra_slot) in [
        (json_alias_idx, extra_json_type_slot),
        (toml_item_alias_idx, extra_toml_item_type_slot),
    ] {
        if let (Some(ai), Some((slot, ptr))) = (alias_idx, extra_slot) {
            let alias = &meta.type_aliases[ai];
            let head = unsafe {
                TypeHead::new(
                    TypeTag::from_raw(alias.type_tag),
                    alias_ptrs[ai].cast::<Object>(),
                )
            };
            unsafe {
                slot.write(TypeObject::new(None, RealizedTy::TypeAlias(head)));
                if const { needs_drop::<TypeObject>() } {
                    builder.register_object_drop(ptr.cast());
                }
            }
        }
    }

    // 2f. Long strings
    for (si, text) in meta.strings.iter().enumerate() {
        let slot = string_slots[si];
        let shared = SharedStr::from(text.as_str());
        let byte_len = shared.byte_len() as u64;
        let char_len = shared.char_len() as u64;
        let hash = StringHash::new(fnv1a_32(text.as_bytes()));
        unsafe {
            slot.write(StringObject::new(hash, byte_len, char_len, Some(shared)));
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
    let mut pkg_aliases: Vec<Vec<(LocalName, ThinPtr<TypeAliasObject>)>> =
        (0..pkg_count).map(|_| Vec::new()).collect();
    let mut pkg_globals: Vec<Vec<(LocalName, u32)>> = (0..pkg_count).map(|_| Vec::new()).collect();

    for (ci, cls) in meta.classes.iter().enumerate() {
        if !binding.lists_class(ci, cls.pkg_idx) {
            continue;
        }
        pkg_classes[cls.pkg_idx as usize].push((
            LocalName {
                name: SharedStr::from(cls.name.as_str()),
                namespace: SharedStr::from(cls.namespace_path.as_deref().unwrap_or("")),
            },
            class_ptrs[ci],
        ));
    }
    for (ei, en) in meta.enums.iter().enumerate() {
        if !binding.lists_enum(ei, en.pkg_idx) {
            continue;
        }
        pkg_enums[en.pkg_idx as usize].push((
            LocalName {
                name: SharedStr::from(en.name.as_str()),
                namespace: SharedStr::from(en.namespace_path.as_deref().unwrap_or("")),
            },
            enum_ptrs[ei],
        ));
    }
    for (fi, func) in meta.functions.iter().enumerate() {
        if func.is_free_export && binding.lists_function(fi, func.pkg_idx) {
            pkg_funcs[func.pkg_idx as usize].push((
                LocalName {
                    name: SharedStr::from(func.name.as_str()),
                    namespace: SharedStr::from(func.namespace.as_deref().unwrap_or("")),
                },
                func_ptrs[fi],
            ));
        }
    }
    for (ii, iface) in meta.interfaces.iter().enumerate() {
        if !binding.lists_interface(ii, iface.pkg_idx) {
            continue;
        }
        pkg_ifaces[iface.pkg_idx as usize].push((
            LocalName {
                name: SharedStr::from(iface.name.as_str()),
                namespace: SharedStr::from(iface.namespace_path.as_deref().unwrap_or("")),
            },
            iface_ptrs[ii],
        ));
    }
    for (ai, alias) in meta.type_aliases.iter().enumerate() {
        if !binding.lists_alias(ai, alias.pkg_idx) {
            continue;
        }
        pkg_aliases[alias.pkg_idx as usize].push((
            LocalName {
                name: SharedStr::from(alias.name.as_str()),
                namespace: SharedStr::from(alias.namespace_path.as_deref().unwrap_or("")),
            },
            alias_ptrs[ai],
        ));
    }
    for g in &meta.globals {
        if !binding.creates_package(g.pkg_idx) {
            continue;
        }
        pkg_globals[g.pkg_idx as usize].push((
            LocalName {
                name: SharedStr::from(g.name.as_str()),
                namespace: SharedStr::from(g.namespace_path.as_deref().unwrap_or("")),
            },
            g.slot,
        ));
    }

    for (pi, pkg) in meta.packages.iter().enumerate() {
        let Some(slot) = pkg_slots[pi] else {
            continue;
        };
        let dep_edges: Vec<Edge> = pkg
            .edges
            .iter()
            .filter_map(|(edge_name, target_idx)| {
                let target_pkg = *pkg_ptrs.get(*target_idx as usize)?;
                Some(Edge {
                    name: SharedStr::from(edge_name.as_str()),
                    target: unsafe { target_pkg.cast::<Object>() },
                    kind: EdgeKind::Dependency,
                })
            })
            .collect();
        let deps = builder.write_slice(dep_edges.into_iter());
        let surface = match &pkg.surface {
            Some(bytes) => {
                let surface_slice = builder.write_slice(bytes.iter().copied());
                let ptr = NonNull::new(
                    unsafe { surface_slice.as_slice_unchecked() }
                        .as_ptr()
                        .cast_mut(),
                )
                .unwrap_or_else(NonNull::dangling);
                ArenaOption::Some(unsafe { PackageSurface::from_raw_parts(ptr, bytes.len()) })
            }
            None => ArenaOption::None,
        };
        let classes_map = builder.write_map(pkg_classes[pi].drain(..));
        let enums_map = builder.write_map(pkg_enums[pi].drain(..));
        let funcs_map = builder.write_map(pkg_funcs[pi].drain(..));
        let ifaces_map = builder.write_map(pkg_ifaces[pi].drain(..));
        let aliases_map = builder.write_map(pkg_aliases[pi].drain(..));
        let globals_map = builder.write_map(pkg_globals[pi].drain(..));
        unsafe {
            slot.write(PackageObject::new(
                pkg.kind.into(),
                SharedStr::from(pkg.name.as_str()),
                SharedStr::from(pkg.version.as_str()),
                arena_ptr,
                deps,
                classes_map,
                enums_map,
                funcs_map,
                ifaces_map,
                ArenaMap::empty(),
                aliases_map,
                ArenaMap::empty(),
                globals_map,
                surface,
                ArenaOption::None,
            ));
            if const { needs_drop::<PackageObject>() } {
                builder.register_object_drop(pkg_ptrs[pi].cast());
            }
        }
    }

    let arena = builder.finish();

    // Pass 3: Populate writable runtime tables and apply export type patches.
    if tables.class_count > 0 {
        assert_eq!(usize_from_u64(tables.class_count), class_ptrs.len());
        assert!(!tables.classes_ptr.get().is_null());
        for (i, &ptr) in class_ptrs.iter().enumerate() {
            unsafe { tables.classes_ptr.get().add(i).write(Some(ptr)) };
            if !tables.class_symbol_slots_ptr.get().is_null() {
                let slot = unsafe { tables.class_symbol_slots_ptr.get().add(i).read() };
                if !slot.get().is_null() {
                    unsafe {
                        slot.get()
                            .write(AbiPtr::new(ptr.addr().as_ptr().cast::<u8>().cast_const()));
                    }
                }
            }
        }
    }
    if tables.enum_count > 0 {
        assert_eq!(usize_from_u64(tables.enum_count), enum_ptrs.len());
        assert!(!tables.enums_ptr.get().is_null());
        for (i, &ptr) in enum_ptrs.iter().enumerate() {
            unsafe { tables.enums_ptr.get().add(i).write(Some(ptr)) };
            if !tables.enum_symbol_slots_ptr.get().is_null() {
                let slot = unsafe { tables.enum_symbol_slots_ptr.get().add(i).read() };
                if !slot.get().is_null() {
                    unsafe {
                        slot.get()
                            .write(AbiPtr::new(ptr.addr().as_ptr().cast::<u8>().cast_const()));
                    }
                }
            }
        }
    }
    if tables.variant_count > 0 {
        assert_eq!(usize_from_u64(tables.variant_count), variant_ptrs.len());
        assert!(!tables.variants_ptr.get().is_null());
        for (i, &ptr) in variant_ptrs.iter().enumerate() {
            let raw = ptr.addr().cast::<EnumVariantObject>().as_ptr().cast_const();
            unsafe { tables.variants_ptr.get().add(i).write(AbiPtr::new(raw)) };
        }
    }
    if tables.interface_count > 0 {
        assert_eq!(usize_from_u64(tables.interface_count), iface_ptrs.len());
        assert!(!tables.interfaces_ptr.get().is_null());
        for (i, &ptr) in iface_ptrs.iter().enumerate() {
            unsafe { tables.interfaces_ptr.get().add(i).write(Some(ptr)) };
        }
    }
    if tables.type_count > 0 {
        assert_eq!(usize_from_u64(tables.type_count), type_ptrs.len());
        assert!(!tables.types_ptr.get().is_null());
        for (i, &ptr) in type_ptrs.iter().enumerate() {
            let raw = ptr.addr().cast::<TypeObject>().as_ptr().cast_const();
            unsafe { tables.types_ptr.get().add(i).write(AbiPtr::new(raw)) };
        }
    }
    if tables.func_count > 0 {
        assert_eq!(usize_from_u64(tables.func_count), func_ptrs.len());
        assert!(!tables.funcs_ptr.get().is_null());
        for (i, &ptr) in func_ptrs.iter().enumerate() {
            let raw = ptr.addr().cast::<RawFunctionObject>().as_ptr().cast_const();
            unsafe { tables.funcs_ptr.get().add(i).write(AbiPtr::new(raw)) };
        }
    }
    if tables.string_count > 0 {
        assert_eq!(usize_from_u64(tables.string_count), string_ptrs.len());
        assert!(!tables.strings_ptr.get().is_null());
        for (i, &ptr) in string_ptrs.iter().enumerate() {
            let raw = ptr.addr().cast::<StringObject>().as_ptr().cast_const();
            unsafe { tables.strings_ptr.get().add(i).write(AbiPtr::new(raw)) };
        }
    }
    if tables.export_type_patch_count > 0 {
        assert!(!tables.export_type_patches_ptr.get().is_null());
        for i in 0..usize_from_u64(tables.export_type_patch_count) {
            let patch = unsafe { tables.export_type_patches_ptr.get().add(i).read() };
            assert!(!patch.target_slot.get().is_null());
            let ty_raw = type_ptrs[patch.type_idx as usize]
                .addr()
                .cast::<TypeObject>()
                .as_ptr()
                .cast_const();
            unsafe { patch.target_slot.get().write(AbiPtr::new(ty_raw)) };
        }
    }

    let reflect_package = meta.packages.iter().enumerate().find_map(|(i, p)| {
        matches!(
            p.kind,
            bex2_abi::StaticPackageKind::Language(bex2_abi::StaticLangPackage::Reflect)
        )
        .then_some(pkg_ptrs[i])
    });

    let mut interface_assoc_names: Vec<(usize, Box<[baml_type::Name]>)> = meta
        .interfaces
        .iter()
        .enumerate()
        .filter(|(_, iface)| !iface.assoc_names.is_empty())
        .map(|(i, iface)| {
            let names: Box<[baml_type::Name]> = iface
                .assoc_names
                .iter()
                .map(|s| baml_type::Name::new(s.as_str()))
                .collect();
            (iface_ptrs[i].addr().as_ptr() as usize, names)
        })
        .collect();
    interface_assoc_names.sort_unstable_by_key(|(k, _)| *k);

    let mut interface_requires: Vec<(usize, Box<[TyTemplateInterface<TypeHead>]>)> = meta
        .interfaces
        .iter()
        .enumerate()
        .filter(|(_, iface)| !iface.requires.is_empty())
        .map(|(i, iface)| {
            let reqs: Box<[TyTemplateInterface<TypeHead>]> = iface
                .requires
                .iter()
                .map(|r| {
                    let target_assoc = &meta.interfaces[r.iface_idx as usize].assoc_names;
                    TyTemplateInterface {
                        name: ctx.interface_head(r.iface_idx),
                        generics: r
                            .args_ty_indices
                            .iter()
                            .map(|&ti| ctx.build_ty_template_head(ti))
                            .collect(),
                        associated_types: r
                            .assoc_bindings
                            .iter()
                            .filter_map(|&(ai, ti)| {
                                Some((
                                    Name::new(target_assoc.get(ai as usize)?.as_str()),
                                    ctx.build_ty_template_head(ti),
                                ))
                            })
                            .collect(),
                    }
                })
                .collect();
            (iface_ptrs[i].addr().as_ptr() as usize, reqs)
        })
        .collect();
    interface_requires.sort_unstable_by_key(|(k, _)| *k);

    let type_templates: Vec<Option<TyTemplate<TypeHead>>> = (0..meta.types.len())
        .map(|idx| {
            let tmpl = ctx
                .build_ty_template_head(u32::try_from(idx).expect("static type table exceeds u32"));
            template_is_parametric(&tmpl).then_some(tmpl)
        })
        .collect();

    let class_hooks = ClassHooksIndex::build(&class_ptrs);

    let mut structural_ifaces: [Option<(ThinPtr<InterfaceObject>, usize)>; 5] = [None; 5];
    if let Some(baml_pkg) = pkg_ptrs
        .iter()
        .copied()
        .find(|&pkg| unsafe { pkg.as_ref().kind } == PackageKind::Language(LangPackage::Baml))
    {
        let baml_pkg_ref = unsafe { baml_pkg.as_ref() };
        let entries = unsafe { baml_pkg_ref.interfaces.as_slice_unchecked() };
        let find_iface_method = |ns: &str, iface_name: &str, method_name: &str| {
            let iface_ptr = entries
                .iter()
                .find(|MapEntry { key: local, .. }| {
                    &*local.namespace == ns && &*local.name == iface_name
                })
                .map(|MapEntry { value: iface, .. }| *iface)?;
            let method_idx = unsafe { iface_ptr.as_ref() }
                .methods()
                .iter()
                .position(|m| &*m.name == method_name)?;
            Some((iface_ptr, method_idx))
        };
        structural_ifaces[HookKind::Eq as usize] = find_iface_method("ops", "Equals", "eq");
        structural_ifaces[HookKind::Hash as usize] = find_iface_method("ops", "Equals", "hash");
        structural_ifaces[HookKind::ToString as usize] =
            find_iface_method("", "ToString", "to_string");
        structural_ifaces[HookKind::ToJson as usize] = find_iface_method("", "ToJson", "to_json");
        structural_ifaces[HookKind::FromJson as usize] =
            find_iface_method("", "FromJson", "from_json");
    }

    let program = MaterializedProgram {
        arena,
        root_package_idx: meta.root_package_idx as usize,
        reflect_package,
        packages: pkg_ptrs,
        classes: class_ptrs,
        class_hooks,
        structural_ifaces,
        enums: enum_ptrs,
        variants: variant_ptrs,
        interfaces: iface_ptrs,
        interface_assoc_names,
        interface_requires,
        type_aliases: alias_ptrs,
        types: type_ptrs,
        type_templates,
        functions: func_ptrs,
        strings: string_ptrs,
        well_known,
        dynamic: crate::dynamic::Registry::default(),
        root_override: None,
    };
    BoundMaterialization {
        program,
        appended_rules,
    }
}

fn template_is_parametric(tmpl: &TyTemplate<TypeHead>) -> bool {
    match tmpl {
        TyTemplate::TypeArgRef(_) | TyTemplate::AssociatedTypeProjection { .. } => true,
        TyTemplate::Class(_, args) => args.iter().any(template_is_parametric),
        TyTemplate::Interface(_, args, assoc) => {
            args.iter().any(template_is_parametric)
                || assoc.iter().any(|(_, t)| template_is_parametric(t))
        }
        TyTemplate::List(inner) => template_is_parametric(inner),
        TyTemplate::Map { key, value } => {
            template_is_parametric(key) || template_is_parametric(value)
        }
        TyTemplate::Tuple(elems) | TyTemplate::Union(elems) => {
            elems.iter().any(template_is_parametric)
        }
        TyTemplate::Function {
            params,
            ret,
            throws,
        } => {
            params.iter().any(|p| template_is_parametric(&p.ty))
                || template_is_parametric(ret)
                || template_is_parametric(throws)
        }
        TyTemplate::Future(ok, err) => template_is_parametric(ok) || template_is_parametric(err),
        _ => false,
    }
}
