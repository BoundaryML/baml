//! The pack-time manifest: facts about exported functions that the run-time
//! export table does not carry, computed by `baml pack --shared` from the
//! linked MIR and linked into the library as two symbols,
//! `baml_boundary_manifest` (UTF-8 JSON bytes) and
//! `baml_boundary_manifest_len` (`usize`).
//!
//! `baml_cli` computes the content (`boundary_manifest.rs`) and links it
//! (`native_shared.rs`). The format is private to one build: the library and the manifest always come from the
//! same `baml pack` run.
//!
//! ```json
//! {"version": 2,
//!  "root_package": "user",
//!  "functions": [{"qualified_name": "...", "name": "...", "may_wait": true,
//!                 "method_of": "ns.Class" | null,
//!                 "type_params": ["T"],
//!                 "generic": {"params": [tpl...], "returns": tpl, "throws": tpl,
//!                             "bounds": [[{"iface": tpl, "args": [tpl...],
//!                                          "assoc": [["Name", tpl]...]}...]...]}}],
//!  "generic_classes": [{"p": "pkg", "ns": "a.b", "n": "Box", "fields": [tpl...]}],
//!  "not_exported": [{"name": "...", "reason": "..."}],
//!  "coverage": {...}}
//! ```
//! `functions[i]` describes export-table entry `i`. `generic` is present for
//! a function whose signature mentions a type parameter: the run-time types
//! cannot hold one, so the library reads those positions from the template
//! (format: `boundary_manifest.rs`, `template_json`). `method_of` is the
//! qualified name of the class a method belongs to, as `describe` writes it.

use serde_json::Value as Json;

pub const MANIFEST_VERSION: u64 = 2;

/// Facts about one export-table entry.
#[derive(Clone, Debug, Default)]
pub struct FunctionFacts {
    pub qualified_name: Option<String>,
    /// The name `describe` gives, when it is not the export table's (a
    /// function of another package is named by its qualified name).
    pub name: Option<String>,
    /// True when the function can sleep, await, spawn, do I/O, call a
    /// function value or a Rust `async` function, transitively.
    pub may_wait: bool,
    /// Qualified name of the class whose method this is.
    pub method_of: Option<String>,
    /// Names of the function frame's type-parameter slots, in slot order.
    pub type_params: Vec<String>,
    pub generic: Option<GenericSig>,
    /// A method of an `implements` block (`"impl"`).
    pub implements: Option<ImplFacts>,
    /// Per-parameter deterministic 64-bit digest of the parameter's default
    /// expression (`None` when the parameter has no default).
    pub default_digests: Vec<Option<u64>>,
}

/// The `implements` block an exported method comes from.
#[derive(Clone, Debug, Default)]
pub struct ImplFacts {
    /// The interface, as a template (`{"k": "iface", ..}`).
    pub interface: Json,
    /// The interface's type arguments, over the export's frame.
    pub args: Vec<Json>,
    pub method: String,
    /// The body is the interface's default.
    pub default: bool,
    /// A default method's frame `[Self, interface arguments.., own type
    /// parameters..]` over the export's own type parameters: substituted
    /// into the signature, and passed as the type arguments.
    pub frame: Option<Vec<Json>>,
}

/// A generic function's signature as templates (`Ty::TypeParam` positions).
#[derive(Clone, Debug, Default)]
pub struct GenericSig {
    pub params: Vec<Json>,
    pub returns: Json,
    pub throws: Json,
    /// Per frame slot, its interface bounds:
    /// `{"iface": tpl, "args": [tpl...], "assoc": [["Name", tpl]...]}`.
    pub bounds: Vec<Vec<Json>>,
}

/// A generic class's field types, as templates over its parameters (the
/// class object keeps them erased).
#[derive(Clone, Debug, Default)]
pub struct GenericClass {
    pub package: String,
    pub namespace: String,
    pub name: String,
    pub fields: Vec<Json>,
}

/// An interface's declared fields (the run-time `InterfaceObject` only stores
/// `field_count`).
#[derive(Clone, Debug, Default)]
pub struct InterfaceFieldDef {
    pub name: String,
    pub ty: Json,
}

#[derive(Clone, Debug, Default)]
pub struct InterfaceDef {
    pub package: String,
    pub namespace: String,
    pub name: String,
    pub fields: Vec<InterfaceFieldDef>,
}

/// A recursive type alias: its body over itself (`{"k": "alias"}` at the
/// self-references).
#[derive(Clone, Debug, Default)]
pub struct AliasDef {
    pub package: String,
    pub namespace: String,
    pub name: String,
    pub body: Json,
}

/// A function `baml pack` left out of the library, and why.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NotExported {
    pub name: String,
    pub reason: String,
}

#[derive(Clone, Debug, Default)]
pub struct Manifest {
    /// The root package's name: its types are named without a package.
    pub root_package: Option<String>,
    pub functions: Vec<FunctionFacts>,
    pub not_exported: Vec<NotExported>,
    pub generic_classes: Vec<GenericClass>,
    pub interfaces: Vec<InterfaceDef>,
    pub aliases: Vec<AliasDef>,
    /// The standard-library coverage count of this build (for reports).
    pub coverage: Option<Json>,
}

