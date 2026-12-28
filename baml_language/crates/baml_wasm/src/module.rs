//! Dual WebAssembly module builder supporting BOTH:
//! 1. **Relocatable `.o` output** (`finish_object`) consumed by `wasm-ld`
//!    (`--gc-sections`) for Option A AOT static linking.
//! 2. **Single-pass dynamic `.wasm` output** (`finish_dynamic`) for Layer 8
//!    `reflect.Package.compile` runtime module loading.
//!
//! Imports and defined functions may be declared in any order; `FuncId`s are
//! remapped into standard wasm function index order (`[imports..., defined...]`)
//! when finishing.

use rustc_hash::FxHashMap;
use wasm_encoder::{
    CodeSection, ConstExpr, DataSection, ElementSection, Elements, EntityType, ExportKind,
    ExportSection, Function as WasmFunction, FunctionSection, GlobalType, ImportSection,
    Instruction, MemoryType, Module, NameMap, NameSection, RefType, TableType, TypeSection,
    ValType,
};

use crate::{
    config::{ModuleBases, RuntimeConfig, WorkerAddr},
    error::EmitError,
    ir::{DataSegId, FuncId, Function, Inst, ParamKind, TypeId},
    obj::{ObjectInput, encode_object},
    plan::{PlanCtx, needs_resume_thunk, plan, thunk_body},
    site_table::{SiteEntry, encode_site_table_with_relocs},
    structure::structure,
    util::to_u32,
};

/// A relocation inside a static data segment.
#[derive(Clone, Debug)]
pub enum DataReloc {
    /// Patch a 4-byte little-endian `u32` at `at` with `addr(target) + addend`.
    DataAddr {
        at: u32,
        target: DataSegId,
        addend: u32,
    },
    /// Patch a 4-byte little-endian `u32` at `at` with `addr(symbol) + addend`.
    DataSymAddr {
        at: u32,
        symbol: String,
        addend: u32,
    },
    /// Patch a 4-byte little-endian `u32` at `at` with the indirect table index of `func`.
    FuncTableIndex { at: u32, func: FuncId },
    /// Patch a 4-byte `u32` at `at` with the final site table's address (`0` if empty).
    SiteTableAddr { at: u32 },
    /// Patch a 4-byte `u32` at `at` with the final site count.
    SiteCount { at: u32 },
    /// Patch a 4-byte `u32` at `at` with `data_len` (dynamic mode; `0` in `.o` mode).
    DataLen { at: u32 },
    /// Patch a 4-byte `u32` at `at` with `table_len` (dynamic mode; `0` in `.o` mode).
    TableLen { at: u32 },
}

/// An exported data symbol defined inside a `DataSegment`.
#[derive(Clone, Debug)]
pub struct ExportedDataSym {
    pub name: String,
    pub offset: u32,
    pub size: u32,
    pub no_strip: bool,
}

/// One static data segment owned by the module.
#[derive(Clone, Debug)]
pub(crate) struct DataSegment {
    pub(crate) name: String,
    pub(crate) align: u32,
    pub(crate) bytes: Vec<u8>,
    pub(crate) relocs: Vec<DataReloc>,
    pub(crate) exported_symbols: Vec<ExportedDataSym>,
}

#[derive(Clone, Debug)]
pub(crate) struct ImportedFunc {
    pub(crate) module: String,
    pub(crate) name: String,
    pub(crate) ty: TypeId,
}

#[derive(Clone, Debug)]
pub(crate) struct DefinedFunc {
    pub(crate) name: String,
    pub(crate) ty: TypeId,
    pub(crate) extra_locals: Vec<ValType>,
    pub(crate) body: Vec<Inst>,
}

enum FuncEntry {
    Import(ImportedFunc),
    Defined {
        name: String,
        ty: TypeId,
        abi: crate::ir::FunctionAbi,
        param_kinds: Vec<ParamKind>,
        results: Vec<ValType>,
        body: Option<(Vec<ValType>, Vec<Inst>)>,
    },
}

/// Result of finishing a dynamic `.wasm` module.
#[derive(Clone, Debug)]
pub struct DynamicModuleOutput {
    pub bytes: Vec<u8>,
    pub data_len: u32,
    pub table_len: u32,
    pub site_count: u32,
    pub site_table_seg: DataSegId,
    pub seg_addrs: Vec<u32>,
}

/// Result of finishing a relocatable scion `.wasm` module (base-global mode).
#[derive(Clone, Debug)]
pub struct ScionWasmOutput {
    pub wasm_bytes: Vec<u8>,
    pub table_len: u32,
    pub site_table: Vec<u8>,
}

/// Result of finishing a relocatable `.o` object file.
#[derive(Clone, Debug)]
pub struct ObjectOutput {
    pub bytes: Vec<u8>,
    pub site_count: u32,
    pub defined_functions: usize,
}

/// Builds a WebAssembly module (either relocatable `.o` or dynamic `.wasm`).
/// Function symbol export entry recorded by [`ModuleBuilder`].
#[derive(Debug, Clone)]
pub(crate) struct FuncExport {
    pub(crate) name: String,
    /// When `true`, marks the symbol as a public Wasm export (`WASM_SYM_EXPORTED`
    /// in `.o` mode, export section entry in dynamic mode). When `false`, emits
    /// a linker-only non-stripped symbol (`WASM_SYM_NO_STRIP`) without adding it
    /// to the final Wasm export section.
    pub(crate) public_export: bool,
}

pub struct ModuleBuilder {
    config: RuntimeConfig,
    /// `Some(bases)` for fixed-base dynamic `.wasm` mode; `None` for `.o` or scion mode.
    dynamic_bases: Option<ModuleBases>,
    /// `true` when building a position-independent scion `.wasm` module whose
    /// arena/table/site bases are supplied via imported immutable `i32` globals.
    scion_mode: bool,
    types: Vec<(Vec<ValType>, Vec<ValType>)>,
    type_map: FxHashMap<(Vec<ValType>, Vec<ValType>), TypeId>,
    /// Unified function list (imports & defined funcs may be added in any order).
    funcs: Vec<FuncEntry>,
    /// Parallel metadata vectors updated incrementally so `define_function` is O(1)
    /// instead of scanning every declared function on each definition.
    func_is_import: Vec<bool>,
    func_results: Vec<usize>,
    import_map: FxHashMap<(String, String), FuncId>,
    exported_funcs: FxHashMap<FuncId, FuncExport>,
    /// Exported immutable `i32` globals pointing at data segments (dynamic mode).
    exported_data_globals: Vec<(String, DataSegId)>,
    segments: Vec<DataSegment>,
    sites: Vec<SiteEntry>,
    site_debug_chains: Vec<u32>,
    next_site_id: u32,
    table_slots: FxHashMap<FuncId, u32>,
    table_funcs: Vec<FuncId>,
    deferred_error: Option<EmitError>,
}

