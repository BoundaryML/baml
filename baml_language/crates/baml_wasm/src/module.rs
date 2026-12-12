//! Module assembly and encoding.
//!
//! A [`ModuleBuilder`] collects imports, function declarations and bodies,
//! static data, table slots, and exports. [`ModuleBuilder::finish`] plans
//! every function (assigning site ids in declaration order), generates the
//! resume thunks, structures the control flow, appends the site table to the
//! static data, and encodes the module. The output depends only on the
//! inputs and the order of the builder calls.

use rustc_hash::FxHashMap;
use wasm_encoder::{
    CodeSection, ConstExpr, DataSection, ElementSection, Elements, EntityType, ExportKind,
    ExportSection, FunctionSection, GlobalSection, GlobalType, ImportSection, Instruction,
    MemoryType, Module, NameMap, NameSection, RefType, TableType, TypeSection, ValType,
};

use crate::{
    config::{ImportName, ModuleBases, RuntimeConfig, WorkerAddr},
    error::EmitError,
    ir::{FuncId, Function, FunctionAbi, Inst, ParamKind, ResultBox, TypeId},
    plan::{PlanCtx, needs_resume_thunk, plan_function, thunk_body},
    site_table::{SiteEntry, encode_site_table},
    structure::structure,
    util::to_u32,
};

#[derive(Clone, Debug)]
enum FuncKind {
    Import(ImportName),
    Declared {
        abi: FunctionAbi,
        param_kinds: Option<Vec<ParamKind>>,
        body: Option<Box<Function>>,
    },
    Thunk {
        target: FuncId,
    },
}

#[derive(Clone, Debug)]
struct FuncEntry {
    name: String,
    params: Vec<ValType>,
    results: Vec<ValType>,
    kind: FuncKind,
}

/// Per-function facts about the encoded module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FunctionInfo {
    /// The function's name.
    pub name: String,
    /// The handle the builder returned.
    pub id: FuncId,
    /// The wasm function index in the encoded module.
    pub func_index: u32,
    /// Size of the encoded body in bytes (locals and instructions).
    pub body_size: u32,
    /// Frame size in bytes; 0 for a function without a frame.
    pub frame_size: u32,
    /// Number of site ids assigned to the function.
    pub site_count: u32,
    /// The resume thunk's absolute table index, if the function has one.
    pub thunk_table_index: Option<u32>,
}

/// The encoded module and what the runtime needs to register it.
#[derive(Clone, Debug)]
pub struct EncodedModule {
    /// The module bytes.
    pub bytes: Vec<u8>,
    /// Absolute address of the site table (see [`crate::site_table`]).
    pub site_table_addr: u32,
    /// Length of the site table in bytes.
    pub site_table_len: u32,
    /// Number of site ids used, starting at `site_base`.
    pub site_count: u32,
    /// Bytes of static data, starting at `data_base`.
    pub data_len: u32,
    /// Number of table slots used, starting at `table_base`.
    pub table_len: u32,
    /// Facts about each defined function and thunk, in `FuncId` order.
    pub functions: Vec<FunctionInfo>,
}

impl EncodedModule {
    /// Looks up a function's info by name.
    pub fn function(&self, name: &str) -> Option<&FunctionInfo> {
        self.functions.iter().find(|f| f.name == name)
    }
}

/// Builds one program module.
#[derive(Clone, Debug)]
pub struct ModuleBuilder {
    config: RuntimeConfig,
    bases: ModuleBases,
    types: Vec<(Vec<ValType>, Vec<ValType>)>,
    type_map: FxHashMap<(Vec<ValType>, Vec<ValType>), u32>,
    funcs: Vec<FuncEntry>,
    table: Vec<FuncId>,
    table_map: FxHashMap<FuncId, u32>,
    data: Vec<u8>,
    exports: Vec<(String, FuncId)>,
    global_exports: Vec<(String, u32)>,
    patches: Vec<(u32, FinishValue)>,
}

/// A value known only when [`ModuleBuilder::finish`] runs, which it writes as
/// a little-endian `u32` into the static data (see
/// [`ModuleBuilder::patch_on_finish`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FinishValue {
    /// Absolute address of the site table.
    SiteTableAddr,
    /// Number of site ids used.
    SiteCount,
    /// Bytes of static data, site table included.
    DataLen,
    /// Number of table slots used.
    TableLen,
}

