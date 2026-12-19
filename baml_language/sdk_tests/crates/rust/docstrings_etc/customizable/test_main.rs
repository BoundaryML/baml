fn docs_source() -> String {
    std::fs::read_to_string("src/docs/mod.rs").expect("read the generated docs module")
}

fn item_doc(src: &str, needle: &str) -> String {
    let lines: Vec<&str> = src.lines().collect();
    let idx = lines
        .iter()
        .position(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("no line containing {needle:?} in the docs module"));
    let mut doc: Vec<&str> = lines[..idx]
        .iter()
        .rev()
        .map(|line| line.trim_start())
        .skip_while(|line| line.starts_with("#["))
        .take_while(|line| line.starts_with("///"))
        .map(|line| {
            let body = &line[3..];
            body.strip_prefix(' ').unwrap_or(body)
        })
        .collect();
    doc.reverse();
    doc.join("\n")
}

#[test]
fn test_main_imports_symbols_reachable() {
    use docstrings_sdk as _;
    use docstrings_sdk::docs as _;
    use docstrings_sdk::docs::{Doc as _, Note as _, Priority as _, Sentiment as _};
}

#[test]
fn test_main_class_doc_summary_and_attributes_section() {
    let src = docs_source();

    assert_eq!(
        item_doc(&src, "pub struct Doc"),
        "A document with a title and an optional body."
    );
    assert_eq!(
        item_doc(&src, "pub title:"),
        "Title shown in lists and search results."
    );
    assert_eq!(item_doc(&src, "pub body:"), "Free-form body text.");
}

#[test]
fn test_main_undocumented_field_listed_as_bare_name_under_attributes() {
    let src = docs_source();

    let summary = item_doc(&src, "pub struct Note");
    assert!(
        summary.starts_with("A multi-line summary.\nContinuation line"),
        "got:\n{summary:?}"
    );
    assert!(
        item_doc(&src, "pub id:").starts_with("Stable identifier"),
        "got:\n{src}"
    );
    assert!(src.contains("pub text:"), "got:\n{src}");
    assert_eq!(item_doc(&src, "pub text:"), "");
}

#[test]
fn test_main_enum_doc_summary_and_members_section() {
    let src = docs_source();

    assert_eq!(
        item_doc(&src, "pub enum Sentiment"),
        "Sentiment labels surfaced by the model."
    );
    assert_eq!(item_doc(&src, "HAPPY"), "Smiling face.");
    assert_eq!(item_doc(&src, "SAD"), "Frowning face.");
    assert_eq!(item_doc(&src, "NEUTRAL"), "");
}

#[test]
fn test_main_enum_summary_only_omits_members_section() {
    use docstrings_sdk::docs::Priority;

    let src = docs_source();
    let doc = item_doc(&src, "pub enum Priority");
    assert_eq!(
        doc,
        "Pin the \"summary only, no member rollup\" case: this enum has a\n\
         class-level `///` but every variant is bare."
    );
    assert!(
        !doc.contains("Members:"),
        "Members: section leaked in:\n{doc}"
    );
    assert_eq!(item_doc(&src, "HIGH"), "");
    assert_eq!(item_doc(&src, "MEDIUM"), "");
    assert_eq!(item_doc(&src, "LOW"), "");
    match Priority::HIGH {
        Priority::HIGH | Priority::MEDIUM | Priority::LOW => {}
    }
}

#[test]
fn test_main_no_inline_field_or_variant_doc_artifacts() {
    let src = docs_source();
    for line in src.lines() {
        let trimmed = line.trim_start();
        if let Some(comment) = trimmed.strip_prefix("//")
            && !comment.starts_with('/')
        {
            assert!(
                !comment.contains("Title shown in lists"),
                "field doc leaked into a plain comment: {line}"
            );
            assert!(
                !comment.contains("Smiling face"),
                "variant doc leaked into a plain comment: {line}"
            );
        }
    }
    assert_eq!(src.matches("Title shown in lists").count(), 1, "{src}");
    assert_eq!(src.matches("Smiling face").count(), 1, "{src}");
}