impl ModuleBuilder {
    /// Starts a builder for Option A relocatable `.o` output.
    pub fn new_object(config: RuntimeConfig) -> Self {
        Self::new_inner(config, None, false)
    }

    /// Starts a builder for single-pass dynamic `.wasm` output with fixed bases.
    pub fn new_dynamic(config: RuntimeConfig, bases: ModuleBases) -> Self {
        assert!(bases.table_base >= 1, "table_base must be >= 1");
        assert!(bases.site_base >= 1, "site_base must be >= 1");
        Self::new_inner(config, Some(bases), false)
    }

    /// Starts a builder for a relocatable base-global scion `.wasm` module
    /// (zero Wasm `DataSection`; arena/table/site bases imported as immutable
    /// `i32` globals `env.__baml_{ro,data,table,site}_base`).
    pub fn new_scion(config: RuntimeConfig) -> Self {
        Self::new_inner(config, None, true)
    }

    fn new_inner(
        config: RuntimeConfig,
        dynamic_bases: Option<ModuleBases>,
        scion_mode: bool,
    ) -> Self {
        let next_site_id = if scion_mode {
            0
        } else {
            dynamic_bases.map_or(1, |b| b.site_base)
        };
        Self {
            config,
            dynamic_bases,
            scion_mode,
            types: Vec::new(),
            type_map: FxHashMap::default(),
            funcs: Vec::new(),
            func_is_import: Vec::new(),
            func_results: Vec::new(),
            import_map: FxHashMap::default(),
            exported_funcs: FxHashMap::default(),
            exported_data_globals: Vec::new(),
            segments: Vec::new(),
            sites: Vec::new(),
            site_debug_chains: Vec::new(),
            next_site_id,
            table_slots: FxHashMap::default(),
            table_funcs: Vec::new(),
            deferred_error: None,
        }
    }

    pub fn config(&self) -> &RuntimeConfig {
        &self.config
    }

    pub fn is_object_mode(&self) -> bool {
        self.dynamic_bases.is_none() && !self.scion_mode
    }

    /// Reserves a 0-based local slot in this scion module's indirect function
    /// table slice (`env.__baml_table_base + slot`). Idempotent per `func`.
    pub fn reserve_table_slot(&mut self, func: FuncId) -> Result<u32, EmitError> {
        if let Some(&slot) = self.table_slots.get(&func) {
            return Ok(slot);
        }
        let slot = to_u32(self.table_funcs.len());
        self.table_slots.insert(func, slot);
        self.table_funcs.push(func);
        Ok(slot)
    }

    /// Interns a wasm function type and returns its [`TypeId`].
    pub fn func_type(&mut self, params: &[ValType], results: &[ValType]) -> TypeId {
        let key = (params.to_vec(), results.to_vec());
        if let Some(&id) = self.type_map.get(&key) {
            return id;
        }
        let id = TypeId(to_u32(self.types.len()));
        self.types.push(key.clone());
        self.type_map.insert(key, id);
        id
    }

    /// Imports a function (may be called lazily in any order).
    ///
    /// Reusing an existing `(module, name)` with the exact same signature
    /// returns its existing [`FuncId`]. Calling again with a different
    /// parameter or result signature records a signature-conflict error that
    /// `finish_object` / `finish_dynamic` will return.
    pub fn import_function(
        &mut self,
        module: &str,
        name: &str,
        params: &[ValType],
        results: &[ValType],
    ) -> FuncId {
        let key = (module.to_string(), name.to_string());
        if let Some(&id) = self.import_map.get(&key) {
            if let Some(FuncEntry::Import(existing)) = self.funcs.get(id.index() as usize) {
                let (existing_params, existing_results) = &self.types[existing.ty.index() as usize];
                if existing_params.as_slice() != params || existing_results.as_slice() != results {
                    let msg = format!(
                        "import `{module}.{name}` signature conflict: previously declared ({existing_params:?}) -> {existing_results:?}, requested ({params:?}) -> {results:?}"
                    );
                    self.deferred_error.get_or_insert(EmitError::Module(msg));
                }
            }
            return id;
        }
        let ty = self.func_type(params, results);
        let id = FuncId(to_u32(self.funcs.len()));
        self.funcs.push(FuncEntry::Import(ImportedFunc {
            module: module.to_string(),
            name: name.to_string(),
            ty,
        }));
        self.func_is_import.push(true);
        self.func_results.push(results.len());
        self.import_map.insert(key, id);
        id
    }

    /// Forward-declares a defined function with raw wasm parameter & result types.
    pub fn declare_function(
        &mut self,
        name: &str,
        params: &[ValType],
        results: &[ValType],
    ) -> FuncId {
        let ty = self.func_type(params, results);
        let id = FuncId(to_u32(self.funcs.len()));
        let param_kinds = params.iter().copied().map(ParamKind::Scalar).collect();
        self.funcs.push(FuncEntry::Defined {
            name: name.to_string(),
            ty,
            abi: crate::ir::FunctionAbi::Raw,
            param_kinds,
            results: results.to_vec(),
            body: None,
        });
        self.func_is_import.push(false);
        self.func_results.push(results.len());
        id
    }

    /// Alias for [`Self::declare_raw_function`] (raw ABI).
    pub fn declare_raw_function(
        &mut self,
        name: &str,
        params: &[ValType],
        results: &[ValType],
    ) -> FuncId {
        self.declare_function(name, params, results)
    }

    /// Forward-declares a BAML ABI function (prepends `fp: i32` before `params`).
    pub fn declare_baml_function(
        &mut self,
        name: &str,
        params: &[ParamKind],
        results: &[ValType],
    ) -> FuncId {
        let mut wasm_params = vec![ValType::I32];
        for &p in params {
            p.push_wasm_types(&mut wasm_params);
        }
        let ty = self.func_type(&wasm_params, results);
        let id = FuncId(to_u32(self.funcs.len()));
        self.funcs.push(FuncEntry::Defined {
            name: name.to_string(),
            ty,
            abi: crate::ir::FunctionAbi::Baml,
            param_kinds: params.to_vec(),
            results: results.to_vec(),
            body: None,
        });
        self.func_is_import.push(false);
        self.func_results.push(results.len());
        id
    }

    /// Creates a [`Function`] IR builder matching a previously declared [`FuncId`].
    pub fn new_function(&self, id: FuncId) -> Function {
        match &self.funcs[id.index() as usize] {
            FuncEntry::Defined {
                name,
                abi,
                param_kinds,
                results,
                ..
            } => Function::new(name, *abi, param_kinds, results),
            FuncEntry::Import(_) => panic!("cannot build body for imported FuncId({id:?})"),
        }
    }

