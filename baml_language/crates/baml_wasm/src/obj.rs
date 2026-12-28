//! Standard WebAssembly Relocatable Object File (`.o`, linking v2) encoder.
//!
//! Emits a relocatable `.o` file directly linkable by `wasm-ld` / `baml-lld`
//! (`-flavor wasm --gc-sections`) alongside `libbex2_wasm_runtime.a`,
//! `libstd_*.a`, and optional BEP-092 `libbaml_native_umbrella.a`.
//!
//! Specification: WebAssembly Tool Conventions — Linking v2 (`linking`,
//! `reloc.CODE`, `reloc.DATA`).

use rustc_hash::FxHashMap;
use wasm_encoder::{
    CodeSection, CustomSection, DataCountSection, DataSection, EntityType, FunctionSection,
    ImportSection, Instruction, MemoryType, Module, RefType, TableType, TypeSection, ValType,
};

use crate::{
    config::{RuntimeConfig, WorkerAddr},
    error::EmitError,
    ir::{FuncId, Inst, TypeId},
    module::{DataReloc, DataSegment, DefinedFunc, ImportedFunc},
    util::{to_u32, write_sleb128, write_sleb128_5, write_uleb128, write_uleb128_5},
};

// WebAssembly relocation types (Tool Conventions — Linking v2).
const R_WASM_FUNCTION_INDEX_LEB: u8 = 0;
const R_WASM_TABLE_INDEX_SLEB: u8 = 1;
const R_WASM_TABLE_INDEX_I32: u8 = 2;
const R_WASM_MEMORY_ADDR_SLEB: u8 = 4;
const R_WASM_MEMORY_ADDR_I32: u8 = 5;
const R_WASM_TYPE_INDEX_LEB: u8 = 6;
const R_WASM_TABLE_NUMBER_LEB: u8 = 20;

// Linking subsection IDs.
const WASM_SEGMENT_INFO: u8 = 5;
const WASM_SYMBOL_TABLE: u8 = 8;

// Symbol table entry kinds.
const SYMTAB_FUNCTION: u8 = 0;
const SYMTAB_DATA: u8 = 1;
const SYMTAB_TABLE: u8 = 5;

// Symbol flags.
const WASM_SYM_BINDING_LOCAL: u32 = 0x02;
const WASM_SYM_UNDEFINED: u32 = 0x10;
const WASM_SYM_EXPORTED: u32 = 0x20;
const WASM_SYM_EXPLICIT_NAME: u32 = 0x40;
const WASM_SYM_NO_STRIP: u32 = 0x80;

#[derive(Clone, Debug)]
struct RelocEntry {
    kind: u8,
    offset: u32,
    index: u32,
    addend: Option<i32>,
}

enum SymEntry {
    Function {
        flags: u32,
        func_index: u32,
        name: Option<String>,
    },
    DataDefined {
        flags: u32,
        name: String,
        seg_index: u32,
        offset: u32,
        size: u32,
    },
    DataUndefined {
        flags: u32,
        name: String,
    },
    Table {
        flags: u32,
        table_index: u32,
        name: String,
    },
}

/// Inputs extracted from `ModuleBuilder` for relocatable `.o` emission.
pub(crate) struct ObjectInput<'a> {
    pub(crate) config: &'a RuntimeConfig,
    pub(crate) types: &'a [(Vec<ValType>, Vec<ValType>)],
    pub(crate) imports: &'a [ImportedFunc],
    pub(crate) defined: &'a [DefinedFunc],
    pub(crate) exported_funcs: &'a FxHashMap<FuncId, crate::module::FuncExport>,
    pub(crate) segments: &'a [DataSegment],
}

