//! Unified [`Scion`] grafting for both Native (Cranelift) and WebAssembly.
//!
//! Places a compiled [`Scion`] (`ArenaImage` + `ScionCode::{Native, Wasm}`)
//! into a fresh page-aligned [`PackageArena`]:
//! 1. Validates `RuntimeAbi` and target code compatibility.
//! 2. Resolves `ImageDependency::{Direct, Transitive, Language}` chains by
//!    walking live `PackageObject::dependencies` edges by exact pointer identity.
//! 3. Allocates monotonic `TypeTag`s (`own_tags`), global slots (`own_globals`),
//!    and (on WASM) indirect table / safepoint site slots.
//! 4. Copies `read_only`, `text`, and `data` into the arena, resolves every
//!    `HostSymbol` and `FixupValue` (registering `ArenaDrop` nodes for every
//!    `SharedStr`, `TyTemplate`, and `RealizedTy`), and finishes page protection.
//! 5. Attaches native GC `StackMaps` or instantiates `ScionCode::Wasm` against
//!    the arena's `(__baml_ro_base, __baml_data_base, __baml_table_base, __baml_site_base)`.
//! 6. Registers packages, class hooks, and foreign-interface `impl_rules`
//!    (CAS-appended via `AtomicOptionThinPtr`) on the host `MaterializedProgram`.

use std::{any::Any, collections::HashMap, ptr::NonNull, sync::Arc};

use baml_type::{
    Freshness, Literal, Name, RealizedFunctionParamTy, RealizedTy, TyTemplate,
    TyTemplateFunctionParamTy, TyTemplateInterface,
};
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
use bex2_abi::ScionArch;
use bex2_abi::{
    DependencyItemKind, HostSymbol, ImageAddress, ImageDependency, ImageTarget, OSWorker, Runtime,
    RuntimeAbi, Scion, ScionCode,
};
use bex2_heap::{ArenaCapacity, PackageArenaBuilder, StackMaps};
use bex2_heap_types::{
    ClassObject, EnumObject, FixupValue, ImageSection, ImageTypeId, InterfaceObject, LangPackage,
    LocalName, MapEntry, Object, ObjectLayout, PackageArena, PackageObject, SharedStr, ThinPtr,
    TypeAliasObject, TypeDesc, TypeHead, TypeTag,
};

use crate::{
    dynamic::RegisterScionParams,
    runtime_compile::CompileDiagnostic,
    runtime_symbols::runtime_symbol_address,
    static_materialize::{MaterializedProgram, parse_decimal_bigint_lean},
};

/// Why grafting a [`Scion`] failed.
#[derive(Debug, thiserror::Error)]
pub enum GraftError {
    #[error("no host program is registered on the runtime")]
    NoHostProgram,
    #[error("prepared scion belongs to a different runtime than the committing worker")]
    RuntimeMismatch,
    #[error("scion runtime ABI mismatch: expected {expected:?}, found {found:?}")]
    RuntimeAbiMismatch {
        expected: RuntimeAbi,
        found: RuntimeAbi,
    },
    #[error("unsupported scion code payload: {0}")]
    UnsupportedCode(&'static str),
    #[error("scion image extents overflow")]
    InvalidExtents,
    #[error("direct mount edge `{edge}` not provided")]
    MissingDirectMount { edge: String },
    #[error("transitive edge `{edge}` not found on dependency {parent}")]
    MissingTransitiveEdge { parent: u32, edge: String },
    #[error("invalid dependency index {index} (count {len})")]
    InvalidDependencyIndex { index: u32, len: usize },
    #[error("dependency {index} is not a PackageObject")]
    DependencyNotAPackage { index: u32 },
    #[error("built-in language package {0:?} is not materialized in host runtime")]
    MissingLanguagePackage(LangPackage),
    #[error("dependency {dep} missing {kind:?} `{namespace}::{name}` (member {member:?})")]
    MissingDependencyItem {
        dep: u32,
        kind: DependencyItemKind,
        namespace: String,
        name: String,
        member: Option<String>,
    },
    #[error("invalid text index {0} in scion image")]
    InvalidTextIndex(u32),
    #[error("invalid type index {0} in scion image")]
    InvalidTypeIndex(u32),
    #[error("fixup at {section:?}+{offset} (size {size}) is out of bounds for section len {len}")]
    FixupOutOfBounds {
        section: ImageSection,
        offset: u64,
        size: usize,
        len: u64,
    },
    #[error("package address {0:?} is outside the image data section")]
    InvalidPackageAddress(ImageAddress),
    #[error("scion image defines no root package")]
    MissingRootPackage,
    #[error("scion image defines {0} packages, expected exactly 1")]
    MultiplePackages(usize),
    #[error("target {0:?} does not point to a nominal declaration")]
    InvalidTypeHead(ImageTarget<HostSymbol>),
    #[error("failed to protect package arena pages: {0}")]
    ArenaProtection(String),
    #[error("failed to instantiate WASM scion module: {0}")]
    WasmInstantiate(String),
}

/// Host callback supplied on WebAssembly targets to reserve table/site ranges
/// and instantiate `ScionCode::Wasm` against the grafted arena's bases.
pub trait WasmScionHost {
    /// Reserves `table_len` consecutive slots in `__indirect_function_table`
    /// and registers `site_table` at a fresh `site_base`.
    /// Returns `(table_base, site_base, guard_resource)`.
    fn reserve_code(
        &mut self,
        table_len: u32,
        site_table: &[u8],
    ) -> Result<(u32, u32, Box<dyn Any + Send + Sync>), String>;

    /// Instantiates `wasm_bytes` with the four immutable base globals
    /// `(__baml_ro_base, __baml_data_base, __baml_table_base, __baml_site_base)`.
    fn instantiate(
        &mut self,
        wasm_bytes: &[u8],
        ro_base: u32,
        data_base: u32,
        table_base: u32,
        site_base: u32,
    ) -> Result<(), String>;
}

/// Result of grafting a [`Scion`] into the live runtime.
#[derive(Debug)]
pub struct GraftedScion {
    /// Runtime package id assigned to the grafted scion's root package.
    pub package_id: u32,
    /// Backing [`PackageArena`] registered on the heap.
    pub arena: ThinPtr<PackageArena>,
    /// Packages defined by the scion, in `LaidOutImage::packages` order.
    pub packages: Vec<ThinPtr<PackageObject>>,
    /// First `TypeTag` assigned to the scion (`OwnTag { offset }` -> `tag_base + offset`).
    pub tag_base: u64,
    /// First `Runtime::globals` slot assigned to the scion (`OwnGlobal { offset }` -> `global_base + offset`).
    pub global_base: u32,
    /// Resolved `$init` entry point (native code address or WASM table index), if any.
    pub init_entry: Option<u64>,
}

/// A [`Scion`] whose [`PackageArena`] has been populated, fixed up, and
/// page-protected, ready for backend code attachment (native `StackMaps` or
/// async/sync WASM instantiation) and registration via [`commit_prepared_scion`].
///
/// Dropping a [`PreparedScion`] without committing it releases the backing
/// [`PackageArena`] and any reserved WASM table/site guard cleanly.
pub struct PreparedScion {
    package_id: u32,
    arena: Option<ThinPtr<PackageArena>>,
    packages: Vec<ThinPtr<PackageObject>>,
    tag_base: u64,
    own_tags: u32,
    global_base: u32,
    own_globals: u32,
    runtime: Option<Arc<Runtime>>,
    host_ptr: *const MaterializedProgram,
    native_stack_maps: Option<StackMaps>,
    type_base: u32,
    type_end: u32,
    templates: Box<[Option<TyTemplate<TypeHead>>]>,
    interface_assoc_names: HashMap<usize, Box<[Name]>>,
    interface_requires: HashMap<usize, Box<[TyTemplateInterface<TypeHead>]>>,
    diagnostics: Box<[CompileDiagnostic]>,
    pub ro_base: u64,
    pub text_base: u64,
    pub data_base: u64,
    pub wasm_table_base: u32,
    pub wasm_site_base: u32,
    pub init_entry: Option<u64>,
    wasm_resource: Option<Box<dyn Any + Send + Sync>>,
}

// SAFETY: `PreparedScion` holds sole uncommitted ownership of its `PackageArena`
// and `wasm_resource` until either committed or dropped.
unsafe impl Send for PreparedScion {}

impl Drop for PreparedScion {
    fn drop(&mut self) {
        if let Some(arena) = self.arena.take() {
            // SAFETY: uncommitted arena has no external references registered yet.
            unsafe { PackageArena::release(arena) };
            let _rt = self.runtime.take();
            if !self.host_ptr.is_null() {
                // Release reservations against the exact host that allocated them,
                // even if `Runtime::set_static_program` was cleared or replaced.
                let host: &MaterializedProgram = unsafe { &*self.host_ptr };
                host.dynamic_packages()
                    .release_uncommitted_scion_reservations(
                        self.package_id,
                        self.tag_base,
                        self.own_tags,
                        self.type_base,
                        self.type_end,
                        self.global_base,
                        self.own_globals,
                    );
            }
        }
        self.wasm_resource = None;
    }
}

struct UncommittedScionGuard<'a> {
    host: &'a MaterializedProgram,
    package_id: u32,
    tag_base: u64,
    own_tags: u32,
    type_base: u32,
    type_end: u32,
    global_base: u32,
    own_globals: u32,
    active: bool,
}

