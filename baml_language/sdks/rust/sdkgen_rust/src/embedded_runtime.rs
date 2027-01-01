//! Embedded native Rust runtime (`src/baml_bridge/`).
//!
//! Instead of depending on an external `baml_native` crate, every generated
//! Rust SDK embeds the runtime source directly as `pub mod baml_bridge`.
//! The source files live in `sdks/rust/bridge_native/src/` and stay the
//! single source of truth for both standalone runtime unit tests and
//! generated crates.

use std::path::PathBuf;

use crate::FileContent;

const MOD_RS_TEMPLATE: &str = include_str!("../../bridge_native/src/lib.rs");

const RUNTIME_MODULES: &[(&str, &str)] = &[
    (
        "src/baml_bridge/check.rs",
        include_str!("../../bridge_native/src/check.rs"),
    ),
    (
        "src/baml_bridge/dynamic.rs",
        include_str!("../../bridge_native/src/dynamic.rs"),
    ),
    (
        "src/baml_bridge/error.rs",
        include_str!("../../bridge_native/src/error.rs"),
    ),
    (
        "src/baml_bridge/function.rs",
        include_str!("../../bridge_native/src/function.rs"),
    ),
    (
        "src/baml_bridge/handles.rs",
        include_str!("../../bridge_native/src/handles.rs"),
    ),
    (
        "src/baml_bridge/host.rs",
        include_str!("../../bridge_native/src/host.rs"),
    ),
    (
        "src/baml_bridge/json.rs",
        include_str!("../../bridge_native/src/json.rs"),
    ),
    (
        "src/baml_bridge/library.rs",
        include_str!("../../bridge_native/src/library.rs"),
    ),
    (
        "src/baml_bridge/realized_ty.rs",
        include_str!("../../bridge_native/src/realized_ty.rs"),
    ),
    (
        "src/baml_bridge/sysops.rs",
        include_str!("../../bridge_native/src/sysops.rs"),
    ),
    (
        "src/baml_bridge/typed.rs",
        include_str!("../../bridge_native/src/typed.rs"),
    ),
    (
        "src/baml_bridge/value.rs",
        include_str!("../../bridge_native/src/value.rs"),
    ),
    (
        "src/baml_bridge/wire.rs",
        include_str!("../../bridge_native/src/wire.rs"),
    ),
];

/// Returns all files for the embedded `baml_bridge` runtime module.
pub(crate) fn files() -> Vec<(PathBuf, FileContent)> {
    let version = baml_version::CANONICAL_VERSION;
    let mod_rs = strip_cfg_test_modules(MOD_RS_TEMPLATE)
        .replace("env!(\"CARGO_PKG_VERSION\")", &format!("{version:?}"));
    assert!(
        !mod_rs.contains("mod tests;"),
        "embedded bridge_native lib.rs still declares `mod tests;`"
    );
    assert!(
        !mod_rs.contains("CARGO_PKG_VERSION"),
        "embedded bridge_native lib.rs still uses CARGO_PKG_VERSION"
    );

    let mut out = Vec::with_capacity(RUNTIME_MODULES.len() + 1);
    out.push((
        PathBuf::from("src/baml_bridge/mod.rs"),
        FileContent::Text(mod_rs),
    ));
    for &(path, content) in RUNTIME_MODULES {
        let stripped = strip_cfg_test_modules(content);
        assert!(
            !stripped.contains("#[cfg(test)]\nmod "),
            "embedded runtime file `{path}` still contains a `#[cfg(test)] mod` block"
        );
        out.push((PathBuf::from(path), FileContent::Text(stripped)));
    }
    out
}

/// Normalizes CRLF line endings and removes top-level `#[cfg(test)] mod ...`
/// declarations and inline modules so generated Rust SDK crates can run
/// `cargo check --all-targets` and `cargo test` without repository-only test
/// fixtures or dev-dependencies.
fn strip_cfg_test_modules(source: &str) -> String {
    let normalized = source.replace("\r\n", "\n");
    let bytes = normalized.as_bytes();
    let mut out = String::with_capacity(normalized.len());
    let mut pos = 0usize;

    while pos < bytes.len() {
        let at_line_start = pos == 0 || bytes[pos - 1] == b'\n';
        if at_line_start
            && normalized[pos..].starts_with("#[cfg(test)]\nmod ")
            && let Some(end) = find_mod_item_end(&normalized, pos + "#[cfg(test)]\n".len())
        {
            pos = end;
            continue;
        }
        let ch = normalized[pos..].chars().next().expect("valid utf-8");
        out.push(ch);
        pos += ch.len_utf8();
    }
    out
}

