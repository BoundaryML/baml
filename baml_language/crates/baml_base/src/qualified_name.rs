use crate::Name;

pub const BAML_STD_PREFIX: &str = "baml.";

pub const BAML_JSON_JSON: &str = "baml.json.json";

pub const AI_STREAM_STREAM: &str = "ai.stream.Stream";

pub const AI_FUNCTION_SPEC: &str = "ai.FunctionSpec";

pub const AI_STREAM_DONE: &str = "ai.stream.Done";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "salsa", derive(salsa::SalsaValue))]
pub struct QualifiedName {
    pub namespace: Namespace,
    pub name: Name,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "salsa", derive(salsa::SalsaValue))]
pub enum Namespace {
    Builtin {
        path: Vec<Name>,
    },

    BamlStd {
        path: Vec<Name>,
    },

    Local,

    UserModule {
        module_path: Vec<Name>,
    },

    Package {
        package_name: Name,
        module_path: Vec<Name>,
    },
}

impl QualifiedName {
    pub fn local(name: Name) -> Self {
        Self {
            namespace: Namespace::Local,
            name,
        }
    }

    pub fn builtin(path: Vec<Name>, name: Name) -> Self {
        Self {
            namespace: Namespace::Builtin { path },
            name,
        }
    }

    pub fn baml_std(path: Vec<Name>, name: Name) -> Self {
        Self {
            namespace: Namespace::BamlStd { path },
            name,
        }
    }

    pub fn user_module(module_path: Vec<Name>, name: Name) -> Self {
        Self {
            namespace: Namespace::UserModule { module_path },
            name,
        }
    }

    pub fn package(package_name: Name, module_path: Vec<Name>, name: Name) -> Self {
        Self {
            namespace: Namespace::Package {
                package_name,
                module_path,
            },
            name,
        }
    }

    pub fn is_local(&self) -> bool {
        matches!(self.namespace, Namespace::Local)
    }

    pub fn is_builtin(&self) -> bool {
        matches!(self.namespace, Namespace::Builtin { .. })
    }

    pub fn is_baml_std(&self) -> bool {
        matches!(self.namespace, Namespace::BamlStd { .. })
    }

    pub fn from_module_path(module_path: &[Name], item_name: Name) -> Self {
        if module_path.is_empty() {
            Self::local(item_name)
        } else if module_path[0].as_str() == "baml" {
            Self::builtin(module_path[1..].to_vec(), item_name)
        } else {
            Self::user_module(module_path.to_vec(), item_name)
        }
    }

    pub fn builtin_primitive(name: Name) -> Self {
        Self {
            namespace: Namespace::Builtin { path: vec![] },
            name,
        }
    }

    pub fn display(&self) -> String {
        match &self.namespace {
            Namespace::Local => self.name.to_string(),
            Namespace::Builtin { path } => {
                let mut parts: Vec<&str> = vec!["baml"];
                parts.extend(path.iter().map(smol_str::SmolStr::as_str));
                parts.push(self.name.as_str());
                parts.join(".")
            }
            Namespace::BamlStd { path } => {
                let mut parts: Vec<&str> = vec!["baml"];
                parts.extend(path.iter().map(smol_str::SmolStr::as_str));
                parts.push(self.name.as_str());
                parts.join(".")
            }
            Namespace::UserModule { module_path } => {
                let mut parts: Vec<&str> =
                    module_path.iter().map(smol_str::SmolStr::as_str).collect();
                parts.push(self.name.as_str());
                parts.join(".")
            }
            Namespace::Package {
                package_name,
                module_path,
            } => {
                let mut parts: Vec<&str> = vec![package_name.as_str()];
                parts.extend(module_path.iter().map(smol_str::SmolStr::as_str));
                parts.push(self.name.as_str());
                parts.join(".")
            }
        }
    }

    pub fn to_runtime_string(&self) -> String {
        self.display()
    }

    pub fn from_builtin_path(path: &str) -> Self {
        let segments: Vec<&str> = path.split('.').collect();
        assert!(!segments.is_empty(), "builtin path cannot be empty");

        if segments[0] != "baml" {
            if segments.len() == 1 {
                return Self {
                    namespace: Namespace::Builtin { path: vec![] },
                    name: Name::new(segments[0]),
                };
            }
            let path_segments: Vec<Name> = segments[..segments.len() - 1]
                .iter()
                .map(|s| Name::new(*s))
                .collect();
            let name = Name::new(segments[segments.len() - 1]);
            return Self {
                namespace: Namespace::Builtin {
                    path: path_segments,
                },
                name,
            };
        }

        if segments.len() == 1 {
            return Self::builtin(vec![], Name::new("baml"));
        }

        let path: Vec<Name> = segments[1..segments.len() - 1]
            .iter()
            .map(|s| Name::new(*s))
            .collect();
        let name = Name::new(segments[segments.len() - 1]);
        Self::builtin(path, name)
    }
}

impl std::fmt::Display for QualifiedName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.display())
    }
}