impl Drop for UncommittedScionGuard<'_> {
    fn drop(&mut self) {
        if self.active {
            self.host
                .dynamic_packages()
                .release_uncommitted_scion_reservations(
                    self.package_id,
                    self.tag_base,
                    self.own_tags,
                    self.type_base,
                    self.type_end,
                    self.global_base,
                    self.own_globals,
                );
        }
    }
}

/// Validates that `ro_base` and `data_base` fit in 32-bit wasm32 linear memory
/// and forwards all four bases to `loader.instantiate`.
pub fn forward_wasm_instantiate(
    loader: &mut dyn WasmScionHost,
    wasm_bytes: &[u8],
    ro_base: u64,
    data_base: u64,
    table_base: u32,
    site_base: u32,
) -> Result<(), GraftError> {
    let ro_base = u32::try_from(ro_base).map_err(|_| GraftError::InvalidExtents)?;
    let data_base = u32::try_from(data_base).map_err(|_| GraftError::InvalidExtents)?;
    loader
        .instantiate(wasm_bytes, ro_base, data_base, table_base, site_base)
        .map_err(GraftError::WasmInstantiate)
}

/// Callback invoked by [`prepare_scion`] for `ScionCode::Wasm` to reserve
/// `(table_base, site_base, resource_guard)`.
pub type WasmReserveFn<'a> =
    &'a mut dyn FnMut(u32, &[u8]) -> Result<(u32, u32, Box<dyn Any + Send + Sync>), String>;

