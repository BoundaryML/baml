//! Import resolution, reachability, renumbering, and encoding.
//!
//! Functions and globals of both inputs are first numbered in one *unified*
//! space: the runtime's own indices, followed by the program's defined
//! entities. Program imports map to the runtime entity they resolve to.
//! Reachability runs over the unified space; the surviving entities are then
//! numbered again in the order runtime imports, runtime definitions, program
//! definitions.

use std::borrow::Cow;

use rustc_hash::FxHashMap;
use wasm_encoder::{
    CodeSection, ConstExpr as EncConstExpr, CustomSection, DataCountSection, DataSection,
    ElementSection, Elements, EntityType, ExportSection, FunctionSection, GlobalSection,
    ImportSection, IndirectNameMap, MemorySection, Module, NameMap, NameSection, StartSection,
    TableSection, TypeSection,
    reencode::{Error as ReencodeError, Reencode, RoundtripReencoder},
};
use wasmparser::{
    BinaryReader, BlockType, ConstExpr, DataKind, ElementItems, ElementKind, ExternalKind,
    FuncType, Name, NameSectionReader, Operator, OperatorsReader, TableInit, TypeRef,
};

use super::{
    ImportProblem, LinkError, LinkOptions, LinkStats, LinkedModule, TableRoots, UnresolvedImport,
    Which,
    info::describe_func,
    parse::{ParsedModule, validate},
    relocs::{DataGraph, TableRefs, table_refs},
    report::{self, LinkReport},
};

/// Links `program` into `runtime`. See the [module documentation](super).
///
/// # Errors
/// [`LinkError::Imports`] lists every program import that the runtime does
/// not export with a matching type. Other variants report invalid or
/// unsupported inputs and layout conflicts.
pub fn link(
    runtime: &[u8],
    program: &[u8],
    options: &LinkOptions,
) -> Result<LinkedModule, LinkError> {
    link_impl(runtime, program, options, false).map(|(m, _)| m)
}

/// Links like [`link`] and also returns a [`LinkReport`]: what was kept and
/// removed, sizes by function and data symbol, and the reason each kept item
/// is live (see [`LinkReport::chain`]).
///
/// # Errors
/// As [`link`].
pub fn link_with_report(
    runtime: &[u8],
    program: &[u8],
    options: &LinkOptions,
) -> Result<(LinkedModule, LinkReport), LinkError> {
    link_impl(runtime, program, options, true).map(|(m, r)| (m, r.expect("report was requested")))
}

