use crate::{
    completion::completions,
    definition::definition_at,
    info::{TypeInfo, type_at},
    resolve::Location,
    test_support::CursorTest,
    usages::usages_at,
};

fn hover(test: &CursorTest) -> TypeInfo {
    type_at(&test.db, test.cursor.file, test.cursor.offset)
        .unwrap_or_else(|| panic!("expected type info at the fixture cursor"))
}

fn usages(test: &CursorTest) -> Vec<String> {
    let mut found: Vec<String> = usages_at(&test.db, test.cursor.file, test.cursor.offset)
        .iter()
        .map(|location| describe(test, location))
        .collect();
    found.sort();
    found
}

fn describe(test: &CursorTest, location: &Location) -> String {
    test.format_file_range_with_text(location.file, location.range)
}

#[test]
fn hover_on_a_global_shows_its_annotation_and_docs() {
    let test = CursorTest::new(
        r#"/// How many times to retry.
global MAX_RETRIES: int = 3;

function f() -> int {
    MAX_RE<[CURSOR]TRIES
}
"#,
    );
    let info = hover(&test);
    assert_eq!(info.to_hover_block(), "global MAX_RETRIES: int");
    assert_eq!(info.docs(), Some("How many times to retry."));
}

#[test]
fn hover_on_an_unannotated_global_shows_the_widened_initializer_type() {
    let test = CursorTest::new(
        r#"global LIMIT = 5;
global NAMES = ["a", "b"];

function f() -> int {
    LIM<[CURSOR]IT + NAMES.length()
}
"#,
    );
    assert_eq!(hover(&test).to_hover_block(), "global LIMIT: int");
}

#[test]
fn hover_on_a_global_with_a_client_value() {
    let test = CursorTest::new(
        r#"global Model = openai.ChatClient.new(model = "gpt-4o-mini");

function f() -> string {
    Mo<[CURSOR]del.model
}
"#,
    );
    assert!(
        hover(&test).to_hover_block().starts_with("global Model: "),
        "{}",
        hover(&test).to_hover_block()
    );
}

#[test]
fn goto_definition_follows_a_namespace_qualified_global() {
    let mut builder = CursorTest::builder();
    builder.source(
        "main.baml",
        r#"function f() -> int {
    root.settings.TIME<[CURSOR]OUT
}
"#,
    );
    builder.source("settings/settings.baml", "global TIMEOUT = 30;\n");
    let test = builder.build();
    let location = definition_at(&test.db, test.cursor.file, test.cursor.offset)
        .expect("a qualified global navigates to its declaration");
    assert_eq!(describe(&test, &location), "settings.baml:1:8 -> TIMEOUT");
}

#[test]
fn references_include_every_spelling_and_skip_shadowing_locals() {
    let mut builder = CursorTest::builder();
    builder.source(
        "main.baml",
        r#"global LIMIT<[CURSOR] = 3;

function direct() -> int {
    LIMIT
}

function shadowed() -> int {
    own LIMIT = 100;
    LIMIT
}

function parameter(LIMIT: int) -> int {
    LIMIT
}
"#,
    );
    builder.source("child/child.baml", "global DOUBLE = root.LIMIT * 2;\n");
    let test = builder.build();
    let found = usages(&test);
    assert_eq!(
        found,
        vec![
            "child.baml:1:22 -> LIMIT".to_string(),
            "main.baml:1:8 -> LIMIT".to_string(),
            "main.baml:4:5 -> LIMIT".to_string(),
        ],
    );
}

#[test]
fn references_to_a_child_namespace_global_include_its_qualified_reads() {
    let mut builder = CursorTest::builder();
    builder.source(
        "main.baml",
        r#"function f() -> int {
    root.settings.TIMEOUT + 1
}
"#,
    );
    builder.source(
        "settings/settings.baml",
        "global TIME<[CURSOR]OUT = 30;\nglobal BUDGET = TIMEOUT * 3;\n",
    );
    let test = builder.build();
    assert_eq!(
        usages(&test),
        vec![
            "main.baml:2:19 -> TIMEOUT".to_string(),
            "settings.baml:1:8 -> TIMEOUT".to_string(),
            "settings.baml:2:17 -> TIMEOUT".to_string(),
        ],
    );
}

#[test]
fn a_local_inside_a_global_initializer_hovers_and_has_references() {
    let test = CursorTest::new(
        r#"global TOTAL = {
    own part = 1;
    pa<[CURSOR]rt + part
};
"#,
    );
    assert_eq!(hover(&test).to_hover_block(), "own part: int");
    assert_eq!(
        usages(&test),
        vec![
            "test.baml:3:12 -> part".to_string(),
            "test.baml:3:5 -> part".to_string(),
        ],
    );
}

