//! The IDE inside an `@` tag's arguments, which are typed apart from any
//! function body: a constructor key or enum variant there names the same
//! declaration it names in code.

use crate::{definition::definition_at, test_support::CursorTest, usages::usages_at};

const SOURCE: &str = "\
enum Mode { Fast, Slow }
class Config { limit: int }
class Tag {
    config: Config,
    mode: Mode,
    implements reflect.Tag {}
    implements reflect.FunctionTag {
        function build_tag(config: Config, mode: Mode) -> Self throws never { Tag { config: config, mode: mode } }
    }
    implements reflect.ClassTag {
        function build_tag(config: Config, mode: Mode) -> Self throws never { Tag { config: config, mode: mode } }
    }
    implements reflect.FieldTag {
        function build_tag(config: Config, mode: Mode) -> Self throws never { Tag { config: config, mode: mode } }
    }
    implements reflect.EnumTag {
        function build_tag(config: Config, mode: Mode) -> Self throws never { Tag { config: config, mode: mode } }
    }
    implements reflect.VariantTag {
        function build_tag(config: Config, mode: Mode) -> Self throws never { Tag { config: config, mode: mode } }
    }
}
@Tag(config = Config { limit: 1 }, mode = Mode.Slow)
function free(limit: int) -> int { limit }
@Tag(config = Config { limit: 2 }, mode = Mode.Slow)
class Holder {
    @Tag(config = Config { limit: 3 }, mode = Mode.Slow)
    value: int,
    @Tag(config = Config { limit: 4 }, mode = Mode.Slow)
    function method(self) -> int { 0 }
}
@Tag(config = Config { limit: 5 }, mode = Mode.Slow)
enum Choice {
    @Tag(config = Config { limit: 6 }, mode = Mode.Slow)
    One,
}
";

fn at(needle: &str, inside: &str) -> CursorTest {
    let start = SOURCE.find(needle).expect("the needle is in the fixture");
    let cursor = start + needle.find(inside).expect("inside the needle") + 1;
    let (before, after) = SOURCE.split_at(cursor);
    CursorTest::new(&format!("{before}<[CURSOR]{after}"))
}

#[test]
fn goto_definition_on_a_constructor_key() {
    for value in 1..=6 {
        let needle = format!("limit: {value}");
        let test = at(&needle, "limit");
        let found = definition_at(&test.db, test.cursor.file, test.cursor.offset)
            .map(|location| test.format_file_range_with_text(location.file, location.range));
        assert_eq!(
            found.as_deref(),
            Some("test.baml:2:16 -> limit"),
            "{needle}"
        );
    }
}

#[test]
fn goto_definition_on_an_enum_variant() {
    for value in 1..=6 {
        let needle = format!("limit: {value} }}, mode = Mode.Slow");
        let test = at(&needle, "Slow");
        let found = definition_at(&test.db, test.cursor.file, test.cursor.offset)
            .map(|location| test.format_file_range_with_text(location.file, location.range));
        assert_eq!(found.as_deref(), Some("test.baml:1:19 -> Slow"), "{needle}");
    }
}

/// Rename reads the same list, so a missed argument would be left behind.
#[test]
fn references_include_tag_arguments() {
    for (needle, inside) in [("limit: int }", "limit"), ("Slow }", "Slow")] {
        let test = at(needle, inside);
        let mut lines: Vec<String> = usages_at(&test.db, test.cursor.file, test.cursor.offset)
            .iter()
            .map(|location| test.format_file_range_with_text(location.file, location.range))
            .collect();
        lines.sort();
        lines.dedup();
        // One per tag; the declaration is not a reference.
        assert_eq!(lines.len(), 6, "{lines:#?}");
    }
}