    /// Exports a defined function publicly under `export_name` (`WASM_SYM_EXPORTED`
    /// in `.o` mode and an entry in the Wasm export section in dynamic mode).
    pub fn export_function(&mut self, func: FuncId, export_name: &str) {
        self.exported_funcs.insert(
            func,
            FuncExport {
                name: export_name.to_string(),
                public_export: true,
            },
        );
    }

    /// Exposes a defined function as a linker-visible, non-stripped symbol
    /// (`WASM_SYM_NO_STRIP` without `WASM_SYM_EXPORTED`) so `wasm-ld` can resolve
    /// references from companion runtime archives without adding it to the public
    /// Wasm export section.
    pub fn export_linker_symbol(&mut self, func: FuncId, symbol_name: &str) {
        self.exported_funcs.insert(
            func,
            FuncExport {
                name: symbol_name.to_string(),
                public_export: false,
            },
        );
    }

    /// Exports an immutable `i32` global holding the address of `seg` (used in
    /// dynamic `.wasm` mode for `BAML_PROGRAM`; in `.o` mode, use `ExportedDataSym`).
    pub fn export_data_global(&mut self, name: &str, seg: DataSegId) {
        self.exported_data_globals.push((name.to_string(), seg));
    }

    /// Returns the dynamic `ModuleBases` if in dynamic mode, or default bases (`0, 1, 1`) in `.o` mode.
    pub fn bases(&self) -> ModuleBases {
        self.dynamic_bases.unwrap_or_default()
    }

    /// Adds a static data segment and returns its [`DataSegId`].
    pub fn add_data_segment(
        &mut self,
        name: impl Into<String>,
        align: u32,
        bytes: Vec<u8>,
        relocs: Vec<DataReloc>,
        exported_symbols: Vec<ExportedDataSym>,
    ) -> DataSegId {
        let id = DataSegId(to_u32(self.segments.len()));
        self.segments.push(DataSegment {
            name: name.into(),
            align: align.max(1),
            bytes,
            relocs,
            exported_symbols,
        });
        id
    }

    /// Appends relocations or replaces bytes on an existing data segment.
    pub fn patch_data_segment(
        &mut self,
        seg: DataSegId,
        bytes: Option<Vec<u8>>,
        relocs: Vec<DataReloc>,
        exported_symbols: Vec<ExportedDataSym>,
    ) {
        let s = &mut self.segments[seg.index() as usize];
        if let Some(b) = bytes {
            s.bytes = b;
        }
        s.relocs.extend(relocs);
        s.exported_symbols.extend(exported_symbols);
    }

    /// Reserves a dynamic table slot for `func` (used only in dynamic mode).
    fn dynamic_table_index(&mut self, func: FuncId) -> Result<u32, EmitError> {
        if let Some(&idx) = self.table_slots.get(&func) {
            return Ok(idx);
        }
        let base = self.dynamic_bases.map_or(1, |b| b.table_base);
        let idx = base
            .checked_add(to_u32(self.table_funcs.len()))
            .filter(|i| i.checked_add(1).is_some())
            .ok_or_else(|| EmitError::Module("dynamic function table index overflow".into()))?;
        self.table_slots.insert(func, idx);
        self.table_funcs.push(func);
        Ok(idx)
    }

    /// Plans, compacts, GC-verifies, and structures `func` into its pre-declared `FuncId`,
    /// generating its resume thunk if needed.
    pub fn define_function(&mut self, id: FuncId, func: &Function) -> Result<(), EmitError> {
        let (declared_ty, declared_abi, declared_name, declared_param_kinds) =
            match self.funcs.get(id.index() as usize) {
                Some(FuncEntry::Defined {
                    ty,
                    abi,
                    name,
                    param_kinds,
                    body,
                    ..
                }) => {
                    if body.is_some() {
                        return Err(EmitError::Module(format!(
                            "function `{name}` is already defined"
                        )));
                    }
                    (*ty, *abi, name.clone(), param_kinds.clone())
                }
                _ => return Err(EmitError::Module("cannot define an imported FuncId".into())),
            };
        let (declared_params, declared_results) = &self.types[declared_ty.index() as usize];
        let actual_params = func.wasm_params();
        if declared_abi != func.abi()
            || declared_param_kinds.as_slice() != func.param_kinds()
            || declared_params.as_slice() != actual_params.as_slice()
            || declared_results.as_slice() != func.results()
        {
            return Err(EmitError::Module(format!(
                "function `{declared_name}` signature mismatch: declared abi={declared_abi:?} {declared_param_kinds:?} ({declared_params:?}) -> {declared_results:?}, got abi={:?} {:?} ({actual_params:?}) -> {:?}",
                func.abi(),
                func.param_kinds(),
                func.results(),
            )));
        }

        // Snapshot builder state so a failed plan/structure attempt leaves no
        // dangling resume thunk declaration or reserved dynamic table slot.
        let saved_funcs_len = self.funcs.len();
        let saved_table_len = self.table_funcs.len();

        // Reserve a resume thunk if this function has any suspendable safepoint.
        let (thunk_func, thunk_table_index) = if needs_resume_thunk(func) {
            let thunk_name = format!("{}__resume", func.name());
            let tf = self.declare_function(&thunk_name, &[ValType::I32], &[]);
            let tbl_idx = if self.dynamic_bases.is_some() {
                match self.dynamic_table_index(tf) {
                    Ok(idx) => idx,
                    Err(e) => {
                        self.funcs.truncate(saved_funcs_len);
                        self.func_is_import.truncate(saved_funcs_len);
                        self.func_results.truncate(saved_funcs_len);
                        return Err(e);
                    }
                }
            } else {
                0
            };
            (Some(tf), tbl_idx)
        } else {
            (None, 0)
        };

        let rollback_thunk = |this: &mut Self| {
            this.funcs.truncate(saved_funcs_len);
            this.func_is_import.truncate(saved_funcs_len);
            this.func_results.truncate(saved_funcs_len);
            if let Some(tf) = thunk_func {
                this.table_slots.remove(&tf);
                this.table_funcs.truncate(saved_table_len);
            }
        };

        let ctx = PlanCtx {
            config: &self.config,
            func_is_import: &self.func_is_import,
            func_results: &self.func_results,
            first_site_id: self.next_site_id,
            thunk_table_index,
            thunk_func,
        };
        let mut pf = match plan(func, &ctx) {
            Ok(pf) => pf,
            Err(e) => {
                rollback_thunk(self);
                return Err(e);
            }
        };
        let Some(new_next_site_id) = u32::try_from(pf.sites.len())
            .ok()
            .and_then(|n| self.next_site_id.checked_add(n))
        else {
            rollback_thunk(self);
            return Err(EmitError::Module("site table ID overflow".into()));
        };
        let body = match structure(&mut pf) {
            Ok(body) => body,
            Err(e) => {
                rollback_thunk(self);
                return Err(e);
            }
        };
        let extra_locals = pf.local_types[pf.num_params as usize..].to_vec();

        self.next_site_id = new_next_site_id;
        self.sites.extend(pf.sites);
        self.site_debug_chains.extend(pf.site_debug_chains);

        if let FuncEntry::Defined { body: slot, .. } = &mut self.funcs[id.index() as usize] {
            *slot = Some((extra_locals, body));
        }

        if let Some(tf) = thunk_func {
            let (t_locals, t_body) = thunk_body(
                id,
                &func.wasm_params(),
                func.results(),
                func.result_box,
                &self.config,
            );
            if let FuncEntry::Defined { body: slot, .. } = &mut self.funcs[tf.index() as usize] {
                *slot = Some((t_locals, t_body));
            }
        }

        Ok(())
    }

