//! Reads a core wasm module into the form the linker works on.
//!
//! Sections are kept as `wasmparser` views into the input bytes; function
//! bodies and constant expressions are re-encoded later with new indices.

use wasmparser::{
    CompositeInnerType, ConstExpr, Data, Element, ExternalKind, FuncType, FunctionBody, GlobalType,
    KnownCustom, MemoryType, Operator, Parser, Payload, TableInit, TableType, TypeRef, Validator,
    WasmFeatures,
};

use super::{LinkError, Which};

/// Features accepted in linker inputs and required of its output. This is
/// the emitter's set plus reference types, which rustc's output declares
/// (it encodes `call_indirect`'s table index as an LEB, which needs it).
pub(crate) fn link_features() -> WasmFeatures {
    WasmFeatures::WASM2 | WasmFeatures::TAIL_CALL
}

/// Validates a module with [`link_features`].
pub(crate) fn validate(bytes: &[u8]) -> Result<(), String> {
    Validator::new_with_features(link_features())
        .validate_all(bytes)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// One import.
#[derive(Clone, Debug)]
pub(crate) struct ImportEntry<'a> {
    pub(crate) module: &'a str,
    pub(crate) name: &'a str,
    pub(crate) ty: TypeRef,
}

/// A defined table.
#[derive(Clone, Debug)]
pub(crate) struct TableDef<'a> {
    pub(crate) ty: TableType,
    pub(crate) init: TableInit<'a>,
}

/// A defined global.
#[derive(Clone, Debug)]
pub(crate) struct GlobalDef<'a> {
    pub(crate) ty: GlobalType,
    pub(crate) init: ConstExpr<'a>,
}

/// One export.
#[derive(Clone, Debug)]
pub(crate) struct ExportEntry<'a> {
    pub(crate) name: &'a str,
    pub(crate) kind: ExternalKind,
    pub(crate) index: u32,
}

/// A custom section other than `name`.
#[derive(Clone, Debug)]
pub(crate) struct Custom<'a> {
    pub(crate) name: &'a str,
    pub(crate) data: &'a [u8],
    /// Offset of `data` in the module bytes.
    pub(crate) data_offset: usize,
}

/// A parsed module. Index spaces follow the wasm rules: imports first.
pub(crate) struct ParsedModule<'a> {
    pub(crate) bytes: &'a [u8],
    pub(crate) types: Vec<FuncType>,
    pub(crate) imports: Vec<ImportEntry<'a>>,
    /// Type index of every function, imports first.
    pub(crate) func_types: Vec<u32>,
    pub(crate) num_func_imports: u32,
    /// Type of every table, imports first.
    pub(crate) table_types: Vec<TableType>,
    pub(crate) tables: Vec<TableDef<'a>>,
    /// Type of every memory, imports first.
    pub(crate) memory_types: Vec<MemoryType>,
    pub(crate) num_memory_imports: u32,
    /// Type of every global, imports first.
    pub(crate) global_types: Vec<GlobalType>,
    pub(crate) num_global_imports: u32,
    pub(crate) globals: Vec<GlobalDef<'a>>,
    pub(crate) exports: Vec<ExportEntry<'a>>,
    pub(crate) start: Option<u32>,
    pub(crate) elements: Vec<Element<'a>>,
    pub(crate) data: Vec<Data<'a>>,
    pub(crate) has_data_count: bool,
    pub(crate) bodies: Vec<FunctionBody<'a>>,
    /// Offset in the module bytes of the code section's contents.
    pub(crate) code_section_offset: Option<usize>,
    /// Offset in the module bytes of the data section's contents.
    pub(crate) data_section_offset: Option<usize>,
    /// The `name` section's contents and their offset.
    pub(crate) name_section: Option<(&'a [u8], usize)>,
    pub(crate) customs: Vec<Custom<'a>>,
}

