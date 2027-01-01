//! Typed pack-time boundary manifest shared between `baml_build` (writer) and
//! `bex2_boundary` (reader).
//!
//! `baml pack --native --shared` encodes [`BoundaryManifest`] with Borsh and
//! links it into the shared library as two `.rodata` symbols:
//! `baml_boundary_manifest` (bytes) and `baml_boundary_manifest_len` (`usize`).
//! `bex2_boundary` decodes it once at `baml_lib_init` and rejects corrupted,
//! truncated, or mismatched-version payloads instead of falling back to silent
//! defaults.

use borsh::{BorshDeserialize, BorshSerialize};
use thiserror::Error;

/// Wire format version for Borsh-encoded [`BoundaryManifest`] payloads.
///
/// Versions 1–2 were untyped JSON; version 3 is typed Borsh.
pub const BOUNDARY_MANIFEST_VERSION: u32 = 3;

#[derive(Debug, Error)]
pub enum BoundaryManifestError {
    #[error("bad boundary manifest: {0}")]
    Decode(#[from] std::io::Error),
    #[error("unsupported boundary manifest version: found {found}, expected {expected}")]
    UnsupportedVersion { found: u32, expected: u32 },
}

/// Package, dot-joined namespace, and item name identifying a declaration.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct QualifiedPath {
    pub package: String,
    pub namespace: String,
    pub name: String,
}

impl QualifiedPath {
    pub fn new(
        package: impl Into<String>,
        namespace: impl Into<String>,
        name: impl Into<String>,
    ) -> Self {
        Self {
            package: package.into(),
            namespace: namespace.into(),
            name: name.into(),
        }
    }
}

/// A literal value inside a [`ManifestTy`].
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum ManifestLiteral {
    Int(i64),
    Bigint(String),
    Float(String),
    String(String),
    Bool(bool),
}

/// One implementor's associated-type binding inside [`ManifestTy::Projection`].
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ManifestProjectionImpl {
    pub for_ty: ManifestTy,
    pub ty: ManifestTy,
}

/// A typed signature/field/alias template carried in the boundary manifest.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum ManifestTy {
    Null,
    Bool,
    Int,
    Float,
    String,
    Bytes,
    Bigint,
    Unknown,
    Never,
    Type,
    /// Enclosing declaration's type parameter (frame slot `i`).
    TypeParam(u32),
    /// Implementation's own type parameter inside a projection's `for_ty`/`ty`.
    ImplParam(u32),
    Literal(ManifestLiteral),
    Class {
        path: QualifiedPath,
        args: Vec<ManifestTy>,
    },
    Enum(QualifiedPath),
    EnumVariant {
        path: QualifiedPath,
        variant: String,
    },
    Interface {
        path: QualifiedPath,
        args: Vec<ManifestTy>,
        assoc: Vec<(String, ManifestTy)>,
    },
    List(Box<ManifestTy>),
    Map {
        key: Box<ManifestTy>,
        value: Box<ManifestTy>,
    },
    Tuple(Vec<ManifestTy>),
    Union(Vec<ManifestTy>),
    Function {
        params: Vec<ManifestTy>,
        /// Optional parameter layout when at least one parameter is optional:
        /// `None` for required positional parameters, `Some(name)` for optional
        /// named parameters. Empty when all parameters are required positional.
        param_layout: Vec<Option<String>>,
        ret: Box<ManifestTy>,
        throws: Box<ManifestTy>,
    },
    Future {
        value: Box<ManifestTy>,
        throws: Box<ManifestTy>,
    },
    /// Reference to a recursive type alias whose body is listed in
    /// [`BoundaryManifest::aliases`].
    Alias(QualifiedPath),
    /// Unpinned associated-type projection (`T.Item`) with candidate
    /// implementors.
    Projection {
        base: Box<ManifestTy>,
        impls: Vec<ManifestProjectionImpl>,
        member: String,
    },
    Erased,
}

