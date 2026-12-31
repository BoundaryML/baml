//! No string in the compiler or the runtime spells a word of this crate.

use std::{collections::BTreeSet, fs, path::Path};

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use walkdir::WalkDir;

use crate::{BORROW, CLONE_INTERFACE, CLONE_METHOD, KEYWORDS, NAMES};

/// Where a word is not BAML's: the start of a path under `crates/`, and the
/// word there (`None` for any).
const NOT_BAML: &[(&str, Option<&str>)] = &[
    // Names of Rust, in crates that read or write Rust.
    ("baml_rust_workspace/", None),
    ("baml_type_macros/", None),
    // A keyword of Python.
    ("baml_cli/src/generate/package_name.rs", Some("global")),
    // JavaScript that has a message about the "global scope".
    ("baml_cli/src/recipe.rs", None),
    // "own generics", in the message of a panic.
    ("baml_compiler2_mir/src/lower.rs", Some("own")),
    // What a linker error calls a global variable.
    ("baml_mir_linker/src/relocate.rs", Some("global")),
];

#[test]
fn no_string_spells_a_word() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("this crate is in `crates/`");
    let mut found = Vec::new();
    let files = WalkDir::new(crates)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|entry| {
            let name = entry.file_name().to_string_lossy();
            match entry.depth() {
                0 => true,
                1 => {
                    (name.starts_with("baml_") || name.starts_with("bex2_"))
                        && !["baml_words", "baml_tests", "baml_test_support"].contains(&&*name)
                }
                2 => name == "src",
                _ => name != "tests" && !name.ends_with("tests.rs"),
            }
        })
        .map(|entry| entry.expect("`crates/` can be read"))
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "rs"));
    for file in files {
        let path = file
            .path()
            .strip_prefix(crates)
            .expect("the walk starts at `crates/`")
            .to_string_lossy()
            .replace('\\', "/");
        let source = fs::read_to_string(file.path()).expect("a source file is UTF-8");
        for (text, word) in words_in_strings(&source) {
            let is_baml = !NOT_BAML
                .iter()
                .any(|(place, only)| path.starts_with(place) && only.is_none_or(|w| w == word));
            if is_baml {
                found.push(format!("`{word}` in crates/{path}: {text}"));
            }
        }
    }
    assert!(
        found.is_empty(),
        "use the constant from `baml_words` for these words:\n{}",
        found.join("\n")
    );
}

#[test]
fn finds_words_and_leaves_rust_and_english_alone() {
    let source = r##"
        /// `KEYWORD` in a doc comment.
        #[error("no `KEYWORD` here")]
        fn f(KEYWORD: String) {
            is("KEYWORD");
            format!("`baml.INTERFACE` of `{class}`");
            format!("call `x.METHOD()`");
            format!("write `KEYWORD {name}`");
            fine("a KEYWORD, `{KEYWORD}`, `xs.KEYWORD()`, and Rust `INTERFACE`");
        }
        #[cfg(test)]
        mod tests { const WORD: &str = "KEYWORD"; }
        const AFTER: &str = r#"KEYWORD"#;
    "##
    .replace("KEYWORD", BORROW)
    .replace("INTERFACE", CLONE_INTERFACE)
    .replace("METHOD", CLONE_METHOD);
    assert_eq!(
        words_in_strings(&source)
            .into_iter()
            .map(|(_, word)| word)
            .collect::<Vec<_>>(),
        [
            BORROW,
            BORROW,
            CLONE_INTERFACE,
            CLONE_METHOD,
            BORROW,
            BORROW,
        ]
    );
}

/// Each string literal of `source` that spells a word, and the word,
/// without comments and code that is only for tests.
fn words_in_strings(source: &str) -> Vec<(String, &'static str)> {
    let mut found = Vec::new();
    let tokens = source.parse().expect("a source file is valid Rust");
    scan(tokens, &mut found);
    found
}

fn scan(tokens: TokenStream, found: &mut Vec<(String, &'static str)>) {
    let mut tokens = tokens.into_iter().peekable();
    while let Some(token) = tokens.next() {
        match token {
            TokenTree::Punct(punct) if punct.as_char() == '#' => {
                // `#![…]`: an attribute of what it is in.
                tokens.next_if(|next| matches!(next, TokenTree::Punct(p) if p.as_char() == '!'));
                let Some(TokenTree::Group(attribute)) =
                    tokens.next_if(|next| matches!(next, TokenTree::Group(_)))
                else {
                    continue;
                };
                let text = attribute.stream().to_string().replace(' ', "");
                if text.starts_with("cfg(test") || text.starts_with("cfg(all(test") {
                    skip_item(&mut tokens);
                } else if !["doc", "expect(", "allow("]
                    .iter()
                    .any(|start| text.starts_with(start))
                {
                    scan(attribute.stream(), found);
                }
            }
            TokenTree::Group(group) => scan(group.stream(), found),
            TokenTree::Literal(literal) => {
                let text = literal.to_string();
                if let (Some(start), Some(end)) = (text.find('"'), text.rfind('"'))
                    && start < end
                {
                    let words = words_in(&text[start + 1..end]);
                    found.extend(words.into_iter().map(|word| (text.clone(), word)));
                }
            }
            TokenTree::Punct(_) | TokenTree::Ident(_) => {}
        }
    }
}

/// Skips to the end of an item: its body or its `;`.
fn skip_item(tokens: &mut impl Iterator<Item = TokenTree>) {
    for token in tokens {
        match token {
            TokenTree::Group(group) if group.delimiter() == Delimiter::Brace => return,
            TokenTree::Punct(punct) if punct.as_char() == ';' => return,
            _ => {}
        }
    }
}

/// The words that `text` spells as BAML: all of `text`, in a path that starts
/// with `baml.`, or in backticks.
fn words_in(text: &str) -> BTreeSet<&'static str> {
    let mut found = BTreeSet::new();
    found.extend(word_or_name(text));

    let not_name = |c: char| !(c.is_alphanumeric() || c == '_');
    for path in text.split(|c| not_name(c) && c != '.') {
        if let Some(path) = path.strip_prefix("baml.") {
            found.extend(path.split('.').filter_map(|segment| find(NAMES, segment)));
        }
    }

    let mut before = "";
    for (i, part) in text.split('`').enumerate() {
        let in_backticks = i % 2 == 1;
        // "Rust `Drop`" is Rust's.
        if in_backticks && !before.ends_with("Rust ") {
            let mut previous = None;
            for piece in part.split_inclusive(not_name) {
                let word = piece.trim_end_matches(not_name);
                found.extend(match previous {
                    // An argument of the message.
                    Some('{') => None,
                    // A member of something: `xs.last()` is only a method.
                    Some('.') => find(NAMES, word),
                    _ => word_or_name(word),
                });
                previous = piece.chars().next_back();
            }
        }
        before = part;
    }
    found
}

fn word_or_name(text: &str) -> Option<&'static str> {
    find(KEYWORDS, text).or_else(|| find(NAMES, text))
}

fn find(words: &[&'static str], text: &str) -> Option<&'static str> {
    words.iter().copied().find(|word| *word == text)
}
