//! The stdlib packages, by language identity.
//!
//! Every package is an anonymous [`SourceRoot`]; names live on dependency
//! edges. The stdlib's packages are nevertheless known to the compiler itself
//! — `baml` declares the builtin companions and the panic classes, `reflect`
//! the sealed reflection views, `ai` what a prompt template lowers to, a
//! provider package the client a `"provider/model"` string resolves to —
//! the way rustc knows `core` and `std`. The compiler refers to them by
//! [`LangPackage`], and the database records which root each one was
//! installed at in a [`LangRoots`]. The manifest name is consulted at
//! install, and read back only where a name genuinely arrives — a path the
//! compiler itself wrote, a mount seam's edge name
//! ([`LangPackage::from_manifest_name`]); nothing resolves a stdlib
//! declaration by a name the program gives its package.
//!
//! The compiler's own desugars name these packages. A desugar lowers to a
//! source-shaped path (`spawn { .. }` becomes a call of
//! `baml.spawn.Plan.new`) marked [`PathOrigin::Compiler`], and HIR reads its
//! first segment as the package by identity: a parameter called `ai` does
//! not capture it, and inside the `baml` package itself — where no edge is
//! called `baml` — it still means the package.

use std::fmt;

use borsh::{BorshDeserialize, BorshSerialize};

use crate::Name;
#[cfg(doc)]
use crate::PathOrigin;
#[cfg(feature = "salsa")]
use crate::files::SourceRoot;

/// A stdlib package, by identity.
///
/// Serializable: an executable records which of its packages is which
/// language package (`PackageKind::Language`), so the runtime finds the
/// stdlib by what it is rather than by a name the program gives it. The
/// discriminant is the wire form: the order of the variants is a contract —
/// append, never reorder.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, BorshSerialize, BorshDeserialize,
)]
pub enum LangPackage {
    Baml,
    Reflect,
    Ai,
    Log,
    Trace,
    Testing,
    Assert,
    Openai,
    Anthropic,
    Typesafeai,
    Google,
    Aws,
    Vercel,
    ClaudeCode,
    Codex,
    Sap,
    /// Declarations as code, for macros (`ast.Function`, `ast.optional`).
    Ast,
}

impl LangPackage {
    /// Every stdlib package, in declaration order: `ALL[i] as usize == i`.
    pub const ALL: [Self; 17] = [
        Self::Baml,
        Self::Reflect,
        Self::Ai,
        Self::Log,
        Self::Trace,
        Self::Testing,
        Self::Assert,
        Self::Openai,
        Self::Anthropic,
        Self::Typesafeai,
        Self::Google,
        Self::Aws,
        Self::Vercel,
        Self::ClaudeCode,
        Self::Codex,
        Self::Sap,
        Self::Ast,
    ];

    pub const fn manifest_name(self) -> &'static str {
        match self {
            Self::Baml => "baml",
            Self::Reflect => "reflect",
            Self::Ai => "ai",
            Self::Log => "log",
            Self::Trace => "trace",
            Self::Testing => "testing",
            Self::Assert => "assert",
            Self::Openai => "openai",
            Self::Anthropic => "anthropic",
            Self::Typesafeai => "typesafeai",
            Self::Google => "google",
            Self::Aws => "aws",
            Self::Vercel => "vercel",
            Self::ClaudeCode => "claude_code",
            Self::Codex => "codex",
            Self::Sap => "sap",
            Self::Ast => "ast",
        }
    }

    #[must_use]
    pub fn from_manifest_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|package| package.manifest_name() == name)
    }

    pub const fn is_manifest_name(name: &str) -> bool {
        let mut i = 0;
        while i < Self::ALL.len() {
            if str_eq(Self::ALL[i].manifest_name(), name) {
                return true;
            }
            i += 1;
        }
        false
    }

    pub const fn is_at_sdk_root(self) -> bool {
        match self {
            Self::Baml | Self::Reflect | Self::Ai | Self::Sap => true,
            Self::Log
            | Self::Trace
            | Self::Testing
            | Self::Assert
            | Self::Openai
            | Self::Anthropic
            | Self::Typesafeai
            | Self::Google
            | Self::Aws
            | Self::Vercel
            | Self::ClaudeCode
            | Self::Codex
            | Self::Ast => false,
        }
    }

    /// Default BEP-092 Rust crate name for a bare `rust function` or
    /// `rust class` in this language package when no explicit `"..."` crate
    /// string is written.
    ///
    /// - `baml` is split across many `std_*` crates, so every `rust` item
    ///   there names its crate explicitly (`None`).
    /// - `reflect`, `ai`, and `trace` declare bare runtime intrinsics and
    ///   untagged builtins (`None`).
    /// - Single-crate language packages backed by a `std_<pkg>` crate
    ///   (currently `sap` -> `"std_sap"`) default to their own crate so their
    ///   sources can write plain `rust function` / `rust class`.
    pub const fn default_rust_crate(self) -> Option<&'static str> {
        match self {
            Self::Sap => Some("std_sap"),
            Self::Baml
            | Self::Reflect
            | Self::Ai
            | Self::Log
            | Self::Trace
            | Self::Testing
            | Self::Assert
            | Self::Openai
            | Self::Anthropic
            | Self::Typesafeai
            | Self::Google
            | Self::Aws
            | Self::Vercel
            | Self::ClaudeCode
            | Self::Codex
            | Self::Ast => None,
        }
    }
}