/// Steps 1–9 of scion grafting: validates `RuntimeAbi` and target compatibility,
/// resolves `ImageDependency` chains, allocates runtime IDs/globals/WASM slots,
/// copies & fixes up `ArenaImage` into a fresh page-protected [`PackageArena`].
///
/// # Safety
/// `worker` must be a live [`OSWorker`] attached to its [`Runtime`], every
/// `ThinPtr<Object>` in `direct_mounts` must point to a valid live object owned
/// by `worker`'s runtime, and `scion` must describe a valid `ArenaImage` for
/// the current host ABI.
#[allow(clippy::too_many_lines)]
pub unsafe fn prepare_scion(
    worker: &mut OSWorker,
    scion: &Scion,
    direct_mounts: &[(String, ThinPtr<Object>)],
    reserve_wasm: Option<WasmReserveFn<'_>>,
) -> Result<PreparedScion, GraftError> {
    if scion.runtime_abi != RuntimeAbi::CURRENT {
        return Err(GraftError::RuntimeAbiMismatch {
            expected: RuntimeAbi::CURRENT,
            found: scion.runtime_abi,
        });
    }

    match scion.image.contents.packages.len() {
        0 => return Err(GraftError::MissingRootPackage),
        1 => {}
        count => return Err(GraftError::MultiplePackages(count)),
    }

    // Validate backend code payload compatibility before mutating runtime state.
    match &scion.code {
        ScionCode::Native { arch, .. } => {
            #[cfg(target_arch = "aarch64")]
            let expected = ScionArch::Aarch64;
            #[cfg(target_arch = "x86_64")]
            let expected = ScionArch::X86_64;
            #[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
            {
                let _ = arch;
                return Err(GraftError::UnsupportedCode(
                    "native machine code is not supported on this target",
                ));
            }
            #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
            if *arch != expected {
                return Err(GraftError::UnsupportedCode(
                    "scion native architecture does not match host processor",
                ));
            }
        }
        ScionCode::Wasm { .. } => {
            if !scion.image.contents.text.is_empty() {
                return Err(GraftError::UnsupportedCode(
                    "WASM scion must not carry native text bytes",
                ));
            }
            if reserve_wasm.is_none() {
                return Err(GraftError::UnsupportedCode(
                    "WASM scion requires a WasmScionHost loader",
                ));
            }
        }
    }

    let host_ptr = worker.runtime().static_program();
    if host_ptr.is_null() {
        return Err(GraftError::NoHostProgram);
    }
    let host: &MaterializedProgram = unsafe { &*host_ptr.cast::<MaterializedProgram>() };

    // 1. Resolve all ImageDependency chains by live pointer identity.
    let resolved_deps = resolve_dependencies(host, &scion.image.dependencies, direct_mounts)?;

    // 2. Reserve WASM slots first (fallible), then monotonic type tags, type
    //    template indices, and global slot indices (without growing
    //    `Runtime::globals` until `commit_prepared_scion`).
    let contents = &scion.image.contents;
    let extents = contents.extents().ok_or(GraftError::InvalidExtents)?;
    let type_count = u32::try_from(contents.types.len()).map_err(|_| GraftError::InvalidExtents)?;

    let (wasm_table_base, wasm_site_base, wasm_resource) = match &scion.code {
        ScionCode::Native { .. } => (0u32, 0u32, None),
        ScionCode::Wasm {
            table_len,
            site_table,
            ..
        } => {
            let reserve =
                reserve_wasm.ok_or(GraftError::UnsupportedCode("missing WasmScionHost"))?;
            let (tb, sb, res) =
                reserve(*table_len, site_table).map_err(GraftError::WasmInstantiate)?;
            (tb, sb, Some(res))
        }
    };

    let current_globals_len = worker.runtime().globals_len();
    let current_globals_u32 =
        u32::try_from(current_globals_len).map_err(|_| GraftError::InvalidExtents)?;
    let (package_id, tag_base, type_base, global_base) = host
        .dynamic_packages()
        .alloc_scion_ids(
            host,
            contents.own_tags,
            type_count,
            current_globals_u32,
            scion.own_globals,
        )
        .ok_or(GraftError::InvalidExtents)?;
    let type_end = type_base
        .checked_add(type_count)
        .ok_or(GraftError::InvalidExtents)?;
    let mut reservations_guard = UncommittedScionGuard {
        host,
        package_id,
        tag_base,
        own_tags: contents.own_tags,
        type_base,
        type_end,
        global_base,
        own_globals: scion.own_globals,
        active: true,
    };

    // 3. Size & map the PackageArena (one drop node per String/Template/Realized fixup).
    let drop_nodes = contents
        .fixups
        .iter()
        .filter(|f| {
            matches!(
                f.value,
                FixupValue::String(_) | FixupValue::Template(_) | FixupValue::Realized(_)
            )
        })
        .count();

    let mut builder = PackageArenaBuilder::new(ArenaCapacity {
        image: extents,
        data: 0,
        drops: drop_nodes,
    });
    let sections = builder.image_sections();
    let arena_ptr = builder.arena_ptr();
    let arena_addr = arena_ptr.addr().as_ptr().addr() as u64;

    // 4. Copy initial section bytes into the arena (remaining `zeroed` tail is already zeroed).
    if !contents.read_only.is_empty() {
        unsafe {
            sections
                .read_only
                .cast::<u8>()
                .as_ptr()
                .copy_from_nonoverlapping(contents.read_only.as_ptr(), contents.read_only.len());
        }
    }
    if !contents.text.is_empty() {
        unsafe {
            sections
                .text
                .cast::<u8>()
                .as_ptr()
                .copy_from_nonoverlapping(contents.text.as_ptr(), contents.text.len());
        }
    }
    if !contents.data.is_empty() {
        unsafe {
            sections
                .data
                .cast::<u8>()
                .as_ptr()
                .copy_from_nonoverlapping(contents.data.as_ptr(), contents.data.len());
        }
    }

    let bases = SectionBases {
        read_only: sections.read_only.addr().get() as u64,
        text: match &scion.code {
            ScionCode::Native { .. } => sections.text.addr().get() as u64,
            ScionCode::Wasm { .. } => u64::from(wasm_table_base),
        },
        data: sections.data.addr().get() as u64,
        read_only_len: extents.read_only,
        text_len: match &scion.code {
            ScionCode::Native { .. } => extents.text,
            ScionCode::Wasm { table_len, .. } => u64::from(*table_len),
        },
        data_len: extents.data,
    };

    // 5. Pass A: Apply all scalar/address/tag/global fixups (except deferred
    //    `ImplMethod`/`ImplMethodEntry` targets that match rules by materialized
    //    `TyTemplate`) so every baked declaration in the arena has its final
    //    TypeTag and pointer fields before we materialize TypeDesc trees.
    for fixup in &contents.fixups {
        let size = fixup.value.size();
        let slot = section_slot(&sections, &bases, fixup.at, size)?;
        match fixup.value {
            FixupValue::Address { target, .. } if target_needs_templates(target) => {}
            FixupValue::Address { target, addend } => {
                let addr =
                    resolve_target_address(&bases, &resolved_deps, &contents.texts, None, target)?
                        .wrapping_add_signed(addend);
                unsafe { slot.as_ptr().cast::<u64>().write_unaligned(addr) };
            }
            FixupValue::Arena => {
                unsafe { slot.as_ptr().cast::<u64>().write_unaligned(arena_addr) };
            }
            FixupValue::OwnTag { offset } => {
                let tag = TypeTag::from_raw(tag_base + u64::from(offset));
                unsafe { slot.as_ptr().cast::<TypeTag>().write_unaligned(tag) };
            }
            FixupValue::ForeignTag(target) => {
                let tag = resolve_target_tag(&bases, &resolved_deps, &contents.texts, target)?;
                unsafe { slot.as_ptr().cast::<TypeTag>().write_unaligned(tag) };
            }
            FixupValue::OwnGlobal { offset } => {
                let gslot = global_base
                    .checked_add(offset)
                    .ok_or(GraftError::InvalidExtents)?;
                unsafe { slot.as_ptr().cast::<u32>().write_unaligned(gslot) };
            }
            FixupValue::ForeignGlobal(target) => {
                let gslot = resolve_target_global(&bases, &resolved_deps, &contents.texts, target)?;
                unsafe { slot.as_ptr().cast::<u32>().write_unaligned(gslot) };
            }
            FixupValue::OwnTypeIndex(ty_id) => {
                let tidx = type_base
                    .checked_add(ty_id.0)
                    .ok_or(GraftError::InvalidExtents)?;
                unsafe { slot.as_ptr().cast::<u32>().write_unaligned(tidx) };
            }
            FixupValue::OwnPackageId => {
                unsafe { slot.as_ptr().cast::<u32>().write_unaligned(package_id) };
            }
            FixupValue::DependencyPackageId(dep_idx) => {
                let dep_obj = *resolved_deps.get(dep_idx as usize).ok_or(
                    GraftError::InvalidDependencyIndex {
                        index: dep_idx,
                        len: resolved_deps.len(),
                    },
                )?;
                if unsafe { dep_obj.as_ref().header().layout } != ObjectLayout::Package {
                    return Err(GraftError::DependencyNotAPackage { index: dep_idx });
                }
                let dep_pkg_id = host
                    .runtime_id_of_package(unsafe { dep_obj.cast::<PackageObject>() })
                    .ok_or(GraftError::InvalidDependencyIndex {
                        index: dep_idx,
                        len: resolved_deps.len(),
                    })?;
                unsafe { slot.as_ptr().cast::<u32>().write_unaligned(dep_pkg_id) };
            }
            FixupValue::String(_) | FixupValue::Template(_) | FixupValue::Realized(_) => {}
        }
    }

    // 6. Materialize TypeDesc tables into TyTemplate<TypeHead> and RealizedTy<TypeHead>.
    let mut templates: Vec<TyTemplate<TypeHead>> = Vec::with_capacity(contents.types.len());
    let mut realized: Vec<RealizedTy<TypeHead>> = Vec::with_capacity(contents.types.len());
    for desc in &contents.types {
        templates.push(build_ty_template(
            desc,
            &templates,
            &bases,
            &resolved_deps,
            &contents.texts,
        )?);
        realized.push(build_realized_ty(
            desc,
            &realized,
            &bases,
            &resolved_deps,
            &contents.texts,
        )?);
    }

    // 7. Pass B: Apply deferred `ImplMethod`/`ImplMethodEntry` fixups (now that
    //    `templates` are materialized), and write owned String, Template, and
    //    Realized fixups with their ArenaDrop nodes.
    for fixup in &contents.fixups {
        let size = fixup.value.size();
        let slot = section_slot(&sections, &bases, fixup.at, size)?;
        match fixup.value {
            FixupValue::Address { target, addend } if target_needs_templates(target) => {
                let addr = resolve_target_address(
                    &bases,
                    &resolved_deps,
                    &contents.texts,
                    Some(&templates),
                    target,
                )?
                .wrapping_add_signed(addend);
                unsafe { slot.as_ptr().cast::<u64>().write_unaligned(addr) };
            }
            FixupValue::String(text_id) => {
                let text = contents
                    .texts
                    .get(text_id.0 as usize)
                    .ok_or(GraftError::InvalidTextIndex(text_id.0))?;
                let ptr = slot.cast::<SharedStr>();
                unsafe {
                    ptr.as_ptr().write(SharedStr::from(text.as_str()));
                    builder.register_list_drop(ptr, 1);
                }
            }
            FixupValue::Template(ty_id) => {
                let tmpl = templates
                    .get(ty_id.0 as usize)
                    .ok_or(GraftError::InvalidTypeIndex(ty_id.0))?
                    .clone();
                let ptr = slot.cast::<TyTemplate<TypeHead>>();
                unsafe {
                    ptr.as_ptr().write(tmpl);
                    builder.register_list_drop(ptr, 1);
                }
            }
            FixupValue::Realized(ty_id) => {
                let rty = realized
                    .get(ty_id.0 as usize)
                    .ok_or(GraftError::InvalidTypeIndex(ty_id.0))?
                    .clone();
                let ptr = slot.cast::<RealizedTy<TypeHead>>();
                unsafe {
                    ptr.as_ptr().write(rty);
                    builder.register_list_drop(ptr, 1);
                }
            }
            FixupValue::Address { .. }
            | FixupValue::Arena
            | FixupValue::OwnTag { .. }
            | FixupValue::ForeignTag(_)
            | FixupValue::OwnGlobal { .. }
            | FixupValue::ForeignGlobal(_)
            | FixupValue::OwnTypeIndex(_)
            | FixupValue::OwnPackageId
            | FixupValue::DependencyPackageId(_) => {}
        }
    }

    // 7b. Materialize interface associated-type names and `requires` edges.
    let mut interface_assoc_names: HashMap<usize, Box<[Name]>> = HashMap::new();
    let mut interface_requires: HashMap<usize, Box<[TyTemplateInterface<TypeHead>]>> =
        HashMap::new();
    for meta in &scion.interface_meta {
        let iface_addr = usize::try_from(resolve_image_address(&bases, meta.interface)?)
            .map_err(|_| GraftError::InvalidExtents)?;
        if !meta.assoc_names.is_empty() {
            let names: Box<[Name]> = meta
                .assoc_names
                .iter()
                .map(|s| Name::new(s.as_str()))
                .collect();
            interface_assoc_names.insert(iface_addr, names);
        }
        if !meta.requires.is_empty() {
            let mut reqs = Vec::with_capacity(meta.requires.len());
            for &req_id in &meta.requires {
                let tmpl = templates
                    .get(req_id.0 as usize)
                    .ok_or(GraftError::InvalidTypeIndex(req_id.0))?;
                let TyTemplate::Interface(name, generics, associated_types) = tmpl else {
                    return Err(GraftError::InvalidTypeIndex(req_id.0));
                };
                reqs.push(TyTemplateInterface {
                    name: *name,
                    generics: generics.clone(),
                    associated_types: associated_types.clone(),
                });
            }
            interface_requires.insert(iface_addr, reqs.into_boxed_slice());
        }
    }

    // 8. Resolve grafted PackageObject pointers before finishing page protection.
    let mut packages = Vec::with_capacity(contents.packages.len());
    for &pkg_addr in &contents.packages {
        if pkg_addr.section != ImageSection::Data
            || pkg_addr
                .offset
                .saturating_add(size_of::<PackageObject>() as u64)
                > bases.data_len
        {
            return Err(GraftError::InvalidPackageAddress(pkg_addr));
        }
        let pkg_off = usize::try_from(pkg_addr.offset).map_err(|_| GraftError::InvalidExtents)?;
        let raw_ptr = unsafe { sections.data.cast::<u8>().add(pkg_off) };
        packages.push(unsafe { ThinPtr::<PackageObject>::from_addr(raw_ptr.cast()) });
    }

    let init_entry = match scion.init_fn {
        Some(addr) => Some(resolve_image_address(&bases, addr)?),
        None => None,
    };

    // Build validated native GC stack maps during preparation so commit installs
    // the exact maps for this prepared image regardless of any caller descriptor.
    let native_stack_maps = if let ScionCode::Native { stack_maps, .. } = &scion.code
        && !stack_maps.is_empty()
    {
        let text_base = usize::try_from(bases.text).map_err(|_| GraftError::InvalidExtents)?;
        let mut pairs: Vec<(usize, &[u32])> = Vec::new();
        for func in stack_maps {
            let fn_base = text_base
                .checked_add(
                    usize::try_from(func.function).map_err(|_| GraftError::InvalidExtents)?,
                )
                .ok_or(GraftError::InvalidExtents)?;
            for site in &func.sites {
                let ret_addr = fn_base
                    .checked_add(site.return_offset as usize)
                    .ok_or(GraftError::InvalidExtents)?;
                pairs.push((ret_addr, &site.slots));
            }
        }
        Some(StackMaps::from_sites(pairs))
    } else {
        None
    };

    // 9. Protect pages (read_only -> RO, text -> RX + icache flush on native, data -> RW).
    let arena = builder
        .try_finish()
        .map_err(|e| GraftError::ArenaProtection(e.to_string()))?;

    let stored_templates: Box<[Option<TyTemplate<TypeHead>>]> = templates
        .into_iter()
        .map(Some)
        .collect::<Vec<_>>()
        .into_boxed_slice();
    let diagnostics: Box<[CompileDiagnostic]> = scion
        .diagnostics
        .iter()
        .cloned()
        .map(CompileDiagnostic::from)
        .collect::<Vec<_>>()
        .into_boxed_slice();
    reservations_guard.active = false;
    Ok(PreparedScion {
        package_id,
        arena: Some(arena),
        packages,
        tag_base,
        own_tags: contents.own_tags,
        global_base,
        own_globals: scion.own_globals,
        runtime: Some(Arc::clone(worker.runtime())),
        host_ptr: host_ptr.cast::<MaterializedProgram>(),
        native_stack_maps,
        type_base,
        type_end,
        templates: stored_templates,
        interface_assoc_names,
        interface_requires,
        diagnostics,
        ro_base: bases.read_only,
        text_base: bases.text,
        data_base: bases.data,
        wasm_table_base,
        wasm_site_base,
        init_entry,
        wasm_resource,
    })
}

