//! Strum enums for fields that appear inside a BAML `generator` block.
//!
//! New backends or policies extend the enums here and the dispatch in
//! `baml-cli generate`.

/// Name of the generated SDK, and of its directory under `output_dir`, when a
/// generator omits `package_name`.
pub const DEFAULT_PACKAGE_NAME: &str = "baml_sdk";

/// Code-generation target. Surfaces as `output_type = "python/pydantic"`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, strum::EnumString, strum::Display, strum::VariantArray,
)]
pub enum OutputType {
    /// Python with Pydantic v2 models.
    #[strum(serialize = "python/pydantic")]
    PythonPydantic,
    /// Python with Pydantic v1 models.
    #[strum(serialize = "python/pydantic/v1")]
    PythonPydanticV1,
    /// TypeScript + Node.js native SDK.
    #[strum(serialize = "typescript/node")]
    TypescriptNode,
    /// Go SDK using the `baml_go` runtime.
    #[strum(serialize = "go")]
    Go,
    /// Rust SDK (`baml_native` runtime crate).
    #[strum(serialize = "rust")]
    Rust,
}

impl OutputType {
    /// Every supported generator target.
    pub const fn all() -> &'static [Self] {
        <Self as strum::VariantArray>::VARIANTS
    }

    /// User-facing name accepted by `baml bridge add`.
    pub const fn add_name(self) -> &'static str {
        match self {
            Self::PythonPydantic => "python/pydantic2",
            Self::PythonPydanticV1 => "python/pydantic/v1",
            Self::TypescriptNode => "typescript/node",
            Self::Go => "go",
            Self::Rust => "rust",
        }
    }

    /// The naming conventions this generator implements.
    pub const fn naming_support(self) -> NamingSupport {
        match self {
            Self::Go => NamingSupport::Only(NamingConvention::Language),
            Self::Rust | Self::PythonPydantic | Self::PythonPydanticV1 => NamingSupport::Either {
                default: NamingConvention::Language,
            },
            Self::TypescriptNode => NamingSupport::Only(NamingConvention::PreserveCase),
        }
    }

    /// The client modes (`async` / `sync`) this generator implements.
    pub const fn client_mode_support(self) -> ClientModeSupport {
        match self {
            Self::Go => ClientModeSupport::NotApplicable,
            Self::Rust | Self::PythonPydantic | Self::PythonPydanticV1 | Self::TypescriptNode => {
                ClientModeSupport::Either {
                    default: ClientMode::Async,
                }
            }
        }
    }

    /// Whether this target supports `backend = "native"` (`baml build --shared`).
    pub const fn supports_native_backend(self) -> bool {
        let _ = self;
        true
    }
}

/// Which runtime a generated SDK calls. Surfaces as `backend = "native"` in a
/// `[bridge.<name>]` section.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, strum::EnumString, strum::Display)]
#[strum(serialize_all = "kebab-case")]
pub enum Backend {
    /// Native AOT shared library (`baml build --shared`), called through its
    /// `baml_lib_*` C ABI.
    #[default]
    Native,
}

/// Identifier-casing policy a code generator must respect. Surfaces as
/// `naming_convention = "preserve-case"` or `naming_convention = "language"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, strum::EnumString, strum::Display)]
#[strum(serialize_all = "kebab-case")]
pub enum NamingConvention {
    /// Emit BAML identifiers verbatim.
    PreserveCase,
    /// Rewrite identifiers to the target language's idiomatic casing
    /// (e.g. `snake_case` for Python functions, `PascalCase` for classes).
    Language,
}

/// Which [`NamingConvention`]s a generator implements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NamingSupport {
    /// Only this convention; a manifest must name it.
    Only(NamingConvention),
    /// Both conventions; `baml generate add` writes `default`.
    Either { default: NamingConvention },
}

impl NamingSupport {
    /// The convention `baml generate add` writes.
    pub const fn default_convention(self) -> NamingConvention {
        match self {
            Self::Only(convention)
            | Self::Either {
                default: convention,
            } => convention,
        }
    }

    /// Whether a manifest may name `convention`.
    pub fn supports(self, convention: NamingConvention) -> bool {
        match self {
            Self::Only(only) => only == convention,
            Self::Either { .. } => true,
        }
    }
}

