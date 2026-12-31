pub const DEFAULT_PACKAGE_NAME: &str = "baml_sdk";

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, strum::EnumString, strum::Display, strum::VariantArray,
)]
pub enum OutputType {
    #[strum(serialize = "python/pydantic")]
    PythonPydantic,
    #[strum(serialize = "python/pydantic/v1")]
    PythonPydanticV1,
    #[strum(serialize = "typescript/node")]
    TypescriptNode,
    #[strum(serialize = "go")]
    Go,
    #[strum(serialize = "rust")]
    Rust,
}

impl OutputType {
    pub const fn all() -> &'static [Self] {
        <Self as strum::VariantArray>::VARIANTS
    }

    pub const fn add_name(self) -> &'static str {
        match self {
            Self::PythonPydantic => "python/pydantic2",
            Self::PythonPydanticV1 => "python/pydantic/v1",
            Self::TypescriptNode => "typescript/node",
            Self::Go => "go",
            Self::Rust => "rust",
        }
    }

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
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, strum::EnumString, strum::Display)]
#[strum(serialize_all = "kebab-case")]
pub enum Backend {
    #[default]
    Native,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, strum::EnumString, strum::Display)]
#[strum(serialize_all = "kebab-case")]
pub enum NamingConvention {
    PreserveCase,
    Language,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NamingSupport {
    Only(NamingConvention),
    Either { default: NamingConvention },
}

impl NamingSupport {
    pub const fn default_convention(self) -> NamingConvention {
        match self {
            Self::Only(convention)
            | Self::Either {
                default: convention,
            } => convention,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Generator {
    pub output_type: OutputType,
    pub output_dir: Option<String>,
    pub naming_convention: NamingConvention,
    /// Async vs sync calling mode written as `client_mode`, when applicable to
    /// the target language.
    pub client_mode: Option<ClientMode>,
    pub sdk_import_path: Option<String>,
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
        Backend, ClientMode, ClientModeSupport, Generator, NamingConvention, NamingSupport,
        OutputType,
    };

    #[test]
    fn backend_parses_from_the_manifest_values() {
        assert!("bridge".parse::<Backend>().is_err());
        assert_eq!("native".parse::<Backend>(), Ok(Backend::Native));
        assert!("boundary".parse::<Backend>().is_err());
        assert_eq!(Backend::default(), Backend::Native);
    }

    #[test]
    fn every_output_type_has_add_defaults() {
        for &output_type in OutputType::all() {
            let generator = Generator::from(output_type);
            let support = output_type.naming_support();
            let mode_support = output_type.client_mode_support();
            assert_eq!(generator.output_type, output_type);
            assert_eq!(generator.naming_convention, support.default_convention());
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