fn translate(
    inst: &Inst,
    func_index: &[u32],
    table_map: &FxHashMap<FuncId, u32>,
    worker: &WorkerAddr,
) -> Instruction<'static> {
    match inst {
        Inst::Wasm(i) => i.clone(),
        Inst::Call(id) => Instruction::Call(func_index[id.0 as usize]),
        Inst::ReturnCall(id) => Instruction::ReturnCall(func_index[id.0 as usize]),
        Inst::CallIndirect(ty) => Instruction::CallIndirect {
            type_index: ty.0,
            table_index: 0,
        },
        Inst::ReturnCallIndirect(ty) => Instruction::ReturnCallIndirect {
            type_index: ty.0,
            table_index: 0,
        },
        Inst::FuncTableIndex(id) => Instruction::I32Const(table_map[id].cast_signed()),
        Inst::WorkerAddr => match worker {
            WorkerAddr::ImportedGlobal(_) => Instruction::GlobalGet(0),
            WorkerAddr::Constant(a) => Instruction::I32Const(a.cast_signed()),
        },
        Inst::FrameAddr(_) => unreachable!("FrameAddr is lowered by the planner"),
    }
}

impl ModuleBuilder {
    /// Starts a module for the given runtime and bases.
    pub fn new(config: RuntimeConfig, bases: ModuleBases) -> Self {
        ModuleBuilder {
            config,
            bases,
            types: Vec::new(),
            type_map: FxHashMap::default(),
            funcs: Vec::new(),
            table: Vec::new(),
            table_map: FxHashMap::default(),
            data: Vec::new(),
            exports: Vec::new(),
            global_exports: Vec::new(),
            patches: Vec::new(),
        }
    }

    /// Current length of the static data in bytes.
    pub fn data_len(&self) -> u32 {
        to_u32(self.data.len())
    }

    /// Overwrites static data previously added at absolute address `addr`.
    ///
    /// # Panics
    /// If the range is outside the data added so far.
    pub fn write_data(&mut self, addr: u32, bytes: &[u8]) {
        let start = (addr - self.bases.data_base) as usize;
        self.data[start..start + bytes.len()].copy_from_slice(bytes);
    }

    /// Asks [`ModuleBuilder::finish`] to write `value` as a little-endian
    /// `u32` at absolute address `addr`, which must lie in data already added.
    pub fn patch_on_finish(&mut self, addr: u32, value: FinishValue) {
        self.patches.push((addr, value));
    }

    /// Defines an immutable `i32` global with the given value and exports it.
    pub fn export_global_i32(&mut self, name: &str, value: u32) {
        self.global_exports.push((name.to_string(), value));
    }

    /// The function type of a declared or imported function.
    pub fn func_signature(&self, id: FuncId) -> (&[ValType], &[ValType]) {
        let e = &self.funcs[id.0 as usize];
        (&e.params, &e.results)
    }

    /// The name of a declared or imported function.
    pub fn func_name(&self, id: FuncId) -> &str {
        &self.funcs[id.0 as usize].name
    }

    /// The runtime configuration.
    pub fn config(&self) -> &RuntimeConfig {
        &self.config
    }

    /// The module bases.
    pub fn bases(&self) -> ModuleBases {
        self.bases
    }

    /// Interns a function type and returns its index.
    pub fn func_type(&mut self, params: &[ValType], results: &[ValType]) -> TypeId {
        let key = (params.to_vec(), results.to_vec());
        if let Some(&t) = self.type_map.get(&key) {
            return TypeId(t);
        }
        let t = to_u32(self.types.len());
        self.types.push(key.clone());
        self.type_map.insert(key, t);
        TypeId(t)
    }

    /// Declares an imported function.
    pub fn import_function(
        &mut self,
        module: &str,
        name: &str,
        params: &[ValType],
        results: &[ValType],
    ) -> FuncId {
        self.func_type(params, results);
        self.push_func(FuncEntry {
            name: name.to_string(),
            params: params.to_vec(),
            results: results.to_vec(),
            kind: FuncKind::Import(ImportName::new(module, name)),
        })
    }

    fn push_func(&mut self, e: FuncEntry) -> FuncId {
        let id = FuncId(to_u32(self.funcs.len()));
        self.funcs.push(e);
        id
    }

