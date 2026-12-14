//! Reachability information from relocation sections
//! ([`TableRoots::Relocations`]).
//!
//! `wasm-ld --emit-relocs` keeps the `linking` section (with its symbol
//! table) and one `reloc.<SECTION>` section per section that had
//! relocations. Every place where the linked code or data holds a function's
//! table index has a `R_WASM_TABLE_INDEX_*` relocation naming that function's
//! symbol: an `i32.const` in code (`TABLE_INDEX_SLEB`) or a word in static
//! data (`TABLE_INDEX_I32`). Every place that holds the address of static
//! data has a `R_WASM_MEMORY_ADDR_*` relocation naming a data symbol: an
//! `i32.const` or a load or store offset in code, or a word in static data.
//! In non-PIC output these relocations are the only way code or data obtains
//! a table index or a static address.
//!
//! Function-level information ([`TableRefs::code_refs`]) makes a function
//! whose index appears only in code a root only once that code is reachable.
//! Data-level information ([`DataGraph`]) does the same for static data: a
//! data symbol is live only if live code, a live data symbol, or a live
//! global's initial value refers to it, and the table indices and addresses
//! stored inside a dead data symbol create no roots. This is what a native
//! linker's `--gc-sections` does. Bytes of the data section that no data
//! symbol covers are always live.
//!
//! [`TableRoots::Relocations`]: super::TableRoots::Relocations

use rustc_hash::FxHashMap;
use wasmparser::{
    BinaryReader, DataKind, ElementItems, ElementKind, Linking, LinkingSectionReader,
    RelocSectionReader, RelocationType, SymbolFlags, SymbolInfo,
};

use super::{LinkError, Which, parse::ParsedModule};

/// Where the runtime module takes table indices and static addresses.
pub(crate) struct TableRefs<'a> {
    /// Functions that are roots because their table index appears in static
    /// data that is always kept: data no data symbol covers, all data when
    /// [`TableRefs::data`] is `None`, or a custom section.
    pub(crate) data_roots: Vec<u32>,
    /// For a function (by function index) whose code takes table indices,
    /// the functions whose indices it takes.
    pub(crate) code_refs: FxHashMap<u32, Vec<u32>>,
    /// Data-symbol-level reachability, when the module describes its static
    /// data completely enough (see [`table_refs`]).
    pub(crate) data: Option<DataGraph<'a>>,
    /// Names of function symbols, by function index.
    pub(crate) func_names: FxHashMap<u32, &'a str>,
}

/// A defined data symbol.
#[derive(Clone, Debug)]
pub(crate) struct DataSym<'a> {
    pub(crate) name: &'a str,
    /// Index of the data segment that holds it.
    pub(crate) segment: u32,
    /// Absolute address of its first byte.
    pub(crate) start: u32,
    /// Size in bytes.
    pub(crate) size: u32,
}

impl DataSym<'_> {
    pub(crate) fn end(&self) -> u32 {
        self.start + self.size
    }
}

/// The reference graph of the runtime's static data.
pub(crate) struct DataGraph<'a> {
    /// Defined data symbols with their bytes in an active data segment,
    /// sorted by start address. Symbols may overlap (aliases, merged
    /// strings).
    pub(crate) syms: Vec<DataSym<'a>>,
    /// `max_end[i]` is the largest end address of `syms[..=i]`.
    max_end: Vec<u32>,
    /// For a function whose code takes static addresses, the data symbols
    /// it refers to.
    pub(crate) code_data: FxHashMap<u32, Vec<u32>>,
    /// For each data symbol, the functions whose table indices it holds.
    pub(crate) sym_funcs: Vec<Vec<u32>>,
    /// For each data symbol, the data symbols whose addresses it holds.
    pub(crate) sym_data: Vec<Vec<u32>>,
    /// Data symbols whose addresses appear in data that no symbol covers.
    pub(crate) root_syms: Vec<u32>,
    /// Weak function references: `(address, function)` for each table index
    /// stored in a weak data symbol (see [`WEAK_MARKER`]). They do not keep
    /// the function alive; if it is removed, the linker zeroes the word.
    pub(crate) weak_slots: Vec<(u32, u32)>,
    /// Lowest and one past the highest address of any data segment.
    pub(crate) range: (u32, u32),
}

