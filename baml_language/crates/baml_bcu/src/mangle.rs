//! Collision-free, deterministic symbol mangling for BEP-092 Rust native glue.
//!
//! Both `baml_rust_workspace` (when emitting `#[unsafe(no_mangle)] pub extern "C" fn`
//! glue shims) and native backends (such as Cranelift when lowering calls to those
//! symbols) share this module so callee symbols can never drift or collide.
//!
//! ## Grammar (mathematically injective over arbitrary UTF-8 inputs)
//!
//! Every segment `s` is first escaped injectively into `[A-Za-z0-9_]`:
//! - ASCII alphanumeric `[A-Za-z0-9]` -> unchanged
//! - `'_'` -> `"_u"`
//! - `'-'` -> `"_h"`
//! - any other byte `b` -> `"_x{:02x}"`
//!
//! Each escaped segment `e` is encoded as `_{e.len()}_{e}` (length-prefixed).
//!
//! - Free function:
//!   `__baml_rust_F{seg(pkg_id)}_{ns.len()}{seg(ns_0)}...{seg(fn_name)}`
//! - Inherent class method:
//!   `__baml_rust_M{seg(pkg_id)}_{ns.len()}{seg(ns_0)}...{seg(class_name)}{seg(method_name)}`
//! - Class descriptor slot:
//!   `__baml_class{seg(pkg_id)}_{ns.len()}{seg(ns_0)}...{seg(class_name)}`
//! - Enum descriptor slot:
//!   `__baml_enum{seg(pkg_id)}_{ns.len()}{seg(ns_0)}...{seg(enum_name)}`
//!
//! Prefix `__baml_rust_I` is reserved for future `ImplMethod` support.

use std::fmt::Write as _;

use baml_base::LangPackage;
use baml_type::wire::Digest;

/// Canonical package identifier segment passed to [`mangle_class_symbol`],
/// [`mangle_enum_symbol`], [`mangle_rust_free_fn`], and [`mangle_rust_method`].
///
/// - Built-in language prelude packages (`baml`, `ai`, `reflect`, `testing`)
///   are unique per toolchain and have pre-generated stdlib Rust glue/bindings
///   keyed by their manifest name (`"baml"`, `"ai"`, …).
/// - Ordinary packages have no globally unique display name (two packages in
///   one link graph may share `"utils"` or `"app"`), so they are keyed by a
///   deterministic 16-hex-char prefix of their `.bmeta` content digest
///   (`h<16-hex>`), permanently eliminating duplicate-`display_name` collisions
///   and remaining invariant across dependency aliases.
pub fn mangle_package_id(lang: Option<LangPackage>, meta_digest: &Digest) -> String {
    if let Some(lp) = lang {
        return lp.manifest_name().to_owned();
    }
    let mut out = String::with_capacity(1 + 16);
    out.push('h');
    for byte in &meta_digest[..8] {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Escape a single identifier segment injectively into `[A-Za-z0-9_]`.
fn escape_segment(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' => out.push(byte as char),
            b'_' => out.push_str("_u"),
            b'-' => out.push_str("_h"),
            other => {
                let _ = write!(out, "_x{other:02x}");
            }
        }
    }
    out
}

fn push_segment(out: &mut String, segment: &str) {
    let escaped = escape_segment(segment);
    let _ = write!(out, "_{}_{}", escaped.len(), escaped);
}

/// Mangle a free `rust function` into a collision-free C/linker symbol name.
///
/// `pkg_id` identifies the defining package (e.g. `claimed.name`, or
/// `name@version` when versioned).
pub fn mangle_rust_free_fn<S: AsRef<str>>(pkg_id: &str, namespace: &[S], fn_name: &str) -> String {
    let mut out = String::from("__baml_rust_F");
    push_segment(&mut out, pkg_id);
    let _ = write!(out, "_{}", namespace.len());
    for ns in namespace {
        push_segment(&mut out, ns.as_ref());
    }
    push_segment(&mut out, fn_name);
    out
}

/// Mangle an inherent `rust function` method on a class into a collision-free
/// C/linker symbol name.
pub fn mangle_rust_method<S: AsRef<str>>(
    pkg_id: &str,
    namespace: &[S],
    class_name: &str,
    method_name: &str,
) -> String {
    let mut out = String::from("__baml_rust_M");
    push_segment(&mut out, pkg_id);
    let _ = write!(out, "_{}", namespace.len());
    for ns in namespace {
        push_segment(&mut out, ns.as_ref());
    }
    push_segment(&mut out, class_name);
    push_segment(&mut out, method_name);
    out
}

