use std::{
    collections::{BTreeMap, HashMap},
    fmt::Write as _,
    path::{Path, PathBuf},
};

use baml_base::SourceFile;
use baml_compiler2_hir::item_data::{file_functions, function_source_map};
use baml_compiler2_mir::{
    BcuResolver, InlineCallee, OptLevel, func_id_for_function, lower_package,
    pretty::display_function,
};
use baml_db::ProjectDatabase;
use bex_vm::debug::{BytecodeFormat, display_program};
use bex_vm_types::Function;

use crate::engine::TestDbExt;

const SNAPSHOT_BASE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/snapshots/baml_src");

#[path = "corpus_snapshot_policy.rs"]
mod snapshot_policy;

fn baml_src_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("baml_src")
}

fn read_corpus_files() -> Vec<(String, String)> {
    let root = baml_src_dir();
    let mut files = Vec::new();
    collect_baml_files(&root, &root, &mut files);
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files
}

fn collect_baml_files(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(dir).expect("read_dir baml_src") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with('.'))
            {
                continue;
            }
            collect_baml_files(root, &path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("baml") {
            let rel = path
                .strip_prefix(root)
                .expect("strip baml_src prefix")
                .to_string_lossy()
                .replace('\\', "/");
            let content = std::fs::read_to_string(&path)
                .expect("read .baml file")
                .replace("\r\n", "\n");
            out.push((rel, content));
        }
    }
}

fn source_dir(source_file: &str) -> String {
    Path::new(source_file)
        .parent()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default()
}

fn snap(dir: &str, name: &str, content: &str) {
    let path = if dir.is_empty() {
        SNAPSHOT_BASE.to_string()
    } else {
        format!("{SNAPSHOT_BASE}/{dir}")
    };
    insta::with_settings!({
        snapshot_path => path,
        omit_expression => true,
        prepend_module_to_snapshot => false,
    }, {
        insta::assert_snapshot!(name, content);
    });
}

fn validate_snapshot_policy(files: &[(String, String)]) {
    for (phase, examples) in [
        ("hir", snapshot_policy::HIR),
        ("mir", snapshot_policy::MIR),
        ("bytecode", snapshot_policy::BYTECODE),
        ("formatter", snapshot_policy::FORMATTER),
    ] {
        let mut destinations = std::collections::BTreeSet::new();
        for example in examples {
            assert!(
                !example.reason.trim().is_empty(),
                "{phase}: missing coverage rationale"
            );
            assert!(
                files.iter().any(|(path, _)| path == example.path),
                "{phase}: selected source is missing: {}",
                example.path
            );
            let key = if phase == "formatter" {
                example.path.to_owned()
            } else {
                source_dir(example.path)
            };
            assert!(
                destinations.insert(key),
                "{phase}: duplicate snapshot destination for {}",
                example.path
            );
            if phase == "mir" || phase == "bytecode" {
                assert!(
                    !example.functions.is_empty(),
                    "{phase}: select specific functions"
                );
                let unique: std::collections::BTreeSet<_> = example.functions.iter().collect();
                assert_eq!(
                    unique.len(),
                    example.functions.len(),
                    "{phase}: duplicate function selector"
                );
            }
        }
    }
}

fn render_selected_mir(db: &ProjectDatabase, file: SourceFile, names: &[&str], out: &mut String) {
    let root = file.source_root(db);
    let module = lower_package(db, root, OptLevel::Two)
        .as_ref()
        .unwrap_or_else(|error| panic!("MIR lowering failed: {error}"));
    let resolver = BcuResolver::new(db, root, module).expect("resolver binds");
    let mut functions = file_functions(db, file).to_vec();
    functions.sort_by_key(|loc| function_source_map(db, *loc).span.start());
    let mut found = std::collections::BTreeSet::new();
    for func_loc in functions {
        let name_span = function_source_map(db, func_loc).name_span;
        let name = &file.text(db)[name_span];
        if names.contains(&name) {
            found.insert(name.to_owned());
            let func_id = func_id_for_function(db, root, func_loc)
                .unwrap_or_else(|| panic!("MIR snapshot function {name} has no FuncId"));
            let mir = &module
                .funcs
                .get_local(func_id)
                .expect("local function exists")
                .body;
            writeln!(
                out,
                "{}",
                display_function(&resolver, &InlineCallee::Func(func_id), mir)
            )
            .unwrap();
        }
    }
    for name in names {
        assert!(
            found.contains(*name),
            "MIR snapshot function {name} missing from {}",
            file.path(db)
        );
    }
}