pub const VENDOR_SEGMENT: &str = "vendor";

pub fn dependency_root_segments() -> impl Iterator<Item = &'static str> {
    LangPackage::ALL
        .into_iter()
        .filter(|package| package.is_at_sdk_root())
        .map(LangPackage::manifest_name)
        .chain([VENDOR_SEGMENT])
}

const fn str_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LangItem {
    package: LangPackage,
    namespace: &'static [Name],
    name: &'static Name,
}

impl LangItem {
    #[must_use]
    pub const fn new(package: LangPackage, path: &'static [Name]) -> Self {
        let Some((name, namespace)) = path.split_last() else {
            panic!("a language item has a name");
        };
        Self {
            package,
            namespace,
            name,
        }
    }

    #[must_use]
    pub const fn package(self) -> LangPackage {
        self.package
    }

    #[must_use]
    pub const fn namespace(self) -> &'static [Name] {
        self.namespace
    }

    #[must_use]
    pub const fn name(self) -> &'static Name {
        self.name
    }

    /// Whether `path` is how another package writes the item.
    #[must_use]
    pub fn is_written_as(self, path: &crate::Path) -> bool {
        let mut segments = path.segments().iter();
        segments
            .next()
            .is_some_and(|package| package.as_str() == self.package.manifest_name())
            && segments.eq(self.namespace.iter().chain([self.name]))
    }
}

impl fmt::Display for LangItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.package.manifest_name())?;
        for segment in self.namespace {
            write!(f, ".{}", segment.as_str())?;
        }
        write!(f, ".{}", self.name.as_str())
    }
}

#[macro_export]
macro_rules! lang_item {
    ($package:ident : $($segment:ident).+) => {
        $crate::LangItem::new(
            $crate::LangPackage::$package,
            $crate::static_path!($($segment).+),
        )
    };
}