    /// Returns the accumulated per-site debug frame-chain indices parallel to `sites`.
    pub(crate) fn site_debug_chains(&self) -> &[u32] {
        &self.site_debug_chains
    }

    /// Encodes the accumulated site table into a new data segment and returns its [`DataSegId`].
    pub fn emit_site_table_segment(&mut self) -> (DataSegId, u32) {
        let (bytes, relocs) = encode_site_table_with_relocs(&self.sites);
        let data_relocs: Vec<DataReloc> = if self.dynamic_bases.is_none() {
            relocs
                .into_iter()
                .map(|(at, func)| DataReloc::FuncTableIndex { at, func })
                .collect()
        } else {
            Vec::new()
        };
        let seg = self.add_data_segment(
            ".rodata.__baml_site_table",
            4,
            bytes,
            data_relocs,
            Vec::new(),
        );
        (seg, to_u32(self.sites.len()))
    }

    pub fn site_count(&self) -> u32 {
        to_u32(self.sites.len())
    }

    pub fn defined_function_count(&self) -> usize {
        self.funcs
            .iter()
            .filter(|f| matches!(f, FuncEntry::Defined { .. }))
            .count()
    }

    /// Reorders `funcs` into `[imports..., defined...]` and rewrites all `FuncId`
    /// references in bodies, exports, table slots, and data relocations.
    #[allow(clippy::type_complexity)]
    fn finalize_func_order(
        funcs: Vec<FuncEntry>,
        exported_funcs: FxHashMap<FuncId, FuncExport>,
        segments: &mut [DataSegment],
        sites: &mut [SiteEntry],
        table_slots: FxHashMap<FuncId, u32>,
        table_funcs: Vec<FuncId>,
    ) -> Result<
        (
            Vec<ImportedFunc>,
            Vec<DefinedFunc>,
            FxHashMap<FuncId, FuncExport>,
            FxHashMap<FuncId, u32>,
            Vec<FuncId>,
        ),
        EmitError,
    > {
        let mut imports = Vec::new();
        let mut defined_raw = Vec::new();
        let mut old_to_new = vec![FuncId(0); funcs.len()];

        for (old_i, entry) in funcs.into_iter().enumerate() {
            match entry {
                FuncEntry::Import(imp) => {
                    old_to_new[old_i] = FuncId(to_u32(imports.len()));
                    imports.push(imp);
                }
                FuncEntry::Defined { name, ty, body, .. } => {
                    let (extra_locals, body) = body.ok_or_else(|| {
                        EmitError::Module(format!("declared function `{name}` was never defined"))
                    })?;
                    defined_raw.push((
                        old_i,
                        DefinedFunc {
                            name,
                            ty,
                            extra_locals,
                            body,
                        },
                    ));
                }
            }
        }
        let num_imports = to_u32(imports.len());
        let mut defined = Vec::with_capacity(defined_raw.len());
        for (def_i, (old_i, df)) in defined_raw.into_iter().enumerate() {
            old_to_new[old_i] = FuncId(num_imports + to_u32(def_i));
            defined.push(df);
        }

        // Rewrite FuncIds in all defined function bodies.
        for df in &mut defined {
            for inst in &mut df.body {
                match inst {
                    Inst::Call(f) | Inst::ReturnCall(f) | Inst::FuncTableIndex(f) => {
                        *f = old_to_new[f.index() as usize];
                    }
                    _ => {}
                }
            }
        }
        // Rewrite FuncIds in data segment relocations and site thunk references.
        for seg in segments {
            for r in &mut seg.relocs {
                if let DataReloc::FuncTableIndex { func, .. } = r {
                    *func = old_to_new[func.index() as usize];
                }
            }
        }
        for site in sites {
            if let Some(tf) = &mut site.thunk_func {
                *tf = old_to_new[tf.index() as usize];
            }
        }
        let new_exports = exported_funcs
            .into_iter()
            .map(|(f, name)| (old_to_new[f.index() as usize], name))
            .collect();
        let new_table_slots = table_slots
            .into_iter()
            .map(|(f, slot)| (old_to_new[f.index() as usize], slot))
            .collect();
        let new_table_funcs = table_funcs
            .into_iter()
            .map(|f| old_to_new[f.index() as usize])
            .collect();

        Ok((
            imports,
            defined,
            new_exports,
            new_table_slots,
            new_table_funcs,
        ))
    }

    /// Validates that every relocation's 4-byte field and every exported symbol
    /// offset lies within its owning segment's final byte length.
    fn validate_segments(&self) -> Result<(), EmitError> {
        for seg in &self.segments {
            let len = seg.bytes.len();
            for r in &seg.relocs {
                let at = match r {
                    DataReloc::DataAddr { at, .. }
                    | DataReloc::DataSymAddr { at, .. }
                    | DataReloc::FuncTableIndex { at, .. }
                    | DataReloc::SiteTableAddr { at }
                    | DataReloc::SiteCount { at }
                    | DataReloc::DataLen { at }
                    | DataReloc::TableLen { at } => *at as usize,
                };
                if at.checked_add(4).is_none_or(|end| end > len) {
                    return Err(EmitError::Module(format!(
                        "relocation at offset {at}..{} exceeds data segment `{}` length {len}",
                        at.saturating_add(4),
                        seg.name,
                    )));
                }
            }
            for sym in &seg.exported_symbols {
                let end = (sym.offset as usize).checked_add(sym.size as usize);
                if end.is_none_or(|e| e > len) {
                    return Err(EmitError::Module(format!(
                        "exported symbol `{}` range {}..{} exceeds data segment `{}` length {len}",
                        sym.name,
                        sym.offset,
                        sym.offset.saturating_add(sym.size),
                        seg.name,
                    )));
                }
            }
        }
        Ok(())
    }