impl ManifestTy {
    /// Converts every [`Self::TypeParam`] into [`Self::ImplParam`] recursively,
    /// used when encoding a projection implementor pattern and its binding.
    pub fn into_impl_params(self) -> Self {
        match self {
            Self::TypeParam(i) => Self::ImplParam(i),
            Self::Class { path, args } => Self::Class {
                path,
                args: args.into_iter().map(Self::into_impl_params).collect(),
            },
            Self::Interface { path, args, assoc } => Self::Interface {
                path,
                args: args.into_iter().map(Self::into_impl_params).collect(),
                assoc: assoc
                    .into_iter()
                    .map(|(k, v)| (k, v.into_impl_params()))
                    .collect(),
            },
            Self::List(inner) => Self::List(Box::new(inner.into_impl_params())),
            Self::Map { key, value } => Self::Map {
                key: Box::new(key.into_impl_params()),
                value: Box::new(value.into_impl_params()),
            },
            Self::Tuple(items) => {
                Self::Tuple(items.into_iter().map(Self::into_impl_params).collect())
            }
            Self::Union(members) => {
                Self::Union(members.into_iter().map(Self::into_impl_params).collect())
            }
            Self::Function {
                params,
                param_layout,
                ret,
                throws,
            } => Self::Function {
                params: params.into_iter().map(Self::into_impl_params).collect(),
                param_layout,
                ret: Box::new(ret.into_impl_params()),
                throws: Box::new(throws.into_impl_params()),
            },
            Self::Future { value, throws } => Self::Future {
                value: Box::new(value.into_impl_params()),
                throws: Box::new(throws.into_impl_params()),
            },
            Self::Projection {
                base,
                impls,
                member,
            } => Self::Projection {
                base: Box::new(base.into_impl_params()),
                impls: impls
                    .into_iter()
                    .map(|it| ManifestProjectionImpl {
                        for_ty: it.for_ty.into_impl_params(),
                        ty: it.ty.into_impl_params(),
                    })
                    .collect(),
                member,
            },
            other => other,
        }
    }
}

/// An interface bound on one type-parameter frame slot.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ManifestBound {
    pub iface: ManifestTy,
    pub args: Vec<ManifestTy>,
    pub assoc: Vec<(String, ManifestTy)>,
}

/// Signature templates and bounds for a generic function (or a function naming
/// a recursive type alias).
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ManifestGenericSig {
    pub params: Vec<ManifestTy>,
    pub returns: ManifestTy,
    pub throws: ManifestTy,
    /// Per frame slot, its interface bounds.
    pub bounds: Vec<Vec<ManifestBound>>,
}

/// Facts for a method belonging to an `implements` block.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ManifestImplFacts {
    pub interface: ManifestTy,
    pub args: Vec<ManifestTy>,
    pub method: String,
    pub default: bool,
    /// A default method's frame `[Self, interface arguments.., own type
    /// parameters..]` over the export's own type parameters: substituted into
    /// the signature and passed as the type arguments.
    pub frame: Option<Vec<ManifestTy>>,
}

/// Pack-time facts for one export-table entry.
#[derive(Clone, Debug, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ManifestFunction {
    pub qualified_name: Option<String>,
    pub name: Option<String>,
    pub may_wait: bool,
    pub method_of: Option<String>,
    pub type_params: Vec<String>,
    pub generic: Option<ManifestGenericSig>,
    pub implements: Option<ManifestImplFacts>,
    pub default_digests: Vec<Option<u64>>,
}

/// A generic class's field types as templates over its type parameters.
#[derive(Clone, Debug, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ManifestGenericClass {
    pub path: QualifiedPath,
    pub fields: Vec<ManifestTy>,
}

/// An interface's declared field (name + template type).
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ManifestInterfaceField {
    pub name: String,
    pub ty: ManifestTy,
}

/// A parameter of a virtual interface method.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ManifestInterfaceParam {
    pub name: String,
    pub ty: ManifestTy,
    pub has_default: bool,
}

/// A virtual instance method of an interface (in `InterfaceObject.methods`
/// dispatch order).
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ManifestInterfaceMethod {
    pub idx: u32,
    pub name: String,
    pub may_wait: bool,
    pub type_params: Vec<String>,
    pub iface_arity: u32,
    pub params: Vec<ManifestInterfaceParam>,
    pub returns: ManifestTy,
    pub throws: ManifestTy,
}

/// Interface metadata from the pack-time manifest.
#[derive(Clone, Debug, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ManifestInterface {
    pub path: QualifiedPath,
    pub type_params: Vec<String>,
    pub fields: Vec<ManifestInterfaceField>,
    pub methods: Vec<ManifestInterfaceMethod>,
}

/// A recursive type alias: its body over itself (`ManifestTy::Alias` at self
/// references).
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ManifestAlias {
    pub path: QualifiedPath,
    pub body: ManifestTy,
}

/// A root-package function omitted from the boundary export table and why.
#[derive(Clone, Debug, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ManifestNotExported {
    pub name: String,
    pub reason: String,
}