impl<'a> ParsedModule<'a> {
    /// Validates and parses a module.
    pub(crate) fn parse(bytes: &'a [u8], which: Which) -> Result<Self, LinkError> {
        validate(bytes).map_err(|message| LinkError::InvalidInput { which, message })?;
        let err = |e: wasmparser::BinaryReaderError| LinkError::InvalidInput {
            which,
            message: e.to_string(),
        };
        let unsupported = |message: String| LinkError::Unsupported { which, message };
        let mut m = ParsedModule {
            bytes,
            types: Vec::new(),
            imports: Vec::new(),
            func_types: Vec::new(),
            num_func_imports: 0,
            table_types: Vec::new(),
            tables: Vec::new(),
            memory_types: Vec::new(),
            num_memory_imports: 0,
            global_types: Vec::new(),
            num_global_imports: 0,
            globals: Vec::new(),
            exports: Vec::new(),
            start: None,
            elements: Vec::new(),
            data: Vec::new(),
            has_data_count: false,
            bodies: Vec::new(),
            code_section_offset: None,
            data_section_offset: None,
            name_section: None,
            customs: Vec::new(),
        };
        for payload in Parser::new(0).parse_all(bytes) {
            match payload.map_err(err)? {
                Payload::TypeSection(r) => {
                    for group in r {
                        let group = group.map_err(err)?;
                        if group.is_explicit_rec_group() {
                            return Err(unsupported("recursive type groups".into()));
                        }
                        for sub in group.into_types() {
                            match sub.composite_type.inner {
                                CompositeInnerType::Func(f)
                                    if sub.is_final && sub.supertype_idx.is_none() =>
                                {
                                    m.types.push(f);
                                }
                                _ => return Err(unsupported("non-function types".into())),
                            }
                        }
                    }
                }
                Payload::ImportSection(r) => {
                    for imp in r.into_imports() {
                        let imp = imp.map_err(err)?;
                        match imp.ty {
                            TypeRef::Func(t) => {
                                m.func_types.push(t);
                                m.num_func_imports += 1;
                            }
                            TypeRef::Table(t) => m.table_types.push(t),
                            TypeRef::Memory(t) => {
                                m.memory_types.push(t);
                                m.num_memory_imports += 1;
                            }
                            TypeRef::Global(t) => {
                                m.global_types.push(t);
                                m.num_global_imports += 1;
                            }
                            _ => {
                                return Err(unsupported(format!(
                                    "import `{}.{}` of this kind",
                                    imp.module, imp.name
                                )));
                            }
                        }
                        m.imports.push(ImportEntry {
                            module: imp.module,
                            name: imp.name,
                            ty: imp.ty,
                        });
                    }
                }
                Payload::FunctionSection(r) => {
                    for t in r {
                        m.func_types.push(t.map_err(err)?);
                    }
                }
                Payload::TableSection(r) => {
                    for t in r {
                        let t = t.map_err(err)?;
                        m.table_types.push(t.ty);
                        m.tables.push(TableDef {
                            ty: t.ty,
                            init: t.init,
                        });
                    }
                }
                Payload::MemorySection(r) => {
                    for t in r {
                        m.memory_types.push(t.map_err(err)?);
                    }
                }
                Payload::GlobalSection(r) => {
                    for g in r {
                        let g = g.map_err(err)?;
                        m.global_types.push(g.ty);
                        m.globals.push(GlobalDef {
                            ty: g.ty,
                            init: g.init_expr,
                        });
                    }
                }
                Payload::ExportSection(r) => {
                    for e in r {
                        let e = e.map_err(err)?;
                        m.exports.push(ExportEntry {
                            name: e.name,
                            kind: e.kind,
                            index: e.index,
                        });
                    }
                }
                Payload::StartSection { func, .. } => m.start = Some(func),
                Payload::ElementSection(r) => {
                    for e in r {
                        m.elements.push(e.map_err(err)?);
                    }
                }
                Payload::DataCountSection { .. } => m.has_data_count = true,
                Payload::DataSection(r) => {
                    m.data_section_offset = Some(r.range().start);
                    for d in r {
                        m.data.push(d.map_err(err)?);
                    }
                }
                Payload::CodeSectionStart { range, .. } => {
                    m.code_section_offset = Some(range.start);
                }
                Payload::CodeSectionEntry(body) => m.bodies.push(body),
                Payload::CustomSection(c) => {
                    if let KnownCustom::Name(_) = c.as_known() {
                        m.name_section = Some((c.data(), c.data_offset()));
                    } else {
                        m.customs.push(Custom {
                            name: c.name(),
                            data: c.data(),
                            data_offset: c.data_offset(),
                        });
                    }
                }
                Payload::TagSection(_) => return Err(unsupported("tags".into())),
                Payload::Version { .. } | Payload::End(_) => {}
                other => {
                    return Err(unsupported(format!("section {other:?}")));
                }
            }
        }
        Ok(m)
    }

    pub(crate) fn num_funcs(&self) -> u32 {
        u32::try_from(self.func_types.len()).expect("function count fits in u32")
    }

    pub(crate) fn num_globals(&self) -> u32 {
        u32::try_from(self.global_types.len()).expect("global count fits in u32")
    }

    /// The type of function `f`.
    pub(crate) fn func_type(&self, f: u32) -> &FuncType {
        &self.types[self.func_types[f as usize] as usize]
    }

    /// The body of defined function `f` (an index in the function space).
    pub(crate) fn body(&self, f: u32) -> Option<&FunctionBody<'a>> {
        f.checked_sub(self.num_func_imports)
            .map(|i| &self.bodies[i as usize])
    }

    /// Evaluates a constant `i32` expression: `i32.const`, or `global.get`
    /// of an immutable defined global whose initialiser is constant.
    pub(crate) fn eval_i32(&self, expr: &ConstExpr<'_>) -> Option<i32> {
        self.eval_i32_depth(expr, 0)
    }

    fn eval_i32_depth(&self, expr: &ConstExpr<'_>, depth: u32) -> Option<i32> {
        if depth > 16 {
            return None;
        }
        let mut r = expr.get_operators_reader();
        let v = match r.read().ok()? {
            Operator::I32Const { value } => value,
            Operator::GlobalGet { global_index } => {
                let g = global_index.checked_sub(self.num_global_imports)?;
                let def = self.globals.get(g as usize)?;
                if def.ty.mutable {
                    return None;
                }
                self.eval_i32_depth(&def.init, depth + 1)?
            }
            _ => return None,
        };
        match r.read().ok()? {
            Operator::End if r.eof() => Some(v),
            _ => None,
        }
    }

    /// The export with the given name.
    pub(crate) fn export(&self, name: &str) -> Option<&ExportEntry<'a>> {
        self.exports.iter().find(|e| e.name == name)
    }
}

/// Formats a function type as `(i32, i64) -> (i64)`.
pub(crate) fn format_func_type(t: &FuncType) -> String {
    let list = |v: &[wasmparser::ValType]| {
        v.iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!("({}) -> ({})", list(t.params()), list(t.results()))
}