    /// Finishes as a standard WebAssembly relocatable object file (`.o`) for `wasm-ld`.
    pub fn finish_object(mut self) -> Result<ObjectOutput, EmitError> {
        if let Some(err) = self.deferred_error.take() {
            return Err(err);
        }
        if self.dynamic_bases.is_some() {
            return Err(EmitError::Module(
                "cannot finish a dynamic-mode builder as a relocatable object".into(),
            ));
        }
        self.validate_segments()?;
        let (site_table_seg, site_count) = self.emit_site_table_segment();
        // Resolve meta relocations (`SiteTableAddr`, `SiteCount`, `DataLen`, `TableLen`) in `.o` mode.
        for seg in &mut self.segments {
            let mut kept = Vec::with_capacity(seg.relocs.len());
            for r in std::mem::take(&mut seg.relocs) {
                match r {
                    DataReloc::SiteTableAddr { at } => {
                        if site_count == 0 {
                            let a = at as usize;
                            seg.bytes[a..a + 4].copy_from_slice(&0u32.to_le_bytes());
                        } else {
                            kept.push(DataReloc::DataAddr {
                                at,
                                target: site_table_seg,
                                addend: 0,
                            });
                        }
                    }
                    DataReloc::SiteCount { at } => {
                        let a = at as usize;
                        seg.bytes[a..a + 4].copy_from_slice(&site_count.to_le_bytes());
                    }
                    DataReloc::DataLen { at } | DataReloc::TableLen { at } => {
                        // Explicitly zeroed in `.o` mode (wasm-ld manages linear memory & table).
                        let a = at as usize;
                        seg.bytes[a..a + 4].copy_from_slice(&0u32.to_le_bytes());
                    }
                    other => kept.push(other),
                }
            }
            seg.relocs = kept;
        }
        let (imports, defined, exported_funcs, _, _) = Self::finalize_func_order(
            self.funcs,
            self.exported_funcs,
            &mut self.segments,
            &mut self.sites,
            self.table_slots,
            self.table_funcs,
        )?;
        let defined_functions = defined.len();
        let bytes = encode_object(&ObjectInput {
            config: &self.config,
            types: &self.types,
            imports: &imports,
            defined: &defined,
            exported_funcs: &exported_funcs,
            segments: &self.segments,
        })?;
        Ok(ObjectOutput {
            bytes,
            site_count,
            defined_functions,
        })
    }

