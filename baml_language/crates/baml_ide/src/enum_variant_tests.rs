//! The IDE over a path that starts with an enum variant
//! (`root.signs.Turn.Left.degrees()`): each segment is what it names, as it is
//! in a path that ends at the variant.

use text_size::TextSize;

use crate::{
    definition::definition_at,
    test_support::CursorTest,
    tokens::{SemanticTokenType, semantic_tokens},
    usages::usages_at,
};

const SIGNS: &str = "\
interface Steers { function degrees(self) -> int throws never; }
enum Turn { Left, Right }
implement Steers for Turn { function degrees(self) -> int throws never { 90 } }
function exact() -> Turn { Turn.Left }
function inside() -> int { Turn.Left.degrees() }
";

/// A project with [`SIGNS`] in the namespace `signs`, and `main` beside it.
fn project(main: &str, signs: &str) -> CursorTest {
    let mut builder = CursorTest::builder();
    builder.source("main.baml", main);
    builder.source("signs/signs.baml", signs);
    builder.build()
}

#[test]
fn goto_definition_on_each_segment() {
    for (path, expected) in [
        (
            "root.signs.Tu<[CURSOR]rn.Left.degrees()",
            Some("signs.baml:2:6 -> Turn"),
        ),
        (
            "root.signs.Turn.Le<[CURSOR]ft.degrees()",
            Some("signs.baml:2:13 -> Left"),
        ),
        (
            "root.signs.Turn.Left.deg<[CURSOR]rees()",
            Some("signs.baml:3:38 -> degrees"),
        ),
        ("root.si<[CURSOR]gns.Turn.Left.degrees()", None),
    ] {
        let test = project(&format!("function f() -> int {{ {path} }}\n"), SIGNS);
        let found = definition_at(&test.db, test.cursor.file, test.cursor.offset)
            .map(|location| test.format_file_range_with_text(location.file, location.range));
        assert_eq!(found.as_deref(), expected, "{path}");
    }
}

#[test]
fn references_to_a_variant_include_the_paths_that_start_with_it() {
    let signs = SIGNS.replacen("Left,", "Le<[CURSOR]ft,", 1);
    let test = project(
        "function f() -> int { root.signs.Turn.Left.degrees() }\n",
        &signs,
    );
    let mut found: Vec<String> = usages_at(&test.db, test.cursor.file, test.cursor.offset)
        .iter()
        .map(|location| test.format_file_range_with_text(location.file, location.range))
        .collect();
    found.sort();
    assert_eq!(
        found,
        [
            "main.baml:1:39 -> Left",
            "signs.baml:4:33 -> Left",
            "signs.baml:5:33 -> Left",
        ],
    );
}

#[test]
fn each_segment_has_its_own_token() {
    let main = "function f() -> int { root.signs.Turn.Left.degrees() }\n";
    let test = project(&format!("{main}<[CURSOR]"), SIGNS);
    let tokens = semantic_tokens(&test.db, test.cursor.file);
    let token_type = |segment: &str| {
        let start = main
            .find(segment)
            .and_then(|at| TextSize::try_from(at).ok())
            .unwrap_or_else(|| panic!("`{segment}` is in the fixture"));
        tokens
            .iter()
            .find(|token| token.range.start() == start)
            .map(|token| token.token_type)
    };
    assert_eq!(token_type("signs"), Some(SemanticTokenType::Namespace));
    assert_eq!(token_type("Turn"), Some(SemanticTokenType::Enum));
    assert_eq!(token_type("Left"), Some(SemanticTokenType::EnumMember));
    assert_eq!(token_type("degrees"), Some(SemanticTokenType::Method));
}
