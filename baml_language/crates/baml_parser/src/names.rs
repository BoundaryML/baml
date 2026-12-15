//! Which names a namespace, a package and a dependency may have.
//!
//! A namespace is written after a dot (`root.oauth.Provider`), where most words
//! of the language are free. A dependency comes first (`auth.User`), where its
//! name competes with everything else a path can start with. A package's own
//! name has to work as that first word, as a folder and as a Rust crate.
//!
//! | Position | Refused | Where that comes from |
//! |---|---|---|
//! | any namespace | `root` | [`ROOT_SEGMENT`] |
//! | | keywords, names that are no identifier | what the parser takes after a dot: [`PATH_SEGMENT`] |
//! | namespace directly in a package, also | root modules of generated clients | [`dependency_root_segments`] |
//! | dependency of a stdlib package | `root`, `env` | [`ROOT_SEGMENT`], [`ENV`] |
//! | any other dependency, also | stdlib packages | [`LangPackage`] |
//! | | `user` | [`USER`] |
//! | a package's own name, also | keywords | what the parser takes as a name: [`Ident`] |
//! | | words that mean something else at the start of a path | literals, catch keywords, [`NEVER_FIRST`] |
//! | | anything but `a-z`, `0-9` and `_`, or a digit first | [`is_package_spelling`] |
//! | | names with a meaning in generated Rust | [`RUST_NAMES`] |
//!
//! A new keyword or stdlib package needs no change here: both are read from
//! the sets the compiler itself uses.

use baml_base::{LangPackage, dependency_root_segments};
use baml_syntax::{
    lexer::lex,
    token::{
        Ident, KindSet, TokenIdx, TokenSet as _,
        sets::{CatchKw, LiteralExprToken},
    },
};

use crate::lookahead::PATH_SEGMENT;

/// By hand: `root` is how a package spells itself, Rust's `crate`.
pub const ROOT_SEGMENT: &str = "root";

/// By hand: `env.NAME` reads an environment variable, so no package can be `env`.
const ENV: &str = "env";

/// By hand: the wire codec reads the package name `user` as the artifact's own package.
const USER: &str = "user";

/// By hand: `std`, `core` and `alloc` are Rust's own crates, `impls` is a module
/// of every generated crate, and `baml_native_rt` is the runtime crate that a
/// package called `native_rt` would collide with.
const RUST_NAMES: [&str; 5] = ["std", "core", "alloc", "impls", "native_rt"];

/// By hand: `_` is the wildcard pattern, and inside a method `self` is the value.
const NEVER_FIRST: [&str; 2] = ["_", "self"];

/// Where a name is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Position {
    /// A namespace directly in its package: `root.name`.
    TopLevelNamespace,
    /// A namespace inside another one: `root.outer.name`.
    NestedNamespace,
    /// What a package calls one of its dependencies: `name.Item`.
    Dependency,
    /// The same in a stdlib package, which names its siblings itself. Other
    /// packages have an edge to each of them already.
    StdlibDependency,
    /// `[package].name`: what `-p` takes, and what other packages call it
    /// unless their dependency key says otherwise.
    Package,
}

/// Why `name` can't be used at `position`, as a clause to put in an error;
/// `None` when it can.
pub fn why_refused(name: &str, position: Position) -> Option<String> {
    match position {
        Position::TopLevelNamespace if dependency_root_segments().any(|root| root == name) => Some(
            format!("generated clients have a module of their own called `{name}`"),
        ),
        Position::TopLevelNamespace | Position::NestedNamespace => {
            if name == ROOT_SEGMENT {
                Some(format!("`{ROOT_SEGMENT}` is this package"))
            } else if is_path_segment(name) {
                None
            } else if is_word(name) {
                Some(format!(
                    "`{name}` is a BAML keyword, so `{ROOT_SEGMENT}.{name}` can't be written"
                ))
            } else {
                Some(format!("`{name}` is not a valid BAML name"))
            }
        }
        Position::Dependency if LangPackage::is_manifest_name(name) => {
            Some(format!("`{name}` is a standard library package"))
        }
        Position::Dependency if name == USER => {
            Some(format!("compiled code calls its own package `{USER}`"))
        }
        Position::Dependency | Position::StdlibDependency => match name {
            ROOT_SEGMENT => Some(format!("`{ROOT_SEGMENT}` is this package")),
            ENV => Some(format!("`{ENV}` reads environment variables")),
            _ => None,
        },
        Position::Package => why_refused(name, Position::Dependency).or_else(|| {
            if !is_package_spelling(name) {
                Some(
                    "a package name has only lowercase letters, digits and `_`, and doesn't \
                     start with a digit"
                        .to_string(),
                )
            } else if !starts_a_path(name) {
                Some(format!(
                    "`{name}` is a BAML keyword, so other packages couldn't write `{name}.Item`"
                ))
            } else if RUST_NAMES.contains(&name) {
                Some(format!(
                    "`{name}` has a meaning of its own in generated Rust"
                ))
            } else {
                None
            }
        }),
    }
}