/// Summary of native runtime coverage recorded at pack time.
#[derive(Clone, Debug, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ManifestCoverage {
    pub rust_functions: u32,
    pub native: u32,
    pub unimplemented: u32,
}

/// The complete pack-time boundary manifest linked into a `--shared` library.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct BoundaryManifest {
    pub version: u32,
    pub root_package: Option<String>,
    pub functions: Vec<ManifestFunction>,
    pub not_exported: Vec<ManifestNotExported>,
    pub generic_classes: Vec<ManifestGenericClass>,
    pub interfaces: Vec<ManifestInterface>,
    pub aliases: Vec<ManifestAlias>,
    pub coverage: Option<ManifestCoverage>,
}

impl Default for BoundaryManifest {
    fn default() -> Self {
        Self {
            version: BOUNDARY_MANIFEST_VERSION,
            root_package: None,
            functions: Vec::new(),
            not_exported: Vec::new(),
            generic_classes: Vec::new(),
            interfaces: Vec::new(),
            aliases: Vec::new(),
            coverage: None,
        }
    }
}

impl BoundaryManifest {
    /// Serializes this manifest into Borsh bytes.
    pub fn encode(&self) -> Result<Vec<u8>, std::io::Error> {
        borsh::to_vec(self)
    }

    /// Decodes a Borsh-encoded manifest, rejecting unknown versions, truncated
    /// payloads, and trailing garbage. An empty slice yields [`Self::default`].
    pub fn decode(bytes: &[u8]) -> Result<Self, BoundaryManifestError> {
        if bytes.is_empty() {
            return Ok(Self::default());
        }
        let manifest: Self = borsh::from_slice(bytes)?;
        if manifest.version != BOUNDARY_MANIFEST_VERSION {
            return Err(BoundaryManifestError::UnsupportedVersion {
                found: manifest.version,
                expected: BOUNDARY_MANIFEST_VERSION,
            });
        }
        Ok(manifest)
    }