impl DataGraph<'_> {
    /// Appends every data symbol whose bytes contain `addr` to `out`. An
    /// address one past a symbol's end is not inside it.
    pub(crate) fn covering(&self, addr: u32, out: &mut Vec<u32>) {
        if addr < self.range.0 || addr >= self.range.1 {
            return;
        }
        let mut i = self.syms.partition_point(|s| s.start <= addr);
        while i > 0 {
            i -= 1;
            if self.max_end[i] <= addr {
                break;
            }
            if self.syms[i].end() > addr {
                out.push(u32::try_from(i).expect("fits"));
            }
        }
    }

    /// The data symbols a reference to symbol `sym` (if defined) with value
    /// `value` keeps alive: the named symbol, and every symbol that contains
    /// the referenced address. The second part keeps data reached through
    /// an addend that points outside the named symbol.
    fn targets(&self, sym: Option<u32>, value: u32, out: &mut Vec<u32>) {
        out.extend(sym);
        self.covering(value, out);
    }
}

/// A data symbol whose name contains this text holds *weak* function
/// references: the table indices stored in it do not keep their functions
/// alive. When a function is removed for lack of other references, the
/// linker zeroes the word that held its index, so a Rust
/// `Option<fn(...)>` static reads as `None`. The runtime uses this for
/// optional subsystems that a program enables by keeping an export (see
/// `ExportFilter`): the export's code takes the function's address, the
/// weak static lets the runtime call it without keeping it.
pub const WEAK_MARKER: &str = "__BAML_WEAK_";

fn is_table_index(t: RelocationType) -> bool {
    matches!(
        t,
        RelocationType::TableIndexSleb
            | RelocationType::TableIndexI32
            | RelocationType::TableIndexSleb64
            | RelocationType::TableIndexI64
            | RelocationType::TableIndexRelSleb
            | RelocationType::TableIndexRelSleb64
    )
}

fn is_memory_addr(t: RelocationType) -> bool {
    matches!(
        t,
        RelocationType::MemoryAddrLeb
            | RelocationType::MemoryAddrSleb
            | RelocationType::MemoryAddrI32
            | RelocationType::MemoryAddrLeb64
            | RelocationType::MemoryAddrSleb64
            | RelocationType::MemoryAddrI64
            | RelocationType::MemoryAddrRelSleb
            | RelocationType::MemoryAddrRelSleb64
            | RelocationType::MemoryAddrTlsSleb
            | RelocationType::MemoryAddrTlsSleb64
            | RelocationType::MemoryAddrLocrelI32
    )
}

/// Reads the value a memory-address relocation patched, as an address.
fn read_addr(bytes: &[u8], at: usize, ty: RelocationType) -> Option<u32> {
    let mut r = BinaryReader::new(bytes.get(at..)?, 0);
    let fixed = |n: usize| bytes.get(at..at + n);
    let v: i64 = match ty {
        RelocationType::MemoryAddrLeb => i64::from(r.read_var_u32().ok()?),
        RelocationType::MemoryAddrSleb => i64::from(r.read_var_i32().ok()?),
        RelocationType::MemoryAddrLeb64 => i64::try_from(r.read_var_u64().ok()?).ok()?,
        RelocationType::MemoryAddrSleb64 => r.read_var_i64().ok()?,
        RelocationType::MemoryAddrI32 => i64::from(u32::from_le_bytes(fixed(4)?.try_into().ok()?)),
        RelocationType::MemoryAddrI64 => i64::from_le_bytes(fixed(8)?.try_into().ok()?),
        _ => return None,
    };
    // Addresses are 32-bit; a negative `i32.const` is an address past 2 GiB.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Some(v as u32)
}