/// Attaches native `StackMaps` (if `code` is `ScionCode::Native`) and registers
/// `prepared` in `worker`'s host `DynamicPackages` registry.
///
/// # Safety
/// - `worker` must be a live [`OSWorker`] in `SAFEPOINT_RUNNING` attached to
///   the same [`Runtime`] that prepared `prepared`.
/// - Every [`OSWorker`] executing compiled code against `worker.runtime()` must
///   be registered on `worker.runtime().safepoint` so STW global-buffer growth
///   updates its cached `(globals_ptr, globals_len)` header fields; peer
///   workers parked in `IN_NATIVE` or `IDLE` must not concurrently access their
///   `WorkerRuntimeHeader` fields during STW. Non-`OSWorker` mutators (such as
///   `Mutator<()>`) attached to the same coordinator are safely skipped when
///   refreshing cached globals.
/// - For `ScionCode::Wasm`, the module must have been instantiated against
///   `prepared`'s four bases before committing.
pub unsafe fn commit_prepared_scion(
    worker: &mut OSWorker,
    mut prepared: PreparedScion,
    staged: bool,
) -> Result<GraftedScion, GraftError> {
    let Some(prepared_rt) = prepared.runtime.as_ref() else {
        return Err(GraftError::RuntimeMismatch);
    };
    if !Arc::ptr_eq(worker.runtime(), prepared_rt) {
        return Err(GraftError::RuntimeMismatch);
    }

    let host_ptr = worker.runtime().static_program();
    if host_ptr.is_null() {
        return Err(GraftError::NoHostProgram);
    }
    if !std::ptr::eq(host_ptr.cast::<MaterializedProgram>(), prepared.host_ptr) {
        return Err(GraftError::RuntimeMismatch);
    }
    let host: &MaterializedProgram = unsafe { &*host_ptr.cast::<MaterializedProgram>() };

    if prepared.own_globals > 0 {
        let needed_globals = (prepared.global_base as usize)
            .checked_add(prepared.own_globals as usize)
            .ok_or(GraftError::InvalidExtents)?;
        let sp = Arc::clone(&worker.runtime().safepoint);
        let rt = Arc::clone(worker.runtime());
        loop {
            // SAFETY: `with_stop_the_world_mutators` only casts mutators
            // registered with `WorkerRuntimeHeader` (skipping unrelated
            // `Mutator<()>` extensions), and peer workers parked in
            // `IN_NATIVE`/`IDLE` do not concurrently access `WorkerRuntimeHeader`
            // fields (guaranteed by `commit_prepared_scion`'s safety contract).
            if let Some(()) = unsafe {
                sp.with_stop_the_world_mutators(&mut worker.0, |_stw, exts| {
                    let (_, cur_len) = rt.globals_raw_parts();
                    if needed_globals > cur_len {
                        let (new_ptr, new_len) = rt.grow_globals(needed_globals);
                        for ext in exts.iter_mut() {
                            ext.globals_ptr = bex2_heap_types::AbiMutPtr::new(new_ptr);
                            ext.globals_len = new_len as u64;
                        }
                    }
                })
            } {
                break;
            }
        }
    }

    if let Some(extra) = prepared.native_stack_maps.take() {
        let runtime = Arc::clone(worker.runtime());
        runtime.safepoint.add_stack_maps(&mut worker.0, &extra);
    }

    let arena = prepared.arena.take().expect("PreparedScion arena present");
    let packages = std::mem::take(&mut prepared.packages);
    let templates = std::mem::replace(&mut prepared.templates, Box::new([]));
    let interface_assoc_names = std::mem::take(&mut prepared.interface_assoc_names);
    let interface_requires = std::mem::take(&mut prepared.interface_requires);
    let diagnostics = std::mem::replace(&mut prepared.diagnostics, Box::new([]));
    let wasm_resource = prepared.wasm_resource.take();

    host.dynamic_packages().register_scion(
        host,
        RegisterScionParams {
            package_id: prepared.package_id,
            arena,
            packages: packages.clone(),
            tag_base: prepared.tag_base,
            own_tags: prepared.own_tags,
            type_base: prepared.type_base,
            type_end: prepared.type_end,
            global_base: prepared.global_base,
            own_globals: prepared.own_globals,
            type_templates: templates,
            interface_assoc_names,
            interface_requires,
            diagnostics,
            resources: wasm_resource,
            staged,
        },
    );

    Ok(GraftedScion {
        package_id: prepared.package_id,
        arena,
        packages,
        tag_base: prepared.tag_base,
        global_base: prepared.global_base,
        init_entry: prepared.init_entry,
    })
}

/// Synchronously grafts `scion` into `worker`'s live runtime and heap.
///
/// When `staged` is `true`, the new package is hidden from `loaded_packages()`
/// until the caller calls `program.dynamic_packages().publish_package(package_id, pkg)`
/// (or undoes registration on `$init` failure via `rollback_package(package_id)`).
///
/// # Safety
/// Combines the safety requirements of [`prepare_scion`] and
/// [`commit_prepared_scion`]: `worker` must be a live [`OSWorker`] in
/// `SAFEPOINT_RUNNING` attached to its [`Runtime`], every `direct_mounts`
/// pointer must belong to that runtime, and every [`OSWorker`] sharing
/// `worker.runtime()` must be registered on `worker.runtime().safepoint`
/// without concurrently mutating `WorkerRuntimeHeader` while parked in
/// `IN_NATIVE`/`IDLE` (non-`OSWorker` mutators on the coordinator are safely
/// skipped during global-buffer refresh).
pub unsafe fn graft_scion(
    worker: &mut OSWorker,
    scion: &Scion,
    direct_mounts: &[(String, ThinPtr<Object>)],
    staged: bool,
    mut wasm_host: Option<&mut dyn WasmScionHost>,
) -> Result<GraftedScion, GraftError> {
    let has_wasm_host = wasm_host.is_some();
    let mut reserve_cb = |table_len: u32, site_table: &[u8]| {
        wasm_host
            .as_deref_mut()
            .expect("checked wasm_host present")
            .reserve_code(table_len, site_table)
    };
    let prepared = unsafe {
        prepare_scion(
            worker,
            scion,
            direct_mounts,
            if has_wasm_host {
                Some(&mut reserve_cb)
            } else {
                None
            },
        )?
    };
    if let ScionCode::Wasm { wasm_bytes, .. } = &scion.code {
        let loader = wasm_host.ok_or(GraftError::UnsupportedCode("missing WasmScionHost"))?;
        if let Err(err) = forward_wasm_instantiate(
            loader,
            wasm_bytes,
            prepared.ro_base,
            prepared.data_base,
            prepared.wasm_table_base,
            prepared.wasm_site_base,
        ) {
            drop(prepared);
            return Err(err);
        }
    }
    unsafe { commit_prepared_scion(worker, prepared, staged) }
}