/// Starting at `mod ...`, returns the byte index immediately past the
/// terminating `;` or matching `}` (plus a trailing `\n` if present).
fn find_mod_item_end(source: &str, mut pos: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut depth = 0usize;
    let mut seen_brace = false;

    while pos < bytes.len() {
        match bytes[pos] {
            b'/' if pos + 1 < bytes.len() && bytes[pos + 1] == b'/' => {
                pos += 2;
                while pos < bytes.len() && bytes[pos] != b'\n' {
                    pos += 1;
                }
            }
            b'/' if pos + 1 < bytes.len() && bytes[pos + 1] == b'*' => {
                pos += 2;
                let mut block_depth = 1usize;
                while pos + 1 < bytes.len() && block_depth > 0 {
                    if bytes[pos] == b'/' && bytes[pos + 1] == b'*' {
                        block_depth += 1;
                        pos += 2;
                    } else if bytes[pos] == b'*' && bytes[pos + 1] == b'/' {
                        block_depth -= 1;
                        pos += 2;
                    } else {
                        pos += 1;
                    }
                }
            }
            b'r' if pos + 1 < bytes.len() && matches!(bytes[pos + 1], b'"' | b'#') => {
                let mut p = pos + 1;
                let mut hashes = 0usize;
                while p < bytes.len() && bytes[p] == b'#' {
                    hashes += 1;
                    p += 1;
                }
                if p < bytes.len() && bytes[p] == b'"' {
                    p += 1;
                    while p < bytes.len() {
                        if bytes[p] == b'"'
                            && p + hashes < bytes.len()
                            && bytes[p + 1..=p + hashes].iter().all(|&b| b == b'#')
                        {
                            pos = p + 1 + hashes;
                            break;
                        }
                        p += 1;
                    }
                    if p >= bytes.len() {
                        return None;
                    }
                } else {
                    pos += 1;
                }
            }
            b'"' => {
                pos += 1;
                while pos < bytes.len() {
                    if bytes[pos] == b'\\' {
                        pos += 2;
                    } else if bytes[pos] == b'"' {
                        pos += 1;
                        break;
                    } else {
                        pos += 1;
                    }
                }
            }
            b'\'' => {
                // Distinguish char literals (`'{'`, `'\''`, `'\u{7b}'`) from
                // lifetimes (`'a`, `'static`).
                if pos + 1 < bytes.len() && bytes[pos + 1] == b'\\' {
                    pos += 2;
                    while pos < bytes.len() && bytes[pos] != b'\'' {
                        pos += 1;
                    }
                    if pos < bytes.len() {
                        pos += 1;
                    }
                } else if pos + 2 < bytes.len() && bytes[pos + 2] == b'\'' {
                    pos += 3;
                } else {
                    pos += 1;
                }
            }
            b';' if !seen_brace => {
                pos += 1;
                if pos < bytes.len() && bytes[pos] == b'\n' {
                    pos += 1;
                }
                return Some(pos);
            }
            b'{' => {
                seen_brace = true;
                depth += 1;
                pos += 1;
            }
            b'}' if seen_brace => {
                depth -= 1;
                pos += 1;
                if depth == 0 {
                    if pos < bytes.len() && bytes[pos] == b'\n' {
                        pos += 1;
                    }
                    return Some(pos);
                }
            }
            _ => pos += 1,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_runtime_strips_all_cfg_test_modules_and_repo_fixtures() {
        let embedded = files();
        for (path, content) in &embedded {
            let FileContent::Text(text) = content else {
                continue;
            };
            assert!(
                !text.contains("#[cfg(test)]\nmod "),
                "{} still contains a #[cfg(test)] mod block",
                path.display()
            );
            assert!(
                !text.contains("../../../../crates/bex2_boundary/"),
                "{} still references repo-only test fixtures",
                path.display()
            );
        }
    }

    #[test]
    fn strip_cfg_test_modules_handles_braces_in_strings_and_comments() {
        let input = "pub fn keep() -> i32 { 1 }\r\n\r\n\
                     #[cfg(test)]\r\n\
                     mod tests {\r\n\
                         const A: &str = \"}\";\r\n\
                         const B: &str = r#\"}\"\"#;\r\n\
                         const C: char = '}';\r\n\
                         // }\r\n\
                         /* } */\r\n\
                     }\r\n\
                     pub fn after() -> i32 { 2 }\r\n";
        assert_eq!(
            strip_cfg_test_modules(input),
            "pub fn keep() -> i32 { 1 }\n\npub fn after() -> i32 { 2 }\n"
        );
    }
}