/// The table slot of each function in the runtime's active element
/// segments with constant offsets.
fn table_slots(rt: &ParsedModule<'_>) -> FxHashMap<u32, u32> {
    let mut slots = FxHashMap::default();
    for e in &rt.elements {
        if let (
            ElementKind::Active {
                table_index: None | Some(0),
                offset_expr,
            },
            ElementItems::Functions(fs),
        ) = (&e.kind, &e.items)
            && let Some(base) = rt.eval_i32(offset_expr)
        {
            for (i, f) in fs.clone().into_iter().enumerate() {
                if let Ok(f) = f {
                    slots
                        .entry(f)
                        .or_insert(base.cast_unsigned() + u32::try_from(i).expect("fits"));
                }
            }
        }
    }
    slots
}

fn bad(message: String) -> LinkError {
    LinkError::InvalidInput {
        which: Which::Runtime,
        message,
    }
}

/// A symbol table entry, as far as relocations need it.
#[derive(Clone, Copy)]
enum Sym {
    Func(u32),
    /// A data symbol: its index in [`DataGraph::syms`] if it is defined in
    /// an active data segment.
    Data(Option<u32>),
    Other,
}

/// Placement of each data segment: absolute address and the offset of its
/// bytes relative to the data section's contents. `None` for a passive
/// segment or one with a non-constant offset.
fn segment_layout(rt: &ParsedModule<'_>) -> Vec<Option<(u32, usize, usize)>> {
    let Some(base) = rt.data_section_offset else {
        return Vec::new();
    };
    rt.data
        .iter()
        .map(|d| {
            let DataKind::Active { offset_expr, .. } = &d.kind else {
                return None;
            };
            let addr = rt.eval_i32(offset_expr)?.cast_unsigned();
            let start = (d.data.as_ptr() as usize).checked_sub(rt.bytes.as_ptr() as usize)?;
            Some((addr, start.checked_sub(base)?, d.data.len()))
        })
        .collect()
}