struct SectionBases {
    read_only: u64,
    text: u64,
    data: u64,
    read_only_len: u64,
    text_len: u64,
    data_len: u64,
}

fn section_slot(
    sections: &bex2_heap::ImageSections,
    bases: &SectionBases,
    at: ImageAddress,
    size: usize,
) -> Result<NonNull<u8>, GraftError> {
    let (base_ptr, len) = match at.section {
        ImageSection::ReadOnly => (sections.read_only.cast::<u8>(), bases.read_only_len),
        ImageSection::Text => (sections.text.cast::<u8>(), bases.text_len),
        ImageSection::Data => (sections.data.cast::<u8>(), bases.data_len),
    };
    let end = at
        .offset
        .checked_add(size as u64)
        .ok_or(GraftError::FixupOutOfBounds {
            section: at.section,
            offset: at.offset,
            size,
            len,
        })?;
    if end > len {
        return Err(GraftError::FixupOutOfBounds {
            section: at.section,
            offset: at.offset,
            size,
            len,
        });
    }
    let off = usize::try_from(at.offset).map_err(|_| GraftError::InvalidExtents)?;
    Ok(unsafe { base_ptr.add(off) })
}

fn resolve_image_address(bases: &SectionBases, addr: ImageAddress) -> Result<u64, GraftError> {
    let (base, len) = match addr.section {
        ImageSection::ReadOnly => (bases.read_only, bases.read_only_len),
        ImageSection::Text => (bases.text, bases.text_len),
        ImageSection::Data => (bases.data, bases.data_len),
    };
    if addr.offset > len {
        return Err(GraftError::FixupOutOfBounds {
            section: addr.section,
            offset: addr.offset,
            size: 0,
            len,
        });
    }
    base.checked_add(addr.offset)
        .ok_or(GraftError::InvalidExtents)
}

fn resolve_dependencies(
    host: &MaterializedProgram,
    deps: &[ImageDependency],
    direct_mounts: &[(String, ThinPtr<Object>)],
) -> Result<Vec<ThinPtr<Object>>, GraftError> {
    let mut resolved: Vec<ThinPtr<Object>> = Vec::with_capacity(deps.len());
    for dep in deps {
        let target = match dep {
            ImageDependency::Direct { edge, .. } => direct_mounts
                .iter()
                .find(|(name, _)| name == edge)
                .map(|(_, ptr)| *ptr)
                .ok_or_else(|| GraftError::MissingDirectMount { edge: edge.clone() })?,
            ImageDependency::Transitive { parent, edge } => {
                let parent_idx = parent.0 as usize;
                let parent_obj =
                    *resolved
                        .get(parent_idx)
                        .ok_or(GraftError::InvalidDependencyIndex {
                            index: parent.0,
                            len: resolved.len(),
                        })?;
                if unsafe { parent_obj.as_ref().header().layout } != ObjectLayout::Package {
                    return Err(GraftError::DependencyNotAPackage { index: parent.0 });
                }
                let pkg = unsafe { parent_obj.cast::<PackageObject>().as_ref() };
                let edges = unsafe { pkg.dependencies.as_slice_unchecked() };
                edges
                    .iter()
                    .find(|e| &*e.name == edge.as_str())
                    .map(|e| e.target)
                    .ok_or_else(|| GraftError::MissingTransitiveEdge {
                        parent: parent.0,
                        edge: edge.clone(),
                    })?
            }
            ImageDependency::Language(lang) => {
                let pkg = host
                    .lang_package(*lang)
                    .ok_or(GraftError::MissingLanguagePackage(*lang))?;
                unsafe { pkg.cast::<Object>() }
            }
        };
        resolved.push(target);
    }
    Ok(resolved)
}

enum ResolvedItem {
    Address(u64),
    TypeTag(TypeTag),
    GlobalSlot(u32),
}

fn lookup_text(texts: &[String], id: bex2_heap_types::ImageTextId) -> Result<&str, GraftError> {
    texts
        .get(id.0 as usize)
        .map(String::as_str)
        .ok_or(GraftError::InvalidTextIndex(id.0))
}

fn matches_local(local: &LocalName, ns: &str, name: &str) -> bool {
    &*local.namespace == ns && &*local.name == name
}

fn target_needs_templates(target: ImageTarget<HostSymbol>) -> bool {
    matches!(
        target,
        ImageTarget::Outside(HostSymbol::DependencyItem {
            kind: DependencyItemKind::ImplMethod { .. }
                | DependencyItemKind::ImplMethodEntry { .. },
            ..
        })
    )
}

