//! What the compiler needs to know about a runtime module before it compiles
//! a program for static linking, and the check of the runtime import table
//! against a runtime module.

use std::{collections::BTreeMap, fmt};

use baml_native_plan::runtime_imports::{AbiType, RuntimeImport};
use wasm_encoder::ValType;
use wasmparser::{ExternalKind, TypeRef};

use super::{
    LinkError, Which,
    parse::{ParsedModule, format_func_type},
};
use crate::config::ModuleBases;

/// A function signature in wasm value types.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FuncSig {
    /// Parameter types.
    pub params: Vec<ValType>,
    /// Result types.
    pub results: Vec<ValType>,
}

fn val_name(t: ValType) -> &'static str {
    match t {
        ValType::I32 => "i32",
        ValType::I64 => "i64",
        ValType::F32 => "f32",
        ValType::F64 => "f64",
        ValType::V128 => "v128",
        ValType::Ref(_) => "ref",
    }
}

impl fmt::Display for FuncSig {
    /// Formats as `(i32, i64) -> (i64)`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let list = |v: &[ValType]| {
            v.iter()
                .map(|&t| val_name(t))
                .collect::<Vec<_>>()
                .join(", ")
        };
        write!(f, "({}) -> ({})", list(&self.params), list(&self.results))
    }
}

/// An exported global.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GlobalSig {
    /// The value type.
    pub ty: ValType,
    /// Whether the global is mutable.
    pub mutable: bool,
    /// The value, for an immutable `i32` global with a constant initialiser
    /// (for example the address of `BAML_WASM_WORKER`).
    pub const_i32: Option<i32>,
}

/// Facts about a runtime module that a program compiled for static linking
/// depends on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeModuleInfo {
    /// Exported functions by export name.
    pub functions: BTreeMap<String, FuncSig>,
    /// Exported globals by export name.
    pub globals: BTreeMap<String, GlobalSig>,
    /// Name under which the memory is exported, if it is.
    pub memory_export: Option<String>,
    /// Name under which the table is exported, if it is.
    pub table_export: Option<String>,
    /// Initial memory size in 64 KiB pages.
    pub memory_pages: u64,
    /// Maximum memory size in pages, if limited.
    pub memory_max_pages: Option<u64>,
    /// Initial table size.
    pub table_size: u64,
    /// Maximum table size, if limited.
    pub table_max: Option<u64>,
    /// The bases a statically linked program must use: `data_base` is the
    /// first byte past the runtime's initial memory (rounded up to 16),
    /// `table_base` the runtime table's initial length, `site_base` 1.
    pub bases: ModuleBases,
}

fn convert(t: wasmparser::ValType) -> ValType {
    ValType::try_from(t).expect("core value types convert")
}

impl RuntimeModuleInfo {
    /// Reads a runtime module.
    ///
    /// The module must define or import exactly one memory and one table.
    pub fn parse(bytes: &[u8]) -> Result<Self, LinkError> {
        let m = ParsedModule::parse(bytes, Which::Runtime)?;
        let unsupported = |message: &str| LinkError::Unsupported {
            which: Which::Runtime,
            message: message.to_string(),
        };
        if m.memory_types.len() != 1 {
            return Err(unsupported("a number of memories other than one"));
        }
        if m.table_types.len() != 1 {
            return Err(unsupported("a number of tables other than one"));
        }
        let mem = m.memory_types[0];
        let table = m.table_types[0];
        if mem.memory64 || mem.page_size_log2.is_some() {
            return Err(unsupported("a 64-bit memory or custom page size"));
        }
        let mut info = RuntimeModuleInfo {
            functions: BTreeMap::new(),
            globals: BTreeMap::new(),
            memory_export: None,
            table_export: None,
            memory_pages: mem.initial,
            memory_max_pages: mem.maximum,
            table_size: table.initial,
            table_max: table.maximum,
            bases: ModuleBases {
                data_base: 0,
                table_base: 0,
                site_base: 1,
            },
        };
        let data_base = (mem.initial * 65536).next_multiple_of(16);
        info.bases.data_base = u32::try_from(data_base)
            .map_err(|_| unsupported("an initial memory of 4 GiB or more"))?;
        info.bases.table_base = u32::try_from(table.initial)
            .map_err(|_| unsupported("a table with 2^32 or more initial slots"))?;
        for e in &m.exports {
            let name = e.name.to_string();
            match e.kind {
                ExternalKind::Func => {
                    let t = m.func_type(e.index);
                    info.functions.insert(
                        name,
                        FuncSig {
                            params: t.params().iter().copied().map(convert).collect(),
                            results: t.results().iter().copied().map(convert).collect(),
                        },
                    );
                }
                ExternalKind::Global => {
                    let g = m.global_types[e.index as usize];
                    let const_i32 = if g.mutable {
                        None
                    } else {
                        e.index
                            .checked_sub(m.num_global_imports)
                            .and_then(|d| m.eval_i32(&m.globals[d as usize].init))
                    };
                    info.globals.insert(
                        name,
                        GlobalSig {
                            ty: convert(g.content_type),
                            mutable: g.mutable,
                            const_i32,
                        },
                    );
                }
                ExternalKind::Memory => info.memory_export = Some(name),
                ExternalKind::Table => info.table_export = Some(name),
                _ => {}
            }
        }
        // Mention unused imports of unexpected kinds early.
        if m.imports.iter().any(|i| matches!(i.ty, TypeRef::Tag(_))) {
            return Err(unsupported("tag imports"));
        }
        Ok(info)
    }