/// Encodes a standard relocatable WebAssembly `.o` file.
#[allow(clippy::too_many_lines)]
pub(crate) fn encode_object(input: &ObjectInput<'_>) -> Result<Vec<u8>, EmitError> {
    // Validate all segment alignments before emitting (WASM_SEGMENT_INFO stores
    // alignment as `log2(align)`, so non-power-of-two alignments cannot be represented).
    for seg in input.segments {
        let align = seg.align.max(1);
        if !align.is_power_of_two() {
            return Err(EmitError::Module(format!(
                "data segment `{}` alignment {align} is not a power of two",
                seg.name
            )));
        }
    }

    let mut syms: Vec<SymEntry> = Vec::new();
    let mut non_local_syms: rustc_hash::FxHashSet<String> = rustc_hash::FxHashSet::default();
    let mut register_non_local = |name: &str| -> Result<(), EmitError> {
        if !non_local_syms.insert(name.to_string()) {
            return Err(EmitError::Module(format!(
                "duplicate non-local symbol name `{name}` in relocatable object"
            )));
        }
        Ok(())
    };
    let num_imports = to_u32(input.imports.len());

    // 1. Register function symbols (imports first, then defined functions).
    //    `func_sym[func_id.index()]` = symbol table index.
    let total_funcs = input.imports.len() + input.defined.len();
    let mut func_sym: Vec<u32> = Vec::with_capacity(total_funcs);
    for (i, imp) in input.imports.iter().enumerate() {
        register_non_local(&imp.name)?;
        let sym_idx = to_u32(syms.len());
        syms.push(SymEntry::Function {
            flags: WASM_SYM_UNDEFINED,
            func_index: to_u32(i),
            name: Some(imp.name.clone()),
        });
        func_sym.push(sym_idx);
    }
    for (i, df) in input.defined.iter().enumerate() {
        let func_idx = num_imports + to_u32(i);
        let fid = FuncId(func_idx);
        let sym_idx = to_u32(syms.len());
        if let Some(export) = input.exported_funcs.get(&fid) {
            register_non_local(&export.name)?;
            let flags = if export.public_export {
                WASM_SYM_EXPORTED | WASM_SYM_NO_STRIP
            } else {
                WASM_SYM_NO_STRIP
            };
            syms.push(SymEntry::Function {
                flags,
                func_index: func_idx,
                name: Some(export.name.clone()),
            });
        } else {
            syms.push(SymEntry::Function {
                flags: WASM_SYM_BINDING_LOCAL | WASM_SYM_EXPLICIT_NAME,
                func_index: func_idx,
                name: Some(df.name.clone()),
            });
        }
        func_sym.push(sym_idx);
    }

    // 2. Register table 0 symbol (`__indirect_function_table`).
    register_non_local(&input.config.table_import.name)?;
    let table_sym = to_u32(syms.len());
    syms.push(SymEntry::Table {
        flags: WASM_SYM_UNDEFINED | WASM_SYM_NO_STRIP,
        table_index: 0,
        name: input.config.table_import.name.clone(),
    });

    // 3. Register defined data segment symbols & any exported symbols inside segments.
    //    `seg_sym[seg_idx]` = local symbol at offset 0 of that segment.
    let mut seg_sym: Vec<u32> = Vec::with_capacity(input.segments.len());
    let mut named_data_syms: FxHashMap<String, u32> = FxHashMap::default();
    for (si, seg) in input.segments.iter().enumerate() {
        let s_idx = to_u32(syms.len());
        syms.push(SymEntry::DataDefined {
            flags: WASM_SYM_BINDING_LOCAL,
            name: format!(".Lseg_{si}"),
            seg_index: to_u32(si),
            offset: 0,
            size: to_u32(seg.bytes.len()),
        });
        seg_sym.push(s_idx);

        for sym in &seg.exported_symbols {
            register_non_local(&sym.name)?;
            let exp_idx = to_u32(syms.len());
            let flags = if sym.no_strip { WASM_SYM_NO_STRIP } else { 0 };
            syms.push(SymEntry::DataDefined {
                flags,
                name: sym.name.clone(),
                seg_index: to_u32(si),
                offset: sym.offset,
                size: sym.size,
            });
            named_data_syms.insert(sym.name.clone(), exp_idx);
        }
    }

    // Helper to look up or lazily create an undefined data symbol (e.g. `BAML_WASM_WORKER`).
    let mut get_or_add_data_sym = |name: &str| -> Result<u32, EmitError> {
        if let Some(&idx) = named_data_syms.get(name) {
            return Ok(idx);
        }
        register_non_local(name)?;
        let idx = to_u32(syms.len());
        syms.push(SymEntry::DataUndefined {
            flags: WASM_SYM_UNDEFINED,
            name: name.to_string(),
        });
        named_data_syms.insert(name.to_string(), idx);
        Ok(idx)
    };

    // Pre-register worker data symbol if configured.
    let worker_data_sym = match &input.config.worker {
        WorkerAddr::DataSymbol(name) => Some(get_or_add_data_sym(name)?),
        WorkerAddr::Constant(_) => None,
        WorkerAddr::ImportedGlobal(_) => {
            return Err(EmitError::Module(
                "relocatable .o mode requires WorkerAddr::DataSymbol or Constant".into(),
            ));
        }
    };

    // Pre-scan code & data relocations for any additional external data symbols.
    for df in input.defined {
        for inst in &df.body {
            if let Inst::DataSymAddr { symbol, .. } = inst {
                let _ = get_or_add_data_sym(symbol)?;
            }
        }
    }
    for seg in input.segments {
        for r in &seg.relocs {
            if let DataReloc::DataSymAddr { symbol, .. } = r {
                let _ = get_or_add_data_sym(symbol)?;
            }
        }
    }

    // 4. Build standard sections while tracking exact section indices!
    let mut module = Module::new();
    let mut section_count = 0u32;

    // Section: Type
    let mut type_sec = TypeSection::new();
    for (params, results) in input.types {
        type_sec
            .ty()
            .function(params.iter().copied(), results.iter().copied());
    }
    module.section(&type_sec);
    section_count += 1;

    // Section: Import (memory, table, imported functions)
    let mut import_sec = ImportSection::new();
    import_sec.import(
        &input.config.memory_import.module,
        &input.config.memory_import.name,
        EntityType::Memory(MemoryType {
            minimum: 0,
            maximum: None,
            memory64: false,
            shared: false,
            page_size_log2: None,
        }),
    );
    import_sec.import(
        &input.config.table_import.module,
        &input.config.table_import.name,
        EntityType::Table(TableType {
            element_type: RefType::FUNCREF,
            minimum: 0,
            maximum: None,
            table64: false,
            shared: false,
        }),
    );
    for imp in input.imports {
        import_sec.import(&imp.module, &imp.name, EntityType::Function(imp.ty.index()));
    }
    module.section(&import_sec);
    section_count += 1;

    // Section: Function
    let mut func_sec = FunctionSection::new();
    for df in input.defined {
        func_sec.function(df.ty.index());
    }
    module.section(&func_sec);
    section_count += 1;

    // Section: DataCount (must precede Code)
    if !input.segments.is_empty() {
        let dc_sec = DataCountSection {
            count: to_u32(input.segments.len()),
        };
        module.section(&dc_sec);
        section_count += 1;
    }

    // Section: Code (encode manually into payload so every reloc offset is exact!)
    let code_section_index = section_count;
    let mut code_payload = Vec::new();
    let mut code_relocs: Vec<RelocEntry> = Vec::new();
    write_uleb128(&mut code_payload, to_u32(input.defined.len()));

    for df in input.defined {
        let mut body = Vec::new();
        // Run-length encode extra locals.
        let mut runs: Vec<(u32, ValType)> = Vec::new();
        for &ty in &df.extra_locals {
            if let Some(last) = runs.last_mut()
                && last.1 == ty
            {
                last.0 += 1;
            } else {
                runs.push((1, ty));
            }
        }
        write_uleb128(&mut body, to_u32(runs.len()));
        for (count, ty) in runs {
            write_uleb128(&mut body, count);
            wasm_encoder::Encode::encode(&ty, &mut body);
        }

        // Encode instructions, recording body-relative relocations.
        let mut body_relocs: Vec<RelocEntry> = Vec::new();
        for inst in &df.body {
            encode_relocatable_inst(
                inst,
                &mut body,
                &mut body_relocs,
                &func_sym,
                table_sym,
                &seg_sym,
                &named_data_syms,
                worker_data_sym,
                input.config,
            );
        }
        // Function end opcode (`0x0B`).
        body.push(0x0B);

        // Append body length + body bytes to `code_payload`, rebasing reloc offsets.
        write_uleb128(&mut code_payload, to_u32(body.len()));
        let body_start = to_u32(code_payload.len());
        for mut r in body_relocs {
            r.offset += body_start;
            code_relocs.push(r);
        }
        code_payload.extend_from_slice(&body);
    }

    // Emit raw Code section (`SectionId::Code = 10`).
    let _ = CodeSection::new(); // keep import checked
    module.section(&wasm_encoder::RawSection {
        id: wasm_encoder::SectionId::Code as u8,
        data: &code_payload,
    });
    section_count += 1;

    // Section: Data (encode manually so reloc.DATA offsets are byte-exact!)
    let mut data_section_index = None;
    let mut data_relocs: Vec<RelocEntry> = Vec::new();
    if !input.segments.is_empty() {
        data_section_index = Some(section_count);
        let mut data_payload = Vec::new();
        write_uleb128(&mut data_payload, to_u32(input.segments.len()));

        let mut vaddr = 0u32;
        for seg in input.segments {
            let align = seg.align.max(1);
            if !align.is_power_of_two() {
                return Err(EmitError::Module(format!(
                    "data segment `{}` alignment {align} is not a power of two",
                    seg.name
                )));
            }
            vaddr = vaddr.checked_next_multiple_of(align).ok_or_else(|| {
                EmitError::Module(format!(
                    "data segment `{}` alignment {align} overflows 4 GiB object layout",
                    seg.name
                ))
            })?;
            // Active segment for memory 0: flag 0, i32.const vaddr, end (0x0B).
            data_payload.push(0x00);
            data_payload.push(0x41);
            write_sleb128(&mut data_payload, vaddr.cast_signed());
            data_payload.push(0x0B);
            write_uleb128(&mut data_payload, to_u32(seg.bytes.len()));
            let bytes_start = to_u32(data_payload.len());
            data_payload.extend_from_slice(&seg.bytes);

            for r in &seg.relocs {
                match r {
                    DataReloc::DataAddr { at, target, addend } => {
                        data_relocs.push(RelocEntry {
                            kind: R_WASM_MEMORY_ADDR_I32,
                            offset: bytes_start + *at,
                            index: seg_sym[target.index() as usize],
                            addend: Some(addend.cast_signed()),
                        });
                    }
                    DataReloc::DataSymAddr { at, symbol, addend } => {
                        data_relocs.push(RelocEntry {
                            kind: R_WASM_MEMORY_ADDR_I32,
                            offset: bytes_start + *at,
                            index: named_data_syms[symbol],
                            addend: Some(addend.cast_signed()),
                        });
                    }
                    DataReloc::FuncTableIndex { at, func } => {
                        data_relocs.push(RelocEntry {
                            kind: R_WASM_TABLE_INDEX_I32,
                            offset: bytes_start + *at,
                            index: func_sym[func.index() as usize],
                            addend: None,
                        });
                    }
                    DataReloc::SiteTableAddr { .. }
                    | DataReloc::SiteCount { .. }
                    | DataReloc::DataLen { .. }
                    | DataReloc::TableLen { .. } => {
                        unreachable!("meta relocations resolved before encode_object");
                    }
                }
            }
            vaddr = vaddr.checked_add(to_u32(seg.bytes.len())).ok_or_else(|| {
                EmitError::Module(format!(
                    "data segment `{}` size overflows 4 GiB object layout",
                    seg.name
                ))
            })?;
        }

        let _ = DataSection::new();
        module.section(&wasm_encoder::RawSection {
            id: wasm_encoder::SectionId::Data as u8,
            data: &data_payload,
        });
        // section_count += 1; (no more standard sections follow)
    }

    // 5. Custom Section: "linking" (version 2) — MUST precede reloc.* sections!
    let linking_bytes = encode_linking_section(input.segments, &syms);
    module.section(&CustomSection {
        name: "linking".into(),
        data: linking_bytes.into(),
    });

    // 6. Custom Section: "reloc.CODE"
    if !code_relocs.is_empty() {
        let reloc_bytes = encode_reloc_section(code_section_index, &code_relocs);
        module.section(&CustomSection {
            name: "reloc.CODE".into(),
            data: reloc_bytes.into(),
        });
    }

    // 7. Custom Section: "reloc.DATA" (LLVM requires ascending offset order).
    if let Some(dsi) = data_section_index
        && !data_relocs.is_empty()
    {
        data_relocs.sort_by_key(|r| r.offset);
        let reloc_bytes = encode_reloc_section(dsi, &data_relocs);
        module.section(&CustomSection {
            name: "reloc.DATA".into(),
            data: reloc_bytes.into(),
        });
    }

    // 8. Optional Custom Section: "name"
    if input.config.emit_names {
        let mut names = wasm_encoder::NameSection::new();
        let mut func_names = wasm_encoder::NameMap::new();
        for (i, imp) in input.imports.iter().enumerate() {
            func_names.append(to_u32(i), &imp.name);
        }
        for (i, df) in input.defined.iter().enumerate() {
            func_names.append(num_imports + to_u32(i), &df.name);
        }
        names.functions(&func_names);
        module.section(&names);
    }

    let bytes = module.finish();
    crate::module::validate_module(&bytes)?;
    Ok(bytes)
}

