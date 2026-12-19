use baml_base::SourceFile;
use baml_compiler2_ast::ast::FunctionOrigin;
use baml_compiler2_hir::{contributions::Definition, file_symbol_contributions};
use baml_syntax::{
    nodes::{AnyExpr, FileTree, TestDef},
    token::TokenKind,
    tree::AnyNode as _,
};
use text_size::TextRange;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileActionKind {
    RunInPlayground,
    RunTest,
    RunTestSet,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileAction {
    pub name: String,
    pub name_span: TextRange,
    pub kind: FileActionKind,
}

pub fn file_actions(db: &dyn baml_compiler2_hir::Db, file: SourceFile) -> Vec<FileAction> {
    let contribs = file_symbol_contributions(db, file);
    let mut actions = Vec::new();

    for (name, contrib) in &contribs.values {
        match contrib.definition {
            Definition::Function(loc) => {
                let func = baml_compiler2_hir::item_data::function_data(db, loc);
                match func.metadata.origin {
                    FunctionOrigin::UserDefined => {}
                    FunctionOrigin::Companion
                    | FunctionOrigin::Internal
                    | FunctionOrigin::AutoDerive
                    | FunctionOrigin::TestInitializer => continue,
                }
                if func.metadata.is_language_internal {
                    continue;
                }

                actions.push(FileAction {
                    name: name.to_string(),
                    name_span: contrib.name_span,
                    kind: FileActionKind::RunInPlayground,
                });
            }
            Definition::Class(_)
            | Definition::Enum(_)
            | Definition::Interface(_)
            | Definition::TypeAlias(_)
            | Definition::Let(_) => {}
        }
    }

    let tree = baml_parser::typed_tree(db, file);
    collect_test_actions(&tree, &mut actions);

    actions
}

fn collect_test_actions(tree: &FileTree, actions: &mut Vec<FileAction>) {
    let tokens = tree.tokens();
    let mut found: Vec<FileAction> = tree
        .arenas()
        .ids::<TestDef>()
        .filter_map(|id| {
            let test = tree.get(id);
            let kind = if tokens.kind(test.kw.idx) == TokenKind::Test {
                FileActionKind::RunTest
            } else {
                FileActionKind::RunTestSet
            };
            let name = test.name.ok()?;
            let name_id = name
                .any_node_id()
                .unwrap_or_else(|| unreachable!("every alternative of `AnyExpr` is a node"));
            let name_span = tokens.text_range(tree.arenas().span(name_id));
            let text = match name {
                AnyExpr::String(lit) => string_value(tree.token_text(tree.get(lit).token.idx)),
                _ => tree.text()[name_span].to_string(),
            };
            Some(FileAction {
                name: text,
                name_span,
                kind,
            })
        })
        .collect();
    found.sort_by_key(|action| action.name_span.start());
    actions.extend(found);
}

fn string_value(text: &str) -> String {
    if let Some(body) = text.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        baml_base::escape::unescape_string_literal(body)
    } else if let Some(body) = text
        .strip_prefix("r\"")
        .or_else(|| text.strip_prefix("b\""))
        .and_then(|s| s.strip_suffix('"'))
    {
        body.to_string()
    } else {
        text.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::ProjectTest;

    #[test]
    fn file_actions_include_only_user_defined_functions() {
        let mut builder = ProjectTest::builder();
        builder.source(
            "main.baml",
            r##"
function summarize(input: string) -> string {
    client: GPT4
    prompt: `summarize ${input}`
}
"##,
        );
        let project = builder.build();

        let actions = file_actions(&project.db, project.files[0]);
        let playground_actions: Vec<_> = actions
            .iter()
            .filter(|action| action.kind == FileActionKind::RunInPlayground)
            .collect();

        assert_eq!(playground_actions.len(), 1);
        assert_eq!(playground_actions[0].name, "summarize");
    }

    #[test]
    fn file_actions_include_tests_nested_in_testsets() {
        let mut builder = ProjectTest::builder();
        builder.source(
            "main.baml",
            r##"
testset "math" {
    test "adds" {
        assert.equal(1 + 1, 2)
    }

    testset "nested" {
        test "subtracts" {
            assert.equal(2 - 1, 1)
        }
    }
}
"##,
        );
        let project = builder.build();

        let actions = file_actions(&project.db, project.files[0]);
        let tests: Vec<_> = actions
            .iter()
            .filter(|action| action.kind == FileActionKind::RunTest)
            .map(|action| action.name.as_str())
            .collect();
        let testsets: Vec<_> = actions
            .iter()
            .filter(|action| action.kind == FileActionKind::RunTestSet)
            .map(|action| action.name.as_str())
            .collect();

        assert_eq!(tests, vec!["adds", "subtracts"]);
        assert_eq!(testsets, vec!["math", "nested"]);
    }
}