#[allow(clippy::too_many_lines)]
fn link_impl(
    runtime: &[u8],
    program: &[u8],
    options: &LinkOptions,
    want_report: bool,
) -> Result<(LinkedModule, Option<LinkReport>), LinkError> {
    let rt = ParsedModule::parse(runtime, Which::Runtime)?;
    let pr = ParsedModule::parse(program, Which::Program)?;
    check_shapes(&rt, &pr)?;
    let res = resolve_imports(&rt, &pr)?;
    let layout = plan_layout(&rt, &pr, &res)?;

    let refs = match options.table_roots {
        TableRoots::AllSlots => None,
        TableRoots::Relocations | TableRoots::RelocationsKeepData => {
            let mut refs = table_refs(&rt)?;
            if options.table_roots == TableRoots::RelocationsKeepData
                && let Some(r) = refs.as_mut()
                && let Some(graph) = r.data.take()
            {
                for fs in graph.sym_funcs {
                    r.data_roots.extend(fs);
                }
                r.data_roots
                    .extend(graph.weak_slots.iter().map(|&(_, f)| f));
                r.data_roots.sort_unstable();
                r.data_roots.dedup();
            }
            refs
        }
    };
    let live = reachability(&rt, &pr, &res, options, refs.as_ref(), want_report)?;
    let graph = refs.as_ref().and_then(|r| r.data.as_ref());
    let rt_data_plan = plan_rt_data(&rt, &pr, graph, &live);

    let n_rt_funcs = rt.num_funcs();
    let n_rt_globals = rt.num_globals();

    // Final function and global numbering.
    let mut func_final: Vec<Option<u32>> = vec![None; live.funcs.len()];
    let mut next = 0u32;
    let rt_func_order = (0..rt.num_func_imports).chain(rt.num_func_imports..n_rt_funcs);
    for u in rt_func_order.chain(n_rt_funcs..to_u32(live.funcs.len())) {
        if live.funcs[u as usize] {
            func_final[u as usize] = Some(next);
            next += 1;
        }
    }
    let mut global_final: Vec<Option<u32>> = vec![None; live.globals.len()];
    let mut next = 0u32;
    for u in 0..to_u32(live.globals.len()) {
        if live.globals[u as usize] {
            global_final[u as usize] = Some(next);
            next += 1;
        }
    }

    // Types: deduplicated, in order of first use (runtime first).
    let mut types_out: Vec<FuncType> = Vec::new();
    let mut type_ids: FxHashMap<FuncType, u32> = FxHashMap::default();
    let mut intern = |used: &[bool], types: &[FuncType]| -> Vec<Option<u32>> {
        types
            .iter()
            .zip(used)
            .map(|(t, &u)| {
                u.then(|| {
                    *type_ids.entry(t.clone()).or_insert_with(|| {
                        types_out.push(t.clone());
                        to_u32(types_out.len() - 1)
                    })
                })
            })
            .collect()
    };
    let rt_types = intern(&live.rt_types, &rt.types);
    let pr_types = intern(&live.pr_types, &pr.types);

    // Element segment numbering: a runtime active segment may be split.
    let rt_elem_plan = plan_rt_elements(&rt, &live, refs.is_some());
    let mut elem_index = Vec::new();
    let mut n_elems = 0u32;
    for pieces in &rt_elem_plan {
        elem_index.push(n_elems);
        n_elems += to_u32(pieces.len().max(1));
    }
    let pr_elem_index: Vec<u32> = (0..to_u32(pr.elements.len()))
        .map(|i| n_elems + i)
        .collect();

    let mut rt_map = Remap {
        funcs: (0..n_rt_funcs).map(|u| func_final[u as usize]).collect(),
        globals: (0..n_rt_globals)
            .map(|u| global_final[u as usize])
            .collect(),
        types: rt_types,
        tables: (0..to_u32(rt.table_types.len())).collect(),
        memories: (0..to_u32(rt.memory_types.len())).collect(),
        data: {
            let mut first = 0u32;
            rt_data_plan
                .iter()
                .map(|p| {
                    let i = first;
                    first += to_u32(p.count());
                    i
                })
                .collect()
        },
        elems: elem_index,
    };
    let n_rt_data = to_u32(rt_data_plan.iter().map(DataPlan::count).sum::<usize>());
    let mut pr_map = Remap {
        funcs: res.funcs.iter().map(|&u| func_final[u as usize]).collect(),
        globals: res
            .globals
            .iter()
            .map(|&u| global_final[u as usize])
            .collect(),
        types: pr_types,
        tables: res.tables.clone(),
        memories: res.memories.clone(),
        data: (0..to_u32(pr.data.len())).map(|i| n_rt_data + i).collect(),
        elems: pr_elem_index,
    };

    let mut stats = LinkStats {
        runtime_bytes: runtime.len(),
        program_bytes: program.len(),
        functions_before: to_u32(rt.bodies.len() + pr.bodies.len()),
        used_relocations: refs.is_some(),
        used_data_symbols: graph.is_some(),
        runtime_data_bytes_before: rt.data.iter().map(|d| d.data.len()).sum(),
        runtime_data_bytes_after: rt_data_plan.iter().map(|p| p.stored_bytes(&rt)).sum(),
        data_symbols_removed: live
            .data
            .as_ref()
            .map_or(0, |d| to_u32(d.iter().filter(|&&l| !l).count())),
        ..LinkStats::default()
    };

    let mut module = Module::new();

    // Types.
    let mut types = TypeSection::new();
    for t in &types_out {
        let params: Vec<_> = t.params().iter().map(|&v| enc_val(v)).collect();
        let results: Vec<_> = t.results().iter().map(|&v| enc_val(v)).collect();
        types.ty().function(params, results);
    }
    module.section(&types);

    // Imports: the runtime's, minus unused functions and globals.
    let mut imports = ImportSection::new();
    let (mut fi, mut gi, mut ti, mut mi) = (0u32, 0u32, 0u32, 0u32);
    for imp in &rt.imports {
        match imp.ty {
            TypeRef::Func(t) => {
                if live.funcs[fi as usize] {
                    let ty = rt_map.type_index(t).map_err(internal)?;
                    imports.import(imp.module, imp.name, EntityType::Function(ty));
                } else {
                    stats
                        .imports_removed
                        .push(format!("{}.{}", imp.module, imp.name));
                }
                fi += 1;
            }
            TypeRef::Global(g) => {
                if live.globals[gi as usize] {
                    let ty = RoundtripReencoder.global_type(g).map_err(internal)?;
                    imports.import(imp.module, imp.name, EntityType::Global(ty));
                }
                gi += 1;
            }
            TypeRef::Table(t) => {
                let mut ty = RoundtripReencoder.table_type(t).map_err(internal)?;
                ty.minimum = layout.table_min[ti as usize];
                imports.import(imp.module, imp.name, EntityType::Table(ty));
                ti += 1;
            }
            TypeRef::Memory(m) => {
                let mut ty = RoundtripReencoder.memory_type(m).map_err(internal)?;
                ty.minimum = layout.memory_min[mi as usize];
                imports.import(imp.module, imp.name, EntityType::Memory(ty));
                mi += 1;
            }
            _ => unreachable!("rejected by the parser"),
        }
    }
    if !rt.imports.is_empty() {
        module.section(&imports);
    }

    // Functions.
    let mut functions = FunctionSection::new();
    let mut live_bodies: Vec<(Which, u32)> = Vec::new();
    for f in rt.num_func_imports..n_rt_funcs {
        if live.funcs[f as usize] {
            functions.function(
                rt_map
                    .type_index(rt.func_types[f as usize])
                    .map_err(internal)?,
            );
            live_bodies.push((Which::Runtime, f));
        }
    }
    for (i, &t) in pr.func_types[pr.num_func_imports as usize..]
        .iter()
        .enumerate()
    {
        if live.funcs[(n_rt_funcs + to_u32(i)) as usize] {
            functions.function(pr_map.type_index(t).map_err(internal)?);
            live_bodies.push((Which::Program, pr.num_func_imports + to_u32(i)));
        }
    }
    stats.functions_after = to_u32(live_bodies.len());
    stats.functions_removed = stats.functions_before - stats.functions_after;
    module.section(&functions);

    // Tables and memories (runtime-defined, resized).
    if !rt.tables.is_empty() {
        let mut tables = TableSection::new();
        let n_imported = rt.table_types.len() - rt.tables.len();
        for (i, t) in rt.tables.iter().enumerate() {
            let mut ty = RoundtripReencoder.table_type(t.ty).map_err(internal)?;
            ty.minimum = layout.table_min[n_imported + i];
            match &t.init {
                TableInit::RefNull => tables.table(ty),
                TableInit::Expr(e) => {
                    let e = rt_map.const_expr(e.clone()).map_err(internal)?;
                    tables.table_with_init(ty, &e)
                }
            };
        }
        module.section(&tables);
    }
    let n_mem_imported = rt.num_memory_imports as usize;
    if rt.memory_types.len() > n_mem_imported {
        let mut memories = MemorySection::new();
        for (i, &m) in rt.memory_types[n_mem_imported..].iter().enumerate() {
            let mut ty = RoundtripReencoder.memory_type(m).map_err(internal)?;
            ty.minimum = layout.memory_min[n_mem_imported + i];
            memories.memory(ty);
        }
        module.section(&memories);
    }

    // Globals.
    let mut globals = GlobalSection::new();
    let mut n_globals_out = 0u32;
    for (i, g) in rt.globals.iter().enumerate() {
        if live.globals[rt.num_global_imports as usize + i] {
            let ty = RoundtripReencoder.global_type(g.ty).map_err(internal)?;
            globals.global(ty, &rt_map.const_expr(g.init.clone()).map_err(internal)?);
            n_globals_out += 1;
        }
    }
    for (i, g) in pr.globals.iter().enumerate() {
        if live.globals[n_rt_globals as usize + i] {
            let ty = RoundtripReencoder.global_type(g.ty).map_err(internal)?;
            globals.global(ty, &pr_map.const_expr(g.init.clone()).map_err(internal)?);
            n_globals_out += 1;
        }
    }
    stats.globals_removed = to_u32(rt.globals.len() + pr.globals.len()) - n_globals_out;
    if n_globals_out > 0 {
        module.section(&globals);
    }

    // Exports.
    let mut exports = ExportSection::new();
    let mut seen: rustc_hash::FxHashSet<&str> = rustc_hash::FxHashSet::default();
    for (m, map) in [(&rt, &mut rt_map), (&pr, &mut pr_map)] {
        for e in &m.exports {
            if !options.exports.keeps(e.name) {
                continue;
            }
            if !seen.insert(e.name) {
                return Err(LinkError::DuplicateExport(e.name.to_string()));
            }
            let kind = RoundtripReencoder.export_kind(e.kind).map_err(internal)?;
            let index = map.external_index(e.kind, e.index).map_err(internal)?;
            exports.export(e.name, kind, index);
        }
    }
    module.section(&exports);

    // Start.
    if let Some(s) = rt.start {
        module.section(&StartSection {
            function_index: rt_map.function_index(s).map_err(internal)?,
        });
    } else if let Some(s) = pr.start {
        module.section(&StartSection {
            function_index: pr_map.function_index(s).map_err(internal)?,
        });
    }

    // Elements.
    let mut elements = ElementSection::new();
    for (e, pieces) in rt.elements.iter().zip(&rt_elem_plan) {
        stats.table_slots_cleared += encode_element(&mut elements, e, Some(pieces), &mut rt_map)?;
    }
    for e in &pr.elements {
        encode_element(&mut elements, e, None, &mut pr_map)?;
    }
    if !elements.is_empty() {
        module.section(&elements);
    }

    if rt.has_data_count || pr.has_data_count {
        module.section(&DataCountSection {
            count: n_rt_data + to_u32(pr.data.len()),
        });
    }

    // Code.
    let mut code = CodeSection::new();
    for &(which, f) in &live_bodies {
        let (m, map) = match which {
            Which::Runtime => (&rt, &mut rt_map),
            Which::Program => (&pr, &mut pr_map),
        };
        let body = m.body(f).expect("live body").clone();
        map.parse_function_body(&mut code, body).map_err(internal)?;
    }
    stats.output_code_bytes = code.byte_len();
    module.section(&code);

    // Data.
    let mut data = DataSection::new();
    for plan in &rt_data_plan {
        let d = &rt.data[plan.segment];
        if let (Some(pieces), DataKind::Active { memory_index, .. }) = (&plan.pieces, &d.kind) {
            let mem = rt_map.memory_index(*memory_index).map_err(internal)?;
            for (addr, bytes) in pieces {
                data.active(
                    mem,
                    &EncConstExpr::i32_const(addr.cast_signed()),
                    bytes.iter().copied(),
                );
            }
            continue;
        }
        encode_data(&mut data, d, &mut rt_map)?;
    }
    for d in &pr.data {
        encode_data(&mut data, d, &mut pr_map)?;
    }
    if !data.is_empty() {
        module.section(&data);
    }

    // Custom sections.
    if options.keep_names {
        let names = build_names(&rt, &pr, &rt_map, &pr_map)?;
        module.section(&names);
    }
    if options.keep_custom_sections {
        for m in [&rt, &pr] {
            for c in &m.customs {
                if c.name == "linking"
                    || c.name.starts_with("reloc.")
                    || c.name.starts_with(".debug_")
                {
                    continue;
                }
                module.section(&CustomSection {
                    name: Cow::Borrowed(c.name),
                    data: Cow::Borrowed(c.data),
                });
            }
        }
    }

    let bytes = module.finish();
    validate(&bytes).map_err(LinkError::Validation)?;
    stats.output_bytes = bytes.len();
    let report = want_report
        .then(|| report::build(&rt, &pr, &res, &live, refs.as_ref(), options, &rt_data_plan));
    Ok((
        LinkedModule {
            bytes,
            memory_pages: layout.memory_min.first().copied().unwrap_or(0),
            table_size: layout.table_min.first().copied().unwrap_or(0),
            stats,
        },
        report,
    ))
}