    /// Declares a BAML function (`fp: i32` followed by `params`). Define its
    /// body later with [`ModuleBuilder::define_function`]; the id can be
    /// called before that.
    pub fn declare_function(
        &mut self,
        name: &str,
        params: &[ParamKind],
        results: &[ValType],
    ) -> FuncId {
        let mut wasm_params = vec![ValType::I32];
        for p in params {
            p.push_wasm_types(&mut wasm_params);
        }
        self.func_type(&wasm_params, results);
        self.push_func(FuncEntry {
            name: name.to_string(),
            params: wasm_params,
            results: results.to_vec(),
            kind: FuncKind::Declared {
                abi: FunctionAbi::Baml,
                param_kinds: Some(params.to_vec()),
                body: None,
            },
        })
    }

    /// Declares a function with the [`FunctionAbi::Raw`] convention and
    /// plain wasm parameters (each a `Scalar` local).
    pub fn declare_raw_function(
        &mut self,
        name: &str,
        params: &[ValType],
        results: &[ValType],
    ) -> FuncId {
        self.func_type(params, results);
        self.push_func(FuncEntry {
            name: name.to_string(),
            params: params.to_vec(),
            results: results.to_vec(),
            kind: FuncKind::Declared {
                abi: FunctionAbi::Raw,
                param_kinds: None,
                body: None,
            },
        })
    }

    /// Starts a [`Function`] whose signature matches the declaration.
    ///
    /// # Panics
    /// If `id` is not a declared function.
    pub fn new_function(&self, id: FuncId) -> Function {
        let e = &self.funcs[id.0 as usize];
        let FuncKind::Declared {
            abi, param_kinds, ..
        } = &e.kind
        else {
            panic!("`{}` is not a declared function", e.name);
        };
        match abi {
            FunctionAbi::Baml => Function::new(
                &e.name,
                FunctionAbi::Baml,
                param_kinds.as_deref().unwrap_or(&[]),
                &e.results,
            ),
            FunctionAbi::Raw => {
                let kinds: Vec<ParamKind> =
                    e.params.iter().map(|&t| ParamKind::Scalar(t)).collect();
                Function::new(&e.name, FunctionAbi::Raw, &kinds, &e.results)
            }
        }
    }

    /// Supplies the body of a declared function.
    pub fn define_function(&mut self, id: FuncId, f: Function) -> Result<(), EmitError> {
        let e = &mut self.funcs[id.0 as usize];
        let bad = |m: &str| EmitError::BadDefinition {
            function: e.name.clone(),
            message: m.to_string(),
        };
        let FuncKind::Declared { abi, body, .. } = &e.kind else {
            return Err(bad("not a declared function"));
        };
        if body.is_some() {
            return Err(bad("defined twice"));
        }
        if f.abi != *abi || f.wasm_params() != e.params || f.results != e.results {
            return Err(bad("signature does not match the declaration"));
        }
        if let FuncKind::Declared { body, .. } = &mut e.kind {
            *body = Some(Box::new(f));
        }
        Ok(())
    }

    /// The absolute table index of a function, adding it to the element
    /// segment on first use.
    pub fn table_index(&mut self, id: FuncId) -> u32 {
        if let Some(&i) = self.table_map.get(&id) {
            return i;
        }
        // Wraps only for bases that `finish` rejects.
        let i = self.bases.table_base.wrapping_add(to_u32(self.table.len()));
        self.table.push(id);
        self.table_map.insert(id, i);
        i
    }

    /// Appends static data and returns its absolute address.
    ///
    /// # Panics
    /// If `align` is not a power of two.
    pub fn add_data(&mut self, bytes: &[u8], align: u32) -> u32 {
        assert!(align.is_power_of_two(), "alignment must be a power of two");
        let start = to_u32(self.data.len()).next_multiple_of(align);
        self.data.resize(start as usize, 0);
        self.data.extend_from_slice(bytes);
        // Wraps only for bases that `finish` rejects.
        self.bases.data_base.wrapping_add(start)
    }

    /// Exports a function under `name`.
    pub fn export_function(&mut self, id: FuncId, name: &str) {
        self.exports.push((name.to_string(), id));
    }

