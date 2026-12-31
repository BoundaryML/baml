use baml_base::{LangPackage, VENDOR_SEGMENT};

use crate::Name;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeImport {
    Package(String),
    RelativeFromRoot(String),
}

impl RuntimeImport {
    pub fn ts_specifier(&self, depth: usize) -> String {
        match self {
            Self::Package(pkg) => pkg.clone(),
            Self::RelativeFromRoot(module) => {
                if depth == 0 {
                    format!("./{module}.js")
                } else {
                    format!("{}{module}.js", "../".repeat(depth))
                }
            }
        }
    }

    pub fn py_specifier(&self, depth: usize) -> String {
        match self {
            Self::Package(pkg) => pkg.clone(),
            Self::RelativeFromRoot(module) => {
                format!("{}{module}", ".".repeat(depth + 1))
            }
        }
    }
}

pub fn namespace_segments(name: &Name) -> Vec<String> {
    let mut segments = Vec::new();
    if !name.is_local() {
        let package = name.package().as_str();
        if !LangPackage::from_manifest_name(package).is_some_and(LangPackage::is_at_sdk_root) {
            segments.push(VENDOR_SEGMENT.to_owned());
        }
        segments.push(package.to_owned());
    }
    segments.extend(name.namespace().iter().map(|part| part.as_str().to_owned()));
    segments
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use baml_base::dependency_root_segments;

    use super::*;
    #[test]
    fn builtin_and_external_packages_have_distinct_roots() {
        for (package, expected) in [
            ("user", vec!["nested"]),
            ("baml", vec!["baml", "nested"]),
            ("ai", vec!["ai", "nested"]),
            ("reflect", vec!["reflect", "nested"]),
            ("sap", vec!["sap", "nested"]),
            ("trace", vec!["vendor", "trace", "nested"]),
            ("aws", vec!["vendor", "aws", "nested"]),
            ("vendor_pkg", vec!["vendor", "vendor_pkg", "nested"]),
        ] {
            let name = Name::new(package.into(), vec!["nested".into()], "Thing".into());
            assert_eq!(namespace_segments(&name), expected);
        }
    }

    #[test]
    fn dependency_roots_are_the_first_segments_dependencies_get() {
        let first_segments: BTreeSet<String> = LangPackage::ALL
            .into_iter()
            .map(LangPackage::manifest_name)
            .chain(["vendor_pkg"])
            .map(|package| {
                let name = Name::new(package.into(), Vec::new(), "Thing".into());
                namespace_segments(&name).swap_remove(0)
            })
            .collect();
        assert_eq!(
            first_segments,
            dependency_root_segments()
                .map(str::to_owned)
                .collect::<BTreeSet<_>>()
        );
    }
}
