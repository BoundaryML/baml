//! Verifies that ALL 17 embedded BAML standard library packages pass full
//! type checking and ownership/borrow checking with zero errors.

use std::fmt::Write as _;

use baml_base::SourceRootKind;
use baml_compiler_diagnostics::Severity;
use baml_db::ProjectDatabase;

#[test]
fn check_stdlib_ownership() {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();

    let roots: Vec<_> = db
        .source_roots()
        .into_iter()
        .filter(|r| r.kind(&db) == SourceRootKind::Stdlib)
        .collect();
    assert_eq!(
        roots.len(),
        17,
        "expected all 17 embedded stdlib packages to be loaded"
    );

    let mut total_errors = 0usize;
    let mut printed = 0usize;
    let max_print = 200usize;
    let mut report = String::new();
    let mut per_file: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();

    for root in roots {
        let mut files = root.files(&db).clone();
        files.sort_by_key(|f| f.path(&db).to_string());

        for file in files {
            let path_str = file.path(&db).to_string();
            let text = file.text(&db);
            let diags = baml_db::check_file(&db, file);
            for d in diags {
                if d.severity == Severity::Error {
                    total_errors += 1;
                    *per_file.entry(path_str.clone()).or_default() += 1;
                    if printed < max_print {
                        let line_col = d
                            .annotations
                            .first()
                            .map(|a| {
                                let offset = usize::from(a.span.range.start()).min(text.len());
                                let before = &text[..offset];
                                let line = before.bytes().filter(|&b| b == b'\n').count() + 1;
                                let col = before.rsplit('\n').next().map_or(1, |s| s.len() + 1);
                                format!("{line}:{col}")
                            })
                            .unwrap_or_else(|| "?:?".to_string());
                        let _ = writeln!(
                            report,
                            "{path_str}:{line_col} [{}] {}",
                            d.id.code(),
                            d.message
                        );
                        printed += 1;
                    }
                }
            }
        }
    }

    if total_errors > 0 {
        let _ = writeln!(
            report,
            "\n=== Error counts by file ({total_errors} total) ==="
        );
        for (f, n) in &per_file {
            let _ = writeln!(report, "  {n:4}  {f}");
        }
    }
    assert_eq!(
        total_errors, 0,
        "found {total_errors} ownership/type errors across the 17 embedded stdlib packages:\n{report}"
    );
}
