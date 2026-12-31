use std::path::{Path, PathBuf};

use baml_fmt::{FormatOptions, format, oracle};

fn options(text: &str) -> (FormatOptions, &str) {
    let mut options = FormatOptions::default();
    let Some(rest) = text.strip_prefix("// fmt:") else {
        return (options, text);
    };
    let (header, source) = rest.split_once('\n').unwrap_or((rest, ""));
    for pair in header.split_whitespace() {
        let (key, value) = pair
            .split_once('=')
            .unwrap_or_else(|| panic!("`// fmt:` header entry without `=`: {pair}"));
        let value: usize = value
            .parse()
            .unwrap_or_else(|e| panic!("`// fmt:` header value for {key} is not a number: {e}"));
        match key {
            "line_width" => options.line_width = value,
            "indent_width" => options.indent_width = value,
            other => panic!("unknown `// fmt:` header key: {other}"),
        }
    }
    (options, source)
}

#[test]
fn cases() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases");
    let mut violations: Vec<String> = Vec::new();
    let mut count = 0usize;

    let mut snapshots: Vec<PathBuf> = Vec::new();
    let hidden = |entry: &walkdir::DirEntry| {
        entry.depth() > 0
            && entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with('.'))
    };
    for entry in walkdir::WalkDir::new(&root)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|entry| !hidden(entry))
    {
        let entry = entry.unwrap_or_else(|e| panic!("walking {}: {e}", root.display()));
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("snap") {
            snapshots.push(path.to_path_buf());
        }
        if path.extension().and_then(|e| e.to_str()) != Some("baml") {
            continue;
        }
        let rel = path
            .strip_prefix(&root)
            .unwrap_or_else(|_| unreachable!("walkdir yields paths under its root"))
            .display()
            .to_string();
        let text = std::fs::read_to_string(path)
            .unwrap_or_else(|e| panic!("reading {}: {e}", path.display()));
        let (options, source) = options(&text);

        let formatted = match format(source, &options) {
            Ok(formatted) => formatted,
            Err(error) => {
                violations.push(format!("{rel}: formatter failed: {error}"));
                continue;
            }
        };
        match format(&formatted, &options) {
            Ok(second) if second == formatted => {}
            Ok(_) => violations.push(format!("{rel}: formatting is not idempotent")),
            Err(error) => violations.push(format!("{rel}: second pass failed: {error}")),
        }
        // The formatter reads the file with every line break as `\n`, as the
        // database stores it; the oracle must compare the same text.
        let normalized = source.replace("\r\n", "\n").replace('\r', "\n");
        if let Err(violation) = oracle::check(&baml_parser::parse(&normalized).tree, &formatted) {
            violations.push(format!("{rel}: {violation}"));
        }

        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_else(|| unreachable!("a `.baml` path has a UTF-8 stem"));
        let dir = path
            .parent()
            .unwrap_or_else(|| unreachable!("a case file lives in a directory"));
        insta::with_settings!({
            snapshot_path => dir,
            prepend_module_to_snapshot => false,
            omit_expression => true,
        }, {
            insta::assert_snapshot!(format!("{stem}.fmt"), formatted);
        });
        count += 1;
    }

    assert!(
        violations.is_empty(),
        "{} formatter case violation(s):\n{}",
        violations.len(),
        violations.join("\n")
    );
    assert!(count > 0, "no cases found under {}", root.display());
    let orphans: Vec<String> = snapshots
        .iter()
        .filter(|snapshot| {
            let name = snapshot
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            let stem = name.strip_suffix(".fmt.snap");
            stem.is_none_or(|stem| !snapshot.with_file_name(format!("{stem}.baml")).exists())
        })
        .map(|snapshot| snapshot.display().to_string())
        .collect();
    assert!(
        orphans.is_empty(),
        "snapshot(s) without a case:\n{}",
        orphans.join("\n")
    );
}
