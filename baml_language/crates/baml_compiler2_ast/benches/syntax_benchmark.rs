//! Syntax-layer benchmarks: lex → parse → lower, each stage in isolation.
//!
//! Run with: `cargo bench -p baml_compiler2_ast --bench syntax_benchmark`
//!
//! Every per-file compile step is O(file); this bench pins how that cost is
//! split between the lexer, the parser and tree→AST lowering so that a syntax
//! change can be held to "never slower at any size".
//! Inputs scale from a realistic file to a stress size no real project reaches:
//!
//! * `stress_x1` — `baml_tests/projects/parser_stress/large_file.baml` as is
//!   (≈7k lines), the largest hand-written v1 file in the repo.
//! * `stress_x8` / `stress_x64` — the same file repeated (≈1 MB / ≈8.5 MB).
//!   Duplicated declarations are irrelevant here: lex, parse and lowering never
//!   look at names, so the repeat only scales the input.
//!
//! Each stage is measured with the earlier stages run outside the timed
//! region, so `parse` excludes lexing and `lower` excludes both.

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

// ============================================================================
// Inputs
// ============================================================================

/// The input names, in the order they are reported.
fn inputs() -> Vec<&'static str> {
    sources().iter().map(|(name, _)| *name).collect()
}

/// The sources, read and scaled once so disk I/O never lands in a sample.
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

// ============================================================================
// Benchmarks
// ============================================================================

/// The modal lexer alone.
#[divan::bench(args = inputs())]
fn lex_only_typed(bencher: Bencher, name: &str) {
    let src = source(name);
    bencher
        .counter(BytesCount::of_str(src))
        .bench(|| black_box(baml_syntax::lexer::lex(black_box(src))));
}

/// The parser, lexing included: it reads the text straight into the tree.
#[divan::bench(args = inputs())]
fn lex_parse_typed(bencher: Bencher, name: &str) {
    let src = source(name);
    bencher
        .counter(BytesCount::of_str(src))
        .bench(|| black_box(baml_parser::parse(black_box(src))));
}

/// Building the IDE's parent/owner index over a typed tree.
#[divan::bench(args = inputs())]
fn tree_index_typed(bencher: Bencher, name: &str) {
    let src = source(name);
    let tree = baml_parser::parse(src).tree;
    bencher
        .counter(BytesCount::of_str(src))
        .bench(|| black_box(baml_syntax::index::TreeIndex::build(black_box(&tree))));
}

/// Lowering a parsed tree to AST items.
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

/// The whole per-file syntax step, as a compile or an LSP edit pays it.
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