#[test]
fn snapshot_policy_is_valid() {
    validate_snapshot_policy(&read_corpus_files());
}

#[test]
fn snapshot_inventory_matches_policy() {
    fn collect(dir: &Path, files: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).expect("read snapshot directory") {
            let path = entry.expect("snapshot entry").path();
            if path.is_dir() {
                collect(&path, files);
            } else if path.extension().is_some_and(|ext| ext == "snap") {
                files.push(path);
            }
        }
    }
    let root = Path::new(SNAPSHOT_BASE);
    let mut expected = std::collections::BTreeSet::new();
    for (phase, examples) in [
        ("hir", snapshot_policy::HIR),
        ("mir", snapshot_policy::MIR),
        ("bytecode", snapshot_policy::BYTECODE),
        ("fmt", snapshot_policy::FORMATTER),
    ] {
        for example in examples {
            let name = if phase == "fmt" {
                format!(
                    "{}.fmt.snap",
                    Path::new(example.path)
                        .file_stem()
                        .unwrap()
                        .to_str()
                        .unwrap()
                )
            } else {
                format!("{phase}.snap")
            };
            expected.insert(root.join(source_dir(example.path)).join(name));
        }
    }
    let mut files = Vec::new();
    collect(root, &mut files);
    let actual: std::collections::BTreeSet<_> = files
        .into_iter()
        .filter(|path| {
            !path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .ends_with("diagnostics.snap")
        })
        .collect();
    assert_eq!(
        actual, expected,
        "missing or orphaned corpus goldens; update the policy and snapshots together"
    );
}

#[test]
fn corpus_snapshots() {
    use baml_compiler_diagnostics::{Diagnostic, DiagnosticPhase, RenderConfig, render_diagnostic};

    let files = read_corpus_files();
    assert!(!files.is_empty(), "no .baml files found in baml_src/");
    validate_snapshot_policy(&files);

    let mut db = ProjectDatabase::new();
    let package = db.workspace(Path::new("."));
    let mut source_files: Vec<(String, SourceFile)> = Vec::with_capacity(files.len());
    for (rel, content) in &files {
        let sf = db.file(rel, content);
        source_files.push((rel.clone(), sf));
    }

    let diagnostics = baml_db::collect_compiler2_diagnostics(&db);

    let all_files = baml_compiler2_hir::compiler2_all_files(&db);
    let (sources, file_paths) = crate::utils::sources_to_render(&db, &all_files);

    crate::utils::assert_diagnostic_spans_exclude_trivia("baml_src", &diagnostics, &sources);

    let config = RenderConfig::test();
    let phase_name = |phase: DiagnosticPhase| match phase {
        DiagnosticPhase::Parse => "parse",
        DiagnosticPhase::Hir => "hir",
        DiagnosticPhase::Validation => "validation",
        DiagnosticPhase::Type => "type",
    };

    let errors: Vec<_> = diagnostics
        .iter()
        .filter(|d| d.severity == baml_compiler_diagnostics::Severity::Error)
        .collect();
    if !errors.is_empty() {
        let mut rendered = String::new();
        for diag in &errors {
            let line = render_diagnostic(diag, &sources, &file_paths, &config);
            writeln!(rendered, "  [{}] {}", phase_name(diag.phase), line).unwrap();
        }
        panic!(
            "the baml_src corpus must compile with zero error diagnostics, got {}:\n{rendered}",
            errors.len(),
        );
    }

    let corpus_paths: HashMap<baml_db::FileId, String> = source_files
        .iter()
        .map(|(rel, sf)| (sf.file_id(&db), rel.clone()))
        .collect();
    let destination = |diag: &Diagnostic| -> (String, String) {
        match diag.file_id() {
            Some(file_id) => match corpus_paths.get(&file_id) {
                Some(rel) => (source_dir(rel), "diagnostics".to_string()),
                None => ("stdlib".to_string(), "diagnostics".to_string()),
            },
            None => (String::new(), "_unlocated.diagnostics".to_string()),
        }
    };

    let mut by_dir: BTreeMap<(String, String), Vec<&Diagnostic>> = BTreeMap::new();
    for diag in &diagnostics {
        by_dir.entry(destination(diag)).or_default().push(diag);
    }

    for ((dir, name), mut diags) in by_dir {
        diags.sort_by_key(|diag| {
            let path = diag
                .file_id()
                .and_then(|file_id| corpus_paths.get(&file_id).cloned())
                .unwrap_or_default();
            (path, diag.primary_span().map(|span| span.range.start()))
        });

        let mut output = String::new();
        writeln!(output, "=== COMPILER2 DIAGNOSTICS ===").unwrap();
        for diag in diags {
            let rendered = render_diagnostic(diag, &sources, &file_paths, &config);
            writeln!(output, "  [{}] {}", phase_name(diag.phase), rendered).unwrap();
        }
        snap(&dir, &name, &output);
    }

    let selected_file = |path: &str| {
        source_files
            .iter()
            .find(|(rel, _)| rel == path)
            .unwrap_or_else(|| panic!("selected source missing: {path}"))
            .1
    };
    for example in snapshot_policy::HIR {
        let out = format!(
            "=== HIR ===\n{}",
            crate::compiler2_tir::support::render_hir(&db, selected_file(example.path))
        );
        snap(&source_dir(example.path), "hir", &out);
    }
    for example in snapshot_policy::MIR {
        let mut out = String::from("=== MIR2 ===\n");
        render_selected_mir(
            &db,
            selected_file(example.path),
            example.functions,
            &mut out,
        );
        snap(&source_dir(example.path), "mir", &out);
    }

    let program = baml_db::CheckedWorld::collect(&db, package)
        .expect("the world checks")
        .compile(baml_compiler2_emit::OptLevel::Two)
        .expect("bytecode emit should succeed for an error-free corpus");

    let heap = crate::engine::bound_pool(&program);

    let by_name: BTreeMap<_, _> =
        crate::engine::named_and_interface_body_functions(&program).collect();
    for example in snapshot_policy::BYTECODE {
        let mut functions: Vec<(String, &Function)> = Vec::new();
        for name in example.functions {
            let idx = *by_name
                .get(*name)
                .unwrap_or_else(|| panic!("bytecode snapshot function missing: {name}"));
            let func = crate::engine::bound_function(&heap, idx)
                .unwrap_or_else(|| panic!("bytecode snapshot entry is not a function: {name}"));
            assert_eq!(
                func.source_file.replace('\\', "/"),
                example.path,
                "wrong source for {name}"
            );
            functions.push((name.strip_prefix("user.").unwrap_or(name).to_string(), func));
        }
        functions.sort_by(|(a, _), (b, _)| a.cmp(b));
        snap(
            &source_dir(example.path),
            "bytecode",
            &display_program(&functions, BytecodeFormat::Textual),
        );
    }
}