/// Mangle a nominal class descriptor pointer slot into a collision-free C/linker
/// symbol name (`*const ClassObject` populated once at program startup).
pub fn mangle_class_symbol<S: AsRef<str>>(
    pkg_id: &str,
    namespace: &[S],
    class_name: &str,
) -> String {
    let mut out = String::from("__baml_class");
    push_segment(&mut out, pkg_id);
    let _ = write!(out, "_{}", namespace.len());
    for ns in namespace {
        push_segment(&mut out, ns.as_ref());
    }
    push_segment(&mut out, class_name);
    out
}

/// Mangle a nominal enum descriptor pointer slot into a collision-free C/linker
/// symbol name (`*const EnumObject` populated once at program startup).
pub fn mangle_enum_symbol<S: AsRef<str>>(pkg_id: &str, namespace: &[S], enum_name: &str) -> String {
    let mut out = String::from("__baml_enum");
    push_segment(&mut out, pkg_id);
    let _ = write!(out, "_{}", namespace.len());
    for ns in namespace {
        push_segment(&mut out, ns.as_ref());
    }
    push_segment(&mut out, enum_name);
    out
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[derive(Debug, PartialEq, Eq)]
    enum Demangled {
        Free {
            pkg_id: String,
            namespace: Vec<String>,
            fn_name: String,
        },
        Method {
            pkg_id: String,
            namespace: Vec<String>,
            class_name: String,
            method_name: String,
        },
        Class {
            pkg_id: String,
            namespace: Vec<String>,
            class_name: String,
        },
        Enum {
            pkg_id: String,
            namespace: Vec<String>,
            enum_name: String,
        },
    }

    fn unescape_segment(escaped: &str) -> String {
        let bytes = escaped.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'_' {
                match bytes[i + 1] {
                    b'u' => {
                        out.push(b'_');
                        i += 2;
                    }
                    b'h' => {
                        out.push(b'-');
                        i += 2;
                    }
                    b'x' => {
                        let hex = std::str::from_utf8(&bytes[i + 2..i + 4]).unwrap();
                        out.push(u8::from_str_radix(hex, 16).unwrap());
                        i += 4;
                    }
                    other => panic!("unexpected escape: _{}", other as char),
                }
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        String::from_utf8(out).unwrap()
    }

    fn take_usize(s: &str) -> (usize, &str) {
        let s = s.strip_prefix('_').expect("expected leading '_'");
        let end = s.find('_').expect("expected trailing '_'");
        let n: usize = s[..end].parse().expect("expected decimal length");
        (n, &s[end..])
    }

    fn take_segment(s: &str) -> (String, &str) {
        let (len, rest) = take_usize(s);
        let rest = rest.strip_prefix('_').expect("expected '_' after len");
        let (seg, tail) = rest.split_at(len);
        (unescape_segment(seg), tail)
    }

    fn demangle(sym: &str) -> Demangled {
        #[derive(Clone, Copy)]
        enum Kind {
            Free,
            Method,
            Class,
            Enum,
        }
        assert!(
            sym.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
            "symbol contains invalid C identifier chars: {sym}"
        );
        let (kind, rest) = if let Some(rest) = sym.strip_prefix("__baml_rust_F") {
            (Kind::Free, rest)
        } else if let Some(rest) = sym.strip_prefix("__baml_rust_M") {
            (Kind::Method, rest)
        } else if let Some(rest) = sym.strip_prefix("__baml_class") {
            (Kind::Class, rest)
        } else if let Some(rest) = sym.strip_prefix("__baml_enum") {
            (Kind::Enum, rest)
        } else {
            panic!("invalid prefix: {sym}");
        };
        let (pkg_id, rest) = take_segment(rest);
        let (ns_len, mut rest) = take_usize(rest);
        let mut namespace = Vec::with_capacity(ns_len);
        for _ in 0..ns_len {
            let (seg, next) = take_segment(rest);
            namespace.push(seg);
            rest = next;
        }
        match kind {
            Kind::Method => {
                let (class_name, rest) = take_segment(rest);
                let (method_name, rest) = take_segment(rest);
                assert!(rest.is_empty(), "trailing bytes: {rest}");
                Demangled::Method {
                    pkg_id,
                    namespace,
                    class_name,
                    method_name,
                }
            }
            Kind::Free => {
                let (fn_name, rest) = take_segment(rest);
                assert!(rest.is_empty(), "trailing bytes: {rest}");
                Demangled::Free {
                    pkg_id,
                    namespace,
                    fn_name,
                }
            }
            Kind::Class => {
                let (class_name, rest) = take_segment(rest);
                assert!(rest.is_empty(), "trailing bytes: {rest}");
                Demangled::Class {
                    pkg_id,
                    namespace,
                    class_name,
                }
            }
            Kind::Enum => {
                let (enum_name, rest) = take_segment(rest);
                assert!(rest.is_empty(), "trailing bytes: {rest}");
                Demangled::Enum {
                    pkg_id,
                    namespace,
                    enum_name,
                }
            }
        }
    }

    #[test]
    fn mangling_is_injective_and_invertible_across_adversarial_cases() {
        let cases = vec![
            (
                mangle_rust_free_fn("my_pkg", &[] as &[&str], "gcd"),
                Demangled::Free {
                    pkg_id: "my_pkg".into(),
                    namespace: vec![],
                    fn_name: "gcd".into(),
                },
            ),
            (
                mangle_rust_free_fn("my", &["pkg"], "gcd"),
                Demangled::Free {
                    pkg_id: "my".into(),
                    namespace: vec!["pkg".into()],
                    fn_name: "gcd".into(),
                },
            ),
            (
                mangle_rust_free_fn("a_b", &["c"], "d"),
                Demangled::Free {
                    pkg_id: "a_b".into(),
                    namespace: vec!["c".into()],
                    fn_name: "d".into(),
                },
            ),
            (
                mangle_rust_free_fn("a", &["b_c"], "d"),
                Demangled::Free {
                    pkg_id: "a".into(),
                    namespace: vec!["b_c".into()],
                    fn_name: "d".into(),
                },
            ),
            (
                mangle_rust_free_fn("a", &["b", "c"], "d"),
                Demangled::Free {
                    pkg_id: "a".into(),
                    namespace: vec!["b".into(), "c".into()],
                    fn_name: "d".into(),
                },
            ),
            (
                mangle_rust_method("baml", &["fs"], "File", "_read"),
                Demangled::Method {
                    pkg_id: "baml".into(),
                    namespace: vec!["fs".into()],
                    class_name: "File".into(),
                    method_name: "_read".into(),
                },
            ),
            (
                mangle_rust_method("baml", &[] as &[&str], "fs_File", "read"),
                Demangled::Method {
                    pkg_id: "baml".into(),
                    namespace: vec![],
                    class_name: "fs_File".into(),
                    method_name: "read".into(),
                },
            ),
            (
                mangle_rust_free_fn("baml", &["fs", "File"], "_read"),
                Demangled::Free {
                    pkg_id: "baml".into(),
                    namespace: vec!["fs".into(), "File".into()],
                    fn_name: "_read".into(),
                },
            ),
            // Leading digits, hyphens, versions, empty segments, unicode
            (
                mangle_rust_free_fn("my-pkg@1.2.3", &["123", "_u_h_x00"], "f_1"),
                Demangled::Free {
                    pkg_id: "my-pkg@1.2.3".into(),
                    namespace: vec!["123".into(), "_u_h_x00".into()],
                    fn_name: "f_1".into(),
                },
            ),
            (
                mangle_rust_method("pkg", &[""], "", "π"),
                Demangled::Method {
                    pkg_id: "pkg".into(),
                    namespace: vec![String::new()],
                    class_name: String::new(),
                    method_name: "π".into(),
                },
            ),
            // Class & enum symbols: injective and disjoint from each other and from functions
            (
                mangle_class_symbol("baml", &["errors"], "Io"),
                Demangled::Class {
                    pkg_id: "baml".into(),
                    namespace: vec!["errors".into()],
                    class_name: "Io".into(),
                },
            ),
            (
                mangle_enum_symbol("baml", &["errors"], "Io"),
                Demangled::Enum {
                    pkg_id: "baml".into(),
                    namespace: vec!["errors".into()],
                    enum_name: "Io".into(),
                },
            ),
            (
                mangle_rust_free_fn("baml", &["errors"], "Io"),
                Demangled::Free {
                    pkg_id: "baml".into(),
                    namespace: vec!["errors".into()],
                    fn_name: "Io".into(),
                },
            ),
            (
                mangle_class_symbol("a_b", &["c"], "D"),
                Demangled::Class {
                    pkg_id: "a_b".into(),
                    namespace: vec!["c".into()],
                    class_name: "D".into(),
                },
            ),
            (
                mangle_class_symbol("a", &["b_c"], "D"),
                Demangled::Class {
                    pkg_id: "a".into(),
                    namespace: vec!["b_c".into()],
                    class_name: "D".into(),
                },
            ),
            (
                mangle_class_symbol("my-pkg@1.0", &[] as &[&str], "Point"),
                Demangled::Class {
                    pkg_id: "my-pkg@1.0".into(),
                    namespace: vec![],
                    class_name: "Point".into(),
                },
            ),
            (
                mangle_enum_symbol("my-pkg@1.0", &[] as &[&str], "Point"),
                Demangled::Enum {
                    pkg_id: "my-pkg@1.0".into(),
                    namespace: vec![],
                    enum_name: "Point".into(),
                },
            ),
        ];

        let mut seen = HashSet::new();
        for (sym, expected) in cases {
            assert!(seen.insert(sym.clone()), "collision detected: {sym}");
            assert_eq!(demangle(&sym), expected);
        }
    }
}