    /// Plans, structures, and encodes the module.
    #[allow(clippy::too_many_lines)]
    pub fn finish(mut self) -> Result<EncodedModule, EmitError> {
        if self.bases.table_base == 0 {
            return Err(EmitError::InvalidBases(
                "table_base must be at least 1".into(),
            ));
        }
        if self.bases.site_base == 0 {
            return Err(EmitError::InvalidBases(
                "site_base must be at least 1".into(),
            ));
        }
        if !self.bases.data_base.is_multiple_of(16) {
            return Err(EmitError::InvalidBases(
                "data_base must be 16-byte aligned".into(),
            ));
        }

        // Check bodies, register table slots used by FuncTableIndex, and
        // create resume thunks.
        let n_declared = self.funcs.len();
        let mut thunk_of: FxHashMap<FuncId, (FuncId, u32)> = FxHashMap::default();
        for i in 0..n_declared {
            let id = FuncId(to_u32(i));
            let (body, name) = match &self.funcs[i].kind {
                FuncKind::Declared { body, .. } => (body.clone(), self.funcs[i].name.clone()),
                _ => continue,
            };
            let Some(body) = body else {
                return Err(EmitError::Undefined(name));
            };
            if needs_resume_thunk(&body) {
                check_result_box(&body, &self.funcs)?;
            }
            for b in &body.blocks {
                for inst in &b.insts {
                    if let Inst::FuncTableIndex(t) = inst {
                        self.table_index(*t);
                    }
                }
            }
            if needs_resume_thunk(&body) {
                let thunk = self.push_func(FuncEntry {
                    name: format!("{name}$resume"),
                    params: vec![ValType::I32],
                    results: vec![],
                    kind: FuncKind::Thunk { target: id },
                });
                self.func_type(&[ValType::I32], &[]);
                let slot = self.table_index(thunk);
                thunk_of.insert(id, (thunk, slot));
            }
        }

        // Function index space: imports first, then everything else.
        let mut func_index = vec![0u32; self.funcs.len()];
        let mut next = 0;
        for (i, f) in self.funcs.iter().enumerate() {
            if matches!(f.kind, FuncKind::Import(_)) {
                func_index[i] = next;
                next += 1;
            }
        }
        for (i, f) in self.funcs.iter().enumerate() {
            if !matches!(f.kind, FuncKind::Import(_)) {
                func_index[i] = next;
                next += 1;
            }
        }
        let func_is_import: Vec<bool> = self
            .funcs
            .iter()
            .map(|f| matches!(f.kind, FuncKind::Import(_)))
            .collect();
        let func_results: Vec<usize> = self.funcs.iter().map(|f| f.results.len()).collect();

        // Plan and structure.
        let mut bodies: Vec<Body> = Vec::new();
        let mut sites: Vec<SiteEntry> = Vec::new();
        for i in 0..self.funcs.len() {
            let id = FuncId(to_u32(i));
            match &self.funcs[i].kind {
                FuncKind::Import(_) => {}
                FuncKind::Declared { body, .. } => {
                    let f = body.as_ref().expect("checked above");
                    let ctx = PlanCtx {
                        config: &self.config,
                        func_is_import: &func_is_import,
                        func_results: &func_results,
                        first_site_id: self.bases.site_base.wrapping_add(to_u32(sites.len())),
                        thunk_table_index: thunk_of.get(&id).map_or(0, |t| t.1),
                    };
                    let mut pf = plan_function(f, &ctx)?;
                    let insts = structure(&mut pf)?;
                    let site_count = to_u32(pf.sites.len());
                    sites.extend(pf.sites);
                    bodies.push(Body {
                        id,
                        locals: pf.local_types,
                        num_params: pf.num_params,
                        insts,
                        frame_size: pf.frame_size,
                        site_count,
                    });
                }
                FuncKind::Thunk { target } => {
                    let t = &self.funcs[target.0 as usize];
                    let FuncKind::Declared { body: Some(tb), .. } = &t.kind else {
                        unreachable!("thunk target is a defined function");
                    };
                    let (extra, insts) =
                        thunk_body(*target, &t.params, &t.results, tb.result_box, &self.config);
                    let mut locals = vec![ValType::I32];
                    locals.extend(extra);
                    bodies.push(Body {
                        id,
                        locals,
                        num_params: 1,
                        insts,
                        frame_size: 0,
                        site_count: 0,
                    });
                }
            }
        }

        // Site table at the end of the static data.
        let site_table = encode_site_table(&sites);
        let site_table_addr = self.add_data(&site_table, 8);
        let site_count = to_u32(sites.len());
        let data_len = to_u32(self.data.len());
        let table_len = to_u32(self.table.len());
        for (addr, v) in std::mem::take(&mut self.patches) {
            let val = match v {
                FinishValue::SiteTableAddr => site_table_addr,
                FinishValue::SiteCount => site_count,
                FinishValue::DataLen => data_len,
                FinishValue::TableLen => table_len,
            };
            self.write_data(addr, &val.to_le_bytes());
        }

        // Site ids, table slots, and data must fit the 32-bit spaces.
        if u64::from(self.bases.site_base) + sites.len() as u64 > u64::from(u32::MAX) + 1 {
            return Err(EmitError::InvalidBases(format!(
                "{} site ids from site_base {} exceed u32",
                sites.len(),
                self.bases.site_base
            )));
        }
        if u64::from(self.bases.table_base) + self.table.len() as u64 > u64::from(u32::MAX) {
            return Err(EmitError::InvalidBases(format!(
                "{} table slots from table_base {} exceed the 32-bit table size",
                self.table.len(),
                self.bases.table_base
            )));
        }
        if u64::from(self.bases.data_base) + self.data.len() as u64 > 1 << 32 {
            return Err(EmitError::InvalidBases(format!(
                "{} bytes of data from data_base {:#x} exceed 4 GiB",
                self.data.len(),
                self.bases.data_base
            )));
        }

        // Encode.
        let mut module = Module::new();
        let mut types = TypeSection::new();
        for (p, r) in &self.types {
            types.ty().function(p.iter().copied(), r.iter().copied());
        }
        module.section(&types);

        let mut imports = ImportSection::new();
        let data_end = u64::from(self.bases.data_base) + self.data.len() as u64;
        imports.import(
            &self.config.memory_import.module,
            &self.config.memory_import.name,
            EntityType::Memory(MemoryType {
                minimum: data_end.div_ceil(65536),
                maximum: None,
                memory64: false,
                shared: false,
                page_size_log2: None,
            }),
        );
        imports.import(
            &self.config.table_import.module,
            &self.config.table_import.name,
            EntityType::Table(TableType {
                element_type: RefType::FUNCREF,
                table64: false,
                minimum: u64::from(self.bases.table_base) + self.table.len() as u64,
                maximum: None,
                shared: false,
            }),
        );
        if let WorkerAddr::ImportedGlobal(n) = &self.config.worker {
            imports.import(
                &n.module,
                &n.name,
                EntityType::Global(GlobalType {
                    val_type: ValType::I32,
                    mutable: false,
                    shared: false,
                }),
            );
        }
        for f in &self.funcs {
            if let FuncKind::Import(n) = &f.kind {
                let ty = self.type_map[&(f.params.clone(), f.results.clone())];
                imports.import(&n.module, &n.name, EntityType::Function(ty));
            }
        }
        module.section(&imports);

        let mut functions = FunctionSection::new();
        for b in &bodies {
            let f = &self.funcs[b.id.0 as usize];
            functions.function(self.type_map[&(f.params.clone(), f.results.clone())]);
        }
        module.section(&functions);

        let imported_globals =
            u32::from(matches!(self.config.worker, WorkerAddr::ImportedGlobal(_)));
        if !self.global_exports.is_empty() {
            let mut globals = GlobalSection::new();
            for (_, v) in &self.global_exports {
                globals.global(
                    GlobalType {
                        val_type: ValType::I32,
                        mutable: false,
                        shared: false,
                    },
                    &ConstExpr::i32_const(v.cast_signed()),
                );
            }
            module.section(&globals);
        }

        let mut exports = ExportSection::new();
        for (name, id) in &self.exports {
            exports.export(name, ExportKind::Func, func_index[id.0 as usize]);
        }
        for (i, (name, _)) in self.global_exports.iter().enumerate() {
            exports.export(name, ExportKind::Global, imported_globals + to_u32(i));
        }
        module.section(&exports);

        if !self.table.is_empty() {
            let mut elems = ElementSection::new();
            let idx: Vec<u32> = self
                .table
                .iter()
                .map(|id| func_index[id.0 as usize])
                .collect();
            elems.active(
                None,
                &ConstExpr::i32_const(self.bases.table_base.cast_signed()),
                Elements::Functions(idx.into()),
            );
            module.section(&elems);
        }

        let mut code = CodeSection::new();
        let mut infos = Vec::new();
        for b in &bodies {
            let locals: Vec<(u32, ValType)> = run_length(&b.locals[b.num_params as usize..]);
            let mut func = wasm_encoder::Function::new(locals);
            for inst in &b.insts {
                func.instruction(&translate(
                    inst,
                    &func_index,
                    &self.table_map,
                    &self.config.worker,
                ));
            }
            func.instruction(&Instruction::End);
            let before = code.byte_len();
            code.function(&func);
            let body_size = to_u32(code.byte_len() - before);
            infos.push(FunctionInfo {
                name: self.funcs[b.id.0 as usize].name.clone(),
                id: b.id,
                func_index: func_index[b.id.0 as usize],
                body_size,
                frame_size: b.frame_size,
                site_count: b.site_count,
                thunk_table_index: thunk_of.get(&b.id).map(|t| t.1),
            });
        }
        module.section(&code);

        let mut data = DataSection::new();
        data.active(
            0,
            &ConstExpr::i32_const(self.bases.data_base.cast_signed()),
            self.data.iter().copied(),
        );
        module.section(&data);

        if self.config.emit_names {
            let mut names = NameSection::new();
            let mut fnames = NameMap::new();
            let mut order: Vec<(u32, &str)> = self
                .funcs
                .iter()
                .enumerate()
                .map(|(i, f)| (func_index[i], f.name.as_str()))
                .collect();
            order.sort_unstable();
            for (i, n) in order {
                fnames.append(i, n);
            }
            names.functions(&fnames);
            module.section(&names);
        }

        Ok(EncodedModule {
            bytes: module.finish(),
            site_table_addr,
            site_table_len: to_u32(site_table.len()),
            site_count: to_u32(sites.len()),
            data_len: to_u32(self.data.len()),
            table_len: to_u32(self.table.len()),
            functions: infos,
        })
    }
}