#[test]
fn goto_definition_on_a_local_inside_a_global_initializer() {
    let test = CursorTest::new(
        r#"global TOTAL = {
    own part = 1;
    pa<[CURSOR]rt + 2
};
"#,
    );
    let location = definition_at(&test.db, test.cursor.file, test.cursor.offset)
        .expect("a local of an initializer navigates to its declaration");
    assert_eq!(describe(&test, &location), "test.baml:2:9 -> part");
}

#[test]
fn a_member_inside_a_global_initializer_resolves() {
    let test = CursorTest::new(
        r#"class Settings {
    retries: int
}

global SETTINGS = Settings { retries: 2 };
global RETRIES = SETTINGS.retr<[CURSOR]ies;
"#,
    );
    let TypeInfo::LocalVar { name, ty, .. } = hover(&test) else {
        panic!("a field read hovers as the field");
    };
    assert_eq!((name.as_str(), ty.as_str()), ("retries", "int"));
}

#[test]
fn completion_after_a_global_offers_its_members() {
    let test = CursorTest::new(
        r#"global NAMES: string[] = ["a"];

function f() -> int {
    NAMES.<[CURSOR]
    0
}
"#,
    );
    let items = completions(&test.db, test.cursor.file, test.cursor.offset);
    assert!(
        items.iter().any(|item| item.label == "length"),
        "{:?}",
        items.iter().map(|item| &item.label).collect::<Vec<_>>()
    );
}

#[test]
fn completion_inside_a_global_initializer_offers_members() {
    let test = CursorTest::new(
        r#"global NAMES: string[] = ["a"];
global COUNT = NAMES.<[CURSOR];
"#,
    );
    let items = completions(&test.db, test.cursor.file, test.cursor.offset);
    assert!(
        items.iter().any(|item| item.label == "length"),
        "{:?}",
        items.iter().map(|item| &item.label).collect::<Vec<_>>()
    );
}

fn type_hints(test: &CursorTest) -> Vec<String> {
    crate::annotations::file_annotations(&test.db, test.cursor.file)
        .iter()
        .filter(|hint| hint.kind == crate::annotations::AnnotationKind::Type)
        .map(|hint| {
            let text = test.cursor.file.text(&test.db);
            let line = text[..usize::from(hint.offset)].matches('\n').count() + 1;
            format!("{line}{}", hint.label)
        })
        .collect()
}

#[test]
fn an_unannotated_global_gets_a_type_hint_like_a_local() {
    let test = CursorTest::new(
        r#"function count() -> int {
    3
}

global FROM_CALL = count();
global ANNOTATED: int = count();
global LITERAL<[CURSOR] = 4;
global FROM_BLOCK = {
    own inner = count();
    inner
};
"#,
    );
    assert_eq!(
        type_hints(&test),
        vec![
            "5: int".to_string(),
            "8: int".to_string(),
            "9: int".to_string()
        ],
    );
}

#[test]
fn global_tokens_are_readonly_variables_and_qualifiers_are_namespaces() {
    use crate::tokens::{ModifierSet, SemanticTokenType, semantic_tokens};

    let main = r#"global LIMIT = 3;

function f() -> int {
    own local = 1;
    LIMIT + root.settings.TIMEOUT + local
}
"#;
    let mut builder = CursorTest::builder();
    builder.source("main.baml", &format!("{main}<[CURSOR]"));
    builder.source("settings/settings.baml", "global TIMEOUT = 30;\n");
    let test = builder.build();
    let tokens = semantic_tokens(&test.db, test.cursor.file);
    let class_at = |needle: &str, nth: usize| {
        let offset = main
            .match_indices(needle)
            .nth(nth)
            .map(|(at, _)| text_size::TextSize::try_from(at).unwrap())
            .unwrap_or_else(|| panic!("`{needle}` #{nth} is in the fixture"));
        tokens
            .iter()
            .find(|token| token.range.start() == offset)
            .map(|token| (token.token_type, token.modifiers))
            .unwrap_or_else(|| panic!("`{needle}` #{nth} is tokenized"))
    };
    assert_eq!(
        class_at("LIMIT", 0),
        (
            SemanticTokenType::Variable,
            ModifierSet::DECLARATION | ModifierSet::READONLY
        )
    );
    assert_eq!(
        class_at("LIMIT", 1),
        (SemanticTokenType::Variable, ModifierSet::READONLY)
    );
    assert_eq!(
        class_at("settings", 0),
        (SemanticTokenType::Namespace, ModifierSet::empty())
    );
    assert_eq!(
        class_at("TIMEOUT", 0),
        (SemanticTokenType::Variable, ModifierSet::READONLY)
    );
    assert_eq!(
        class_at("local", 1),
        (SemanticTokenType::Variable, ModifierSet::empty())
    );
}