/// Encodes one data segment with its indices remapped.
fn encode_data(
    out: &mut DataSection,
    d: &wasmparser::Data<'_>,
    map: &mut Remap,
) -> Result<(), LinkError> {
    match &d.kind {
        DataKind::Passive => {
            out.passive(d.data.iter().copied());
        }
        DataKind::Active {
            memory_index,
            offset_expr,
        } => {
            let mem = map.memory_index(*memory_index).map_err(internal)?;
            let off = map.const_expr(offset_expr.clone()).map_err(internal)?;
            out.active(mem, &off, d.data.iter().copied());
        }
    }
    Ok(())
}

fn to_u32(n: usize) -> u32 {
    u32::try_from(n).expect("index fits in u32")
}

fn internal<E: std::fmt::Display>(e: E) -> LinkError {
    LinkError::Internal(e.to_string())
}

fn enc_val(v: wasmparser::ValType) -> wasm_encoder::ValType {
    wasm_encoder::ValType::try_from(v).expect("core value types convert")
}

/// Rejects input shapes the linker does not handle.
fn check_shapes(rt: &ParsedModule<'_>, pr: &ParsedModule<'_>) -> Result<(), LinkError> {
    let unsupported = |which, message: &str| LinkError::Unsupported {
        which,
        message: message.to_string(),
    };
    if rt.memory_types.len() > 1 {
        return Err(unsupported(Which::Runtime, "more than one memory"));
    }
    if pr.memory_types.len() > pr.num_memory_imports as usize {
        return Err(unsupported(Which::Program, "a memory definition"));
    }
    if !pr.tables.is_empty() {
        return Err(unsupported(Which::Program, "a table definition"));
    }
    if rt.start.is_some() && pr.start.is_some() {
        return Err(LinkError::Unsupported {
            which: Which::Program,
            message: "a start function while the runtime module also has one".into(),
        });
    }
    Ok(())
}

/// Program index spaces mapped to the unified space.
pub(crate) struct Resolution {
    /// Program function index to unified function index.
    funcs: Vec<u32>,
    /// Program global index to unified global index.
    globals: Vec<u32>,
    /// Program table index to runtime table index.
    tables: Vec<u32>,
    /// Program memory index to runtime memory index.
    memories: Vec<u32>,
}

fn kind_name(k: ExternalKind) -> &'static str {
    match k {
        ExternalKind::Func | ExternalKind::FuncExact => "function",
        ExternalKind::Table => "table",
        ExternalKind::Memory => "memory",
        ExternalKind::Global => "global",
        ExternalKind::Tag => "tag",
    }
}

fn describe_global(g: wasmparser::GlobalType) -> String {
    if g.mutable {
        format!("global (mut {})", g.content_type)
    } else {
        format!("global {}", g.content_type)
    }
}

fn describe_table(t: wasmparser::TableType) -> String {
    format!(
        "table {}{}",
        if t.table64 { "i64 " } else { "" },
        t.element_type
    )
}

fn describe_memory(m: wasmparser::MemoryType) -> String {
    let mut s = "memory".to_string();
    if m.memory64 {
        s.push_str(" i64");
    }
    if m.shared {
        s.push_str(" shared");
    }
    if let Some(p) = m.page_size_log2 {
        s.push_str(" (page size 2^");
        s.push_str(&p.to_string());
        s.push(')');
    }
    s
}

fn resolve_imports(rt: &ParsedModule<'_>, pr: &ParsedModule<'_>) -> Result<Resolution, LinkError> {
    let mut problems = Vec::new();
    let mut funcs = Vec::new();
    let mut globals = Vec::new();
    let mut tables = Vec::new();
    let mut memories = Vec::new();
    for imp in &pr.imports {
        let expected = match imp.ty {
            TypeRef::Func(t) => describe_func(&pr.types[t as usize]),
            TypeRef::Global(g) => describe_global(g),
            TypeRef::Table(t) => describe_table(t),
            TypeRef::Memory(m) => describe_memory(m),
            _ => unreachable!("rejected by the parser"),
        };
        let want_kind = match imp.ty {
            TypeRef::Func(_) => ExternalKind::Func,
            TypeRef::Global(_) => ExternalKind::Global,
            TypeRef::Table(_) => ExternalKind::Table,
            _ => ExternalKind::Memory,
        };
        let problem = match rt.export(imp.name) {
            None => Some(ImportProblem::NotExported),
            Some(e) if e.kind != want_kind => Some(ImportProblem::WrongKind {
                found: kind_name(e.kind).to_string(),
            }),
            Some(e) => match imp.ty {
                TypeRef::Func(t) => {
                    let found = rt.func_type(e.index);
                    (found != &pr.types[t as usize]).then(|| ImportProblem::TypeMismatch {
                        found: describe_func(found),
                    })
                }
                TypeRef::Global(g) => {
                    let found = rt.global_types[e.index as usize];
                    (found.content_type != g.content_type || found.mutable != g.mutable).then(
                        || ImportProblem::TypeMismatch {
                            found: describe_global(found),
                        },
                    )
                }
                TypeRef::Table(t) => {
                    let found = rt.table_types[e.index as usize];
                    (found.element_type != t.element_type || found.table64 != t.table64).then(
                        || ImportProblem::TypeMismatch {
                            found: describe_table(found),
                        },
                    )
                }
                TypeRef::Memory(m) => {
                    let found = rt.memory_types[e.index as usize];
                    (found.memory64 != m.memory64
                        || found.shared != m.shared
                        || found.page_size_log2 != m.page_size_log2)
                        .then(|| ImportProblem::TypeMismatch {
                            found: describe_memory(found),
                        })
                }
                _ => unreachable!("rejected by the parser"),
            },
        };
        let index = rt.export(imp.name).map_or(0, |e| e.index);
        match imp.ty {
            TypeRef::Func(_) => funcs.push(index),
            TypeRef::Global(_) => globals.push(index),
            TypeRef::Table(_) => tables.push(index),
            _ => memories.push(index),
        }
        if let Some(problem) = problem {
            problems.push(UnresolvedImport {
                module: imp.module.to_string(),
                name: imp.name.to_string(),
                expected,
                problem,
            });
        }
    }
    if !problems.is_empty() {
        return Err(LinkError::Imports(problems));
    }
    let n_rt_funcs = rt.num_funcs();
    funcs.extend((0..to_u32(pr.bodies.len())).map(|i| n_rt_funcs + i));
    let n_rt_globals = rt.num_globals();
    globals.extend((0..to_u32(pr.globals.len())).map(|i| n_rt_globals + i));
    Ok(Resolution {
        funcs,
        globals,
        tables,
        memories,
    })
}