    /// Finishes as a standalone single-pass dynamic `.wasm` module.
    #[allow(clippy::too_many_lines)]
    pub fn finish_dynamic(mut self) -> Result<DynamicModuleOutput, EmitError> {
        if let Some(err) = self.deferred_error.take() {
            return Err(err);
        }
        let bases = self
            .dynamic_bases
            .ok_or_else(|| EmitError::Module("builder was not created in dynamic mode".into()))?;
        self.validate_segments()?;
        let (site_table_seg, site_count) = self.emit_site_table_segment();

        let (imports, defined, exported_funcs, mut func_to_slot, mut table_funcs) =
            Self::finalize_func_order(
                self.funcs,
                self.exported_funcs,
                &mut self.segments,
                &mut self.sites,
                self.table_slots,
                self.table_funcs,
            )?;

        // 1. Lay out all data segments sequentially from `bases.data_base`.
        //    When `bases.data_base == 0`, reserve 8 bytes of leading padding so
        //    no static segment (especially static metadata) ever lands at null
        //    address `0` (which the runtime treats as absent/uninitialized).
        let mut cursor = if bases.data_base == 0 {
            8
        } else {
            bases.data_base
        };
        let mut seg_addrs = Vec::with_capacity(self.segments.len());
        let mut sym_addrs: FxHashMap<String, u32> = FxHashMap::default();
        for seg in &self.segments {
            let align = seg.align.max(1);
            if !align.is_power_of_two() {
                return Err(EmitError::Module(format!(
                    "data segment `{}` alignment {align} is not a power of two",
                    seg.name
                )));
            }
            cursor = cursor
                .checked_next_multiple_of(align)
                .ok_or_else(|| EmitError::Module("data segment alignment exceeds 4 GiB".into()))?;
            let addr = cursor;
            seg_addrs.push(addr);
            for sym in &seg.exported_symbols {
                let sym_addr = addr.checked_add(sym.offset).ok_or_else(|| {
                    EmitError::Module(format!(
                        "exported data symbol `{}` address overflow ({addr} + {})",
                        sym.name, sym.offset
                    ))
                })?;
                sym_addrs.insert(sym.name.clone(), sym_addr);
            }
            cursor = cursor
                .checked_add(to_u32(seg.bytes.len()))
                .ok_or_else(|| EmitError::Module("data segments exceed 4 GiB".into()))?;
        }
        let data_len = cursor - bases.data_base;

        // 2. Collect all functions referenced by `FuncTableIndex` in code or data.
        let mut ensure_table_slot = |fid: FuncId| -> Result<u32, EmitError> {
            if let Some(&idx) = func_to_slot.get(&fid) {
                return Ok(idx);
            }
            let idx = bases
                .table_base
                .checked_add(to_u32(table_funcs.len()))
                .filter(|i| i.checked_add(1).is_some())
                .ok_or_else(|| EmitError::Module("dynamic function table index overflow".into()))?;
            func_to_slot.insert(fid, idx);
            table_funcs.push(fid);
            Ok(idx)
        };

        for df in &defined {
            for inst in &df.body {
                if let Inst::FuncTableIndex(fid) = inst {
                    ensure_table_slot(*fid)?;
                }
            }
        }
        for seg in &self.segments {
            for r in &seg.relocs {
                if let DataReloc::FuncTableIndex { func, .. } = r {
                    ensure_table_slot(*func)?;
                }
            }
        }

        // 3. Patch all data segment relocations in-place.
        let table_len = to_u32(table_funcs.len());
        if table_len > 0 && bases.table_base.checked_add(table_len).is_none() {
            return Err(EmitError::Module(
                "dynamic function table range overflows u32".into(),
            ));
        }
        for seg in &mut self.segments {
            for r in &seg.relocs {
                let (at, val) = match r {
                    DataReloc::DataAddr { at, target, addend } => {
                        let base = seg_addrs[target.index() as usize];
                        let resolved = base.checked_add(*addend).ok_or_else(|| {
                            EmitError::Module(format!(
                                "dynamic data relocation overflow ({base} + {addend}) in segment `{}`",
                                seg.name
                            ))
                        })?;
                        (*at as usize, resolved)
                    }
                    DataReloc::DataSymAddr { at, symbol, addend } => {
                        let base = *sym_addrs.get(symbol).ok_or_else(|| {
                            EmitError::Module(format!(
                                "unresolved data symbol `{symbol}` in dynamic module"
                            ))
                        })?;
                        let resolved = base.checked_add(*addend).ok_or_else(|| {
                            EmitError::Module(format!(
                                "dynamic data symbol `{symbol}` relocation overflow ({base} + {addend})"
                            ))
                        })?;
                        (*at as usize, resolved)
                    }
                    DataReloc::FuncTableIndex { at, func } => (*at as usize, func_to_slot[func]),
                    DataReloc::SiteTableAddr { at } => {
                        let addr = if site_count == 0 {
                            0
                        } else {
                            seg_addrs[site_table_seg.index() as usize]
                        };
                        (*at as usize, addr)
                    }
                    DataReloc::SiteCount { at } => (*at as usize, site_count),
                    DataReloc::DataLen { at } => (*at as usize, data_len),
                    DataReloc::TableLen { at } => (*at as usize, table_len),
                };
                seg.bytes[at..at + 4].copy_from_slice(&val.to_le_bytes());
            }
        }

        // 4. Emit standard wasm sections.
        let mut module = Module::new();

        let mut type_sec = TypeSection::new();
        for (params, results) in &self.types {
            type_sec
                .ty()
                .function(params.iter().copied(), results.iter().copied());
        }
        module.section(&type_sec);

        let mut import_sec = ImportSection::new();
        import_sec.import(
            &self.config.memory_import.module,
            &self.config.memory_import.name,
            EntityType::Memory(MemoryType {
                minimum: 0,
                maximum: None,
                memory64: false,
                shared: false,
                page_size_log2: None,
            }),
        );
        import_sec.import(
            &self.config.table_import.module,
            &self.config.table_import.name,
            EntityType::Table(TableType {
                element_type: RefType::FUNCREF,
                minimum: 0,
                maximum: None,
                table64: false,
                shared: false,
            }),
        );
        let worker_global_idx = match &self.config.worker {
            WorkerAddr::ImportedGlobal(imp) => {
                import_sec.import(
                    &imp.module,
                    &imp.name,
                    EntityType::Global(GlobalType {
                        val_type: ValType::I32,
                        mutable: false,
                        shared: false,
                    }),
                );
                Some(0u32)
            }
            WorkerAddr::Constant(_) => None,
            WorkerAddr::DataSymbol(_) => {
                return Err(EmitError::Module(
                    "dynamic mode requires WorkerAddr::ImportedGlobal or Constant".into(),
                ));
            }
        };
        for imp in &imports {
            import_sec.import(&imp.module, &imp.name, EntityType::Function(imp.ty.index()));
        }
        module.section(&import_sec);

        let mut func_sec = FunctionSection::new();
        for df in &defined {
            func_sec.function(df.ty.index());
        }
        module.section(&func_sec);

        // Defined immutable `i32` globals for `exported_data_globals` (e.g. `BAML_PROGRAM`).
        let first_defined_global = u32::from(worker_global_idx.is_some());
        if !self.exported_data_globals.is_empty() {
            let mut global_sec = wasm_encoder::GlobalSection::new();
            for (_, seg) in &self.exported_data_globals {
                let addr = seg_addrs[seg.index() as usize];
                global_sec.global(
                    GlobalType {
                        val_type: ValType::I32,
                        mutable: false,
                        shared: false,
                    },
                    &ConstExpr::i32_const(addr.cast_signed()),
                );
            }
            module.section(&global_sec);
        }

        if exported_funcs.values().any(|e| e.public_export)
            || !self.exported_data_globals.is_empty()
        {
            let mut exports: Vec<(ExportKind, u32, &str)> = exported_funcs
                .iter()
                .filter(|(_, exp)| exp.public_export)
                .map(|(fid, exp)| (ExportKind::Func, fid.index(), exp.name.as_str()))
                .collect();
            for (i, (name, _)) in self.exported_data_globals.iter().enumerate() {
                exports.push((
                    ExportKind::Global,
                    first_defined_global + to_u32(i),
                    name.as_str(),
                ));
            }
            exports.sort_by_key(|(_, _, name)| *name);
            let mut export_sec = ExportSection::new();
            for (kind, idx, name) in exports {
                export_sec.export(name, kind, idx);
            }
            module.section(&export_sec);
        }

        if !table_funcs.is_empty() {
            let mut elem_sec = ElementSection::new();
            let indices: Vec<u32> = table_funcs.iter().map(|f| f.index()).collect();
            elem_sec.active(
                Some(0),
                &ConstExpr::i32_const(bases.table_base.cast_signed()),
                Elements::Functions(indices.into()),
            );
            module.section(&elem_sec);
        }

        let mut code_sec = CodeSection::new();
        for df in &defined {
            let mut wf = WasmFunction::new_with_locals_types(df.extra_locals.iter().copied());
            for inst in &df.body {
                match inst {
                    Inst::Wasm(w) => {
                        wf.instruction(w);
                    }
                    Inst::Call(fid) => {
                        wf.instruction(&Instruction::Call(fid.index()));
                    }
                    Inst::ReturnCall(fid) => {
                        wf.instruction(&Instruction::ReturnCall(fid.index()));
                    }
                    Inst::CallIndirect(ty) => {
                        wf.instruction(&Instruction::CallIndirect {
                            type_index: ty.index(),
                            table_index: 0,
                        });
                    }
                    Inst::ReturnCallIndirect(ty) => {
                        wf.instruction(&Instruction::ReturnCallIndirect {
                            type_index: ty.index(),
                            table_index: 0,
                        });
                    }
                    Inst::FuncTableIndex(fid) => {
                        wf.instruction(&Instruction::I32Const(func_to_slot[fid].cast_signed()));
                    }
                    Inst::WorkerAddr => match &self.config.worker {
                        WorkerAddr::ImportedGlobal(_) => {
                            wf.instruction(&Instruction::GlobalGet(
                                worker_global_idx.expect("worker global imported"),
                            ));
                        }
                        WorkerAddr::Constant(addr) => {
                            wf.instruction(&Instruction::I32Const(addr.cast_signed()));
                        }
                        WorkerAddr::DataSymbol(_) => unreachable!(),
                    },
                    Inst::DataAddr { segment, offset } => {
                        let base = seg_addrs[segment.index() as usize];
                        let addr = base.checked_add(*offset).ok_or_else(|| {
                            EmitError::Module(format!(
                                "dynamic code DataAddr overflow ({base} + {offset})"
                            ))
                        })?;
                        wf.instruction(&Instruction::I32Const(addr.cast_signed()));
                    }
                    Inst::DataSymAddr { symbol, offset } => {
                        let base = *sym_addrs.get(symbol).ok_or_else(|| {
                            EmitError::Module(format!("unresolved data symbol `{symbol}`"))
                        })?;
                        let addr = base.checked_add(*offset).ok_or_else(|| {
                            EmitError::Module(format!(
                                "dynamic code DataSymAddr `{symbol}` overflow ({base} + {offset})"
                            ))
                        })?;
                        wf.instruction(&Instruction::I32Const(addr.cast_signed()));
                    }
                    Inst::SiteId(id) => {
                        wf.instruction(&Instruction::I32Const(id.cast_signed()));
                    }
                    Inst::ArenaRoAddr { .. } | Inst::ArenaDataAddr { .. } => {
                        return Err(EmitError::Module(
                            "ArenaRoAddr/ArenaDataAddr are scion-mode only".into(),
                        ));
                    }
                    Inst::FrameAddr(_) => unreachable!("FrameAddr lowered during planning"),
                    Inst::KeepAlive(..) => unreachable!("KeepAlive lowered during planning"),
                }
            }
            wf.instruction(&Instruction::End);
            code_sec.function(&wf);
        }
        module.section(&code_sec);

        if !self.segments.is_empty() {
            let mut data_sec = DataSection::new();
            for (seg, &addr) in self.segments.iter().zip(&seg_addrs) {
                if !seg.bytes.is_empty() {
                    data_sec.active(
                        0,
                        &ConstExpr::i32_const(addr.cast_signed()),
                        seg.bytes.iter().copied(),
                    );
                }
            }
            module.section(&data_sec);
        }

        if self.config.emit_names {
            let mut names = NameSection::new();
            let mut func_names = NameMap::new();
            for (i, imp) in imports.iter().enumerate() {
                func_names.append(to_u32(i), &imp.name);
            }
            let num_imports = to_u32(imports.len());
            for (i, df) in defined.iter().enumerate() {
                func_names.append(num_imports + to_u32(i), &df.name);
            }
            names.functions(&func_names);
            module.section(&names);
        }

        let bytes = module.finish();
        validate_module(&bytes)?;

        Ok(DynamicModuleOutput {
            bytes,
            data_len,
            table_len,
            site_count,
            site_table_seg,
            seg_addrs,
        })
    }

