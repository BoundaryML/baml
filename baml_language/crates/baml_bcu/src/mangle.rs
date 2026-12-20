//! Collision-free, deterministic names for the symbols of Rust functions and BAML types.
//!
//! `baml_rust_workspace`, which writes the Rust functions that compiled BAML calls,
//! and the native backends, which call them, both get the names from here.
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
///   deterministic 16-hex-char prefix of the digest of what their Rust code is
///   compiled against (`rust_interface_digest`, `h<16-hex>`), permanently eliminating duplicate-`display_name` collisions
///   and remaining invariant across dependency aliases.
/// - The digest is of what a package declares, not of its Rust code. Two
///   packages that differ only in that get their own names from `suffix`, which
///   packages from outside the project have.
pub fn mangle_package_id(
    lang: Option<LangPackage>,
    rust_digest: &Digest,
    suffix: Option<&str>,
) -> String {
    if let Some(lp) = lang {
        return lp.manifest_name().to_owned();
    }
    let mut out = String::with_capacity(1 + 16);
    out.push('h');
    for byte in &rust_digest[..8] {
        let _ = write!(out, "{byte:02x}");
    }
    out.push_str(suffix.unwrap_or_default());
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

/// The kinds of mangled symbol: each a prefix, then the package id and the
/// namespace, then a fixed number of trailing names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Symbol {
    RustFreeFn,
    RustMethod,
    Class,
    Enum,
}

impl Symbol {
    const fn prefix(self) -> &'static str {
        match self {
            Self::RustFreeFn => "__baml_rust_F",
            Self::RustMethod => "__baml_rust_M",
            Self::Class => "__baml_class",
            Self::Enum => "__baml_enum",
        }
    }

    fn mangle<S: AsRef<str>>(self, pkg_id: &str, namespace: &[S], names: &[&str]) -> String {
        let mut out = String::from(self.prefix());
        push_segment(&mut out, pkg_id);
        let _ = write!(out, "_{}", namespace.len());
        for segment in namespace
            .iter()
            .map(AsRef::as_ref)
            .chain(names.iter().copied())
        {
            push_segment(&mut out, segment);
        }
        out
    }
}

/// Mangle a free `rust function` into a collision-free C/linker symbol name.
///
/// `pkg_id` identifies the defining package (e.g. `claimed.name`, or
/// `name@version` when versioned).
pub fn mangle_rust_free_fn<S: AsRef<str>>(pkg_id: &str, namespace: &[S], fn_name: &str) -> String {
    Symbol::RustFreeFn.mangle(pkg_id, namespace, &[fn_name])
}

/// Mangle an inherent `rust function` method on a class into a collision-free
/// C/linker symbol name.
pub fn mangle_rust_method<S: AsRef<str>>(
    pkg_id: &str,
    namespace: &[S],
    class_name: &str,
    method_name: &str,
) -> String {
    Symbol::RustMethod.mangle(pkg_id, namespace, &[class_name, method_name])
}

/// Mangle a nominal class descriptor pointer slot into a collision-free C/linker
/// symbol name (`*const ClassObject` populated once at program startup).
pub fn mangle_class_symbol<S: AsRef<str>>(
    pkg_id: &str,
    namespace: &[S],
    class_name: &str,
) -> String {
    Symbol::Class.mangle(pkg_id, namespace, &[class_name])
}