/// Sizes of the runtime's memories and tables after linking.
struct Layout {
    memory_min: Vec<u64>,
    table_min: Vec<u64>,
}

fn plan_layout(
    rt: &ParsedModule<'_>,
    pr: &ParsedModule<'_>,
    res: &Resolution,
) -> Result<Layout, LinkError> {
    let mut memory_min: Vec<u64> = rt.memory_types.iter().map(|m| m.initial).collect();
    let mut table_min: Vec<u64> = rt.table_types.iter().map(|t| t.initial).collect();
    let non_constant = |what: &str| LinkError::Unsupported {
        which: Which::Program,
        message: format!("a {what} segment with a non-constant offset"),
    };

    // Requirements stated by the program's import types.
    let (mut ti, mut mi) = (0usize, 0usize);
    for imp in &pr.imports {
        match imp.ty {
            TypeRef::Table(t) => {
                let r = res.tables[ti] as usize;
                table_min[r] = table_min[r].max(t.initial);
                if let Some(max) = t.maximum
                    && rt.table_types[r].maximum.is_none_or(|m| m > max)
                {
                    return Err(LinkError::Layout(format!(
                        "the program imports a table with at most {max} slots, but the runtime's table may grow beyond that"
                    )));
                }
                ti += 1;
            }
            TypeRef::Memory(m) => {
                let r = res.memories[mi] as usize;
                memory_min[r] = memory_min[r].max(m.initial);
                if let Some(max) = m.maximum
                    && rt.memory_types[r].maximum.is_none_or(|x| x > max)
                {
                    return Err(LinkError::Layout(format!(
                        "the program imports a memory of at most {max} pages, but the runtime's memory may grow beyond that"
                    )));
                }
                mi += 1;
            }
            _ => {}
        }
    }

    // Program data must lie past the runtime's initial memory.
    for (i, d) in pr.data.iter().enumerate() {
        let DataKind::Active {
            memory_index,
            offset_expr,
        } = &d.kind
        else {
            continue;
        };
        let r = res.memories[*memory_index as usize] as usize;
        let start = u64::from(
            pr.eval_i32(offset_expr)
                .ok_or_else(|| non_constant("data"))?
                .cast_unsigned(),
        );
        let end = start + d.data.len() as u64;
        if end > 1 << 32 {
            return Err(LinkError::Layout(format!(
                "program data segment {i} at [{start:#x}, {end:#x}) ends past the 4 GiB address space"
            )));
        }
        let rt_end = rt.memory_types[r].initial * 65536;
        if start < rt_end {
            return Err(LinkError::Layout(format!(
                "program data segment {i} at [{start:#x}, {end:#x}) overlaps the runtime module's memory, which ends at {rt_end:#x}; compile the program with data_base >= {rt_end:#x}"
            )));
        }
        memory_min[r] = memory_min[r].max(end.div_ceil(65536));
    }
    // Program table slots must lie past the runtime's initial table.
    for (i, e) in pr.elements.iter().enumerate() {
        let ElementKind::Active {
            table_index,
            offset_expr,
        } = &e.kind
        else {
            continue;
        };
        let r = res.tables[table_index.unwrap_or(0) as usize] as usize;
        let start = u64::from(
            pr.eval_i32(offset_expr)
                .ok_or_else(|| non_constant("element"))?
                .cast_unsigned(),
        );
        let count = match &e.items {
            ElementItems::Functions(f) => f.count(),
            ElementItems::Expressions(_, x) => x.count(),
        };
        let end = start + u64::from(count);
        if end > u64::from(u32::MAX) {
            return Err(LinkError::Layout(format!(
                "program element segment {i} at slots [{start}, {end}) ends past the 32-bit table index space"
            )));
        }
        let rt_end = rt.table_types[r].initial;
        if start < rt_end {
            return Err(LinkError::Layout(format!(
                "program element segment {i} at slots [{start}, {end}) overlaps the runtime module's table, which has {rt_end} slots; compile the program with table_base >= {rt_end}"
            )));
        }
        table_min[r] = table_min[r].max(end);
    }
    for (i, m) in rt.memory_types.iter().enumerate() {
        if let Some(max) = m.maximum
            && memory_min[i] > max
        {
            return Err(LinkError::Layout(format!(
                "the program needs {} memory pages, but the runtime's memory has at most {max}",
                memory_min[i]
            )));
        }
    }
    for (i, t) in rt.table_types.iter().enumerate() {
        if let Some(max) = t.maximum
            && table_min[i] > max
        {
            return Err(LinkError::Layout(format!(
                "the program needs {} table slots, but the runtime's table has at most {max}",
                table_min[i]
            )));
        }
    }
    Ok(Layout {
        memory_min,
        table_min,
    })
}

/// The live set over the unified index spaces.
pub(crate) struct Live {
    pub(crate) funcs: Vec<bool>,
    pub(crate) globals: Vec<bool>,
    rt_types: Vec<bool>,
    pr_types: Vec<bool>,
    /// Liveness of each runtime data symbol ([`DataGraph::syms`]), when the
    /// runtime module has data-level relocation information.
    pub(crate) data: Option<Vec<bool>>,
    /// Why each live function, global, and data symbol was marked.
    pub(crate) why_funcs: Vec<Why>,
    pub(crate) why_globals: Vec<Why>,
    pub(crate) why_data: Vec<Why>,
    /// Every reference found between live items, as `(from, to)` pairs of
    /// [`Live::node_id`]s (`from` is [`ROOT_NODE`] for a root). Recorded
    /// only for a report.
    pub(crate) edges: Vec<(u32, u32)>,
}

/// The source node of a root reference in [`Live::edges`].
pub(crate) const ROOT_NODE: u32 = u32::MAX;

impl Live {
    /// A dense id over functions, then globals, then data symbols.
    pub(crate) fn node_id(&self, item: Item) -> u32 {
        let nf = to_u32(self.funcs.len());
        let ng = to_u32(self.globals.len());
        match item {
            Item::Func(u) => u,
            Item::Global(u) => nf + u,
            Item::Data(s) => nf + ng + s,
        }
    }

    fn why_node(&self, w: Why) -> u32 {
        match w {
            Why::Func(u) => self.node_id(Item::Func(u)),
            Why::Global(u) => self.node_id(Item::Global(u)),
            Why::Data(s) => self.node_id(Item::Data(s)),
            _ => ROOT_NODE,
        }
    }
}

/// The first reason an item was found live: a root, or the item whose code,
/// data, or initial value refers to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Why {
    /// Not live.
    None,
    /// A kept export of the given input (index into its exports).
    Export(Which, u32),
    /// The start function.
    Start,
    /// An element segment item, which is a root under
    /// [`TableRoots::AllSlots`] and for program segments.
    TableSlot,
    /// An element segment's offset or item expression, or a table
    /// initialiser.
    ConstExpr,
    /// A data segment's offset expression.
    DataOffset,
    /// Static data that is always kept (no data symbol covers it, or the
    /// module has no data-level information), or a custom section.
    KeptData,
    /// A word of the program's static data that holds a runtime data address.
    ProgramData,
    /// Tree shaking is off.
    NoShake,
    /// Referred to by the code of this function (unified index).
    Func(u32),
    /// Referred to by the initial value of this global (unified index).
    Global(u32),
    /// Referred to by this runtime data symbol.
    Data(u32),
}