/// Reads the runtime module's relocation information. Returns `None` if the
/// module has no `linking` section or no `reloc.CODE` section, in which case
/// every table slot must stay a root.
///
/// Data-symbol-level information ([`TableRefs::data`]) is returned only when
/// every data segment is active at a constant address, no relocation is
/// position-independent or thread-local, and no code uses `memory.init` or
/// `data.drop`; otherwise all static data stays live, as without it.
#[allow(clippy::too_many_lines)]
pub(crate) fn table_refs<'a>(rt: &ParsedModule<'a>) -> Result<Option<TableRefs<'a>>, LinkError> {
    let err = |e: wasmparser::BinaryReaderError| bad(format!("relocation sections: {e}"));
    let Some(code_offset) = rt.code_section_offset else {
        return Ok(None);
    };
    let layout = segment_layout(rt);
    let mut data_ok = layout.iter().all(Option::is_some);
    let mut func_names: FxHashMap<u32, &'a str> = FxHashMap::default();
    let mut symbols: Option<Vec<Sym>> = None;
    let mut data_syms: Vec<DataSym<'a>> = Vec::new();
    let mut relocs: Vec<(&'a str, RelocSectionReader<'a>)> = Vec::new();
    for c in &rt.customs {
        if c.name != "linking" && !c.name.starts_with("reloc.") {
            continue;
        }
        let reader = BinaryReader::new(c.data, c.data_offset);
        if c.name == "linking" {
            let linking = LinkingSectionReader::new(reader).map_err(err)?;
            for sub in linking.subsections() {
                if let Linking::SymbolTable(map) = sub.map_err(err)? {
                    let mut syms = Vec::new();
                    for s in map {
                        syms.push(match s.map_err(err)? {
                            SymbolInfo::Func { index, name, .. } => {
                                if let Some(n) = name {
                                    func_names.entry(index).or_insert(n);
                                }
                                Sym::Func(index)
                            }
                            SymbolInfo::Data {
                                flags,
                                name,
                                symbol: Some(d),
                            } if !flags.contains(SymbolFlags::ABSOLUTE) => {
                                match layout.get(d.index as usize).copied().flatten() {
                                    Some((addr, _, len))
                                        if u64::from(d.offset) + u64::from(d.size)
                                            <= len as u64 =>
                                    {
                                        data_syms.push(DataSym {
                                            name,
                                            segment: d.index,
                                            start: addr + d.offset,
                                            size: d.size,
                                        });
                                        Sym::Data(Some(
                                            u32::try_from(data_syms.len() - 1).expect("fits"),
                                        ))
                                    }
                                    _ => {
                                        // A symbol outside every data segment
                                        // (for example in an omitted `.bss`)
                                        // holds no stored bytes; one that
                                        // overruns its segment means the
                                        // table does not describe this
                                        // layout.
                                        if layout.get(d.index as usize).is_some() {
                                            data_ok = false;
                                        }
                                        Sym::Data(None)
                                    }
                                }
                            }
                            SymbolInfo::Data { .. } => Sym::Data(None),
                            _ => Sym::Other,
                        });
                    }
                    symbols = Some(syms);
                }
            }
        } else {
            relocs.push((
                &c.name["reloc.".len()..],
                RelocSectionReader::new(reader).map_err(err)?,
            ));
        }
    }
    let Some(mut symbols) = symbols else {
        return Ok(None);
    };
    if !relocs.iter().any(|(s, _)| *s == "CODE") {
        return Ok(None);
    }
    if rt.data_section_offset.is_some() && !relocs.iter().any(|(s, _)| *s == "DATA") {
        // Data without relocations holds no pointers, which is possible but
        // unusual enough that it is safer to keep all data.
        data_ok = false;
    }
    if data_ok && uses_data_indices(rt)? {
        data_ok = false;
    }

    // Sort the data symbols by address and renumber the symbol table's
    // references to them.
    let mut order: Vec<u32> = (0..u32::try_from(data_syms.len()).expect("fits")).collect();
    order.sort_by_key(|&i| (data_syms[i as usize].start, data_syms[i as usize].size));
    let mut new_index = vec![0u32; data_syms.len()];
    for (new, &old) in order.iter().enumerate() {
        new_index[old as usize] = u32::try_from(new).expect("fits");
    }
    for s in &mut symbols {
        if let Sym::Data(Some(i)) = s {
            *i = new_index[*i as usize];
        }
    }
    let syms: Vec<DataSym<'a>> = order
        .iter()
        .map(|&i| data_syms[i as usize].clone())
        .collect();
    let mut max_end = Vec::with_capacity(syms.len());
    let mut reach = 0u32;
    for s in &syms {
        reach = reach.max(s.end());
        max_end.push(reach);
    }
    let range = layout
        .iter()
        .flatten()
        .fold((u32::MAX, 0u32), |(lo, hi), &(a, _, n)| {
            (lo.min(a), hi.max(a + u32::try_from(n).expect("fits")))
        });
    let n_syms = syms.len();
    let mut graph = DataGraph {
        syms,
        max_end,
        code_data: FxHashMap::default(),
        sym_funcs: vec![Vec::new(); n_syms],
        sym_data: vec![Vec::new(); n_syms],
        root_syms: Vec::new(),
        weak_slots: Vec::new(),
        range,
    };

    // Body ranges (relative to the code section contents) in order.
    let starts: Vec<usize> = rt
        .bodies
        .iter()
        .map(|b| b.range().start - code_offset)
        .collect();
    let ends: Vec<usize> = rt
        .bodies
        .iter()
        .map(|b| b.range().end - code_offset)
        .collect();

    let mut out = TableRefs {
        data_roots: Vec::new(),
        code_refs: FxHashMap::default(),
        data: None,
        func_names,
    };
    let func_target = |index: u32| -> Result<u32, LinkError> {
        match symbols.get(index as usize) {
            Some(Sym::Func(f)) => Ok(*f),
            _ => Err(bad(format!(
                "table-index relocation names symbol {index}, which is not a function"
            ))),
        }
    };
    let slots = table_slots(rt);
    // Each relocation must point at the function's actual table index or
    // the data symbol's address. This rejects relocation sections that a
    // post-link tool left stale.
    let check = |f: u32, found: Option<i64>, section: &str, off: usize| {
        let want = slots.get(&f).copied();
        if found.is_some() && found == want.map(i64::from) {
            Ok(())
        } else {
            Err(bad(format!(
                "reloc.{section} entry at offset {off:#x} does not hold the table index of function {f} \
                 (found {found:?}, table slot {want:?}); the relocation sections do not describe this module"
            )))
        }
    };
    let mut targets = Vec::new();
    let mut covering = Vec::new();
    for (section, r) in &relocs {
        for e in r.entries() {
            let e = e.map_err(err)?;
            let off = e.offset as usize;
            if is_table_index(e.ty) {
                if matches!(
                    e.ty,
                    RelocationType::TableIndexRelSleb | RelocationType::TableIndexRelSleb64
                ) {
                    return Err(LinkError::Unsupported {
                        which: Which::Runtime,
                        message: "position-independent table references".into(),
                    });
                }
                let f = func_target(e.index)?;
                match *section {
                    "CODE" => {
                        let i = starts.partition_point(|&s| s <= off);
                        if i == 0 || off >= ends[i - 1] {
                            return Err(bad(format!(
                                "code relocation at offset {off:#x} is outside every function body"
                            )));
                        }
                        let mut r = BinaryReader::new(&rt.bytes[code_offset + off..], 0);
                        let found = match e.ty {
                            RelocationType::TableIndexSleb => r.read_var_i32().ok().map(i64::from),
                            RelocationType::TableIndexSleb64 => r.read_var_i64().ok(),
                            _ => None,
                        };
                        check(f, found, section, off)?;
                        let func = rt.num_func_imports + u32::try_from(i - 1).expect("fits");
                        out.code_refs.entry(func).or_default().push(f);
                    }
                    "DATA" => {
                        let base = rt
                            .data_section_offset
                            .ok_or_else(|| bad("reloc.DATA without a data section".to_string()))?;
                        let at = |n: usize| rt.bytes.get(base + off..base + off + n);
                        let found = match e.ty {
                            RelocationType::TableIndexI32 => at(4).map(|b| {
                                i64::from(u32::from_le_bytes(b.try_into().expect("4 bytes")))
                            }),
                            RelocationType::TableIndexI64 => at(8).and_then(|b| {
                                i64::try_from(u64::from_le_bytes(b.try_into().expect("8 bytes")))
                                    .ok()
                            }),
                            _ => None,
                        };
                        check(f, found, section, off)?;
                        covering.clear();
                        let addr = data_address(&layout, off);
                        if data_ok && let Some(addr) = addr {
                            graph.covering(addr, &mut covering);
                        }
                        if covering.is_empty() {
                            out.data_roots.push(f);
                        } else if e.ty == RelocationType::TableIndexI32
                            && covering
                                .iter()
                                .all(|&s| graph.syms[s as usize].name.contains(WEAK_MARKER))
                        {
                            graph
                                .weak_slots
                                .push((addr.expect("covered by a symbol"), f));
                        } else {
                            for &s in &covering {
                                graph.sym_funcs[s as usize].push(f);
                            }
                        }
                    }
                    // Any other section (debug information, for example) is
                    // kept whole, so its references are roots.
                    _ => out.data_roots.push(f),
                }
                continue;
            }
            if !is_memory_addr(e.ty) {
                // A function index stored in data (`FUNCTION_INDEX_I32`) is
                // treated like a table index, to be safe. Other kinds name
                // types, globals, or sections, which the linker tracks by
                // other means.
                if *section == "DATA"
                    && let Some(Sym::Func(f)) = symbols.get(e.index as usize)
                {
                    covering.clear();
                    if data_ok && let Some(addr) = data_address(&layout, off) {
                        graph.covering(addr, &mut covering);
                    }
                    if covering.is_empty() {
                        out.data_roots.push(*f);
                    } else {
                        for &s in &covering {
                            graph.sym_funcs[s as usize].push(*f);
                        }
                    }
                }
                continue;
            }
            if !data_ok {
                continue;
            }
            if matches!(
                e.ty,
                RelocationType::MemoryAddrRelSleb
                    | RelocationType::MemoryAddrRelSleb64
                    | RelocationType::MemoryAddrTlsSleb
                    | RelocationType::MemoryAddrTlsSleb64
                    | RelocationType::MemoryAddrLocrelI32
            ) {
                data_ok = false;
                continue;
            }
            let sym = match symbols.get(e.index as usize) {
                Some(Sym::Data(s)) => *s,
                _ => {
                    return Err(bad(format!(
                        "memory-address relocation names symbol {}, which is not a data symbol",
                        e.index
                    )));
                }
            };
            let (bytes, at) = match *section {
                "CODE" => (rt.bytes, code_offset + off),
                "DATA" => (
                    rt.bytes,
                    rt.data_section_offset.expect("checked above") + off,
                ),
                // Custom sections are dropped; what they point at does not
                // matter.
                _ => continue,
            };
            let Some(value) = read_addr(bytes, at, e.ty) else {
                return Err(bad(format!(
                    "reloc.{section} entry at offset {off:#x} cannot be read"
                )));
            };
            if let Some(s) = sym {
                let want = i64::from(graph.syms[s as usize].start) + e.addend;
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let want = want as u32;
                if want != value {
                    return Err(bad(format!(
                        "reloc.{section} entry at offset {off:#x} does not hold the address of data symbol `{}` \
                         plus {} (found {value:#x}); the relocation sections do not describe this module",
                        graph.syms[s as usize].name, e.addend
                    )));
                }
            }
            targets.clear();
            graph.targets(sym, value, &mut targets);
            if *section == "CODE" {
                let i = starts.partition_point(|&s| s <= off);
                if i == 0 || off >= ends[i - 1] {
                    return Err(bad(format!(
                        "code relocation at offset {off:#x} is outside every function body"
                    )));
                }
                let func = rt.num_func_imports + u32::try_from(i - 1).expect("fits");
                graph
                    .code_data
                    .entry(func)
                    .or_default()
                    .extend_from_slice(&targets);
            } else {
                covering.clear();
                if let Some(addr) = data_address(&layout, off) {
                    graph.covering(addr, &mut covering);
                } else {
                    return Err(bad(format!(
                        "reloc.DATA entry at offset {off:#x} is outside every data segment"
                    )));
                }
                if covering.is_empty() {
                    graph.root_syms.extend_from_slice(&targets);
                } else {
                    for &s in &covering {
                        graph.sym_data[s as usize].extend_from_slice(&targets);
                    }
                }
            }
        }
    }
    for v in out.code_refs.values_mut() {
        v.sort_unstable();
        v.dedup();
    }
    out.data_roots.sort_unstable();
    out.data_roots.dedup();
    if data_ok {
        for v in graph
            .code_data
            .values_mut()
            .chain(&mut graph.sym_funcs)
            .chain(&mut graph.sym_data)
        {
            v.sort_unstable();
            v.dedup();
        }
        graph.root_syms.sort_unstable();
        graph.root_syms.dedup();
        out.data = Some(graph);
    } else {
        // Without data-level information every table index stored in data
        // is a root, as before.
        for fs in graph.sym_funcs {
            out.data_roots.extend(fs);
        }
        out.data_roots
            .extend(graph.weak_slots.iter().map(|&(_, f)| f));
        out.data_roots.sort_unstable();
        out.data_roots.dedup();
    }
    Ok(Some(out))
}

/// The absolute address of the byte at `off` in the data section's contents.
fn data_address(layout: &[Option<(u32, usize, usize)>], off: usize) -> Option<u32> {
    layout.iter().flatten().find_map(|&(addr, start, len)| {
        (off >= start && off < start + len)
            .then(|| addr + u32::try_from(off - start).expect("fits"))
    })
}

/// Whether any code refers to data segments by index (`memory.init`,
/// `data.drop`), which re-splitting the data section would break.
fn uses_data_indices(rt: &ParsedModule<'_>) -> Result<bool, LinkError> {
    use wasmparser::Operator;
    for body in &rt.bodies {
        let mut r = body
            .get_operators_reader()
            .map_err(|e| bad(e.to_string()))?;
        while !r.eof() {
            if matches!(
                r.read().map_err(|e| bad(e.to_string()))?,
                Operator::MemoryInit { .. } | Operator::DataDrop { .. }
            ) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
