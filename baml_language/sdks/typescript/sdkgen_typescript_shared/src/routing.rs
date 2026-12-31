//! Shared routing: turns a `baml_sdkgen_types::Name` into the leaf `index.ts`
//! directory path (under `baml_sdk/`) where that symbol's TypeScript
//! representation lives. Single source of truth for per-symbol placement;
//! `generate` uses this to enumerate leaves and interior
//! directories, and later phases reuse it when resolving cross-leaf type
//! references.
//!
//! The namespace logic is identical to the Python emitter
//! (`sdkgen_python_pydantic2/src/routing.rs`); only the in-directory filename
//! differs (`__init__.py` → `index.ts`), and that mapping lives in
//! `lib.rs`, not here.
//!
//! The `pkg` field in the codegen-facing `Name` is the literal package
//! name from HIR — `"user"` for project files, `"baml"` for stdlib,
//! `"<vendor>"` for declared external packages.
//!
//! `"baml"` and `"ai"` route under their public package names, anything else
//! under `vendor/<pkg>/`. Routing is independent of the symbol kind.

#[cfg(test)]
use std::path::PathBuf;

use baml_sdkgen_types::Name;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct LeafPath {
    pub(crate) segments: Vec<String>,
}

impl LeafPath {
    #[cfg(test)]
    pub(crate) fn init_ts(&self) -> PathBuf {
        let mut p = PathBuf::new();
        for seg in &self.segments {
            p.push(seg);
        }
        p.push("index.ts");
        p
    }

    #[cfg(test)]
    pub(crate) fn is_root(&self) -> bool {
        self.segments.is_empty()
    }
}

fn sanitize_module_segment(seg: &str) -> String {
    seg.to_string()
}

pub(crate) fn route(name: &Name) -> LeafPath {
    LeafPath {
        segments: baml_sdkgen_types::namespace_segments(name)
            .iter()
            .map(|segment| sanitize_module_segment(segment))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use baml_base::Name as BaseName;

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
        let lp = route(&name("user", &[], "Foo"));
        assert!(lp.is_root());
        assert_eq!(lp.init_ts(), PathBuf::from("index.ts"));
    }

    #[test]
    fn user_with_ns_routes_under_ns() {
        let lp = route(&name("user", &["lorem"], "Resume"));
        assert_eq!(lp.segments, vec!["lorem".to_string()]);
        assert_eq!(lp.init_ts(), PathBuf::from("lorem/index.ts"));
    }

    #[test]
    fn vendor_routes_under_vendor_pkg() {
        let lp = route(&name("aws", &["s3"], "Bucket"));
        assert_eq!(
            lp.segments,
            vec!["vendor".to_string(), "aws".to_string(), "s3".to_string()]
        );
        assert_eq!(lp.init_ts(), PathBuf::from("vendor/aws/s3/index.ts"));
    }

    #[test]
    fn baml_routes_under_baml() {
        let lp = route(&name("baml", &["http"], "Response"));
        assert_eq!(lp.segments, vec!["baml".to_string(), "http".to_string()]);
        assert_eq!(lp.init_ts(), PathBuf::from("baml/http/index.ts"));
    }

    #[test]
    fn ai_routes_under_ai() {
        let lp = route(&name("ai", &["stream"], "Stream"));
        assert_eq!(lp.segments, vec!["ai".to_string(), "stream".to_string()]);
        assert_eq!(lp.init_ts(), PathBuf::from("ai/stream/index.ts"));
    }

    #[test]
    fn user_deeper_ns() {
        let lp = route(&name("user", &["a", "b"], "Thing"));
        assert_eq!(lp.segments, vec!["a".to_string(), "b".to_string()]);
    }

    #[test]
    fn assert_package_segment_passes_through() {
        let lp = route(&name("assert", &[], "is_true"));
        assert_eq!(
            lp.segments,
            vec!["vendor".to_string(), "assert".to_string()]
        );
    }

    #[test]
    fn keyword_does_not_collide() {
        let lp = route(&name("user", &["helpers"], "Foo"));
        assert_eq!(lp.segments, vec!["helpers".to_string()]);
    }
}