#[derive(Clone, Copy)]
pub(crate) enum Item {
    Func(u32),
    Global(u32),
    Data(u32),
}

/// An index found while scanning code or a constant expression, in the
/// scanned module's own index space.
enum Ref {
    Func(u32),
    Global(u32),
    Type(u32),
    /// An `i32.const` or `i64.const` operand.
    Const(u64),
}

fn scan_ops(
    mut r: OperatorsReader<'_>,
    mut f: impl FnMut(Ref),
) -> Result<(), wasmparser::BinaryReaderError> {
    while !r.eof() {
        match r.read()? {
            Operator::Call { function_index }
            | Operator::ReturnCall { function_index }
            | Operator::RefFunc { function_index } => f(Ref::Func(function_index)),
            Operator::GlobalGet { global_index } | Operator::GlobalSet { global_index } => {
                f(Ref::Global(global_index));
            }
            Operator::CallIndirect { type_index, .. }
            | Operator::ReturnCallIndirect { type_index, .. } => f(Ref::Type(type_index)),
            Operator::Block { blockty } | Operator::Loop { blockty } | Operator::If { blockty } => {
                if let BlockType::FuncType(t) = blockty {
                    f(Ref::Type(t));
                }
            }
            Operator::I32Const { value } => f(Ref::Const(u64::from(value.cast_unsigned()))),
            Operator::I64Const { value } => f(Ref::Const(value.cast_unsigned())),
            _ => {}
        }
    }
    Ok(())
}

struct Marker<'r, 'g> {
    live: Live,
    /// Items to scan, in breadth-first order so that the recorded reasons
    /// form shortest retention chains.
    work: std::collections::VecDeque<Item>,
    res: &'r Resolution,
    graph: Option<&'g DataGraph<'g>>,
    n_rt_funcs: u32,
    n_rt_globals: u32,
    /// The reason recorded for items marked next.
    cur: Why,
    scratch: Vec<u32>,
    /// Whether to record [`Live::edges`].
    record: bool,
    /// The data symbols that contain the value of one of the runtime's
    /// exported constant `i32` globals: the only runtime static data a
    /// program can be compiled against.
    exported_syms: rustc_hash::FxHashSet<u32>,
}

impl Marker<'_, '_> {
    fn edge(&mut self, to: Item) {
        if self.record {
            let e = (self.live.why_node(self.cur), self.live.node_id(to));
            self.live.edges.push(e);
        }
    }

    fn func(&mut self, u: u32) {
        self.edge(Item::Func(u));
        if !std::mem::replace(&mut self.live.funcs[u as usize], true) {
            self.live.why_funcs[u as usize] = self.cur;
            self.work.push_back(Item::Func(u));
        }
    }

    fn global(&mut self, u: u32) {
        self.edge(Item::Global(u));
        if !std::mem::replace(&mut self.live.globals[u as usize], true) {
            self.live.why_globals[u as usize] = self.cur;
            self.work.push_back(Item::Global(u));
        }
    }

    fn data(&mut self, s: u32) {
        if self.live.data.is_some() {
            self.edge(Item::Data(s));
        }
        if let Some(d) = self.live.data.as_mut()
            && !std::mem::replace(&mut d[s as usize], true)
        {
            self.live.why_data[s as usize] = self.cur;
            self.work.push_back(Item::Data(s));
        }
    }

    /// Marks the data symbols in [`Marker::exported_syms`] that contain
    /// address `v`, a constant in the program's code or data.
    fn program_address(&mut self, v: u64) {
        let (Some(g), Ok(v)) = (self.graph, u32::try_from(v)) else {
            return;
        };
        if self.exported_syms.is_empty() || v < g.range.0 || v >= g.range.1 {
            return;
        }
        let mut found = std::mem::take(&mut self.scratch);
        found.clear();
        g.covering(v, &mut found);
        for &s in &found {
            if self.exported_syms.contains(&s) {
                self.data(s);
            }
        }
        self.scratch = found;
    }

    /// Marks every runtime data symbol that contains address `v`.
    fn address(&mut self, v: u64) {
        let (Some(g), Ok(v)) = (self.graph, u32::try_from(v)) else {
            return;
        };
        let mut found = std::mem::take(&mut self.scratch);
        found.clear();
        g.covering(v, &mut found);
        for &s in &found {
            self.data(s);
        }
        self.scratch = found;
    }

    /// Marks a reference found in `which`'s code.
    fn mark(&mut self, which: Which, r: Ref) {
        match (which, r) {
            (Which::Runtime, Ref::Func(f)) => self.func(f),
            (Which::Program, Ref::Func(f)) => self.func(self.res.funcs[f as usize]),
            (Which::Runtime, Ref::Global(g)) => self.global(g),
            (Which::Program, Ref::Global(g)) => self.global(self.res.globals[g as usize]),
            (Which::Runtime, Ref::Type(t)) => self.live.rt_types[t as usize] = true,
            (Which::Program, Ref::Type(t)) => self.live.pr_types[t as usize] = true,
            // Runtime code obtains static addresses only through
            // relocations, which `DataGraph` records. Program code has no
            // relocations, and the only runtime addresses it can be compiled
            // against are the values of exported globals
            // (`RuntimeModuleInfo`); a constant that points into a data
            // symbol containing one of them (for example the worker's
            // address, or a field of the worker, compiled in as a constant)
            // keeps that symbol.
            (Which::Runtime, Ref::Const(_)) => {}
            (Which::Program, Ref::Const(v)) => self.program_address(v),
        }
    }

    fn split(&self, u: u32, is_func: bool) -> (Which, u32) {
        let n = if is_func {
            self.n_rt_funcs
        } else {
            self.n_rt_globals
        };
        match u.checked_sub(n) {
            None => (Which::Runtime, u),
            Some(i) => (Which::Program, i),
        }
    }
}

fn scan_expr(m: &mut Marker<'_, '_>, which: Which, e: &ConstExpr<'_>) -> Result<(), LinkError> {
    scan_ops(e.get_operators_reader(), |r| m.mark(which, r)).map_err(internal)
}

