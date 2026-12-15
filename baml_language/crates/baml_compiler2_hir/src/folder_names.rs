//! Folders whose name cannot name a namespace.

use baml_base::{
    SourceFile, SourceRoot, SourceRootKind, Span,
    namespace::{BAML_SRC_DIR, folder_names, is_transparent_folder},
};
use baml_compiler_diagnostics::diagnostic::{Diagnostic, DiagnosticId, DiagnosticPhase};
use baml_parser::names::{Position, why_refused};
use indexmap::{IndexMap, map::Entry};
use text_size::TextRange;

use crate::{file_package::root_relative_path, package::visible_packages};

/// A folder holding BAML files that has to be renamed before the names in its
/// package mean anything.
#[derive(Debug, Clone, PartialEq, Eq, salsa::SalsaValue)]
pub struct MisnamedFolder {
    /// The folder, relative to its package: `baml_src/support/my-prompts`.
    pub path: String,
    /// What is wrong and what to do about it.
    pub message: String,
    /// The first file in the folder, where the error is shown.
    pub file: SourceFile,
}

impl MisnamedFolder {
    pub fn to_diagnostic(&self, db: &dyn crate::Db) -> Diagnostic {
        Diagnostic::error(DiagnosticId::InvalidFolderName, self.message.clone())
            .with_primary(
                Span {
                    file_id: self.file.file_id(db),
                    range: TextRange::empty(0.into()),
                },
                format!("this file is in `{}/`", self.path),
            )
            .with_phase(DiagnosticPhase::Validation)
    }
}

/// The misnamed folders of `package`, one entry each, outer before inner. The
/// standard library names its folders as it likes (`baml.env`).
#[salsa::tracked(returns(ref))]
pub fn misnamed_folders(db: &dyn crate::Db, package: SourceRoot) -> Vec<MisnamedFolder> {
    if package.kind(db) == SourceRootKind::Stdlib {
        return Vec::new();
    }
    let mut files: Vec<_> = package
        .files(db)
        .iter()
        .map(|file| (root_relative_path(db, *file), *file))
        .collect();
    files.sort_by(|(left, _), (right, _)| left.cmp(right));
    // An editor can have files open that are next to `baml_src/`. They are not
    // the project's, so their folders don't matter.
    if files.iter().any(|(path, _)| path.starts_with(BAML_SRC_DIR)) {
        files.retain(|(path, _)| path.starts_with(BAML_SRC_DIR));
    }

    let mut folders: IndexMap<String, Option<MisnamedFolder>> = IndexMap::new();
    for (relative, file) in files {
        let mut path = String::new();
        let mut directly_in_package = true;
        for (depth, name) in folder_names(&relative).into_iter().enumerate() {
            if depth == 0 && name == BAML_SRC_DIR {
                path = name;
                continue;
            }
            path = format!("{path}{}{name}", if path.is_empty() { "" } else { "/" });
            if let Entry::Vacant(entry) = folders.entry(path.clone()) {
                let message = message(&path, &name, directly_in_package);
                entry.insert(message.map(|message| MisnamedFolder {
                    path: path.clone(),
                    message,
                    file,
                }));
            }
            directly_in_package &= is_transparent_folder(&name);
        }
    }
    folders.into_values().flatten().collect()
}

/// Whether a misnamed folder keeps names from being resolved in `package`: one
/// of its own, or one of a package it can see. The folder is then the error to
/// report, and an unresolved name only a consequence of it.
#[salsa::tracked]
pub fn has_misnamed_folders_in_reach(db: &dyn crate::Db, package: SourceRoot) -> bool {
    visible_packages(db, package)
        .iter()
        .any(|visible| !misnamed_folders(db, *visible).is_empty())
}

/// The error for the folder at `path`, called `name`, if it needs one.
fn message(path: &str, name: &str, directly_in_package: bool) -> Option<String> {
    if let Some(rest) = name.strip_prefix("ns_") {
        let rename = format!("a namespace is named exactly like its folder: rename `{path}/`");
        return Some(match problem(rest, directly_in_package) {
            None if !rest.is_empty() && !is_transparent_folder(rest) => {
                format!("{rename} to `{rest}/`")
            }
            Some(problem) if !rest.is_empty() => {
                format!("{rename} without the `ns_`. It can't be `{rest}/` either: {problem}")
            }
            _ => format!("{rename} without the `ns_`"),
        });
    }
    let problem = problem(name, directly_in_package)?;
    Some(format!("`{path}/` can't be a namespace: {problem}"))
}

