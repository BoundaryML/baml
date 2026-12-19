use baml_sdkgen_types::Name;

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct PackagePath {
    pub(crate) segments: Vec<String>,
}

impl PackagePath {
    pub(crate) fn java_package(&self) -> String {
        let mut out = String::from("baml_sdk");
        for seg in &self.segments {
            out.push('.');
            out.push_str(seg);
        }
        out
    }
}

pub(crate) const JAVA_KEYWORDS: &[&str] = &[
    "abstract",
    "assert",
    "boolean",
    "break",
    "byte",
    "case",
    "catch",
    "char",
    "class",
    "const",
    "continue",
    "default",
    "do",
    "double",
    "else",
    "enum",
    "extends",
    "final",
    "finally",
    "float",
    "for",
    "goto",
    "if",
    "implements",
    "import",
    "instanceof",
    "int",
    "interface",
    "long",
    "native",
    "new",
    "package",
    "private",
    "protected",
    "public",
    "return",
    "short",
    "static",
    "strictfp",
    "super",
    "switch",
    "synchronized",
    "this",
    "throw",
    "throws",
    "transient",
    "try",
    "void",
    "volatile",
    "while",
    "true",
    "false",
    "null",
    "_",
];

pub(crate) const JAVA_OBJECT_FINAL_METHODS: &[&str] = &[
    "wait",
    "notify",
    "notifyAll",
    "getClass",
    "equals",
    "hashCode",
    "toString",
];

pub(crate) fn java_method_identifier(seg: &str) -> String {
    if JAVA_OBJECT_FINAL_METHODS.contains(&seg) {
        return format!("{seg}$");
    }
    java_identifier(seg)
}

pub(crate) fn java_identifier(seg: &str) -> String {
    if JAVA_KEYWORDS.contains(&seg) {
        return format!("{seg}$");
    }
    let mut out = String::with_capacity(seg.len());
    for (i, ch) in seg.chars().enumerate() {
        let valid = if i == 0 {
            ch.is_alphabetic() || ch == '_' || ch == '$'
        } else {
            ch.is_alphanumeric() || ch == '_' || ch == '$'
        };
        out.push(if valid { ch } else { '_' });
    }
    out
}

pub(crate) fn route(name: &Name) -> PackagePath {
    PackagePath {
        segments: baml_sdkgen_types::namespace_segments(name)
            .iter()
            .map(|segment| java_identifier(segment))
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
    fn user_no_ns_routes_to_root_package() {
        let pp = route(&name("user", &[], "Foo"));
        assert!(pp.segments.is_empty());
        assert_eq!(pp.java_package(), "baml_sdk");
    }

    #[test]
    fn user_with_ns_routes_under_ns() {
        let pp = route(&name("user", &["lorem"], "Resume"));
        assert_eq!(pp.segments, vec!["lorem".to_string()]);
        assert_eq!(pp.java_package(), "baml_sdk.lorem");
    }

    #[test]
    fn ai_and_reflect_use_builtin_roots_with_target_escaping() {
        for package in ["ai", "reflect"] {
            assert_eq!(
                route(&name(package, &["void"], "Thing")).segments,
                [package, "void$"]
            );
        }
    }

    #[test]
    fn vendor_routes_under_vendor_pkg() {
        let pp = route(&name("aws", &["s3"], "Bucket"));
        assert_eq!(
            pp.segments,
            vec!["vendor".to_string(), "aws".to_string(), "s3".to_string()]
        );
        assert_eq!(pp.java_package(), "baml_sdk.vendor.aws.s3");
    }

    #[test]
    fn baml_routes_under_baml() {
        let pp = route(&name("baml", &["http"], "Response"));
        assert_eq!(pp.segments, vec!["baml".to_string(), "http".to_string()]);
    }

    #[test]
    fn user_deeper_ns() {
        let pp = route(&name("user", &["a", "b"], "Thing"));
        assert_eq!(pp.segments, vec!["a".to_string(), "b".to_string()]);
    }

    #[test]
    fn keyword_namespace_segment_is_escaped() {
        let pp = route(&name("user", &["void"], "VoidProbe"));
        assert_eq!(pp.segments, vec!["void$".to_string()]);
        assert_eq!(pp.java_package(), "baml_sdk.void$");
    }

    #[test]
    fn keyword_vendor_package_is_escaped() {
        let pp = route(&name("new", &[], "Thing"));
        assert_eq!(pp.segments, vec!["vendor".to_string(), "new$".to_string()]);
    }

    #[test]
    fn java_identifier_escapes_and_filters() {
        assert_eq!(java_identifier("void"), "void$");
        assert_eq!(java_identifier("new"), "new$");
        assert_eq!(java_identifier("helpers"), "helpers");
        assert_eq!(java_identifier("Keep$dollar"), "Keep$dollar");
        assert_eq!(java_identifier("has space"), "has_space");
        assert_eq!(java_identifier("_"), "_$");
    }

    #[test]
    fn object_final_methods_are_escaped_in_method_position() {
        assert_eq!(java_method_identifier("wait"), "wait$");
        assert_eq!(java_method_identifier("notify"), "notify$");
        assert_eq!(java_method_identifier("close"), "close");
        assert_eq!(java_method_identifier("new"), "new$");
        assert_eq!(java_identifier("wait"), "wait");
    }
}
