#[cfg(test)]
use std::path::PathBuf;

use baml_sdkgen_types::Name;

#[cfg(test)]
use crate::names::PYTHON_KEYWORDS;
use crate::names::is_python_keyword;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct LeafPath {
    pub(crate) segments: Vec<String>,
}

impl LeafPath {
    #[cfg(test)]
    pub(crate) fn init_py(&self) -> PathBuf {
        let mut p = PathBuf::new();
        for seg in &self.segments {
            p.push(seg);
        }
        p.push("__init__.py");
        p
    }

    #[cfg(test)]
    pub(crate) fn is_root(&self) -> bool {
        self.segments.is_empty()
    }
}

/// Python's hard keywords. A keyword cannot be used in a dotted reference or
/// relative import, so every routed occurrence receives a trailing `_`.
/// Sanitize a path segment so it's a usable Python module identifier.
///
/// In addition to the hard keywords above, a user namespace named `type`
/// receives a trailing underscore so it cannot shadow the Python builtin in
/// sibling annotations. Runtime BAML FQNs are built from `Name`, not
/// `LeafPath`, so routing does not alter them.
pub(crate) fn sanitize_python_module_segment(seg: &str) -> String {
    let mut projected = String::new();
    for (index, ch) in seg.chars().enumerate() {
        if ch == '_' || ch.is_alphanumeric() && (index > 0 || ch.is_alphabetic()) {
            projected.push(ch);
        } else {
            projected.push('_');
        }
    }
    if projected.is_empty() {
        projected.push('_');
    }
    if projected == "type" || is_python_keyword(&projected) {
        projected.push('_');
    }
    projected
}

pub(crate) fn route(name: &Name) -> LeafPath {
    LeafPath {
        segments: raw_route_segments(name)
            .into_iter()
            .map(|segment| sanitize_python_module_segment(&segment))
            .collect(),
    }
}

pub(crate) use baml_sdkgen_types::namespace_segments as raw_route_segments;

#[cfg(test)]
mod tests {
    use baml_base::Name as BaseName;
    use pretty_assertions::assert_eq;

    use super::*;

    fn name(pkg: &str, ns: &[&str], n: &str) -> Name {
        Name::new(
            BaseName::new(pkg),
            ns.iter().map(|s| BaseName::new(*s)).collect(),
            BaseName::new(n),
        )
    }

    #[test]
    fn user_no_ns_routes_to_root_leaf() {
        let n = name("user", &[], "Foo");
        let lp = route(&n);
        assert!(lp.is_root());
        assert_eq!(lp.init_py(), PathBuf::from("__init__.py"));
    }

    #[test]
    fn user_with_ns_routes_under_ns() {
        let n = name("user", &["lorem"], "Resume");
        let lp = route(&n);
        assert_eq!(lp.segments, vec!["lorem".to_string()]);
        assert_eq!(lp.init_py(), PathBuf::from("lorem/__init__.py"));
    }

    #[test]
    fn vendor_routes_under_vendor_pkg() {
        let n = name("aws", &["s3"], "Bucket");
        let lp = route(&n);
        assert_eq!(
            lp.segments,
            vec!["vendor".to_string(), "aws".to_string(), "s3".to_string()]
        );
        assert_eq!(lp.init_py(), PathBuf::from("vendor/aws/s3/__init__.py"));
    }

    #[test]
    fn baml_routes_under_baml() {
        let n = name("baml", &["http"], "Response");
        let lp = route(&n);
        assert_eq!(lp.segments, vec!["baml".to_string(), "http".to_string()]);
        assert_eq!(lp.init_py(), PathBuf::from("baml/http/__init__.py"));
    }

    #[test]
    fn ai_routes_under_ai() {
        let n = name("ai", &["stream"], "Stream");
        let lp = route(&n);
        assert_eq!(lp.segments, vec!["ai".to_string(), "stream".to_string()]);
        assert_eq!(lp.init_py(), PathBuf::from("ai/stream/__init__.py"));
    }

    #[test]
    fn user_deeper_ns() {
        let n = name("user", &["a", "b"], "Thing");
        let lp = route(&n);
        assert_eq!(lp.segments, vec!["a".to_string(), "b".to_string()]);
    }

    #[test]
    fn assert_package_segment_is_sanitized() {
        let n = name("assert", &[], "is_true");
        let lp = route(&n);
        assert_eq!(
            lp.segments,
            vec!["vendor".to_string(), "assert_".to_string()]
        );
    }

    #[test]
    fn assert_namespace_segment_is_sanitized() {
        let n = name("user", &["assert"], "Foo");
        let lp = route(&n);
        assert_eq!(lp.segments, vec!["assert_".to_string()]);
    }

    #[test]
    fn every_python_keyword_segment_is_sanitized_in_packages_and_namespaces() {
        for &keyword in PYTHON_KEYWORDS {
            let expected = format!("{keyword}_");

            let package_name = name(keyword, &[], "Thing");
            let package_leaf = route(&package_name);
            assert_eq!(
                package_leaf.segments,
                vec!["vendor".to_string(), expected.clone()],
                "package segment {keyword:?}",
            );

            let namespace_name = name("user", &[keyword], "Thing");
            let namespace_leaf = route(&namespace_name);
            assert_eq!(
                namespace_leaf.segments,
                vec![expected],
                "namespace segment {keyword:?}",
            );
        }
    }

    #[test]
    fn type_namespace_segment_is_sanitized() {
        let n = name("user", &["type"], "of_value");
        let lp = route(&n);
        assert_eq!(lp.segments, vec!["type_".to_string()]);
    }
}