#[allow(clippy::too_many_lines)]
fn reachability(
    rt: &ParsedModule<'_>,
    pr: &ParsedModule<'_>,
    res: &Resolution,
    options: &LinkOptions,
    refs: Option<&TableRefs<'_>>,
    record: bool,
) -> Result<Live, LinkError> {
    let n_rt_funcs = rt.num_funcs();
    let n_rt_globals = rt.num_globals();
    let n_funcs = (n_rt_funcs as usize) + pr.bodies.len();
    let n_globals = (n_rt_globals as usize) + pr.globals.len();
    let graph = refs.and_then(|r| r.data.as_ref());
    let n_data = graph.map_or(0, |g| g.syms.len());
    let mut m = Marker {
        live: Live {
            funcs: vec![false; n_funcs],
            globals: vec![false; n_globals],
            rt_types: vec![false; rt.types.len()],
            pr_types: vec![false; pr.types.len()],
            data: graph.map(|_| vec![false; n_data]),
            why_funcs: vec![Why::None; n_funcs],
            why_globals: vec![Why::None; n_globals],
            why_data: vec![Why::None; n_data],
            edges: Vec::new(),
        },
        work: std::collections::VecDeque::new(),
        res,
        graph,
        n_rt_funcs,
        n_rt_globals,
        cur: Why::None,
        scratch: Vec::new(),
        record,
        exported_syms: rustc_hash::FxHashSet::default(),
    };
    if let Some(g) = graph {
        let mut found = Vec::new();
        for e in &rt.exports {
            if e.kind != ExternalKind::Global {
                continue;
            }
            let Some(v) = e
                .index
                .checked_sub(rt.num_global_imports)
                .and_then(|i| rt.globals.get(i as usize))
                .and_then(|d| rt.eval_i32(&d.init))
            else {
                continue;
            };
            g.covering(v.cast_unsigned(), &mut found);
        }
        m.exported_syms.extend(found);
    }

    // Exports.
    for name in &options.exports.names {
        if rt.export(name).is_none() && pr.export(name).is_none() {
            return Err(LinkError::MissingExport(name.clone()));
        }
    }
    for (which, module) in [(Which::Runtime, rt), (Which::Program, pr)] {
        for (i, e) in module.exports.iter().enumerate() {
            if !options.exports.keeps(e.name) {
                continue;
            }
            m.cur = Why::Export(which, to_u32(i));
            match e.kind {
                ExternalKind::Func => m.mark(which, Ref::Func(e.index)),
                ExternalKind::Global => m.mark(which, Ref::Global(e.index)),
                _ => {}
            }
        }
        if let Some(s) = module.start {
            m.cur = Why::Start;
            m.mark(which, Ref::Func(s));
        }
        // Element segments: offsets, expressions, and (unless refined)
        // function items.
        for e in &module.elements {
            let refined = which == Which::Runtime
                && refs.is_some()
                && matches!(e.kind, ElementKind::Active { .. });
            m.cur = Why::ConstExpr;
            if let ElementKind::Active { offset_expr, .. } = &e.kind {
                scan_expr(&mut m, which, offset_expr)?;
            }
            if matches!(e.kind, ElementKind::Declared) {
                continue;
            }
            match &e.items {
                ElementItems::Functions(fs) => {
                    if !refined {
                        m.cur = Why::TableSlot;
                        for f in fs.clone() {
                            m.mark(which, Ref::Func(f.map_err(internal)?));
                        }
                    }
                }
                ElementItems::Expressions(_, xs) => {
                    for x in xs.clone() {
                        scan_expr(&mut m, which, &x.map_err(internal)?)?;
                    }
                }
            }
        }
        m.cur = Why::DataOffset;
        for d in &module.data {
            if let DataKind::Active { offset_expr, .. } = &d.kind {
                scan_expr(&mut m, which, offset_expr)?;
            }
        }
        m.cur = Why::ConstExpr;
        for t in &module.tables {
            if let TableInit::Expr(e) = &t.init {
                scan_expr(&mut m, which, e)?;
            }
        }
    }
    if let Some(refs) = refs {
        m.cur = Why::KeptData;
        for &f in &refs.data_roots {
            m.func(f);
        }
        if let Some(g) = graph {
            for &s in &g.root_syms {
                m.data(s);
            }
        }
    }
    // Words of the program's static data that hold runtime data addresses
    // (values of exported globals, as for constants in program code).
    if graph.is_some() && !m.exported_syms.is_empty() {
        m.cur = Why::ProgramData;
        for d in &pr.data {
            let DataKind::Active { offset_expr, .. } = &d.kind else {
                continue;
            };
            let Some(base) = pr.eval_i32(offset_expr) else {
                continue;
            };
            let base = base.cast_unsigned();
            let skip = (4 - (base % 4)) % 4;
            for w in d
                .data
                .get(skip as usize..)
                .unwrap_or(&[])
                .as_chunks::<4>()
                .0
            {
                let v = u32::from_le_bytes(*w);
                m.program_address(u64::from(v));
            }
        }
    }
    if !options.tree_shake {
        m.cur = Why::NoShake;
        for u in 0..to_u32(n_funcs) {
            m.func(u);
        }
        for u in 0..to_u32(n_globals) {
            m.global(u);
        }
        for s in 0..to_u32(n_data) {
            m.data(s);
        }
    }

    while let Some(item) = m.work.pop_front() {
        match item {
            Item::Func(u) => {
                m.cur = Why::Func(u);
                let (which, f) = m.split(u, true);
                let module = match which {
                    Which::Runtime => rt,
                    Which::Program => pr,
                };
                let local = match which {
                    Which::Runtime => f,
                    Which::Program => pr.num_func_imports + f,
                };
                m.mark(which, Ref::Type(module.func_types[local as usize]));
                if let Some(body) = module.body(local) {
                    let ops = body.get_operators_reader().map_err(internal)?;
                    scan_ops(ops, |r| m.mark(which, r)).map_err(internal)?;
                }
                if which == Which::Runtime
                    && let Some(refs) = refs
                {
                    if let Some(targets) = refs.code_refs.get(&f) {
                        for &t in targets {
                            m.func(t);
                        }
                    }
                    if let Some(targets) = graph.and_then(|g| g.code_data.get(&f)) {
                        for &s in targets {
                            m.data(s);
                        }
                    }
                }
            }
            Item::Global(u) => {
                m.cur = Why::Global(u);
                let (which, g) = m.split(u, false);
                let module = match which {
                    Which::Runtime => rt,
                    Which::Program => pr,
                };
                let def = match which {
                    Which::Runtime => g.checked_sub(rt.num_global_imports),
                    Which::Program => Some(g),
                };
                if let Some(d) = def {
                    let init = module.globals[d as usize].init.clone();
                    // A runtime global's initial value may be a static
                    // address (an exported data symbol such as the worker,
                    // or the stack pointer); keep the data it points into.
                    if which == Which::Runtime {
                        let mut consts = Vec::new();
                        scan_ops(init.get_operators_reader(), |r| {
                            if let Ref::Const(v) = r {
                                consts.push(v);
                            }
                        })
                        .map_err(internal)?;
                        for v in consts {
                            m.address(v);
                        }
                    }
                    scan_expr(&mut m, which, &init)?;
                }
            }
            Item::Data(s) => {
                m.cur = Why::Data(s);
                let g = graph.expect("data items need a data graph");
                for &f in &g.sym_funcs[s as usize] {
                    m.func(f);
                }
                for &t in &g.sym_data[s as usize] {
                    m.data(t);
                }
            }
        }
    }
    Ok(m.live)
}

/// How one runtime data segment is written: the segment index and, if it
/// is rewritten, the `(address, bytes)` pieces it becomes. `None` keeps the
/// segment as it is.
pub(crate) struct DataPlan {
    pub(crate) segment: usize,
    pub(crate) pieces: Option<Vec<(u32, Vec<u8>)>>,
}

impl DataPlan {
    /// Number of output segments.
    pub(crate) fn count(&self) -> usize {
        self.pieces.as_ref().map_or(1, Vec::len)
    }

    /// Number of stored bytes.
    pub(crate) fn stored_bytes(&self, rt: &ParsedModule<'_>) -> usize {
        self.pieces.as_ref().map_or_else(
            || rt.data[self.segment].data.len(),
            |p| p.iter().map(|(_, b)| b.len()).sum(),
        )
    }
}

/// A run of zero bytes at least this long ends a data segment piece. A
/// piece costs about eight bytes of header, so shorter runs stay inline.
const ZERO_GAP: usize = 16;

