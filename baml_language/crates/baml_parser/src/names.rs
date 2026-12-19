use baml_base::{LangPackage, dependency_root_segments};
use baml_syntax::{
    lexer::lex,
    token::{
        Ident, KindSet, TokenIdx, TokenSet as _,
        sets::{CatchKw, LiteralExprToken},
    },
};

use crate::lookahead::PATH_SEGMENT;

pub const ROOT_SEGMENT: &str = "root";

const ENV: &str = "env";

const USER: &str = "user";

const RUST_NAMES: [&str; 5] = ["std", "core", "alloc", "impls", "native_rt"];

const NEVER_FIRST: [&str; 2] = ["_", "self"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Position {
    TopLevelNamespace,
    NestedNamespace,
    Dependency,
    StdlibDependency,
    Package,
}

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

pub fn with_underscores(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

fn is_path_segment(name: &str) -> bool {
    is_one_of(name, PATH_SEGMENT)
}

fn starts_a_path(name: &str) -> bool {
    is_one_of(name, Ident::KINDS)
        && !is_one_of(name, LiteralExprToken::KINDS.union(CatchKw::KINDS))
        && !NEVER_FIRST.contains(&name)
}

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
}