#[allow(clippy::too_many_arguments)]
fn encode_relocatable_inst(
    inst: &Inst,
    body: &mut Vec<u8>,
    relocs: &mut Vec<RelocEntry>,
    func_sym: &[u32],
    table_sym: u32,
    seg_sym: &[u32],
    named_data_syms: &FxHashMap<String, u32>,
    worker_data_sym: Option<u32>,
    config: &RuntimeConfig,
) {
    match inst {
        Inst::Wasm(w) => wasm_encoder::Encode::encode(w, body),
        Inst::Call(fid) => {
            body.push(0x10); // call
            let off = to_u32(body.len());
            write_uleb128_5(body, fid.index());
            relocs.push(RelocEntry {
                kind: R_WASM_FUNCTION_INDEX_LEB,
                offset: off,
                index: func_sym[fid.index() as usize],
                addend: None,
            });
        }
        Inst::ReturnCall(fid) => {
            body.push(0x12); // return_call
            let off = to_u32(body.len());
            write_uleb128_5(body, fid.index());
            relocs.push(RelocEntry {
                kind: R_WASM_FUNCTION_INDEX_LEB,
                offset: off,
                index: func_sym[fid.index() as usize],
                addend: None,
            });
        }
        Inst::CallIndirect(ty) => {
            body.push(0x11); // call_indirect
            encode_indirect_immediates(*ty, body, relocs, table_sym);
        }
        Inst::ReturnCallIndirect(ty) => {
            body.push(0x13); // return_call_indirect
            encode_indirect_immediates(*ty, body, relocs, table_sym);
        }
        Inst::FuncTableIndex(fid) => {
            body.push(0x41); // i32.const
            let off = to_u32(body.len());
            write_sleb128_5(body, 0);
            relocs.push(RelocEntry {
                kind: R_WASM_TABLE_INDEX_SLEB,
                offset: off,
                index: func_sym[fid.index() as usize],
                addend: None,
            });
        }
        Inst::WorkerAddr => match &config.worker {
            WorkerAddr::DataSymbol(_) => {
                let sym = worker_data_sym.expect("worker data sym registered");
                body.push(0x41); // i32.const
                let off = to_u32(body.len());
                write_sleb128_5(body, 0);
                relocs.push(RelocEntry {
                    kind: R_WASM_MEMORY_ADDR_SLEB,
                    offset: off,
                    index: sym,
                    addend: Some(0),
                });
            }
            WorkerAddr::Constant(addr) => {
                wasm_encoder::Encode::encode(&Instruction::I32Const(addr.cast_signed()), body);
            }
            WorkerAddr::ImportedGlobal(_) => unreachable!("rejected earlier"),
        },
        Inst::DataAddr { segment, offset } => {
            body.push(0x41); // i32.const
            let off = to_u32(body.len());
            write_sleb128_5(body, offset.cast_signed());
            relocs.push(RelocEntry {
                kind: R_WASM_MEMORY_ADDR_SLEB,
                offset: off,
                index: seg_sym[segment.index() as usize],
                addend: Some(offset.cast_signed()),
            });
        }
        Inst::DataSymAddr { symbol, offset } => {
            body.push(0x41); // i32.const
            let off = to_u32(body.len());
            write_sleb128_5(body, offset.cast_signed());
            relocs.push(RelocEntry {
                kind: R_WASM_MEMORY_ADDR_SLEB,
                offset: off,
                index: named_data_syms[symbol],
                addend: Some(offset.cast_signed()),
            });
        }
        Inst::SiteId(id) => {
            wasm_encoder::Encode::encode(&Instruction::I32Const(id.cast_signed()), body);
        }
        Inst::ArenaRoAddr { .. } | Inst::ArenaDataAddr { .. } => {
            unreachable!("ArenaRoAddr/ArenaDataAddr are scion-mode only")
        }
        Inst::FrameAddr(_) => unreachable!("FrameAddr lowered during planning"),
        Inst::KeepAlive(..) => unreachable!("KeepAlive lowered during planning"),
    }
}

