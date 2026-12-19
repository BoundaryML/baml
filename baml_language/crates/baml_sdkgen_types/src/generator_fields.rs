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
    #[strum(serialize = "swift")]
    Swift,
    #[strum(serialize = "go")]
    Go,
    #[strum(serialize = "rust")]
    Rust,
    #[strum(serialize = "typescript/web")]
    TypescriptWeb,
    #[strum(serialize = "java")]
    Java,
    #[strum(serialize = "cpp")]
    Cpp,
    #[strum(serialize = "csharp")]
    CSharp,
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
            Self::TypescriptWeb => "typescript/web",
            Self::Swift => "swift",
            Self::Go => "go",
            Self::Rust => "rust",
            Self::Java => "java",
            Self::Cpp => "cpp",
            Self::CSharp => "csharp",
        }
    }

    pub const fn naming_support(self) -> NamingSupport {
        match self {
            Self::Go | Self::CSharp => NamingSupport::Only(NamingConvention::Language),
            Self::Rust | Self::PythonPydantic | Self::PythonPydanticV1 => NamingSupport::Either {
                default: NamingConvention::Language,
            },
            Self::TypescriptNode | Self::TypescriptWeb | Self::Swift | Self::Java | Self::Cpp => {
                NamingSupport::Only(NamingConvention::PreserveCase)
            }
        }
    }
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

    pub fn supports(self, convention: NamingConvention) -> bool {
        match self {
            Self::Only(only) => only == convention,
            Self::Either { .. } => true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Generator {
    pub output_type: OutputType,
    pub output_dir: Option<String>,
    pub naming_convention: NamingConvention,
    pub sdk_import_path: Option<String>,
    pub max_typed_union_arity: Option<usize>,
}

impl From<OutputType> for Generator {
    fn from(output_type: OutputType) -> Self {
        Self {
            output_type,
            output_dir: None,
            naming_convention: output_type.naming_support().default_convention(),
            sdk_import_path: None,
            max_typed_union_arity: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Generator, NamingConvention, NamingSupport, OutputType};

    #[test]
    fn every_output_type_has_add_defaults() {
        for &output_type in OutputType::all() {
            let generator = Generator::from(output_type);
            let support = output_type.naming_support();
            assert_eq!(generator.output_type, output_type);
            assert_eq!(generator.naming_convention, support.default_convention());
            assert!(support.supports(generator.naming_convention));
            assert!(!output_type.add_name().is_empty());
        }

        for output_type in [
            OutputType::Go,
            OutputType::CSharp,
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
    }
}