/// Plans the runtime's data segments. With data-level liveness, the bytes of
/// data symbols that are not live (and that no live symbol overlaps) are
/// zeroed, and each active segment is split at runs of zeros, which the
/// zero-initialised memory already holds. Without it, segments are kept as
/// they are.
fn plan_rt_data(
    rt: &ParsedModule<'_>,
    pr: &ParsedModule<'_>,
    graph: Option<&DataGraph<'_>>,
    live_set: &Live,
) -> Vec<DataPlan> {
    let live = live_set.data.as_deref();
    let keep = |i: usize| DataPlan {
        segment: i,
        pieces: None,
    };
    let (Some(graph), Some(live)) = (graph, live) else {
        return (0..rt.data.len()).map(keep).collect();
    };
    // Splitting relies on the memory starting zeroed, which holds for a
    // memory the module defines, and on segments not overlapping, so that
    // dropping zeros does not expose an earlier segment's bytes.
    let defined_memory = rt.num_memory_imports == 0 && pr.num_memory_imports <= 1;
    let mut ranges: Vec<(u64, u64)> = Vec::new();
    for m in [rt, pr] {
        for d in &m.data {
            if let DataKind::Active { offset_expr, .. } = &d.kind
                && let Some(a) = m.eval_i32(offset_expr)
            {
                let a = u64::from(a.cast_unsigned());
                ranges.push((a, a + d.data.len() as u64));
            }
        }
    }
    ranges.sort_unstable();
    let disjoint = ranges.windows(2).all(|w| w[0].1 <= w[1].0);
    let split = defined_memory && disjoint;

    let mut plans = Vec::new();
    for (i, d) in rt.data.iter().enumerate() {
        let base = match &d.kind {
            DataKind::Active { offset_expr, .. } => rt.eval_i32(offset_expr),
            DataKind::Passive => None,
        };
        let Some(base) = base.map(i32::cast_unsigned) else {
            plans.push(keep(i));
            continue;
        };
        let mut bytes = d.data.to_vec();
        let end = base + to_u32(bytes.len());
        // 1 for bytes that only dead symbols cover.
        let mut dead = vec![0u8; bytes.len()];
        for pass_live in [false, true] {
            for (s, sym) in graph.syms.iter().enumerate() {
                if live[s] != pass_live || sym.size == 0 || sym.start >= end || sym.end() <= base {
                    continue;
                }
                let lo = (sym.start.max(base) - base) as usize;
                let hi = (sym.end().min(end) - base) as usize;
                dead[lo..hi].fill(u8::from(!pass_live));
            }
        }
        for (b, &x) in bytes.iter_mut().zip(&dead) {
            if x == 1 {
                *b = 0;
            }
        }
        // Weak references to removed functions become null.
        for &(addr, f) in &graph.weak_slots {
            if !live_set.funcs[f as usize] && addr >= base && addr + 4 <= end {
                let at = (addr - base) as usize;
                bytes[at..at + 4].fill(0);
            }
        }
        let pieces = if split {
            split_zeros(base, &bytes)
        } else {
            vec![(base, bytes)]
        };
        plans.push(DataPlan {
            segment: i,
            pieces: Some(pieces),
        });
    }
    plans
}

/// Splits `bytes` (at address `base`) into pieces without leading or
/// trailing zeros and without inner zero runs of [`ZERO_GAP`] bytes or more.
fn split_zeros(base: u32, bytes: &[u8]) -> Vec<(u32, Vec<u8>)> {
    let mut pieces = Vec::new();
    let mut i = 0;
    let n = bytes.len();
    while i < n {
        while i < n && bytes[i] == 0 {
            i += 1;
        }
        if i == n {
            break;
        }
        let start = i;
        let mut last_nonzero = i;
        let mut zeros = 0;
        while i < n {
            if bytes[i] == 0 {
                zeros += 1;
                if zeros >= ZERO_GAP {
                    break;
                }
            } else {
                zeros = 0;
                last_nonzero = i;
            }
            i += 1;
        }
        pieces.push((base + to_u32(start), bytes[start..=last_nonzero].to_vec()));
    }
    pieces
}

/// For each runtime element segment, the pieces it is encoded as: `(offset
/// delta, first item, item count)`. Only active function segments under
/// [`TableRoots::Relocations`] are split; other segments are one piece
/// covering all items. An empty list means no live items remain.
fn plan_rt_elements(
    rt: &ParsedModule<'_>,
    live: &Live,
    refined: bool,
) -> Vec<Vec<(u32, u32, u32)>> {
    rt.elements
        .iter()
        .map(|e| {
            let n = match &e.items {
                ElementItems::Functions(f) => f.count(),
                ElementItems::Expressions(_, x) => x.count(),
            };
            let split = refined
                && matches!(e.kind, ElementKind::Active { .. })
                && matches!(e.items, ElementItems::Functions(_));
            if !split {
                return vec![(0, 0, n)];
            }
            let ElementItems::Functions(fs) = &e.items else {
                unreachable!()
            };
            let items: Vec<u32> = fs.clone().into_iter().map(|f| f.unwrap_or(0)).collect();
            let mut pieces: Vec<(u32, u32, u32)> = Vec::new();
            for (i, &f) in items.iter().enumerate() {
                if !live.funcs[f as usize] {
                    continue;
                }
                let i = to_u32(i);
                match pieces.last_mut() {
                    Some((_, first, len)) if *first + *len == i => *len += 1,
                    _ => pieces.push((i, i, 1)),
                }
            }
            pieces
        })
        .collect()
}

/// Encodes one element segment (split into `pieces` for a refined runtime
/// segment) and returns the number of slots left empty.
fn encode_element(
    out: &mut ElementSection,
    e: &wasmparser::Element<'_>,
    pieces: Option<&[(u32, u32, u32)]>,
    map: &mut Remap,
) -> Result<u32, LinkError> {
    let (funcs, exprs): (Vec<u32>, Vec<EncConstExpr>) = match &e.items {
        ElementItems::Functions(fs) => {
            let mut v = Vec::new();
            for f in fs.clone() {
                v.push(f.map_err(internal)?);
            }
            (v, Vec::new())
        }
        ElementItems::Expressions(_, xs) => {
            let mut v = Vec::new();
            for x in xs.clone() {
                v.push(map.const_expr(x.map_err(internal)?).map_err(internal)?);
            }
            (Vec::new(), v)
        }
    };
    let total = match &e.items {
        ElementItems::Functions(_) => to_u32(funcs.len()),
        ElementItems::Expressions(..) => to_u32(exprs.len()),
    };
    let elements_for =
        |map: &mut Remap, first: u32, len: u32| -> Result<Elements<'static>, LinkError> {
            match &e.items {
                ElementItems::Functions(_) => {
                    let mut v = Vec::new();
                    for &f in &funcs[first as usize..(first + len) as usize] {
                        v.push(map.function_index(f).map_err(internal)?);
                    }
                    Ok(Elements::Functions(Cow::Owned(v)))
                }
                ElementItems::Expressions(t, _) => Ok(Elements::Expressions(
                    RoundtripReencoder.ref_type(*t).map_err(internal)?,
                    Cow::Owned(exprs[first as usize..(first + len) as usize].to_vec()),
                )),
            }
        };
    match &e.kind {
        ElementKind::Passive => {
            let els = elements_for(map, 0, total)?;
            out.passive(els);
            Ok(0)
        }
        ElementKind::Declared => {
            // Declarations only license `ref.func`; keep the live ones.
            let ElementItems::Functions(_) = &e.items else {
                let els = elements_for(map, 0, total)?;
                out.declared(els);
                return Ok(0);
            };
            let kept: Vec<u32> = funcs
                .iter()
                .filter_map(|&f| map.funcs.get(f as usize).copied().flatten())
                .collect();
            out.declared(Elements::Functions(Cow::Owned(kept)));
            Ok(0)
        }
        ElementKind::Active {
            table_index,
            offset_expr,
        } => {
            let table = table_index
                .map(|t| map.table_index(t))
                .transpose()
                .map_err(internal)?;
            let whole = [(0, 0, total)];
            // A segment whose items were all removed is kept with no items,
            // so that element segment indices stay one per input segment.
            let empty = [(0, 0, 0)];
            let pieces = match pieces {
                None => &whole[..],
                Some([]) => &empty[..],
                Some(p) => p,
            };
            if pieces == whole {
                let off = map.const_expr(offset_expr.clone()).map_err(internal)?;
                let els = elements_for(map, 0, total)?;
                out.active(table, &off, els);
                return Ok(0);
            }
            let base = Remap::eval_base(offset_expr)?;
            let mut kept = 0;
            for &(delta, first, len) in pieces {
                let off = EncConstExpr::i32_const(base.wrapping_add(delta.cast_signed()));
                let els = elements_for(map, first, len)?;
                out.active(table, &off, els);
                kept += len;
            }
            Ok(total - kept)
        }
    }
}