/// A written type spelling as it appears in a stdlib native KEY: every path
/// headed by `root.` is spelled under `package`, the stdlib package's fixed
/// name, so `root.TypeView` written inside `reflect` keys as
/// `reflect.TypeView`. A native key names a `rust function` body, and the MIR
/// lowering spells its `{iface}$for${target}` segment through this function.
/// The segment is otherwise the written text verbatim — a string literal in a
/// type argument included, whatever it contains.
///
/// A key is not a name: nothing resolves it, and `Function.name` renders the
/// canonical display form. Spelling the package here only keeps the key
/// reading as the package rather than as a namespace called `root`.
#[must_use]
pub fn native_key_spelling(package: &str, written: &str) -> String {
    const ROOT: &str = "root.";
    let mut out = String::with_capacity(written.len());
    let mut rest = written;
    let mut path_start = true;
    while !rest.is_empty() {
        if path_start && rest.starts_with(ROOT) {
            out.push_str(package);
            out.push('.');
            rest = &rest[ROOT.len()..];
            path_start = false;
            continue;
        }
        if let Some(literal) = string_literal_prefix(rest) {
            out.push_str(literal);
            rest = &rest[literal.len()..];
            path_start = false;
            continue;
        }
        let c = rest
            .chars()
            .next()
            .unwrap_or_else(|| unreachable!("non-empty"));
        path_start = !(c.is_alphanumeric() || c == '_' || c == '.');
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

fn string_literal_prefix(text: &str) -> Option<&str> {
    let mut chars = text.char_indices();
    if chars.next()?.1 != '"' {
        return None;
    }
    let mut escaped = false;
    for (index, c) in chars {
        match (escaped, c) {
            (true, _) => escaped = false,
            (false, '\\') => escaped = true,
            (false, '"') => return Some(&text[..=index]),
            (false, _) => {}
        }
    }
    Some(text)
}

#[cfg(feature = "salsa")]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct LangRoots {
    roots: [Option<SourceRoot>; LangPackage::ALL.len()],
}

#[cfg(feature = "salsa")]
impl LangRoots {
    #[must_use]
    pub fn get(self, package: LangPackage) -> Option<SourceRoot> {
        self.roots[package as usize]
    }

    #[must_use]
    pub fn is(self, package: LangPackage, root: SourceRoot) -> bool {
        self.get(package) == Some(root)
    }

    #[must_use]
    pub fn with(mut self, package: LangPackage, root: SourceRoot) -> Self {
        self.roots[package as usize] = Some(root);
        self
    }

    #[must_use]
    pub fn package_of(self, root: SourceRoot) -> Option<LangPackage> {
        LangPackage::ALL
            .into_iter()
            .find(|package| self.roots[*package as usize] == Some(root))
    }
}

#[cfg(test)]
mod tests {
    use super::{LangItem, LangPackage, native_key_spelling};
    use crate::Name;

    #[test]
    fn a_lang_item_is_a_package_and_a_path_and_renders_under_the_manifest_name() {
        const TABLE: LangItem = lang_item!(Baml: toml.Table);
        assert_eq!(TABLE.package(), LangPackage::Baml);
        assert_eq!(TABLE.namespace(), &[Name::new_static("toml")]);
        assert_eq!(TABLE.name(), &Name::new_static("Table"));
        assert_eq!(TABLE.to_string(), "baml.toml.Table");

        let arg = lang_item!(Reflect: Arg);
        assert!(arg.namespace().is_empty());
        assert_eq!(arg.to_string(), "reflect.Arg");

        let value = lang_item!(Reflect: enum.Value);
        assert_eq!(value.to_string(), "reflect.enum.Value");
        assert_eq!(value, lang_item!(Reflect: enum.Value));
        assert_ne!(value, lang_item!(Reflect: class.Field));
    }

    #[test]
    fn a_native_key_spells_root_as_the_package() {
        assert_eq!(
            native_key_spelling("reflect", "root.TypeView$for$Type"),
            "reflect.TypeView$for$Type"
        );
        assert_eq!(
            native_key_spelling("baml", "root.io.Read$for$root.fs.File"),
            "baml.io.Read$for$baml.fs.File"
        );
        assert_eq!(
            native_key_spelling("baml", "Add<root.time.Duration>"),
            "Add<baml.time.Duration>"
        );
        assert_eq!(native_key_spelling("baml", "sub.root.Foo"), "sub.root.Foo");
        assert_eq!(native_key_spelling("baml", "rooted.Foo"), "rooted.Foo");
        assert_eq!(native_key_spelling("baml", "root"), "root");
        assert_eq!(
            native_key_spelling("baml", r#"Tag<"root.x", root.Foo>"#),
            r#"Tag<"root.x", baml.Foo>"#
        );
        assert_eq!(
            native_key_spelling("baml", r#"Tag<"a\"root.x", root.Foo>"#),
            r#"Tag<"a\"root.x", baml.Foo>"#
        );
    }

    #[test]
    fn every_package_is_at_its_own_index_and_round_trips_its_name() {
        for (index, package) in LangPackage::ALL.into_iter().enumerate() {
            assert_eq!(package as usize, index);
            assert_eq!(
                LangPackage::from_manifest_name(package.manifest_name()),
                Some(package)
            );
        }
        assert_eq!(LangPackage::from_manifest_name("user"), None);
    }

    #[test]
    fn default_rust_crate_only_applies_to_single_crate_lang_packages() {
        assert_eq!(LangPackage::Sap.default_rust_crate(), Some("std_sap"));
        for package in [
            LangPackage::Baml,
            LangPackage::Reflect,
            LangPackage::Ai,
            LangPackage::Trace,
            LangPackage::Log,
        ] {
            assert_eq!(package.default_rust_crate(), None, "{package:?}");
        }
    }
}
