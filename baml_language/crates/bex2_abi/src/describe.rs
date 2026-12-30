//! Shared [`ExportTable`] v3 reader used by both native (`bex2_embed` /
//! `bex2_boundary`) and WebAssembly (`bex2_runtime::embed` / `bex2_wasm`)
//! embeddings so every target inspects compiled exports through one contract.

use std::fmt;

use bex2_heap_types::{TypeObject, usize_from_u64};

use crate::abi::{
    EXPORT_TABLE_VERSION, ExportTable, ExportedFunc, ExportedParam, ExportedType, TrampolineFn,
};

/// Failure to read a compiled program's [`ExportTable`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DescribeError {
    /// The export table pointer was null.
    NullTable,
    /// The table version does not match [`EXPORT_TABLE_VERSION`].
    UnsupportedVersion { found: u32, expected: u32 },
}

impl fmt::Display for DescribeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NullTable => write!(f, "export table pointer is null"),
            Self::UnsupportedVersion { found, expected } => write!(
                f,
                "unsupported export table version {found} (expected {expected})"
            ),
        }
    }
}

impl std::error::Error for DescribeError {}

/// One parameter of an exported BAML function from [`ExportTable`].
#[derive(Debug, Clone, Copy)]
pub struct ParamDescriptor<'a> {
    pub name: &'a str,
    pub ty: *const TypeObject,
    pub has_default: bool,
}

/// One exported BAML function from [`ExportTable`] v3 (including `throws_ty`).
#[derive(Debug, Clone)]
pub struct FuncDescriptor<'a> {
    pub name: &'a str,
    pub doc: &'a str,
    pub trampoline: TrampolineFn,
    pub params: Vec<ParamDescriptor<'a>>,
    pub return_ty: *const TypeObject,
    pub throws_ty: *const TypeObject,
}

impl FuncDescriptor<'_> {
    /// Returns `true` when this function declares a non-`never` `throws` type.
    ///
    /// # Safety
    /// If `self.throws_ty` is non-null, it must point to a valid static [`TypeObject`].
    #[must_use]
    pub unsafe fn has_throws(&self) -> bool {
        !self.throws_ty.is_null()
            && !matches!(
                unsafe { &(*self.throws_ty).ty },
                baml_type::RealizedTy::Never
            )
    }
}

/// One exported BAML type from [`ExportTable`].
#[derive(Debug, Clone, Copy)]
pub struct TypeDescriptor<'a> {
    pub name: &'a str,
    pub ty: *const TypeObject,
}

/// Decoded view over a static compiled [`ExportTable`] v3.
#[derive(Debug, Clone)]
pub struct ProgramExportInfo<'a> {
    pub version: u32,
    pub funcs: Vec<FuncDescriptor<'a>>,
    pub types: Vec<TypeDescriptor<'a>>,
}

unsafe fn read_utf8<'a>(ptr: *const u8, len: u64) -> &'a str {
    let len = usize_from_u64(len);
    if ptr.is_null() || len == 0 {
        return "";
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    std::str::from_utf8(bytes).unwrap_or("")
}

/// Validates and decodes a static [`ExportTable`] v3 into [`ProgramExportInfo`].
///
/// # Safety
/// If `table` is non-null, it and all interior pointers (`funcs_ptr`,
/// `params_ptr`, `types_ptr`, string slices) must point to valid static rodata
/// emitted by `baml_cranelift` or `baml_wasm` for at least `'a`.
pub unsafe fn describe_export_table<'a>(
    table: *const ExportTable,
) -> Result<ProgramExportInfo<'a>, DescribeError> {
    if table.is_null() {
        return Err(DescribeError::NullTable);
    }
    let et = unsafe { &*table };
    if et.version != EXPORT_TABLE_VERSION {
        return Err(DescribeError::UnsupportedVersion {
            found: et.version,
            expected: EXPORT_TABLE_VERSION,
        });
    }

    let func_count = usize_from_u64(et.func_count);
    let raw_funcs: &[ExportedFunc] = if func_count == 0 || et.funcs_ptr.get().is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(et.funcs_ptr.get(), func_count) }
    };

    let mut funcs = Vec::with_capacity(raw_funcs.len());
    for f in raw_funcs {
        let name = unsafe { read_utf8(f.name_ptr.get(), f.name_len) };
        let doc = unsafe { read_utf8(f.doc_ptr.get(), f.doc_len) };
        let param_count = usize_from_u64(f.param_count);
        let raw_params: &[ExportedParam] = if param_count == 0 || f.params_ptr.get().is_null() {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(f.params_ptr.get(), param_count) }
        };
        let mut params = Vec::with_capacity(raw_params.len());
        for p in raw_params {
            params.push(ParamDescriptor {
                name: unsafe { read_utf8(p.name_ptr.get(), p.name_len) },
                ty: p.ty.get(),
                has_default: p.has_default != 0,
            });
        }
        funcs.push(FuncDescriptor {
            name,
            doc,
            trampoline: f.trampoline.get(),
            params,
            return_ty: f.return_ty.get(),
            throws_ty: f.throws_ty.get(),
        });
    }

    let type_count = usize_from_u64(et.type_count);
    let raw_types: &[ExportedType] = if type_count == 0 || et.types_ptr.get().is_null() {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(et.types_ptr.get(), type_count) }
    };
    let mut types = Vec::with_capacity(raw_types.len());
    for t in raw_types {
        types.push(TypeDescriptor {
            name: unsafe { read_utf8(t.name_ptr.get(), t.name_len) },
            ty: t.ty.get(),
        });
    }

    Ok(ProgramExportInfo {
        version: et.version,
        funcs,
        types,
    })
}