fn resolve_host_symbol(
    bases: &SectionBases,
    resolved_deps: &[ThinPtr<Object>],
    texts: &[String],
    templates: Option<&[TyTemplate<TypeHead>]>,
    sym: HostSymbol,
) -> Result<ResolvedItem, GraftError> {
    match sym {
        HostSymbol::Runtime(rt) => Ok(ResolvedItem::Address(runtime_symbol_address(rt) as u64)),
        HostSymbol::WasmTableEntry(slot) => {
            let slot_u64 = u64::from(slot);
            if slot_u64 >= bases.text_len {
                return Err(GraftError::FixupOutOfBounds {
                    section: ImageSection::Text,
                    offset: slot_u64,
                    size: 1,
                    len: bases.text_len,
                });
            }
            Ok(ResolvedItem::Address(bases.text.wrapping_add(slot_u64)))
        }
        HostSymbol::Dependency(dep_id) => {
            let obj = *resolved_deps.get(dep_id.0 as usize).ok_or(
                GraftError::InvalidDependencyIndex {
                    index: dep_id.0,
                    len: resolved_deps.len(),
                },
            )?;
            Ok(ResolvedItem::Address(obj.addr().as_ptr().addr() as u64))
        }
        HostSymbol::DependencyItem {
            dep,
            kind,
            namespace,
            name,
            member,
        } => {
            let dep_obj =
                *resolved_deps
                    .get(dep.0 as usize)
                    .ok_or(GraftError::InvalidDependencyIndex {
                        index: dep.0,
                        len: resolved_deps.len(),
                    })?;
            if unsafe { dep_obj.as_ref().header().layout } != ObjectLayout::Package {
                return Err(GraftError::DependencyNotAPackage { index: dep.0 });
            }
            let pkg = unsafe { dep_obj.cast::<PackageObject>().as_ref() };
            let ns = lookup_text(texts, namespace)?;
            let item_name = lookup_text(texts, name)?;
            let member_name = match member {
                Some(id) => Some(lookup_text(texts, id)?),
                None => None,
            };
            let missing = || GraftError::MissingDependencyItem {
                dep: dep.0,
                kind,
                namespace: ns.to_owned(),
                name: item_name.to_owned(),
                member: member_name.map(str::to_owned),
            };

            match kind {
                DependencyItemKind::Class | DependencyItemKind::ClassTag => {
                    let cls = unsafe { pkg.classes.as_slice_unchecked() }
                        .iter()
                        .find(|MapEntry { key, .. }| matches_local(key, ns, item_name))
                        .map(|MapEntry { value, .. }| *value)
                        .ok_or_else(missing)?;
                    if kind == DependencyItemKind::Class {
                        Ok(ResolvedItem::Address(cls.addr().as_ptr().addr() as u64))
                    } else {
                        Ok(ResolvedItem::TypeTag(*unsafe { cls.as_ref() }.type_tag()))
                    }
                }
                DependencyItemKind::Enum | DependencyItemKind::EnumTag => {
                    let en = unsafe { pkg.enums.as_slice_unchecked() }
                        .iter()
                        .find(|MapEntry { key, .. }| matches_local(key, ns, item_name))
                        .map(|MapEntry { value, .. }| *value)
                        .ok_or_else(missing)?;
                    if kind == DependencyItemKind::Enum {
                        Ok(ResolvedItem::Address(en.addr().as_ptr().addr() as u64))
                    } else {
                        Ok(ResolvedItem::TypeTag(*unsafe { en.as_ref() }.type_tag()))
                    }
                }
                DependencyItemKind::EnumVariant => {
                    let vname = member_name.ok_or_else(missing)?;
                    let en = unsafe { pkg.enums.as_slice_unchecked() }
                        .iter()
                        .find(|MapEntry { key, .. }| matches_local(key, ns, item_name))
                        .map(|MapEntry { value, .. }| *value)
                        .ok_or_else(missing)?;
                    let variant = unsafe { en.as_ref() }
                        .variants()
                        .iter()
                        .copied()
                        .find(|&v| &*unsafe { v.as_ref() }.name == vname)
                        .ok_or_else(missing)?;
                    Ok(ResolvedItem::Address(variant.addr().as_ptr().addr() as u64))
                }
                DependencyItemKind::Interface | DependencyItemKind::InterfaceTag => {
                    let iface = unsafe { pkg.interfaces.as_slice_unchecked() }
                        .iter()
                        .find(|MapEntry { key, .. }| matches_local(key, ns, item_name))
                        .map(|MapEntry { value, .. }| *value)
                        .ok_or_else(missing)?;
                    if kind == DependencyItemKind::Interface {
                        Ok(ResolvedItem::Address(iface.addr().as_ptr().addr() as u64))
                    } else {
                        Ok(ResolvedItem::TypeTag(*unsafe { iface.as_ref() }.type_tag()))
                    }
                }
                DependencyItemKind::TypeAlias => {
                    let alias = unsafe { pkg.type_aliases.as_slice_unchecked() }
                        .iter()
                        .find(|MapEntry { key, .. }| matches_local(key, ns, item_name))
                        .map(|MapEntry { value, .. }| *value)
                        .ok_or_else(missing)?;
                    Ok(ResolvedItem::Address(alias.addr().as_ptr().addr() as u64))
                }
                DependencyItemKind::Function | DependencyItemKind::FunctionEntry => {
                    let func = unsafe { pkg.free_functions.as_slice_unchecked() }
                        .iter()
                        .find(|MapEntry { key, .. }| matches_local(key, ns, item_name))
                        .map(|MapEntry { value, .. }| *value)
                        .ok_or_else(missing)?;
                    if kind == DependencyItemKind::Function {
                        Ok(ResolvedItem::Address(func.addr().as_ptr().addr() as u64))
                    } else {
                        let entry = unsafe { func.as_ref() }.entry.as_ptr().as_ptr().addr() as u64;
                        Ok(ResolvedItem::Address(entry))
                    }
                }
                DependencyItemKind::ClassMethod | DependencyItemKind::ClassMethodEntry => {
                    let mname = member_name.ok_or_else(missing)?;
                    let cls = unsafe { pkg.classes.as_slice_unchecked() }
                        .iter()
                        .find(|MapEntry { key, .. }| matches_local(key, ns, item_name))
                        .map(|MapEntry { value, .. }| *value)
                        .ok_or_else(missing)?;
                    let cls_ref = unsafe { cls.as_ref() };
                    let func = unsafe { cls_ref.methods().as_slice_unchecked() }
                        .iter()
                        .find(|MapEntry { key, .. }| &**key == mname)
                        .map(|MapEntry { value, .. }| *value)
                        .ok_or_else(missing)?;
                    if kind == DependencyItemKind::ClassMethod {
                        Ok(ResolvedItem::Address(func.addr().as_ptr().addr() as u64))
                    } else {
                        let entry = unsafe { func.as_ref() }.entry.as_ptr().as_ptr().addr() as u64;
                        Ok(ResolvedItem::Address(entry))
                    }
                }
                DependencyItemKind::InterfaceDefault
                | DependencyItemKind::InterfaceDefaultEntry => {
                    let mname = member_name.ok_or_else(missing)?;
                    let iface = unsafe { pkg.interfaces.as_slice_unchecked() }
                        .iter()
                        .find(|MapEntry { key, .. }| matches_local(key, ns, item_name))
                        .map(|MapEntry { value, .. }| *value)
                        .ok_or_else(missing)?;
                    let iface_ref = unsafe { iface.as_ref() };
                    let func = iface_ref
                        .methods()
                        .iter()
                        .find(|m| &*m.name == mname)
                        .and_then(|m| m.default_fn)
                        .ok_or_else(missing)?;
                    if kind == DependencyItemKind::InterfaceDefault {
                        Ok(ResolvedItem::Address(func.addr().as_ptr().addr() as u64))
                    } else {
                        let entry = unsafe { func.as_ref() }.entry.as_ptr().as_ptr().addr() as u64;
                        Ok(ResolvedItem::Address(entry))
                    }
                }
                DependencyItemKind::DefaultImplMethod
                | DependencyItemKind::DefaultImplMethodEntry => {
                    let mname = member_name.ok_or_else(missing)?;
                    let iface = unsafe { pkg.interfaces.as_slice_unchecked() }
                        .iter()
                        .find(|MapEntry { key, .. }| matches_local(key, ns, item_name))
                        .map(|MapEntry { value, .. }| *value)
                        .ok_or_else(missing)?;
                    let iface_ref = unsafe { iface.as_ref() };
                    let idx = iface_ref
                        .methods()
                        .iter()
                        .position(|m| &*m.name == mname)
                        .ok_or_else(missing)?;
                    let default_methods =
                        unsafe { iface_ref.default_impl_methods().as_slice_unchecked() };
                    let func = default_methods
                        .get(idx)
                        .copied()
                        .flatten()
                        .ok_or_else(missing)?;
                    if kind == DependencyItemKind::DefaultImplMethod {
                        Ok(ResolvedItem::Address(func.addr().as_ptr().addr() as u64))
                    } else {
                        let entry = unsafe { func.as_ref() }.entry.as_ptr().as_ptr().addr() as u64;
                        Ok(ResolvedItem::Address(entry))
                    }
                }
                DependencyItemKind::ImplMethod {
                    iface_dep,
                    rule_key,
                }
                | DependencyItemKind::ImplMethodEntry {
                    iface_dep,
                    rule_key,
                } => {
                    let mname = member_name.ok_or_else(missing)?;
                    let templates = templates.ok_or(GraftError::InvalidTypeIndex(rule_key.0))?;
                    let key_tmpl = templates
                        .get(rule_key.0 as usize)
                        .ok_or(GraftError::InvalidTypeIndex(rule_key.0))?;
                    let TyTemplate::Tuple(elems) = key_tmpl else {
                        return Err(GraftError::InvalidTypeIndex(rule_key.0));
                    };
                    let Some((expected_for_ty, expected_iface_args)) = elems.split_first() else {
                        return Err(GraftError::InvalidTypeIndex(rule_key.0));
                    };
                    let iface_pkg_obj = resolved_deps
                        .get(usize::try_from(iface_dep.0).unwrap_or(usize::MAX))
                        .copied()
                        .ok_or(GraftError::InvalidDependencyIndex {
                            index: iface_dep.0,
                            len: resolved_deps.len(),
                        })?;
                    if unsafe { iface_pkg_obj.as_ref().header().layout } != ObjectLayout::Package {
                        return Err(GraftError::DependencyNotAPackage { index: iface_dep.0 });
                    }
                    let iface_pkg = unsafe { iface_pkg_obj.cast::<PackageObject>().as_ref() };
                    let iface_ptr = unsafe { iface_pkg.interfaces.as_slice_unchecked() }
                        .iter()
                        .find(|MapEntry { key, .. }| matches_local(key, ns, item_name))
                        .map(|MapEntry { value, .. }| *value)
                        .ok_or_else(missing)?;
                    let iface_ref = unsafe { iface_ptr.as_ref() };
                    let mi = iface_ref
                        .methods()
                        .iter()
                        .position(|m| &*m.name == mname)
                        .ok_or_else(missing)?;
                    let owner_pkg_ptr = unsafe { dep_obj.cast::<PackageObject>() };
                    let matches_rule = |r: &bex2_heap_types::ImplRuleObject| -> bool {
                        r.owner == owner_pkg_ptr
                            && &r.for_ty_pattern == expected_for_ty
                            && unsafe { r.interface_args.as_slice_unchecked() }
                                == expected_iface_args
                    };
                    let rule_ref = unsafe { pkg.impl_rules.as_slice_unchecked() }
                        .iter()
                        .find(|MapEntry { key, .. }| *key == iface_ptr)
                        .and_then(|MapEntry { value: rules, .. }| {
                            unsafe { rules.as_slice_unchecked() }
                                .iter()
                                .find(|r| matches_rule(r))
                        })
                        .or_else(|| {
                            unsafe { iface_ref.static_rules().as_slice_unchecked() }
                                .iter()
                                .find(|r| matches_rule(r))
                        })
                        .or_else(|| {
                            iface_ref.dynamic_rules().load().and_then(|tbl| {
                                unsafe { tbl.as_ref() }
                                    .rules()
                                    .iter()
                                    .copied()
                                    .find(|p| {
                                        matches_rule(unsafe {
                                            &*p.addr()
                                                .cast::<bex2_heap_types::ImplRuleObject>()
                                                .as_ptr()
                                        })
                                    })
                                    .map(|p| unsafe {
                                        &*p.addr()
                                            .cast::<bex2_heap_types::ImplRuleObject>()
                                            .as_ptr()
                                    })
                            })
                        })
                        .ok_or_else(missing)?;
                    let methods = unsafe { rule_ref.methods.as_slice_unchecked() };
                    let func = methods
                        .get(mi)
                        .and_then(|m| m.as_option())
                        .map(|m| m.function)
                        .ok_or_else(missing)?;
                    if matches!(kind, DependencyItemKind::ImplMethod { .. }) {
                        Ok(ResolvedItem::Address(func.addr().as_ptr().addr() as u64))
                    } else {
                        let entry = unsafe { func.as_ref() }.entry.as_ptr().as_ptr().addr() as u64;
                        Ok(ResolvedItem::Address(entry))
                    }
                }
                DependencyItemKind::GlobalSlot => {
                    let slot = unsafe { pkg.global_slots.as_slice_unchecked() }
                        .iter()
                        .find(|MapEntry { key, .. }| matches_local(key, ns, item_name))
                        .map(|MapEntry { value, .. }| *value)
                        .ok_or_else(missing)?;
                    Ok(ResolvedItem::GlobalSlot(slot))
                }
            }
        }
    }
}