/// A package name as close to `name` as the rules allow: `my-app` becomes
/// `my_app`.
pub fn package_name_like(name: &str) -> String {
    let spelled = with_underscores(name).to_ascii_lowercase();
    let spelled = spelled.trim_matches('_').to_string();
    if spelled.is_empty() {
        "my_app".to_string()
    } else if why_refused(&spelled, Position::Package).is_some() {
        format!("my_{spelled}")
    } else {
        spelled
    }
}

/// `name` with a `_` for every character no BAML name can have.
pub fn with_underscores(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

/// Whether the parser takes `name` after a `.` in a path.
fn is_path_segment(name: &str) -> bool {
    is_one_of(name, PATH_SEGMENT)
}

/// Whether `name.Item` reads as a path wherever a path can be written.
fn starts_a_path(name: &str) -> bool {
    is_one_of(name, Ident::KINDS)
        && !is_one_of(name, LiteralExprToken::KINDS.union(CatchKw::KINDS))
        && !NEVER_FIRST.contains(&name)
}

/// Whether `name` is a single token of one of `kinds`.
fn is_one_of(name: &str, kinds: KindSet) -> bool {
    let tokens = lex(name);
    tokens.len() == 1 && kinds.contains(tokens.kind(TokenIdx(0)))
}

fn is_package_spelling(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn is_word(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use baml_syntax::token::TokenKind;

    use super::*;

    /// Every word the lexer knows, from its own token table, every stdlib
    /// package, and names that are neither.
    fn names() -> impl Iterator<Item = &'static str> {
        TokenKind::ALL
            .iter()
            .map(|kind| kind.describe().trim_matches('`'))
            .filter(|text| text.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
            .chain(LangPackage::ALL.map(LangPackage::manifest_name))
            .chain(["root", "env", "user", "vendor", "auth", "2v", "my-auth"])
    }

    fn refused(position: Position) -> String {
        let mut refused: Vec<_> = names()
            .filter(|name| why_refused(name, position).is_some())
            .collect();
        refused.sort_unstable();
        refused.dedup();
        refused.join(" ")
    }

    #[test]
    fn refused_package_names() {
        assert_eq!(
            refused(Position::Package),
            "2v _ ai anthropic assert await aws baml break catch catch_all catch_all_panics \
             class claude_code codex continue defer else enum env extends false for function \
             generator google if implement implements in instanceof interface is let log match \
             my-auth null openai reflect requires retry_policy return root self spawn \
             template_string test testing testset throw throws trace true typesafeai user \
             vercel while"
        );
        for name in ["std", "core", "alloc", "impls", "native_rt"] {
            assert!(why_refused(name, Position::Package).is_some(), "{name}");
        }
        for name in ["my-app", "My_App", "1st", "a.b", "", "caf\u{e9}"] {
            assert!(why_refused(name, Position::Package).is_some(), "{name}");
        }
        for name in [
            "auth", "my_app", "v2", "_shared", "client", "type", "stream",
        ] {
            assert_eq!(why_refused(name, Position::Package), None, "{name}");
        }
    }

    #[test]
    fn suggested_package_names_are_accepted() {
        for (name, suggested) in [
            ("my-app", "my_app"),
            ("My.App", "my_app"),
            ("1st", "my_1st"),
            ("ai", "my_ai"),
            ("class", "my_class"),
            ("self", "my_self"),
            ("--", "my_app"),
            ("auth", "auth"),
        ] {
            assert_eq!(package_name_like(name), suggested);
            assert_eq!(why_refused(suggested, Position::Package), None);
        }
    }

    /// Any valid TOML key is a dependency name, keywords included, unless it
    /// is one of these.
    #[test]
    fn refused_dependency_names() {
        assert_eq!(
            refused(Position::Dependency),
            "ai anthropic assert aws baml claude_code codex env google log openai \
             reflect root testing trace typesafeai user vercel"
        );
        assert_eq!(refused(Position::StdlibDependency), "env root");
    }

    #[test]
    fn refused_namespace_names() {
        let nested = refused(Position::NestedNamespace);
        assert_eq!(
            nested,
            "2v break catch catch_all continue defer else extends for generator if \
             implement implements in instanceof is let match my-auth requires \
             retry_policy return root template_string test testset throw throws while"
        );
        for name in names() {
            assert_eq!(
                why_refused(name, Position::TopLevelNamespace).is_some(),
                nested.split(' ').any(|refused| refused == name)
                    || dependency_root_segments().any(|root| root == name),
                "{name}"
            );
        }
    }

    /// `user` is no language rule: it is refused only while the codec maps that
    /// spelling onto the artifact's own package, which would fuse a dependency
    /// called `user` with the package that depends on it. When this fails, the
    /// codec no longer does: delete [`USER`] and this test.
    #[test]
    fn user_is_refused_only_while_the_wire_codec_claims_it() {
        assert_eq!(
            baml_type::Package::from_name(baml_type::Name::new(USER)),
            baml_type::Package::Local
        );
    }
}