/// Why `name` cannot name a namespace, and what to call the folder instead.
fn problem(name: &str, directly_in_package: bool) -> Option<String> {
    if is_transparent_folder(name) {
        return None;
    }
    let position = if directly_in_package {
        Position::TopLevelNamespace
    } else {
        Position::NestedNamespace
    };
    let reason = why_refused(name, position)?;
    let example = match suggestion(name, position) {
        Some(example) => format!(" to `{example}/`"),
        None => String::new(),
    };
    Some(format!(
        "{reason}. Rename it{example}, or call it `_{name}/` if it shouldn't be a namespace"
    ))
}

/// A usable name close to `name`, where there is an obvious one.
fn suggestion(name: &str, position: Position) -> Option<String> {
    if name == "test" {
        return Some("tests".to_string());
    }
    let spelled: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    (spelled != name
        && !is_transparent_folder(&spelled)
        && why_refused(&spelled, position).is_none())
    .then_some(spelled)
}

#[cfg(test)]
mod tests {
    use super::message;

    #[test]
    fn ns_prefix_suggests_the_name_without_it() {
        assert_eq!(
            message("a/ns_llm", "ns_llm", false).unwrap(),
            "a namespace is named exactly like its folder: rename `a/ns_llm/` to `llm/`"
        );
        assert_eq!(
            message("ns_test", "ns_test", true).unwrap(),
            "a namespace is named exactly like its folder: rename `ns_test/` without the `ns_`. \
             It can't be `test/` either: `test` is a BAML keyword, so `root.test` can't be \
             written. Rename it to `tests/`, or call it `_test/` if it shouldn't be a \
             namespace"
        );
        for name in ["ns_", "ns__x"] {
            assert_eq!(
                message(name, name, true).unwrap(),
                format!(
                    "a namespace is named exactly like its folder: rename `{name}/` without the \
                     `ns_`"
                )
            );
        }
    }

    #[test]
    fn root_is_refused_at_any_depth() {
        for directly_in_package in [true, false] {
            assert_eq!(
                message("root", "root", directly_in_package).unwrap(),
                "`root/` can't be a namespace: `root` is this package. Rename it, or call it \
                 `_root/` if it shouldn't be a namespace"
            );
        }
    }

    #[test]
    fn keywords_that_cannot_follow_a_dot_are_refused() {
        assert_eq!(
            message("test", "test", true).unwrap(),
            "`test/` can't be a namespace: `test` is a BAML keyword, so `root.test` can't be \
             written. Rename it to `tests/`, or call it `_test/` if it shouldn't be a \
             namespace"
        );
        for name in ["testset", "requires", "retry_policy", "throws"] {
            assert!(message(name, name, false).is_some(), "{name}");
        }
        for name in [
            "class",
            "enum",
            "env",
            "function",
            "interface",
            "tests",
            "client",
        ] {
            assert_eq!(message(name, name, true), None, "{name}");
        }
    }

    #[test]
    fn names_that_are_not_identifiers_are_refused() {
        assert_eq!(
            message("my-prompts", "my-prompts", true).unwrap(),
            "`my-prompts/` can't be a namespace: `my-prompts` is not a valid BAML name. Rename \
             it to `my_prompts/`, or call it `_my-prompts/` if it shouldn't be a \
             namespace"
        );
        for name in ["123", "a b", "caf\u{e9}", "a.b", "a\u{fffd}", "`"] {
            assert!(message(name, name, true).is_some(), "{name}");
        }
    }

    #[test]
    fn generated_client_modules_are_refused_only_directly_in_the_package() {
        assert_eq!(
            message("ai", "ai", true).unwrap(),
            "`ai/` can't be a namespace: generated clients have a module of their own called \
             `ai`. Rename it, or call it `_ai/` if it shouldn't be a namespace"
        );
        for name in ["baml", "ai", "reflect", "vendor"] {
            assert!(message(name, name, true).is_some(), "{name}");
            assert_eq!(message(name, name, false), None, "{name}");
        }
    }

    #[test]
    fn underscore_folders_can_have_any_name() {
        for name in ["_", "_test", "_my-prompts", "_baml_src"] {
            assert_eq!(message(name, name, true), None, "{name}");
        }
    }
}