fn encode_indirect_immediates(
    ty: TypeId,
    body: &mut Vec<u8>,
    relocs: &mut Vec<RelocEntry>,
    table_sym: u32,
) {
    let ty_off = to_u32(body.len());
    write_uleb128_5(body, ty.index());
    relocs.push(RelocEntry {
        kind: R_WASM_TYPE_INDEX_LEB,
        offset: ty_off,
        index: ty.index(),
        addend: None,
    });
    let tbl_off = to_u32(body.len());
    write_uleb128_5(body, 0);
    relocs.push(RelocEntry {
        kind: R_WASM_TABLE_NUMBER_LEB,
        offset: tbl_off,
        index: table_sym,
        addend: None,
    });
}

fn encode_linking_section(segments: &[DataSegment], syms: &[SymEntry]) -> Vec<u8> {
    let mut out = Vec::new();
    // Linking metadata version 2.
    write_uleb128(&mut out, 2);

    // Subsection: WASM_SEGMENT_INFO (5)
    if !segments.is_empty() {
        let mut sub = Vec::new();
        write_uleb128(&mut sub, to_u32(segments.len()));
        for seg in segments {
            write_str(&mut sub, &seg.name);
            let align_log2 = seg.align.max(1).trailing_zeros();
            write_uleb128(&mut sub, align_log2);
            write_uleb128(&mut sub, 0); // flags
        }
        out.push(WASM_SEGMENT_INFO);
        write_uleb128(&mut out, to_u32(sub.len()));
        out.extend_from_slice(&sub);
    }

    // Subsection: WASM_SYMBOL_TABLE (8)
    {
        let mut sub = Vec::new();
        write_uleb128(&mut sub, to_u32(syms.len()));
        for sym in syms {
            match sym {
                SymEntry::Function {
                    flags,
                    func_index,
                    name,
                } => {
                    sub.push(SYMTAB_FUNCTION);
                    write_uleb128(&mut sub, *flags);
                    write_uleb128(&mut sub, *func_index);
                    let is_undef = (*flags & WASM_SYM_UNDEFINED) != 0;
                    let explicit = (*flags & WASM_SYM_EXPLICIT_NAME) != 0;
                    if !is_undef || explicit {
                        if let Some(n) = name {
                            write_str(&mut sub, n);
                        }
                    }
                }
                SymEntry::DataDefined {
                    flags,
                    name,
                    seg_index,
                    offset,
                    size,
                } => {
                    sub.push(SYMTAB_DATA);
                    write_uleb128(&mut sub, *flags);
                    write_str(&mut sub, name);
                    write_uleb128(&mut sub, *seg_index);
                    write_uleb128(&mut sub, *offset);
                    write_uleb128(&mut sub, *size);
                }
                SymEntry::DataUndefined { flags, name } => {
                    sub.push(SYMTAB_DATA);
                    write_uleb128(&mut sub, *flags);
                    write_str(&mut sub, name);
                }
                SymEntry::Table {
                    flags,
                    table_index,
                    name,
                } => {
                    sub.push(SYMTAB_TABLE);
                    write_uleb128(&mut sub, *flags);
                    write_uleb128(&mut sub, *table_index);
                    let is_undef = (*flags & WASM_SYM_UNDEFINED) != 0;
                    let explicit = (*flags & WASM_SYM_EXPLICIT_NAME) != 0;
                    if !is_undef || explicit {
                        write_str(&mut sub, name);
                    }
                }
            }
        }
        out.push(WASM_SYMBOL_TABLE);
        write_uleb128(&mut out, to_u32(sub.len()));
        out.extend_from_slice(&sub);
    }

    out
}

fn encode_reloc_section(section_index: u32, relocs: &[RelocEntry]) -> Vec<u8> {
    let mut out = Vec::new();
    write_uleb128(&mut out, section_index);
    write_uleb128(&mut out, to_u32(relocs.len()));
    for r in relocs {
        out.push(r.kind);
        write_uleb128(&mut out, r.offset);
        write_uleb128(&mut out, r.index);
        if let Some(addend) = r.addend {
            write_sleb128(&mut out, addend);
        }
    }
    out
}

fn write_str(out: &mut Vec<u8>, s: &str) {
    write_uleb128(out, to_u32(s.len()));
    out.extend_from_slice(s.as_bytes());
}