    /// The signature of an exported function.
    pub fn function(&self, name: &str) -> Option<&FuncSig> {
        self.functions.get(name)
    }
}

fn push_abi(out: &mut Vec<ValType>, t: AbiType) {
    match t {
        AbiType::Ptr | AbiType::Usize | AbiType::I32 | AbiType::I8 => out.push(ValType::I32),
        AbiType::I64 => out.push(ValType::I64),
        AbiType::F64 => out.push(ValType::F64),
        AbiType::Value => {
            out.push(ValType::I64);
            out.push(ValType::I64);
        }
    }
}

/// The wasm32 C ABI signature of a runtime import: pointers, `usize`, `i32`,
/// and `i8` are `i32`; `i64` is `i64`; `f64` is `f64`; a `Value` parameter is
/// two `i64`s; a `Value` result is returned through a hidden first `i32`
/// out-pointer parameter, and the function then has no result.
///
/// # Panics
/// If an import has more than one result and one of them is a `Value`.
pub fn runtime_import_signature(imp: &RuntimeImport) -> FuncSig {
    let mut params = Vec::new();
    let mut results = Vec::new();
    let value_result = imp.results.contains(&AbiType::Value);
    if value_result {
        assert_eq!(
            imp.results.len(),
            1,
            "`{}`: a Value result must be the only result",
            imp.symbol
        );
        params.push(ValType::I32);
    } else {
        for &r in imp.results {
            push_abi(&mut results, r);
        }
    }
    for &p in imp.params {
        push_abi(&mut params, p);
    }
    FuncSig { params, results }
}

/// A runtime import whose export is missing from the runtime module or has a
/// different type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeImportMismatch {
    /// The import's symbol.
    pub symbol: &'static str,
    /// The signature the import table implies.
    pub expected: FuncSig,
    /// The runtime module's signature, or `None` if it does not export the
    /// symbol as a function.
    pub found: Option<FuncSig>,
}

impl fmt::Display for RuntimeImportMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.found {
            None => write!(
                f,
                "{}: expected {}, but the runtime module does not export it",
                self.symbol, self.expected
            ),
            Some(found) => write!(
                f,
                "{}: expected {}, but the runtime module exports {}",
                self.symbol, self.expected, found
            ),
        }
    }
}

/// Checks every entry of a runtime import table against a runtime module's
/// exports and returns the entries that are missing or have a different
/// type, in table order.
pub fn check_runtime_imports<'a>(
    info: &RuntimeModuleInfo,
    imports: impl IntoIterator<Item = &'a RuntimeImport>,
) -> Vec<RuntimeImportMismatch> {
    let mut out = Vec::new();
    for imp in imports {
        let expected = runtime_import_signature(imp);
        let found = info.function(imp.symbol);
        if found != Some(&expected) {
            out.push(RuntimeImportMismatch {
                symbol: imp.symbol,
                expected,
                found: found.cloned(),
            });
        }
    }
    out
}

/// Formats the result of [`check_runtime_imports`] as a report: a summary
/// line, then one line per mismatch, missing exports first.
pub fn format_import_mismatches(mismatches: &[RuntimeImportMismatch]) -> String {
    if mismatches.is_empty() {
        return "all runtime imports match the runtime module".to_string();
    }
    let missing: Vec<_> = mismatches.iter().filter(|m| m.found.is_none()).collect();
    let wrong: Vec<_> = mismatches.iter().filter(|m| m.found.is_some()).collect();
    let mut s = format!(
        "{} runtime import(s) do not match the runtime module ({} missing, {} with a different type)",
        mismatches.len(),
        missing.len(),
        wrong.len()
    );
    for m in missing.iter().chain(&wrong) {
        s.push_str("\n  ");
        s.push_str(&m.to_string());
    }
    s
}

/// Formats a wasmparser function type for messages.
pub(crate) fn describe_func(t: &wasmparser::FuncType) -> String {
    format!("func {}", format_func_type(t))
}