    pub fn function(&self, export_index: usize) -> Option<&ManifestFunction> {
        self.functions.get(export_index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_manifest() -> BoundaryManifest {
        let box_path = QualifiedPath::new("user", "containers", "Box");
        let iface_path = QualifiedPath::new("user", "", "Formatter");
        let alias_path = QualifiedPath::new("baml", "json", "json");
        let enum_path = QualifiedPath::new("user", "", "Color");

        BoundaryManifest {
            version: BOUNDARY_MANIFEST_VERSION,
            root_package: Some("user".to_string()),
            functions: vec![ManifestFunction {
                qualified_name: Some("containers.Box.map".to_string()),
                name: Some("containers.Box.map".to_string()),
                may_wait: false,
                method_of: Some("containers.Box".to_string()),
                type_params: vec!["T".to_string(), "U".to_string()],
                generic: Some(ManifestGenericSig {
                    params: vec![
                        ManifestTy::Class {
                            path: box_path.clone(),
                            args: vec![ManifestTy::TypeParam(0)],
                        },
                        ManifestTy::Function {
                            params: vec![ManifestTy::TypeParam(0), ManifestTy::String],
                            param_layout: vec![None, Some("label".to_string())],
                            ret: Box::new(ManifestTy::TypeParam(1)),
                            throws: Box::new(ManifestTy::Unknown),
                        },
                    ],
                    returns: ManifestTy::Projection {
                        base: Box::new(ManifestTy::TypeParam(0)),
                        impls: vec![ManifestProjectionImpl {
                            for_ty: ManifestTy::Class {
                                path: box_path.clone(),
                                args: vec![ManifestTy::TypeParam(0)],
                            }
                            .into_impl_params(),
                            ty: ManifestTy::List(Box::new(ManifestTy::TypeParam(0)))
                                .into_impl_params(),
                        }],
                        member: "Formatter.Out".to_string(),
                    },
                    throws: ManifestTy::Union(vec![
                        ManifestTy::Null,
                        ManifestTy::Literal(ManifestLiteral::String("oops".to_string())),
                        ManifestTy::EnumVariant {
                            path: enum_path.clone(),
                            variant: "Red".to_string(),
                        },
                    ]),
                    bounds: vec![vec![ManifestBound {
                        iface: ManifestTy::Interface {
                            path: iface_path.clone(),
                            args: Vec::new(),
                            assoc: Vec::new(),
                        },
                        args: vec![ManifestTy::Int],
                        assoc: vec![("Out".to_string(), ManifestTy::String)],
                    }]],
                }),
                implements: Some(ManifestImplFacts {
                    interface: ManifestTy::Interface {
                        path: iface_path.clone(),
                        args: Vec::new(),
                        assoc: Vec::new(),
                    },
                    args: vec![ManifestTy::TypeParam(0)],
                    method: "format".to_string(),
                    default: true,
                    frame: Some(vec![
                        ManifestTy::Class {
                            path: box_path.clone(),
                            args: vec![ManifestTy::TypeParam(0)],
                        },
                        ManifestTy::TypeParam(1),
                    ]),
                }),
                default_digests: vec![None, Some(0xdead_beef_cafe_babe)],
            }],
            not_exported: vec![ManifestNotExported {
                name: "secret".to_string(),
                reason: "not available natively".to_string(),
            }],
            generic_classes: vec![ManifestGenericClass {
                path: box_path,
                fields: vec![
                    ManifestTy::TypeParam(0),
                    ManifestTy::Map {
                        key: Box::new(ManifestTy::String),
                        value: Box::new(ManifestTy::Tuple(vec![
                            ManifestTy::Bool,
                            ManifestTy::Float,
                            ManifestTy::Bytes,
                            ManifestTy::Bigint,
                            ManifestTy::Never,
                            ManifestTy::Type,
                            ManifestTy::Enum(enum_path),
                            ManifestTy::Future {
                                value: Box::new(ManifestTy::Int),
                                throws: Box::new(ManifestTy::Erased),
                            },
                        ])),
                    },
                ],
            }],
            interfaces: vec![ManifestInterface {
                path: iface_path.clone(),
                type_params: vec!["A".to_string()],
                fields: vec![ManifestInterfaceField {
                    name: "prefix".to_string(),
                    ty: ManifestTy::String,
                }],
                methods: vec![ManifestInterfaceMethod {
                    idx: 0,
                    name: "format".to_string(),
                    may_wait: false,
                    type_params: vec!["A".to_string()],
                    iface_arity: 1,
                    params: vec![
                        ManifestInterfaceParam {
                            name: "self".to_string(),
                            ty: ManifestTy::Interface {
                                path: iface_path,
                                args: vec![ManifestTy::TypeParam(0)],
                                assoc: Vec::new(),
                            },
                            has_default: false,
                        },
                        ManifestInterfaceParam {
                            name: "value".to_string(),
                            ty: ManifestTy::TypeParam(0),
                            has_default: true,
                        },
                    ],
                    returns: ManifestTy::String,
                    throws: ManifestTy::Unknown,
                }],
            }],
            aliases: vec![ManifestAlias {
                path: alias_path.clone(),
                body: ManifestTy::Union(vec![
                    ManifestTy::Null,
                    ManifestTy::List(Box::new(ManifestTy::Alias(alias_path))),
                ]),
            }],
            coverage: Some(ManifestCoverage {
                rust_functions: 100,
                native: 95,
                unimplemented: 5,
            }),
        }
    }

    #[test]
    fn round_trip_full_manifest() {
        let original = sample_manifest();
        let bytes = original.encode().expect("encode");
        let decoded = BoundaryManifest::decode(&bytes).expect("decode");
        assert_eq!(decoded, original);
    }

    #[test]
    fn empty_bytes_yields_default() {
        assert_eq!(
            BoundaryManifest::decode(&[]).expect("empty decode"),
            BoundaryManifest::default()
        );
    }

    #[test]
    fn rejects_wrong_version() {
        let mut manifest = BoundaryManifest::default();
        manifest.version = 2;
        let bytes = manifest.encode().expect("encode");
        let err = BoundaryManifest::decode(&bytes).unwrap_err();
        assert!(matches!(
            err,
            BoundaryManifestError::UnsupportedVersion {
                found: 2,
                expected: BOUNDARY_MANIFEST_VERSION
            }
        ));
    }

    #[test]
    fn rejects_truncated_trailing_and_json_payloads() {
        let bytes = sample_manifest().encode().expect("encode");
        assert!(BoundaryManifest::decode(&bytes[..bytes.len() - 1]).is_err());

        let mut with_trailing = bytes.clone();
        with_trailing.push(0);
        assert!(BoundaryManifest::decode(&with_trailing).is_err());

        assert!(BoundaryManifest::decode(br#"{"version":2,"functions":[]}"#).is_err());
    }
}
