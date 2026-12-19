use baml_sdk::raises_test::{
    DocLoader, InferredThrow_sync, LoadDoc_sync, PureLen_sync, Reparse_sync,
};

fn _raises_test_source() -> String {
    for path in ["src/raises_test/mod.rs", "src/raises_test.rs", "src/lib.rs"] {
        if let Ok(src) = std::fs::read_to_string(path)
            && src.contains("fn LoadDoc(")
        {
            return src;
        }
    }
    panic!("generated raises_test source not found");
}

fn _getdoc(src: &str, marker: &str) -> Option<String> {
    let lines: Vec<&str> = src.lines().collect();
    let at = lines.iter().position(|line| line.contains(marker))?;
    let mut doc: Vec<&str> = Vec::new();
    for line in lines[..at].iter().rev() {
        let trimmed = line.trim_start();
        if let Some(text) = trimmed.strip_prefix("///") {
            doc.push(text.strip_prefix(' ').unwrap_or(text));
        } else if trimmed.starts_with("#[") {
            continue;
        } else {
            break;
        }
    }
    if doc.is_empty() {
        return None;
    }
    doc.reverse();
    Some(doc.join("\n"))
}

#[test]
fn test_raises_imports() {
    let _: Option<DocLoader> = None;
    let _ = (InferredThrow_sync, LoadDoc_sync, PureLen_sync, Reparse_sync);
}

#[test]
fn test_raises_union_throws_lists_all_names() {
    let src = _raises_test_source();
    let doc = _getdoc(&src, "fn LoadDoc_sync(").expect("no doc comment on LoadDoc_sync");
    assert!(
        doc.trim_end()
            .ends_with("# Errors\n\nThrows `ParseError`, `TimeoutError`."),
        "{doc:?}"
    );
}

#[test]
fn test_raises_async_sibling_also_has_raises() {
    let src = _raises_test_source();
    let doc = _getdoc(&src, "fn LoadDoc(").expect("no doc comment on LoadDoc");
    assert!(
        doc.trim_end()
            .ends_with("# Errors\n\nThrows `ParseError`, `TimeoutError`."),
        "{doc:?}"
    );
}

#[test]
fn test_raises_single_throws() {
    let src = _raises_test_source();
    let doc = _getdoc(&src, "fn Reparse_sync(").expect("no doc comment on Reparse_sync");
    assert!(
        doc.trim_end().ends_with("# Errors\n\nThrows `ParseError`."),
        "{doc:?}"
    );
}

#[test]
fn test_raises_summary_precedes_raises_block() {
    let src = _raises_test_source();
    let doc = _getdoc(&src, "fn LoadDoc_sync(").expect("no doc comment on LoadDoc_sync");
    assert!(doc.starts_with("Load a document from a path."), "{doc:?}");
    assert!(doc.contains("\n\n# Errors\n"), "{doc:?}");
}

#[test]
fn test_raises_inferred_contract_without_clause_still_raises() {
    let src = _raises_test_source();
    let doc =
        _getdoc(&src, "fn InferredThrow_sync(").expect("no doc comment on InferredThrow_sync");
    assert!(
        doc.trim_end().ends_with("# Errors\n\nThrows `ParseError`."),
        "{doc:?}"
    );
}

#[test]
fn test_raises_non_throwing_function_has_no_raises_block() {
    let src = _raises_test_source();
    let doc = _getdoc(&src, "fn PureLen_sync(").unwrap_or_default();
    assert!(!doc.contains("# Errors"), "{doc:?}");
}

#[test]
fn test_raises_method_raises_block_in_pyi() {
    let src = _raises_test_source();

    let load_block = _def_block(&src, "fn load(");
    assert!(
        load_block.contains("# Errors") && load_block.contains("`ParseError`"),
        "{load_block}"
    );

    let create_block = _def_block(&src, "fn create(");
    assert!(
        create_block.contains("# Errors") && create_block.contains("`TimeoutError`"),
        "{create_block}"
    );
}

fn _def_block(src: &str, marker: &str) -> String {
    assert!(src.contains(marker), "marker {marker:?} not found");
    let doc = _getdoc(src, marker).unwrap_or_default();
    format!("{doc}\n{marker}")
}