/// Index maps from one input module to the output.
pub(crate) struct Remap {
    funcs: Vec<Option<u32>>,
    globals: Vec<Option<u32>>,
    types: Vec<Option<u32>>,
    tables: Vec<u32>,
    memories: Vec<u32>,
    data: Vec<u32>,
    elems: Vec<u32>,
}

impl Remap {
    fn eval_base(e: &ConstExpr<'_>) -> Result<i32, LinkError> {
        let mut r = e.get_operators_reader();
        match r.read().map_err(internal)? {
            Operator::I32Const { value } => Ok(value),
            _ => Err(LinkError::Unsupported {
                which: Which::Runtime,
                message: "an element segment whose offset is not an `i32.const`".into(),
            }),
        }
    }
}

fn lookup(v: &[Option<u32>], i: u32, what: &str) -> Result<u32, ReencodeError<String>> {
    v.get(i as usize)
        .copied()
        .flatten()
        .ok_or_else(|| ReencodeError::UserError(format!("{what} {i} is not in the output")))
}

impl Reencode for Remap {
    type Error = String;

    fn function_index(&mut self, func: u32) -> Result<u32, ReencodeError<String>> {
        lookup(&self.funcs, func, "function")
    }

    fn global_index(&mut self, global: u32) -> Result<u32, ReencodeError<String>> {
        lookup(&self.globals, global, "global")
    }

    fn type_index(&mut self, ty: u32) -> Result<u32, ReencodeError<String>> {
        lookup(&self.types, ty, "type")
    }

    fn table_index(&mut self, table: u32) -> Result<u32, ReencodeError<String>> {
        self.tables
            .get(table as usize)
            .copied()
            .ok_or_else(|| ReencodeError::UserError(format!("table {table} is not in the output")))
    }

    fn memory_index(&mut self, memory: u32) -> Result<u32, ReencodeError<String>> {
        self.memories.get(memory as usize).copied().ok_or_else(|| {
            ReencodeError::UserError(format!("memory {memory} is not in the output"))
        })
    }

    fn data_index(&mut self, data: u32) -> Result<u32, ReencodeError<String>> {
        self.data
            .get(data as usize)
            .copied()
            .ok_or_else(|| ReencodeError::UserError(format!("data {data} is not in the output")))
    }

    fn element_index(&mut self, element: u32) -> Result<u32, ReencodeError<String>> {
        self.elems.get(element as usize).copied().ok_or_else(|| {
            ReencodeError::UserError(format!("element segment {element} is not in the output"))
        })
    }
}

/// Collects one name map, remapped and sorted by new index.
fn collect_names<'a>(
    out: &mut Vec<(u32, &'a str)>,
    map: wasmparser::NameMap<'a>,
    remap: impl Fn(u32) -> Option<u32>,
) -> Result<(), wasmparser::BinaryReaderError> {
    for n in map {
        let n = n?;
        if let Some(i) = remap(n.index) {
            out.push((i, n.name));
        }
    }
    Ok(())
}

fn to_name_map(mut v: Vec<(u32, &str)>) -> NameMap {
    v.sort_by_key(|&(i, _)| i);
    v.dedup_by_key(|&mut (i, _)| i);
    let mut m = NameMap::new();
    for (i, n) in v {
        m.append(i, n);
    }
    m
}

/// Builds the output `name` section: module, function, local, global, data,
/// and element names of both inputs at their new indices.
fn build_names(
    rt: &ParsedModule<'_>,
    pr: &ParsedModule<'_>,
    rt_map: &Remap,
    pr_map: &Remap,
) -> Result<NameSection, LinkError> {
    let mut module_name: Option<&str> = None;
    let mut funcs = Vec::new();
    let mut globals = Vec::new();
    let mut data = Vec::new();
    let mut elems = Vec::new();
    let mut locals: Vec<(u32, NameMap)> = Vec::new();
    for (m, map, which) in [(rt, rt_map, Which::Runtime), (pr, pr_map, Which::Program)] {
        let Some((bytes, offset)) = m.name_section else {
            continue;
        };
        // Input validation does not check custom sections, so a malformed
        // name section is an input error.
        let bad = |e: wasmparser::BinaryReaderError| LinkError::InvalidInput {
            which,
            message: format!("name section: {e}"),
        };
        for sub in NameSectionReader::new(BinaryReader::new(bytes, offset)) {
            match sub.map_err(bad)? {
                Name::Module { name, .. } => {
                    module_name.get_or_insert(name);
                }
                Name::Function(n) => {
                    collect_names(&mut funcs, n, |i| {
                        map.funcs.get(i as usize).copied().flatten()
                    })
                    .map_err(bad)?;
                }
                Name::Global(n) => collect_names(&mut globals, n, |i| {
                    map.globals.get(i as usize).copied().flatten()
                })
                .map_err(bad)?,
                Name::Data(n) => {
                    collect_names(&mut data, n, |i| map.data.get(i as usize).copied())
                        .map_err(bad)?;
                }
                Name::Element(n) => {
                    collect_names(&mut elems, n, |i| map.elems.get(i as usize).copied())
                        .map_err(bad)?;
                }
                Name::Local(n) => {
                    for f in n {
                        let f = f.map_err(bad)?;
                        if let Some(i) = map.funcs.get(f.index as usize).copied().flatten() {
                            let mut v = Vec::new();
                            collect_names(&mut v, f.names, Some).map_err(bad)?;
                            locals.push((i, to_name_map(v)));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    let mut names = NameSection::new();
    if let Some(n) = module_name {
        names.module(n);
    }
    names.functions(&to_name_map(funcs));
    if !locals.is_empty() {
        locals.sort_by_key(|(i, _)| *i);
        locals.dedup_by_key(|(i, _)| *i);
        let mut ind = IndirectNameMap::new();
        for (i, m) in &locals {
            ind.append(*i, m);
        }
        names.locals(&ind);
    }
    if !globals.is_empty() {
        names.globals(&to_name_map(globals));
    }
    if !elems.is_empty() {
        names.elements(&to_name_map(elems));
    }
    if !data.is_empty() {
        names.data(&to_name_map(data));
    }
    Ok(names)
}