impl Manifest {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.is_empty() {
            return Ok(Self::default());
        }
        let j: Json = serde_json::from_slice(bytes).map_err(|e| format!("bad manifest: {e}"))?;
        if j.get("version").and_then(Json::as_u64) != Some(MANIFEST_VERSION) {
            return Err("unsupported boundary manifest version".to_string());
        }
        let str_of = |v: &Json, k: &str| v.get(k).and_then(Json::as_str).map(str::to_string);
        let functions = j
            .get("functions")
            .and_then(Json::as_array)
            .map(|fs| {
                fs.iter()
                    .map(|f| FunctionFacts {
                        qualified_name: str_of(f, "qualified_name"),
                        name: str_of(f, "name"),
                        may_wait: f.get("may_wait").and_then(Json::as_bool).unwrap_or(true),
                        method_of: str_of(f, "method_of"),
                        type_params: f
                            .get("type_params")
                            .and_then(Json::as_array)
                            .map(|ts| {
                                ts.iter()
                                    .map(|t| t.as_str().unwrap_or("").to_string())
                                    .collect()
                            })
                            .unwrap_or_default(),
                        implements: f.get("impl").map(|i| ImplFacts {
                            interface: i.get("interface").cloned().unwrap_or(Json::Null),
                            args: i
                                .get("args")
                                .and_then(Json::as_array)
                                .cloned()
                                .unwrap_or_default(),
                            method: str_of(i, "method").unwrap_or_default(),
                            default: i.get("default").and_then(Json::as_bool).unwrap_or(false),
                            frame: i.get("frame").and_then(Json::as_array).cloned(),
                        }),
                        generic: f.get("generic").map(|g| GenericSig {
                            params: g
                                .get("params")
                                .and_then(Json::as_array)
                                .cloned()
                                .unwrap_or_default(),
                            returns: g.get("returns").cloned().unwrap_or(Json::Null),
                            throws: g.get("throws").cloned().unwrap_or(Json::Null),
                            bounds: g
                                .get("bounds")
                                .and_then(Json::as_array)
                                .map(|slots| {
                                    slots
                                        .iter()
                                        .map(|s| s.as_array().cloned().unwrap_or_default())
                                        .collect()
                                })
                                .unwrap_or_default(),
                        }),
                        default_digests: f
                            .get("default_digests")
                            .and_then(Json::as_array)
                            .map(|ds| {
                                ds.iter()
                                    .map(|d| {
                                        d.as_str().and_then(|hex| u64::from_str_radix(hex, 16).ok())
                                    })
                                    .collect()
                            })
                            .unwrap_or_default(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let not_exported = j
            .get("not_exported")
            .and_then(Json::as_array)
            .map(|ns| {
                ns.iter()
                    .map(|n| NotExported {
                        name: str_of(n, "name").unwrap_or_default(),
                        reason: str_of(n, "reason").unwrap_or_default(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let generic_classes = j
            .get("generic_classes")
            .and_then(Json::as_array)
            .map(|cs| {
                cs.iter()
                    .map(|c| GenericClass {
                        package: str_of(c, "p").unwrap_or_default(),
                        namespace: str_of(c, "ns").unwrap_or_default(),
                        name: str_of(c, "n").unwrap_or_default(),
                        fields: c
                            .get("fields")
                            .and_then(Json::as_array)
                            .cloned()
                            .unwrap_or_default(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let interfaces = j
            .get("interfaces")
            .and_then(Json::as_array)
            .map(|ifaces| {
                ifaces
                    .iter()
                    .map(|c| InterfaceDef {
                        package: str_of(c, "p").unwrap_or_default(),
                        namespace: str_of(c, "ns").unwrap_or_default(),
                        name: str_of(c, "n").unwrap_or_default(),
                        fields: c
                            .get("fields")
                            .and_then(Json::as_array)
                            .map(|fs| {
                                fs.iter()
                                    .map(|f| InterfaceFieldDef {
                                        name: str_of(f, "name").unwrap_or_default(),
                                        ty: f.get("type").cloned().unwrap_or(Json::Null),
                                    })
                                    .collect()
                            })
                            .unwrap_or_default(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let aliases = j
            .get("aliases")
            .and_then(Json::as_array)
            .map(|cs| {
                cs.iter()
                    .map(|c| AliasDef {
                        package: str_of(c, "p").unwrap_or_default(),
                        namespace: str_of(c, "ns").unwrap_or_default(),
                        name: str_of(c, "n").unwrap_or_default(),
                        body: c.get("body").cloned().unwrap_or(Json::Null),
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(Self {
            generic_classes,
            interfaces,
            aliases,
            root_package: str_of(&j, "root_package"),
            functions,
            not_exported,
            coverage: j.get("coverage").cloned(),
        })
    }

    pub fn function(&self, export_index: usize) -> Option<&FunctionFacts> {
        self.functions.get(export_index)
    }
}