/// A function body ready to encode.
struct Body {
    id: FuncId,
    locals: Vec<ValType>,
    num_params: u32,
    insts: Vec<Inst>,
    frame_size: u32,
    site_count: u32,
}

fn run_length(types: &[ValType]) -> Vec<(u32, ValType)> {
    let mut out: Vec<(u32, ValType)> = Vec::new();
    for &t in types {
        match out.last_mut() {
            Some((n, last)) if *last == t => *n += 1,
            _ => out.push((1, t)),
        }
    }
    out
}

fn check_result_box(f: &Function, funcs: &[FuncEntry]) -> Result<(), EmitError> {
    let bad = |m: String| EmitError::BadDefinition {
        function: f.name.clone(),
        message: m,
    };
    match f.result_box {
        ResultBox::None => Ok(()),
        ResultBox::Value => {
            if f.results == [ValType::I64, ValType::I64] {
                Ok(())
            } else {
                Err(bad("ResultBox::Value needs (i64, i64) results".into()))
            }
        }
        ResultBox::ScalarWithHeader(_) => match f.results.as_slice() {
            [ValType::I32 | ValType::I64 | ValType::F32 | ValType::F64] => Ok(()),
            r => Err(bad(format!(
                "ResultBox::ScalarWithHeader needs one scalar result, not {r:?}"
            ))),
        },
        ResultBox::Call(g) => {
            let e = funcs
                .get(g.0 as usize)
                .ok_or_else(|| bad("ResultBox::Call names an unknown function".into()))?;
            if e.params == f.results && e.results == [ValType::I64, ValType::I64] {
                Ok(())
            } else {
                Err(bad(
                    "ResultBox::Call function must take the results and return (i64, i64)".into(),
                ))
            }
        }
    }
}

/// Validates a module with the feature set the emitter uses (multi-value,
/// mutable globals, bulk memory, sign extension, saturating float-to-int,
/// tail calls).
pub fn validate_module(bytes: &[u8]) -> Result<(), EmitError> {
    use wasmparser::{Validator, WasmFeatures};
    let features = WasmFeatures::WASM1
        | WasmFeatures::MULTI_VALUE
        | WasmFeatures::BULK_MEMORY
        | WasmFeatures::SIGN_EXTENSION
        | WasmFeatures::SATURATING_FLOAT_TO_INT
        | WasmFeatures::TAIL_CALL;
    Validator::new_with_features(features)
        .validate_all(bytes)
        .map(|_| ())
        .map_err(|e| EmitError::Validation(e.to_string()))
}
