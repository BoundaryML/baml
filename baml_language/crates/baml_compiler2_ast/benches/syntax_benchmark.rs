use std::{path::Path, sync::OnceLock};

use divan::{Bencher, black_box, counter::BytesCount};

#[expect(
    clippy::print_stderr,
    reason = "a bench binary's only channel for a skip notice"
)]
fn main() {
    if cfg!(debug_assertions) {
        eprintln!("Skipping syntax_benchmark in debug/test profile.");
        return;
    }

    divan::main();
}

fn inputs() -> Vec<&'static str> {
    sources().iter().map(|(name, _)| *name).collect()
}

fn sources() -> &'static [(&'static str, String)] {
    static SOURCES: OnceLock<Vec<(&'static str, String)>> = OnceLock::new();
    SOURCES.get_or_init(|| {
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let stress = read(&crates.join("baml_tests/projects/parser_stress/large_file.baml"));
        vec![
            ("stress_x1", stress.clone()),
            ("stress_x8", stress.repeat(8)),
            ("stress_x64", stress.repeat(64)),
        ]
    })
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()))
}

fn source(name: &str) -> &'static str {
    sources()
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, text)| text.as_str())
        .unwrap_or_else(|| unreachable!("`inputs` names only loaded sources"))
}

#[divan::bench(args = inputs())]
fn lex_only_typed(bencher: Bencher, name: &str) {
    let src = source(name);
    bencher
        .counter(BytesCount::of_str(src))
        .bench(|| black_box(baml_syntax::lexer::lex(black_box(src))));
}

#[divan::bench(args = inputs())]
fn lex_parse_typed(bencher: Bencher, name: &str) {
    let src = source(name);
    bencher
        .counter(BytesCount::of_str(src))
        .bench(|| black_box(baml_parser::parse(black_box(src))));
}

#[divan::bench(args = inputs())]
fn tree_index_typed(bencher: Bencher, name: &str) {
    let src = source(name);
    let tree = baml_parser::parse(src).tree;
    bencher
        .counter(BytesCount::of_str(src))
        .bench(|| black_box(baml_syntax::index::TreeIndex::build(black_box(&tree))));
}

#[divan::bench(args = inputs())]
fn lower_only_typed(bencher: Bencher, name: &str) {
    let src = source(name);
    let tree = baml_parser::parse(src).tree;
    bencher.counter(BytesCount::of_str(src)).bench(|| {
        black_box(baml_compiler2_ast::lower_tree::lower_file(
            black_box(&tree),
            None,
            None,
        ))
    });
}

#[divan::bench(args = inputs())]
fn lex_parse_lower_typed(bencher: Bencher, name: &str) {
    let src = source(name);
    bencher.counter(BytesCount::of_str(src)).bench(|| {
        let tree = baml_parser::parse(black_box(src)).tree;
        black_box(baml_compiler2_ast::lower_tree::lower_file(
            &tree, None, None,
        ))
    });
}