fn resolve_target_address(
    bases: &SectionBases,
    resolved_deps: &[ThinPtr<Object>],
    texts: &[String],
    templates: Option<&[TyTemplate<TypeHead>]>,
    target: ImageTarget<HostSymbol>,
) -> Result<u64, GraftError> {
    match target {
        ImageTarget::Image(addr) => resolve_image_address(bases, addr),
        ImageTarget::Outside(sym) => {
            match resolve_host_symbol(bases, resolved_deps, texts, templates, sym)? {
                ResolvedItem::Address(addr) => Ok(addr),
                ResolvedItem::TypeTag(_) | ResolvedItem::GlobalSlot(_) => {
                    Err(GraftError::InvalidTypeHead(target))
                }
            }
        }
    }
}

fn resolve_target_tag(
    bases: &SectionBases,
    resolved_deps: &[ThinPtr<Object>],
    texts: &[String],
    target: ImageTarget<HostSymbol>,
) -> Result<TypeTag, GraftError> {
    match target {
        ImageTarget::Outside(sym) => {
            match resolve_host_symbol(bases, resolved_deps, texts, None, sym)? {
                ResolvedItem::TypeTag(tag) => Ok(tag),
                ResolvedItem::Address(addr) => read_declaration_tag(addr, target),
                ResolvedItem::GlobalSlot(_) => Err(GraftError::InvalidTypeHead(target)),
            }
        }
        ImageTarget::Image(addr) => {
            let ptr = resolve_image_address(bases, addr)?;
            read_declaration_tag(ptr, target)
        }
    }
}

fn resolve_target_global(
    bases: &SectionBases,
    resolved_deps: &[ThinPtr<Object>],
    texts: &[String],
    target: ImageTarget<HostSymbol>,
) -> Result<u32, GraftError> {
    match target {
        ImageTarget::Outside(sym) => {
            match resolve_host_symbol(bases, resolved_deps, texts, None, sym)? {
                ResolvedItem::GlobalSlot(slot) => Ok(slot),
                ResolvedItem::Address(_) | ResolvedItem::TypeTag(_) => {
                    Err(GraftError::InvalidTypeHead(target))
                }
            }
        }
        ImageTarget::Image(_) => Err(GraftError::InvalidTypeHead(target)),
    }
}

fn read_declaration_tag(addr: u64, target: ImageTarget<HostSymbol>) -> Result<TypeTag, GraftError> {
    let raw = usize::try_from(addr).map_err(|_| GraftError::InvalidTypeHead(target))?;
    let nn = NonNull::new(raw as *mut ()).ok_or(GraftError::InvalidTypeHead(target))?;
    let obj = unsafe { ThinPtr::<Object>::from_addr(nn) };
    match unsafe { obj.as_ref().header().layout } {
        ObjectLayout::Class => Ok(*unsafe { obj.cast::<ClassObject>().as_ref() }.type_tag()),
        ObjectLayout::Enum => Ok(*unsafe { obj.cast::<EnumObject>().as_ref() }.type_tag()),
        ObjectLayout::Interface => {
            Ok(*unsafe { obj.cast::<InterfaceObject>().as_ref() }.type_tag())
        }
        ObjectLayout::TypeAlias => Ok(unsafe { obj.cast::<TypeAliasObject>().as_ref() }.type_tag),
        _ => Err(GraftError::InvalidTypeHead(target)),
    }
}

fn resolve_type_head(
    bases: &SectionBases,
    resolved_deps: &[ThinPtr<Object>],
    texts: &[String],
    target: ImageTarget<HostSymbol>,
) -> Result<TypeHead, GraftError> {
    let addr = resolve_target_address(bases, resolved_deps, texts, None, target)?;
    let tag = read_declaration_tag(addr, target)?;
    let raw = usize::try_from(addr).map_err(|_| GraftError::InvalidTypeHead(target))?;
    let nn = NonNull::new(raw as *mut ()).ok_or(GraftError::InvalidTypeHead(target))?;
    let decl = unsafe { ThinPtr::<Object>::from_addr(nn) };
    Ok(unsafe { TypeHead::new(tag, decl) })
}

fn get_ty<T: Clone>(pool: &[T], id: ImageTypeId) -> Result<T, GraftError> {
    pool.get(id.0 as usize)
        .cloned()
        .ok_or(GraftError::InvalidTypeIndex(id.0))
}