/// Mangle a nominal enum descriptor pointer slot into a collision-free C/linker
/// symbol name (`*const EnumObject` populated once at program startup).
pub fn mangle_enum_symbol<S: AsRef<str>>(pkg_id: &str, namespace: &[S], enum_name: &str) -> String {
    Symbol::Enum.mangle(pkg_id, namespace, &[enum_name])
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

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

    /// `(kind, pkg_id, namespace, trailing names)` of a mangled symbol.
    type Demangled = (Symbol, String, Vec<String>, Vec<String>);

    fn demangle(sym: &str) -> Demangled {
        assert!(
            sym.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
            "symbol contains invalid C identifier chars: {sym}"
        );
        let (kind, rest) = [
            Symbol::RustFreeFn,
            Symbol::RustMethod,
            Symbol::Class,
            Symbol::Enum,
        ]
        .into_iter()
        .find_map(|kind| Some((kind, sym.strip_prefix(kind.prefix())?)))
        .unwrap_or_else(|| panic!("invalid prefix: {sym}"));
        let names = if kind == Symbol::RustMethod { 2 } else { 1 };
        let (pkg_id, rest) = take_segment(rest);
        let (ns_len, mut rest) = take_usize(rest);
        let mut segments = Vec::with_capacity(ns_len + names);
        for _ in 0..ns_len + names {
            let (seg, next) = take_segment(rest);
            segments.push(seg);
            rest = next;
        }
        assert!(rest.is_empty(), "trailing bytes: {rest}");
        let names = segments.split_off(ns_len);
        (kind, pkg_id, segments, names)
    }

    #[test]
    fn mangling_is_injective_and_invertible_across_adversarial_cases() {
        use Symbol::{Class, Enum, RustFreeFn as Free, RustMethod as Method};
        let none: &[&str] = &[];
        let cases = [
            (
                mangle_rust_free_fn("my_pkg", none, "gcd"),
                Free,
                "my_pkg",
                none,
                &["gcd"][..],
            ),
            (
                mangle_rust_free_fn("my", &["pkg"], "gcd"),
                Free,
                "my",
                &["pkg"],
                &["gcd"],
            ),
            (
                mangle_rust_free_fn("a_b", &["c"], "d"),
                Free,
                "a_b",
                &["c"],
                &["d"],
            ),
            (
                mangle_rust_free_fn("a", &["b_c"], "d"),
                Free,
                "a",
                &["b_c"],
                &["d"],
            ),
            (
                mangle_rust_free_fn("a", &["b", "c"], "d"),
                Free,
                "a",
                &["b", "c"],
                &["d"],
            ),
            (
                mangle_rust_method("baml", &["fs"], "File", "_read"),
                Method,
                "baml",
                &["fs"],
                &["File", "_read"],
            ),
            (
                mangle_rust_method("baml", none, "fs_File", "read"),
                Method,
                "baml",
                none,
                &["fs_File", "read"],
            ),
            (
                mangle_rust_free_fn("baml", &["fs", "File"], "_read"),
                Free,
                "baml",
                &["fs", "File"],
                &["_read"],
            ),
            // Leading digits, hyphens, versions, empty segments, unicode
            (
                mangle_rust_free_fn("my-pkg@1.2.3", &["123", "_u_h_x00"], "f_1"),
                Free,
                "my-pkg@1.2.3",
                &["123", "_u_h_x00"],
                &["f_1"],
            ),
            (
                mangle_rust_method("pkg", &[""], "", "π"),
                Method,
                "pkg",
                &[""],
                &["", "π"],
            ),
            // Class & enum symbols: injective and disjoint from each other and from functions
            (
                mangle_class_symbol("baml", &["errors"], "Io"),
                Class,
                "baml",
                &["errors"],
                &["Io"],
            ),
            (
                mangle_enum_symbol("baml", &["errors"], "Io"),
                Enum,
                "baml",
                &["errors"],
                &["Io"],
            ),
            (
                mangle_rust_free_fn("baml", &["errors"], "Io"),
                Free,
                "baml",
                &["errors"],
                &["Io"],
            ),
            (
                mangle_class_symbol("a_b", &["c"], "D"),
                Class,
                "a_b",
                &["c"],
                &["D"],
            ),
            (
                mangle_class_symbol("a", &["b_c"], "D"),
                Class,
                "a",
                &["b_c"],
                &["D"],
            ),
            (
                mangle_class_symbol("my-pkg@1.0", none, "Point"),
                Class,
                "my-pkg@1.0",
                none,
                &["Point"],
            ),
            (
                mangle_enum_symbol("my-pkg@1.0", none, "Point"),
                Enum,
                "my-pkg@1.0",
                none,
                &["Point"],
            ),
        ];

        let owned = |parts: &[&str]| parts.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let mut seen = HashSet::new();
        for (sym, kind, pkg_id, namespace, names) in cases {
            assert!(seen.insert(sym.clone()), "collision detected: {sym}");
            assert_eq!(
                demangle(&sym),
                (kind, pkg_id.to_owned(), owned(namespace), owned(names))
            );
        }
    }
}