impl std::fmt::Display for Namespace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Namespace::Local => write!(f, "local"),
            Namespace::Builtin { path } => {
                write!(f, "builtin")?;
                if !path.is_empty() {
                    write!(
                        f,
                        ".{}",
                        path.iter()
                            .map(smol_str::SmolStr::as_str)
                            .collect::<Vec<_>>()
                            .join(".")
                    )?;
                }
                Ok(())
            }
            Namespace::BamlStd { path } => {
                write!(f, "baml")?;
                if !path.is_empty() {
                    write!(
                        f,
                        ".{}",
                        path.iter()
                            .map(smol_str::SmolStr::as_str)
                            .collect::<Vec<_>>()
                            .join(".")
                    )?;
                }
                Ok(())
            }
            Namespace::UserModule { module_path } => {
                write!(
                    f,
                    "mod.{}",
                    module_path
                        .iter()
                        .map(smol_str::SmolStr::as_str)
                        .collect::<Vec<_>>()
                        .join(".")
                )
            }
            Namespace::Package {
                package_name,
                module_path,
            } => {
                write!(f, "pkg.{package_name}")?;
                if !module_path.is_empty() {
                    write!(
                        f,
                        ".{}",
                        module_path
                            .iter()
                            .map(smol_str::SmolStr::as_str)
                            .collect::<Vec<_>>()
                            .join(".")
                    )?;
                }
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_local_qn() {
        let qn = QualifiedName::local(Name::new("User"));
        assert!(qn.is_local());
        assert!(!qn.is_builtin());
        assert_eq!(qn.display(), "User");
        assert_eq!(qn.to_runtime_string(), "User");
    }

    #[test]
    fn test_builtin_qn() {
        let qn = QualifiedName::builtin(vec![Name::new("Array")], Name::new("length"));
        assert!(!qn.is_local());
        assert!(qn.is_builtin());
        assert_eq!(qn.display(), "baml.Array.length");
        assert_eq!(qn.to_runtime_string(), "baml.Array.length");
    }

    #[test]
    fn test_builtin_primitive() {
        let qn = QualifiedName::builtin_primitive(Name::new("int"));
        assert!(qn.is_builtin());
        assert_eq!(qn.display(), "baml.int");
    }

    #[test]
    fn test_baml_std() {
        let qn = QualifiedName::baml_std(vec![Name::new("http")], Name::new("get"));
        assert!(qn.is_baml_std());
        assert_eq!(qn.display(), "baml.http.get");
    }

    #[test]
    fn test_baml_std_prefix_matches_display() {
        assert_eq!(BAML_STD_PREFIX, "baml.");

        let builtin = QualifiedName::builtin(vec![Name::new("Array")], Name::new("length"));
        assert!(builtin.display().starts_with(BAML_STD_PREFIX));

        let std_item = QualifiedName::baml_std(vec![Name::new("http")], Name::new("get"));
        assert!(std_item.display().starts_with(BAML_STD_PREFIX));

        let env = QualifiedName::from_builtin_path("baml.env.get");
        assert!(env.display().starts_with(BAML_STD_PREFIX));
    }

    #[test]
    fn test_user_module() {
        let qn = QualifiedName::user_module(vec![Name::new("users")], Name::new("User"));
        assert!(!qn.is_local());
        assert_eq!(qn.display(), "users.User");
    }

    #[test]
    fn test_package() {
        let qn = QualifiedName::package(
            Name::new("external_pkg"),
            vec![Name::new("auth")],
            Name::new("Token"),
        );
        assert_eq!(qn.display(), "external_pkg.auth.Token");
    }

    #[test]
    fn test_qn_equality() {
        let qn1 = QualifiedName::local(Name::new("User"));
        let qn2 = QualifiedName::local(Name::new("User"));
        let qn3 = QualifiedName::local(Name::new("Admin"));

        assert_eq!(qn1, qn2);
        assert_ne!(qn1, qn3);
    }

    #[test]
    fn test_builtin_deep_path() {
        let qn = QualifiedName::builtin(
            vec![Name::new("http"), Name::new("Response")],
            Name::new("text"),
        );
        assert_eq!(qn.display(), "baml.http.Response.text");
        assert_eq!(qn.to_runtime_string(), "baml.http.Response.text");
    }

    #[test]
    fn test_from_builtin_path_array_method() {
        let qn = QualifiedName::from_builtin_path("baml.Array.length");
        assert!(qn.is_builtin());
        assert_eq!(qn.name.as_str(), "length");
        assert_eq!(qn.display(), "baml.Array.length");
    }

    #[test]
    fn test_from_builtin_path_deep() {
        let qn = QualifiedName::from_builtin_path("baml.http.Response.text");
        assert!(qn.is_builtin());
        assert_eq!(qn.name.as_str(), "text");
        assert_eq!(qn.display(), "baml.http.Response.text");
    }

    #[test]
    fn test_from_builtin_path_free_function() {
        let qn = QualifiedName::from_builtin_path("baml.deep_copy");
        assert!(qn.is_builtin());
        assert_eq!(qn.name.as_str(), "deep_copy");
        assert_eq!(qn.display(), "baml.deep_copy");
    }

    #[test]
    fn test_from_builtin_path_env() {
        let qn = QualifiedName::from_builtin_path("baml.env.get");
        assert!(qn.is_builtin());
        assert_eq!(qn.name.as_str(), "get");
        assert_eq!(qn.display(), "baml.env.get");
    }

    #[test]
    fn test_from_module_path_env() {
        let qn = QualifiedName::from_module_path(&[Name::new("env")], Name::new("get"));
        assert!(!qn.is_builtin());
        assert_eq!(qn.display(), "env.get");
    }

    #[test]
    fn test_roundtrip_builtin_path() {
        let paths = [
            "baml.Array.length",
            "baml.String.to_lower_case",
            "baml.Map.keys",
            "baml.deep_copy",
            "baml.http.Response.text",
            "baml.env.get",
        ];
        for path in paths {
            let qn = QualifiedName::from_builtin_path(path);
            assert_eq!(qn.to_runtime_string(), path, "roundtrip failed for {path}");
        }
    }
}