    /// Finishes as a relocatable base-global scion `.wasm` module:
    /// - Zero Wasm `DataSection` (all data lives in `Scion.image` / `PackageArena`).
    /// - Imports 4 immutable `i32` globals (`env.__baml_{ro,data,table,site}_base`).
    /// - Active element segment at `ConstExpr::global_get(table_base_global)`.
    /// - Site table stores `local_slot + 1` for each suspendable resume thunk
    ///   (`0` = non-suspendable), patched by `WasmScionHost::reserve_code`.
    #[allow(clippy::too_many_lines)]
    pub fn finish_scion(
        mut self,
        layout: &bex2_abi::ImageLayout,
    ) -> Result<ScionWasmOutput, EmitError> {
        if let Some(err) = self.deferred_error.take() {
            return Err(err);
        }
        if !self.scion_mode {
            return Err(EmitError::Module(
                "builder was not created in scion mode".into(),
            ));
        }

        let (imports, defined, _exported_funcs, mut func_to_slot, mut table_funcs) =
            Self::finalize_func_order(
                self.funcs,
                self.exported_funcs,
                &mut self.segments,
                &mut self.sites,
                self.table_slots,
                self.table_funcs,
            )?;

        // Ensure every FuncTableIndex in code and every resume thunk in sites has a local slot.
        let mut ensure_slot = |fid: FuncId| -> u32 {
            if let Some(&slot) = func_to_slot.get(&fid) {
                return slot;
            }
            let slot = to_u32(table_funcs.len());
            func_to_slot.insert(fid, slot);
            table_funcs.push(fid);
            slot
        };
        for df in &defined {
            for inst in &df.body {
                if let Inst::FuncTableIndex(fid) = inst {
                    ensure_slot(*fid);
                }
            }
        }
        for site in &self.sites {
            if let Some(tf) = site.thunk_func {
                ensure_slot(tf);
            }
        }
        let table_len = to_u32(table_funcs.len());

        // Encode site table with `local_slot + 1` in each resume-thunk word (0 = none).
        let site_table = if self.sites.is_empty() {
            Vec::new()
        } else {
            let (mut bytes, relocs) = encode_site_table_with_relocs(&self.sites);
            for (at, tf) in relocs {
                let encoded_slot = func_to_slot[&tf]
                    .checked_add(1)
                    .ok_or_else(|| EmitError::Module("scion table slot overflow".into()))?;
                let a = at as usize;
                bytes[a..a + 4].copy_from_slice(&encoded_slot.to_le_bytes());
            }
            bytes
        };

        let mut module = Module::new();

        let mut type_sec = TypeSection::new();
        for (params, results) in &self.types {
            type_sec
                .ty()
                .function(params.iter().copied(), results.iter().copied());
        }
        module.section(&type_sec);

        let mut import_sec = ImportSection::new();
        import_sec.import(
            &self.config.memory_import.module,
            &self.config.memory_import.name,
            EntityType::Memory(MemoryType {
                minimum: 0,
                maximum: None,
                memory64: false,
                shared: false,
                page_size_log2: None,
            }),
        );
        import_sec.import(
            &self.config.table_import.module,
            &self.config.table_import.name,
            EntityType::Table(TableType {
                element_type: RefType::FUNCREF,
                minimum: 0,
                maximum: None,
                table64: false,
                shared: false,
            }),
        );
        let mut next_global = 0u32;
        let immutable_i32 = EntityType::Global(GlobalType {
            val_type: ValType::I32,
            mutable: false,
            shared: false,
        });
        let worker_global_idx = match &self.config.worker {
            WorkerAddr::ImportedGlobal(imp) => {
                import_sec.import(&imp.module, &imp.name, immutable_i32);
                let g = next_global;
                next_global += 1;
                Some(g)
            }
            WorkerAddr::Constant(_) => None,
            WorkerAddr::DataSymbol(_) => {
                return Err(EmitError::Module(
                    "scion mode requires WorkerAddr::ImportedGlobal or Constant".into(),
                ));
            }
        };
        let ro_base_global = next_global;
        import_sec.import("env", "__baml_ro_base", immutable_i32);
        next_global += 1;
        let data_base_global = next_global;
        import_sec.import("env", "__baml_data_base", immutable_i32);
        next_global += 1;
        let table_base_global = next_global;
        import_sec.import("env", "__baml_table_base", immutable_i32);
        next_global += 1;
        let site_base_global = next_global;
        import_sec.import("env", "__baml_site_base", immutable_i32);

        for imp in &imports {
            import_sec.import(&imp.module, &imp.name, EntityType::Function(imp.ty.index()));
        }
        module.section(&import_sec);

        let mut func_sec = FunctionSection::new();
        for df in &defined {
            func_sec.function(df.ty.index());
        }
        module.section(&func_sec);

        if !table_funcs.is_empty() {
            let mut elem_sec = ElementSection::new();
            let indices: Vec<u32> = table_funcs.iter().map(|f| f.index()).collect();
            elem_sec.active(
                Some(0),
                &ConstExpr::global_get(table_base_global),
                Elements::Functions(indices.into()),
            );
            module.section(&elem_sec);
        }

        let emit_base_plus = |wf: &mut WasmFunction, base_global: u32, offset: u32| {
            wf.instruction(&Instruction::GlobalGet(base_global));
            if offset != 0 {
                wf.instruction(&Instruction::I32Const(offset.cast_signed()));
                wf.instruction(&Instruction::I32Add);
            }
        };

        let mut code_sec = CodeSection::new();
        for df in &defined {
            let mut wf = WasmFunction::new_with_locals_types(df.extra_locals.iter().copied());
            for inst in &df.body {
                match inst {
                    Inst::Wasm(w) => {
                        wf.instruction(w);
                    }
                    Inst::Call(fid) => {
                        wf.instruction(&Instruction::Call(fid.index()));
                    }
                    Inst::ReturnCall(fid) => {
                        wf.instruction(&Instruction::ReturnCall(fid.index()));
                    }
                    Inst::CallIndirect(ty) => {
                        wf.instruction(&Instruction::CallIndirect {
                            type_index: ty.index(),
                            table_index: 0,
                        });
                    }
                    Inst::ReturnCallIndirect(ty) => {
                        wf.instruction(&Instruction::ReturnCallIndirect {
                            type_index: ty.index(),
                            table_index: 0,
                        });
                    }
                    Inst::FuncTableIndex(fid) => {
                        emit_base_plus(&mut wf, table_base_global, func_to_slot[fid]);
                    }
                    Inst::WorkerAddr => match &self.config.worker {
                        WorkerAddr::ImportedGlobal(_) => {
                            wf.instruction(&Instruction::GlobalGet(
                                worker_global_idx.expect("worker global imported"),
                            ));
                        }
                        WorkerAddr::Constant(addr) => {
                            wf.instruction(&Instruction::I32Const(addr.cast_signed()));
                        }
                        WorkerAddr::DataSymbol(_) => unreachable!(),
                    },
                    Inst::ArenaRoAddr { id, addend } => {
                        let addr = layout.address(*id).map_err(|e| {
                            EmitError::Module(format!("missing ArenaRoAddr layout: {e:?}"))
                        })?;
                        let off = u32::try_from(addr.offset)
                            .ok()
                            .and_then(|o| o.checked_add(*addend))
                            .ok_or_else(|| {
                                EmitError::Module("scion ArenaRoAddr offset overflow".into())
                            })?;
                        emit_base_plus(&mut wf, ro_base_global, off);
                    }
                    Inst::ArenaDataAddr { id, addend } => {
                        let addr = layout.address(*id).map_err(|e| {
                            EmitError::Module(format!("missing ArenaDataAddr layout: {e:?}"))
                        })?;
                        let off = u32::try_from(addr.offset)
                            .ok()
                            .and_then(|o| o.checked_add(*addend))
                            .ok_or_else(|| {
                                EmitError::Module("scion ArenaDataAddr offset overflow".into())
                            })?;
                        emit_base_plus(&mut wf, data_base_global, off);
                    }
                    Inst::SiteId(local_id) => {
                        emit_base_plus(&mut wf, site_base_global, *local_id);
                    }
                    Inst::DataAddr { .. } | Inst::DataSymAddr { .. } => {
                        return Err(EmitError::Module(
                            "scion mode does not support Wasm DataSection DataAddr/DataSymAddr"
                                .into(),
                        ));
                    }
                    Inst::FrameAddr(_) => unreachable!("FrameAddr lowered during planning"),
                    Inst::KeepAlive(..) => unreachable!("KeepAlive lowered during planning"),
                }
            }
            wf.instruction(&Instruction::End);
            code_sec.function(&wf);
        }
        module.section(&code_sec);

        if self.config.emit_names {
            let mut names = NameSection::new();
            let mut func_names = NameMap::new();
            for (i, imp) in imports.iter().enumerate() {
                func_names.append(to_u32(i), &imp.name);
            }
            let num_imports = to_u32(imports.len());
            for (i, df) in defined.iter().enumerate() {
                func_names.append(num_imports + to_u32(i), &df.name);
            }
            names.functions(&func_names);
            module.section(&names);
        }

        let wasm_bytes = module.finish();
        validate_module(&wasm_bytes)?;

        Ok(ScionWasmOutput {
            wasm_bytes,
            table_len,
            site_table,
        })
    }
}