fn build_ty_template(
    desc: &TypeDesc<ImageTarget<HostSymbol>>,
    pool: &[TyTemplate<TypeHead>],
    bases: &SectionBases,
    resolved_deps: &[ThinPtr<Object>],
    texts: &[String],
) -> Result<TyTemplate<TypeHead>, GraftError> {
    Ok(match desc {
        TypeDesc::Null => TyTemplate::Null,
        TypeDesc::Bool => TyTemplate::Bool,
        TypeDesc::Int => TyTemplate::Int,
        TypeDesc::Float => TyTemplate::Float,
        TypeDesc::String => TyTemplate::String,
        TypeDesc::Bytes => TyTemplate::Uint8Array,
        TypeDesc::BigInt => TyTemplate::Bigint,
        TypeDesc::Class { class, type_args } => {
            let head = resolve_type_head(bases, resolved_deps, texts, *class)?;
            let args: Box<[TyTemplate<TypeHead>]> = type_args
                .iter()
                .map(|&a| get_ty(pool, a))
                .collect::<Result<Vec<_>, _>>()?
                .into_boxed_slice();
            TyTemplate::Class(head, args)
        }
        TypeDesc::Enum(head) => {
            TyTemplate::Enum(resolve_type_head(bases, resolved_deps, texts, *head)?)
        }
        TypeDesc::EnumVariant { of, name } => TyTemplate::EnumVariant(
            resolve_type_head(bases, resolved_deps, texts, *of)?,
            Name::new(name),
        ),
        TypeDesc::Interface {
            interface,
            type_args,
            assoc_bindings,
        } => {
            let head = resolve_type_head(bases, resolved_deps, texts, *interface)?;
            let args: Box<[TyTemplate<TypeHead>]> = type_args
                .iter()
                .map(|&a| get_ty(pool, a))
                .collect::<Result<Vec<_>, _>>()?
                .into_boxed_slice();
            let assoc: Box<[(Name, TyTemplate<TypeHead>)]> = assoc_bindings
                .iter()
                .map(|(n, t)| Ok((Name::new(n), get_ty(pool, *t)?)))
                .collect::<Result<Vec<_>, GraftError>>()?
                .into_boxed_slice();
            TyTemplate::Interface(head, args, assoc)
        }
        TypeDesc::TypeAlias(head) => {
            TyTemplate::TypeAlias(resolve_type_head(bases, resolved_deps, texts, *head)?)
        }
        TypeDesc::Array(elem) => TyTemplate::List(Box::new(get_ty(pool, *elem)?)),
        TypeDesc::Map { key, value } => TyTemplate::Map {
            key: Box::new(get_ty(pool, *key)?),
            value: Box::new(get_ty(pool, *value)?),
        },
        TypeDesc::Tuple(elems) => TyTemplate::Tuple(
            elems
                .iter()
                .map(|&e| get_ty(pool, e))
                .collect::<Result<Vec<_>, _>>()?
                .into_boxed_slice(),
        ),
        TypeDesc::Optional(inner) => {
            TyTemplate::Union(Box::new([get_ty(pool, *inner)?, TyTemplate::Null]))
        }
        TypeDesc::Union(members) => TyTemplate::Union(
            members
                .iter()
                .map(|&m| get_ty(pool, m))
                .collect::<Result<Vec<_>, _>>()?
                .into_boxed_slice(),
        ),
        TypeDesc::LiteralInt(n) => TyTemplate::Literal(Literal::Int(*n), Freshness::Regular),
        TypeDesc::LiteralBool(b) => TyTemplate::Literal(Literal::Bool(*b), Freshness::Regular),
        TypeDesc::LiteralString(s) => {
            TyTemplate::Literal(Literal::String(s.clone()), Freshness::Regular)
        }
        TypeDesc::LiteralFloat(bits) => TyTemplate::Literal(
            Literal::Float(f64::from_bits(*bits).to_string()),
            Freshness::Regular,
        ),
        TypeDesc::LiteralBigInt(s) => parse_decimal_bigint_lean(s)
            .map_or(TyTemplate::Bigint, |bi| {
                TyTemplate::Literal(Literal::Bigint(bi), Freshness::Regular)
            }),
        TypeDesc::Function {
            params,
            ret,
            throws,
        } => TyTemplate::Function {
            params: params
                .iter()
                .map(|p| {
                    Ok(TyTemplateFunctionParamTy {
                        name: p.name.as_deref().map(Name::new),
                        ty: get_ty(pool, p.ty)?,
                        mode: p.mode,
                    })
                })
                .collect::<Result<Vec<_>, GraftError>>()?
                .into_boxed_slice(),
            ret: Box::new(get_ty(pool, *ret)?),
            throws: Box::new(get_ty(pool, *throws)?),
        },
        TypeDesc::Future { ok, throws } => TyTemplate::Future(
            Box::new(get_ty(pool, *ok)?),
            Box::new(get_ty(pool, *throws)?),
        ),
        TypeDesc::Resource => TyTemplate::Resource,
        TypeDesc::PromptAst => TyTemplate::PromptAst,
        TypeDesc::Unknown => TyTemplate::Unknown,
        TypeDesc::Never => TyTemplate::Never,
        TypeDesc::Type => TyTemplate::Type,
        TypeDesc::TypeArgRef(slot) => TyTemplate::TypeArgRef(*slot),
        TypeDesc::AssociatedTypeProjection {
            base,
            interface,
            interface_args,
            interface_assoc,
            member,
        } => {
            let generics: Box<[TyTemplate<TypeHead>]> = interface_args
                .iter()
                .map(|&a| get_ty(pool, a))
                .collect::<Result<Vec<_>, _>>()?
                .into_boxed_slice();
            let associated_types: Box<[(Name, TyTemplate<TypeHead>)]> = interface_assoc
                .iter()
                .map(|(n, t)| Ok((Name::new(n), get_ty(pool, *t)?)))
                .collect::<Result<Vec<_>, GraftError>>()?
                .into_boxed_slice();
            TyTemplate::AssociatedTypeProjection {
                base: Box::new(get_ty(pool, *base)?),
                interface: Box::new(TyTemplateInterface {
                    name: resolve_type_head(bases, resolved_deps, texts, *interface)?,
                    generics,
                    associated_types,
                }),
                member: Name::new(member),
            }
        }
    })
}

fn build_realized_ty(
    desc: &TypeDesc<ImageTarget<HostSymbol>>,
    pool: &[RealizedTy<TypeHead>],
    bases: &SectionBases,
    resolved_deps: &[ThinPtr<Object>],
    texts: &[String],
) -> Result<RealizedTy<TypeHead>, GraftError> {
    Ok(match desc {
        TypeDesc::Null => RealizedTy::Null,
        TypeDesc::Bool => RealizedTy::Bool,
        TypeDesc::Int => RealizedTy::Int,
        TypeDesc::Float => RealizedTy::Float,
        TypeDesc::String => RealizedTy::String,
        TypeDesc::Bytes => RealizedTy::Uint8Array,
        TypeDesc::BigInt => RealizedTy::Bigint,
        TypeDesc::Class { class, type_args } => {
            let head = resolve_type_head(bases, resolved_deps, texts, *class)?;
            let args: Box<[RealizedTy<TypeHead>]> = type_args
                .iter()
                .map(|&a| get_ty(pool, a))
                .collect::<Result<Vec<_>, _>>()?
                .into_boxed_slice();
            RealizedTy::Class(head, args)
        }
        TypeDesc::Enum(head) => {
            RealizedTy::Enum(resolve_type_head(bases, resolved_deps, texts, *head)?)
        }
        TypeDesc::EnumVariant { of, name } => RealizedTy::EnumVariant(
            resolve_type_head(bases, resolved_deps, texts, *of)?,
            Name::new(name),
        ),
        TypeDesc::Interface {
            interface,
            type_args,
            assoc_bindings,
        } => {
            let head = resolve_type_head(bases, resolved_deps, texts, *interface)?;
            let args: Box<[RealizedTy<TypeHead>]> = type_args
                .iter()
                .map(|&a| get_ty(pool, a))
                .collect::<Result<Vec<_>, _>>()?
                .into_boxed_slice();
            let assoc: Box<[(Name, RealizedTy<TypeHead>)]> = assoc_bindings
                .iter()
                .map(|(n, t)| Ok((Name::new(n), get_ty(pool, *t)?)))
                .collect::<Result<Vec<_>, GraftError>>()?
                .into_boxed_slice();
            RealizedTy::Interface(head, args, assoc)
        }
        TypeDesc::TypeAlias(head) => {
            RealizedTy::TypeAlias(resolve_type_head(bases, resolved_deps, texts, *head)?)
        }
        TypeDesc::Array(elem) => RealizedTy::List(Box::new(get_ty(pool, *elem)?)),
        TypeDesc::Map { key, value } => RealizedTy::Map {
            key: Box::new(get_ty(pool, *key)?),
            value: Box::new(get_ty(pool, *value)?),
        },
        TypeDesc::Tuple(elems) => RealizedTy::Tuple(
            elems
                .iter()
                .map(|&e| get_ty(pool, e))
                .collect::<Result<Vec<_>, _>>()?
                .into_boxed_slice(),
        ),
        TypeDesc::Optional(inner) => RealizedTy::optional(get_ty(pool, *inner)?),
        TypeDesc::Union(members) => RealizedTy::Union(
            members
                .iter()
                .map(|&m| get_ty(pool, m))
                .collect::<Result<Vec<_>, _>>()?
                .into_boxed_slice(),
        ),
        TypeDesc::LiteralInt(n) => RealizedTy::Literal(Literal::Int(*n), Freshness::Regular),
        TypeDesc::LiteralBool(b) => RealizedTy::Literal(Literal::Bool(*b), Freshness::Regular),
        TypeDesc::LiteralString(s) => {
            RealizedTy::Literal(Literal::String(s.clone()), Freshness::Regular)
        }
        TypeDesc::LiteralFloat(bits) => RealizedTy::Literal(
            Literal::Float(f64::from_bits(*bits).to_string()),
            Freshness::Regular,
        ),
        TypeDesc::LiteralBigInt(s) => parse_decimal_bigint_lean(s)
            .map_or(RealizedTy::Bigint, |bi| {
                RealizedTy::Literal(Literal::Bigint(bi), Freshness::Regular)
            }),
        TypeDesc::Function {
            params,
            ret,
            throws,
        } => RealizedTy::Function {
            params: params
                .iter()
                .map(|p| {
                    Ok(RealizedFunctionParamTy {
                        name: p.name.as_deref().map(Name::new),
                        ty: get_ty(pool, p.ty)?,
                        mode: p.mode,
                    })
                })
                .collect::<Result<Vec<_>, GraftError>>()?
                .into_boxed_slice(),
            ret: Box::new(get_ty(pool, *ret)?),
            throws: Box::new(get_ty(pool, *throws)?),
        },
        TypeDesc::Future { ok, throws } => RealizedTy::Future(
            Box::new(get_ty(pool, *ok)?),
            Box::new(get_ty(pool, *throws)?),
        ),
        TypeDesc::Resource => RealizedTy::Resource,
        TypeDesc::PromptAst => RealizedTy::PromptAst,
        TypeDesc::Unknown | TypeDesc::TypeArgRef(_) | TypeDesc::AssociatedTypeProjection { .. } => {
            RealizedTy::Unknown
        }
        TypeDesc::Never => RealizedTy::Never,
        TypeDesc::Type => RealizedTy::Type,
    })
}