/// Whether generated SDK functions and methods are asynchronous or synchronous.
/// Surfaces as `client_mode = "async"` or `client_mode = "sync"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, strum::EnumString, strum::Display)]
#[strum(serialize_all = "kebab-case")]
pub enum ClientMode {
    /// Emit async functions and methods.
    #[default]
    Async,
    /// Emit synchronous (blocking) functions and methods.
    Sync,
}

/// Which [`ClientMode`]s a generator implements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientModeSupport {
    /// Target language has no async/sync function coloring (e.g. Go);
    /// `client_mode` must not be set in the manifest.
    NotApplicable,
    /// Both modes; `baml bridge add` writes `default`.
    Either { default: ClientMode },
}

impl ClientModeSupport {
    /// The mode `baml bridge add` writes, or `None` when the target has no
    /// async/sync distinction.
    pub const fn default_mode(self) -> Option<ClientMode> {
        match self {
            Self::NotApplicable => None,
            Self::Either { default: mode } => Some(mode),
        }
    }

    /// Whether a manifest may name `mode`.
    pub fn supports(self, mode: ClientMode) -> bool {
        let _ = mode;
        matches!(self, Self::Either { .. })
    }
}

/// Manifest-ready generator settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Generator {
    /// Code-generation target written as `output_type`.
    pub output_type: OutputType,
    /// Optional base directory written as `output_dir`.
    pub output_dir: Option<String>,
    /// Identifier-casing policy written as `naming_convention`.
    pub naming_convention: NamingConvention,
    /// Async vs sync calling mode written as `client_mode`, when applicable to
    /// the target language.
    pub client_mode: Option<ClientMode>,
    /// Go module import path for the generated SDK.
    pub sdk_import_path: Option<String>,
    /// Maximum typed union arity for Go output.
    pub max_typed_union_arity: Option<usize>,
}

impl From<OutputType> for Generator {
    fn from(output_type: OutputType) -> Self {
        Self {
            output_type,
            output_dir: None,
            naming_convention: output_type.naming_support().default_convention(),
            client_mode: output_type.client_mode_support().default_mode(),
            sdk_import_path: None,
            max_typed_union_arity: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ClientMode, ClientModeSupport, Generator, NamingConvention, NamingSupport, OutputType,
    };

    #[test]
    fn every_output_type_has_add_defaults() {
        for &output_type in OutputType::all() {
            let generator = Generator::from(output_type);
            let support = output_type.naming_support();
            let mode_support = output_type.client_mode_support();
            assert_eq!(generator.output_type, output_type);
            assert_eq!(generator.naming_convention, support.default_convention());
            assert!(support.supports(generator.naming_convention));
            assert_eq!(generator.client_mode, mode_support.default_mode());
            if let Some(mode) = generator.client_mode {
                assert!(mode_support.supports(mode));
            }
            assert!(!output_type.add_name().is_empty());
        }

        for output_type in [
            OutputType::Go,
            OutputType::Rust,
            OutputType::PythonPydantic,
            OutputType::PythonPydanticV1,
        ] {
            assert_eq!(
                Generator::from(output_type).naming_convention,
                NamingConvention::Language
            );
        }
        assert_eq!(
            Generator::from(OutputType::TypescriptNode).naming_convention,
            NamingConvention::PreserveCase
        );
        assert_eq!(
            OutputType::Rust.naming_support(),
            NamingSupport::Either {
                default: NamingConvention::Language
            }
        );
        for output_type in [
            OutputType::Rust,
            OutputType::PythonPydantic,
            OutputType::PythonPydanticV1,
            OutputType::TypescriptNode,
        ] {
            assert_eq!(
                output_type.client_mode_support(),
                ClientModeSupport::Either {
                    default: ClientMode::Async
                }
            );
            assert_eq!(
                Generator::from(output_type).client_mode,
                Some(ClientMode::Async)
            );
        }
        assert_eq!(
            OutputType::Go.client_mode_support(),
            ClientModeSupport::NotApplicable
        );
        assert_eq!(Generator::from(OutputType::Go).client_mode, None);
    }
}