/// Validates a standalone WebAssembly module with `wasmparser` (enabling tail calls).
pub fn validate_module(bytes: &[u8]) -> Result<(), EmitError> {
    let mut features = wasmparser::WasmFeatures::default();
    features.insert(wasmparser::WasmFeatures::TAIL_CALL);
    let mut validator = wasmparser::Validator::new_with_features(features);
    validator
        .validate_all(bytes)
        .map_err(|e| EmitError::Validation(e.to_string()))?;
    Ok(())
}

/// Validates a linked WebAssembly module and verifies that it exports linear
/// `memory` plus every required function name in `required_exports`.
pub fn validate_module_exports(bytes: &[u8], required_exports: &[&str]) -> Result<(), EmitError> {
    if bytes.is_empty() {
        return Err(EmitError::Validation("empty WebAssembly module".into()));
    }
    validate_module(bytes)?;
    let mut has_memory = false;
    let mut exported_funcs = std::collections::HashSet::new();
    for payload in wasmparser::Parser::new(0).parse_all(bytes) {
        let payload = payload.map_err(|e| EmitError::Validation(e.to_string()))?;
        if let wasmparser::Payload::ExportSection(reader) = payload {
            for export in reader {
                let export = export.map_err(|e| EmitError::Validation(e.to_string()))?;
                if export.name == "memory" && export.kind == wasmparser::ExternalKind::Memory {
                    has_memory = true;
                }
                if export.kind == wasmparser::ExternalKind::Func {
                    exported_funcs.insert(export.name);
                }
            }
        }
    }
    if !has_memory {
        return Err(EmitError::Validation(
            "WebAssembly module is missing required `memory` export".into(),
        ));
    }
    for &req in required_exports {
        if !exported_funcs.contains(req) {
            return Err(EmitError::Validation(format!(
                "WebAssembly module is missing required function export `{req}`"
            )));
        }
    }
    Ok(())
}