#[test]
fn corpus_formatter() {
    let files = read_corpus_files();
    validate_snapshot_policy(&files);
    let options = baml_fmt::FormatOptions::default();

    let mut violations: Vec<String> = Vec::new();

    for (rel, content) in &files {
        let first = match baml_fmt::format(content, &options) {
            Ok(formatted) => formatted,
            Err(e) => {
                let rendered = match e {
                    baml_fmt::FormatterError::ParseErrors(e) => {
                        format!("=== PARSER ERROR ===\n{e:?}")
                    }
                    baml_fmt::FormatterError::Incomplete(e) => {
                        format!("=== PARSER BUG ===\n{e:?}")
                    }
                    baml_fmt::FormatterError::Violation(e) => {
                        format!("=== FORMATTER BUG ===\n{e}")
                    }
                };
                violations.push(format!("formatter rejected corpus file {rel}:\n{rendered}"));
                continue;
            }
        };

        if snapshot_policy::FORMATTER
            .iter()
            .any(|example| example.path == rel)
        {
            let stem = Path::new(rel)
                .file_stem()
                .expect("corpus file has a stem")
                .to_string_lossy();
            snap(&source_dir(rel), &format!("{stem}.fmt"), &first);
        }

        match baml_fmt::format(&first, &options) {
            Ok(second) if first != second => violations.push(format!(
                "formatter is not idempotent for {rel}: second pass differs"
            )),
            Ok(_) => {}
            Err(e) => violations.push(format!(
                "formatter succeeded on corpus file {rel} but failed on its own output:\n{e}"
            )),
        }
    }

    assert!(
        violations.is_empty(),
        "{} formatter violation(s) across the corpus:\n\n{}",
        violations.len(),
        violations.join("\n\n"),
    );
}
