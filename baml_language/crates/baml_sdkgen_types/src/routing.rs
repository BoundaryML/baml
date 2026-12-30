use baml_base::{LangPackage, VENDOR_SEGMENT};

use crate::Name;

/// How a generated file imports the SDK's runtime support module.
///
/// Using this directly at emission time lets bridge and native backends emit
/// clean import specifiers without post-processing / string-rewriting emitted
/// files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeImport {
    /// An external package specifier (e.g. `"@boundaryml/baml-bridge"` or
    /// `"baml_py"`).
    Package(String),
    /// A module generated inside the SDK root (e.g. `"_native_runtime"`),
    /// resolved relative to the emitting file's nesting `depth` (`0` = root).
    RelativeFromRoot(String),
}

impl RuntimeImport {
    /// TypeScript / ESM module specifier from a file at directory `depth`
    /// (`0` = SDK root, `1` = one directory below root, ...).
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

    /// Python relative or package import specifier from a file at directory
    /// `depth` (`0` = SDK root `__init__.py` or sibling module -> `.module`,
    /// `1` = one subpackage down -> `..module`, ...).
    pub fn py_specifier(&self, depth: usize) -> String {
        match self {
            Self::Package(pkg) => pkg.clone(),
            Self::RelativeFromRoot(module) => {
                format!("{}{module}", ".".repeat(depth + 1))
            }
        }
    }
}

/// Package and namespace segments before target-language identifier escaping.
/// Core language packages live at the SDK root; other dependencies live under vendor.
/// The segments name one package each: a local namespace directly in the
/// package cannot be called like one of [`baml_base::dependency_root_segments`].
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
