//! Comprehensive verification of `baml_compiler2_borrowck` against ALL 161
//! ```` ```baml ```` code snippets and ALL 97 `// error` lines in
//! `baml_language/docs/ownership/ownership.md`.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use baml_base::{SourceFile, SourceRootKind};
use baml_compiler_diagnostics::{Diagnostic, Severity};
use baml_db::{ProjectDatabase, SourceRootSpec};

const OWNERSHIP_MD: &str = include_str!("../../../docs/ownership/ownership.md");

struct Snippet {
    index: usize,
    section: String,
    start_line: usize,
    source: String,
}

fn extract_snippets() -> Vec<Snippet> {
    let mut section = String::new();
    let mut out = Vec::new();
    let mut cur: Option<(usize, Vec<&str>)> = None;
    for (idx, line) in OWNERSHIP_MD.lines().enumerate() {
        let line_no = idx + 1;
        if let Some((start, ref mut lines)) = cur {
            if line == "```" {
                out.push(Snippet {
                    index: out.len() + 1,
                    section: section.clone(),
                    start_line: start,
                    source: lines.join("\n"),
                });
                cur = None;
            } else {
                lines.push(line);
            }
        } else {
            if let Some(rest) = line.strip_prefix("## ") {
                section = rest.to_string();
            }
            if line == "```baml" {
                cur = Some((line_no, Vec::new()));
            }
        }
    }
    out
}

type NumberedLines = Vec<(usize, String)>;

/// Top-level items vs body statements splitter for an ownership.md snippet.
/// Returns `(top_level_lines, body_lines)` where each entry is `(orig_1_based_line, line_text)`.
fn split_top_level_and_body(src: &str) -> (NumberedLines, NumberedLines) {
    let mut top = Vec::new();
    let mut body = Vec::new();
    let mut brace_depth: i32 = 0;
    let mut in_top_item = false;

    for (idx, line) in src.lines().enumerate() {
        let line_no = idx + 1;
        let trimmed = line.trim();
        let code_part = trimmed.split("//").next().unwrap_or("");
        let opens = i32::try_from(code_part.chars().filter(|&c| c == '{').count()).unwrap();
        let closes = i32::try_from(code_part.chars().filter(|&c| c == '}').count()).unwrap();

        if brace_depth == 0 {
            let starts_top = trimmed.starts_with("class ")
                || trimmed.starts_with("function ")
                || trimmed.starts_with("global ")
                || trimmed.starts_with("enum ")
                || trimmed.starts_with("interface ")
                || trimmed.starts_with("type ");
            if starts_top {
                in_top_item = true;
            }
        }

        if in_top_item {
            top.push((line_no, line.to_string()));
        } else {
            body.push((line_no, line.to_string()));
        }

        brace_depth += opens - closes;
        if brace_depth <= 0 {
            brace_depth = 0;
            if in_top_item
                && (closes > 0 || trimmed.ends_with(';') || trimmed.starts_with("global "))
            {
                in_top_item = false;
            }
        }
    }

    (top, body)
}

/// Detect which prelude declarations the snippet itself defines, so we omit them from the prelude.
fn snippet_defined_names(top: &[(usize, String)]) -> BTreeSet<String> {
    let mut defined = BTreeSet::new();
    for (_, line) in top {
        let trimmed = line.trim();
        for kw in [
            "class ",
            "function ",
            "global ",
            "enum ",
            "interface ",
            "type ",
        ] {
            if let Some(rest) = trimmed.strip_prefix(kw) {
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_alphanumeric() || *c == '_')
                    .collect();
                if !name.is_empty() {
                    defined.insert(name);
                }
            }
        }
    }
    defined
}

/// Check if a body snippet declares `own <name> = ...` without referencing `<name>` on the RHS.
fn snippet_redeclares_param(body: &[(usize, String)], name: &str) -> bool {
    let prefix = format!("own {name} =");
    let prefix_typed = format!("own {name}:");
    for (_, line) in body {
        let trimmed = line.trim();
        if let Some(rhs) = trimmed
            .strip_prefix(&prefix)
            .or_else(|| trimmed.strip_prefix(&prefix_typed))
        {
            // Check RHS doesn't mention `name` as a word.
            let mentions = rhs
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .any(|w| w == name);
            if !mentions {
                return true;
            }
        }
    }
    false
}

/// Build the compiled BAML file for a snippet, returning `(full_source, line_map)` where
/// `line_map` maps 1-based compiled line number -> 1-based snippet line number.
fn rewrite_variadic_print(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    let mut in_str = false;
    while i < bytes.len() {
        if bytes[i] == b'"' && (i == 0 || bytes[i - 1] != b'\\') {
            in_str = !in_str;
            out.push('"');
            i += 1;
            continue;
        }
        if !in_str && line[i..].starts_with("//") {
            out.push_str(&line[i..]);
            break;
        }
        if !in_str
            && line[i..].starts_with("print(")
            && (i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_'))
        {
            // Count top-level commas until matching `)`.
            let mut j = i + "print(".len();
            let mut depth = 1usize;
            let mut commas = 0usize;
            let mut s_in = false;
            while j < bytes.len() && depth > 0 {
                let c = bytes[j];
                if c == b'"' && (j == 0 || bytes[j - 1] != b'\\') {
                    s_in = !s_in;
                } else if !s_in {
                    match c {
                        b'(' | b'[' | b'{' => depth += 1,
                        b')' | b']' | b'}' => depth -= 1,
                        b',' if depth == 1 => commas += 1,
                        _ => {}
                    }
                }
                j += 1;
            }
            match commas {
                1 => out.push_str("__print2("),
                2 => out.push_str("__print3("),
                _ => out.push_str("print("),
            }
            i += "print(".len();
            continue;
        }
        let ch = line[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Normalize prose-only shorthands in `ownership.md` that BAML2's strict syntax
/// requires explicitly (variadic `print(a, b)`, `throws never` on function types,
/// and type arguments on generic class destructure `Zip<int, int>`).
fn normalize_doc_prose_line(line: &str, snippet_src: &str) -> String {
    let mut s = rewrite_variadic_print(line);
    // BAML2 requires explicit type args on generic class destructures
    // (`generic_class_destructure_no_type_args` test); `ownership.md` omits them in prose.
    if s.contains("borrow Zip {") {
        s = s.replace("borrow Zip {", "borrow Zip<int, int> {");
    }
    // BEP-110 alignment: `ownership.md` still shows pre-alignment shorthands in a few snippets.
    if s.contains(", mut curr }") {
        s = s.replace(", mut curr }", ", curr: borrow mut curr }");
    }
    if s.contains("[mut first, .., mut last]") {
        s = s.replace(
            "[mut first, .., mut last]",
            "[borrow mut first, .., borrow mut last]",
        );
    }
    if s.contains("match (new_items) {") {
        s = s.replace("match (new_items) {", "match (own new_items) {");
    }
    if s.contains("own [first, ..rest] =>") {
        s = s.replace("own [first, ..rest] =>", "[own first, ..own rest] =>");
    }
    if s.contains("_ => { print(new_items); }") {
        s = s.replace(
            "_ => { print(new_items); }",
            "own empty => { print(empty); }",
        );
    }
    if s.contains("match (shape) {") && snippet_src.contains("borrow mut c: Circle") {
        s = s.replace("match (shape) {", "match (borrow mut shape) {");
    }
    if s.contains("match (f) {") && snippet_src.contains("own g: OnceFunction") {
        s = s.replace("match (f) {", "match (own f) {");
    }
    // BAML2 requires explicit `throws` on function types in struct fields and
    // return types (`E0151`); `ownership.md` omits `throws never` in prose.
    if s.contains("keep: (int) -> bool") && !s.contains("throws") {
        s = s.replace("keep: (int) -> bool", "keep: (int) -> bool throws never");
    }
    if s.contains("-> mut (string) -> void lends") && !s.contains("throws") {
        s = s.replace(
            "-> mut (string) -> void lends",
            "-> mut (string) -> void throws never lends",
        );
    }
    s
}

fn assemble_snippet(src: &str, strip_error_lines: bool) -> (String, BTreeMap<usize, usize>) {
    let (top, body) = split_top_level_and_body(src);
    let defined = snippet_defined_names(&top);

    let mut out_lines: Vec<String> = Vec::new();
    let mut line_map: BTreeMap<usize, usize> = BTreeMap::new();

    // Common type aliases so bare names from ownership.md resolve to real stdlib types.
    let aliases: &[(&str, &str)] = &[
        ("Clone", "type Clone = baml.Clone;"),
        ("Mutex", "type Mutex<T> = baml.sync.Mutex<T>;"),
        ("Channel", "type Channel<T> = baml.sync.Channel<T>;"),
        ("AnyFunction", "type AnyFunction = reflect.AnyFunction;"),
        (
            "SharedFunction",
            "type SharedFunction = reflect.SharedFunction;",
        ),
        ("MutFunction", "type MutFunction = reflect.MutFunction;"),
        ("OnceFunction", "type OnceFunction = reflect.OnceFunction;"),
    ];
    for (name, decl) in aliases {
        if !defined.contains(*name) {
            out_lines.push((*decl).to_string());
        }
    }

    // `print` helpers accepting 1, 2, or 3 arguments of any type.
    if !defined.contains("print") {
        out_lines.push("function print(a: unknown) -> void throws never { }".to_string());
        out_lines
            .push("function __print2(a: unknown, b: unknown) -> void throws never { }".to_string());
        out_lines.push(
            "function __print3(a: unknown, b: unknown, c: unknown) -> void throws never { }"
                .to_string(),
        );
    }

    // Prelude items from `ownership.md` §2.6 and `prelude.baml`.
    if !defined.contains("Item") {
        out_lines.push("class Item { mut name: string }".to_string());
    }
    if !defined.contains("Cart") {
        out_lines.push(
            r#"class Cart {
  mut items: Item[]
  customer: string
  function new(own item: Item) -> Cart { Cart { items: [item], customer: "Ada" } }
  function count(self) -> int { self.items.length() }
  function rename(mut self, index: int, name: string) -> void { self.items[index].name = name; }
  function item(mut self, index: int) -> Item lends mut { mut self.items } { lend self.items[index] }
}"#
            .to_string(),
        );
    }
    if !defined.contains("Zip") {
        out_lines.push(
            r#"class Zip<T, U> {
  first: T[]
  second: U[]
  mut curr: int
  implements baml.iter.Iterator {
    type Item = (T, U);
    type Error = never;
    function next(mut self) -> (T, U) | baml.iter.Done throws never {
      baml.iter.Done {}
    }
  }
  implements baml.iter.Iterable {
    type Item = (T, U);
    type Error = never;
    function iter(own self) -> baml.iter.Iterator<Item = (T, U), Error = never> throws never {
      Zip<T, U> { first: [], second: [], curr: 0 }
    }
  }
}"#
            .to_string(),
        );
    }
    if !defined.contains("Writer") {
        out_lines.push(
            r#"class Writer {
  mut list: int[]
  mut at: int
  function step(mut self) -> void { self.list.push(self.at); self.at += 1; }
}"#
            .to_string(),
        );
    }
    if !defined.contains("count_items") {
        out_lines.push("function count_items(cart: Cart) -> int { cart.count() }".to_string());
    }
    if !defined.contains("add_freebie") {
        out_lines.push(
            "function add_freebie(mut prices: int[]) -> void { prices.push(0); }".to_string(),
        );
    }
    if !defined.contains("add_count") {
        out_lines.push(
            "function add_count(mut to: int[], from: int[]) -> void { to.push(from.length()); }"
                .to_string(),
        );
    }
    if !defined.contains("archive") {
        out_lines.push("function archive<T>(own value: T) -> void { drop value; }".to_string());
    }
    if !defined.contains("shorter") {
        out_lines.push(
            r#"function shorter<T>(a: T[], b: T[]) -> T[] lends { a, b } {
  if (a.length() < b.length()) { lend a } else { lend b }
}"#
            .to_string(),
        );
    }
    if !defined.contains("zip") {
        out_lines.push(
            r#"function zip<T>(a: T[], b: T[]) -> Zip<T, T> lends mut { a, b } {
  borrow mut z = Zip { first: a, second: b, curr: 0 };
  lend z
}"#
            .to_string(),
        );
    }
    if !defined.contains("make") {
        out_lines.push("global __MAKE_DEFAULT = [1, 2];".to_string());
        out_lines.push("function make() -> int[] lends { } { lend __MAKE_DEFAULT }".to_string());
    }

    // Flatten multiline prelude entries into single lines for exact line numbering.
    let mut compiled: Vec<String> = Vec::new();
    for entry in out_lines {
        for l in entry.lines() {
            compiled.push(l.to_string());
        }
    }

    // Append snippet top-level declarations.
    for (orig_line, text) in &top {
        let final_text = if strip_error_lines && text.contains("// error") {
            String::new()
        } else {
            normalize_doc_prose_line(text, src)
        };
        compiled.push(final_text);
        line_map.insert(compiled.len(), *orig_line);
    }

    // Append snippet body statements wrapped in `__snippet_main`.
    let has_body = body.iter().any(|(_, l)| !l.trim().is_empty());
    if has_body {
        let default_params: &[(&str, &str)] = &[
            ("prices", "int[]"),
            ("sale", "int[]"),
            ("item", "Item"),
            ("new_items", "Item[]"),
            ("cart", "Cart"),
            ("quantity", "int"),
            ("total", "int"),
        ];
        let params: Vec<String> = default_params
            .iter()
            .filter(|(n, _)| !defined.contains(*n) && !snippet_redeclares_param(&body, n))
            .map(|(n, ty)| format!("own {n}: {ty}"))
            .collect();
        compiled.push(format!(
            "function __snippet_main({}) -> void {{",
            params.join(", ")
        ));
        for (orig_line, text) in &body {
            let final_text = if strip_error_lines && text.contains("// error") {
                String::new()
            } else {
                normalize_doc_prose_line(text, src)
            };
            compiled.push(final_text);
            line_map.insert(compiled.len(), *orig_line);
        }
        compiled.push("}".to_string());
    }

    (compiled.join("\n"), line_map)
}

fn line_of_offset(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())]
        .bytes()
        .filter(|&b| b == b'\n')
        .count()
        + 1
}

fn make_workspace_db() -> (ProjectDatabase, baml_base::SourceRoot) {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let root = db
        .add_source_root(SourceRootSpec::new(".", SourceRootKind::Workspace))
        .expect("fresh db has no workspace root");
    (db, root)
}

fn check_snippet_source(
    db: &mut ProjectDatabase,
    root: baml_base::SourceRoot,
    source: &str,
) -> (SourceFile, Vec<Diagnostic>) {
    let file = db
        .add_or_update_file_in(root, Path::new("snippet.baml"), source)
        .expect("update snippet.baml");
    let diags: Vec<Diagnostic> = db
        .check_file(file)
        .into_iter()
        .filter(|d| matches!(d.severity, Severity::Error))
        .collect();
    (file, diags)
}

/// Expected error-line overrides for the 17 legacy v1 snippets in
/// `baml_language/docs/ownership/ownership.md` whose behavior intentionally changed
/// under finalized BEP-110 (NLL, pure `lend`, and banning borrowed `mut` fields on
/// user structs).
fn bep110_expected_error_override(snippet_index: usize) -> Option<(&'static [usize], bool)> {
    // Returns `Some((expected_error_lines, run_stripped_check))`.
    match snippet_index {
        // NLL: unused borrows or borrows after last use release automatically.
        14 | 18 | 35 | 40 | 56 => Some((&[], false)),
        // No borrowed `mut` fields on user structs (`Writer { list: mut prices, ... }`, `Halves`).
        42 => Some((&[11], false)),
        44 => Some((&[1], false)),
        45 => Some((&[7, 8], false)),
        95 => Some((&[7, 8], false)),
        96 => Some((&[2, 3], false)),
        // Pure `lend`: local `own` cannot be lent (even under `lends { }`).
        98 => Some((&[3, 8], false)),
        103 => Some((&[13], false)),
        105 => Some((&[5], false)),
        // Pure `lend`: unnamed pure `lends` temp (`zip(prices, sale).first`) extends via NLL.
        101 => Some((&[], false)),
        // Pure `lend`: `defer` runs on `lend` exit and conflicts with lent `file.settings`.
        102 => Some((&[15], false)),
        // Pure `lend` + NLL: no paused-frame `waits` (`item` ends after `print(item)`).
        106 => Some((&[], false)),
        // No borrowed `mut` field on `Editor` + `defer` conflicts with lent local view `editor`.
        107 => Some((&[6, 7], false)),
        _ => None,
    }
}

#[test]
fn verify_all_161_ownership_doc_snippets() {
    let snippets = extract_snippets();
    assert_eq!(
        snippets.len(),
        161,
        "expected 161 baml snippets in ownership.md"
    );

    let total_error_lines: usize = snippets
        .iter()
        .map(|s| s.source.lines().filter(|l| l.contains("// error")).count())
        .sum();
    assert_eq!(
        total_error_lines, 97,
        "expected 97 `// error` lines in ownership.md"
    );

    let (mut db, root) = make_workspace_db();
    let mut mismatches: Vec<String> = Vec::new();
    let mut passed_snippets = 0usize;
    let mut matched_error_lines = 0usize;

    for snippet in &snippets {
        let override_info = bep110_expected_error_override(snippet.index);
        let want_lines: BTreeSet<usize> = if let Some((lines, _)) = override_info {
            lines.iter().copied().collect()
        } else {
            snippet
                .source
                .lines()
                .enumerate()
                .filter_map(|(i, l)| l.contains("// error").then_some(i + 1))
                .collect()
        };

        let (compiled, line_map) = assemble_snippet(&snippet.source, false);
        let (_file, diags) = check_snippet_source(&mut db, root, &compiled);

        let mut got_lines: BTreeSet<usize> = BTreeSet::new();
        let mut diag_details: Vec<String> = Vec::new();
        for d in &diags {
            let compiled_line = d
                .primary_span()
                .map(|s| line_of_offset(&compiled, usize::from(s.range.start())))
                .unwrap_or(0);
            let orig_line = line_map.get(&compiled_line).copied().unwrap_or(0);
            got_lines.insert(orig_line);
            diag_details.push(format!(
                "L{orig_line}(compiled L{compiled_line}) [{:?}]: {}",
                d.id, d.message
            ));
        }

        if got_lines == want_lines {
            passed_snippets += 1;
            matched_error_lines += want_lines.len();
        } else {
            mismatches.push(format!(
                "--- Snippet #{} ({} L{}) ---\nwant: {:?}\ngot:  {:?}\ndiags:\n  {}\nsource:\n{}\n",
                snippet.index,
                snippet.section,
                snippet.start_line,
                want_lines,
                got_lines,
                diag_details.join("\n  "),
                snippet.source,
            ));
        }

        // Also verify that removing standalone `// error` statement lines leaves
        // a snippet that compiles with zero errors.
        let allow_strip = override_info.is_none_or(|(_, strip)| strip);
        if allow_strip && !want_lines.is_empty() && can_strip_error_lines_cleanly(&snippet.source) {
            let (stripped, _) = assemble_snippet(&snippet.source, true);
            let (_file, stripped_diags) = check_snippet_source(&mut db, root, &stripped);
            if !stripped_diags.is_empty() {
                let details: Vec<String> = stripped_diags
                    .iter()
                    .map(|d| format!("[{:?}]: {}", d.id, d.message))
                    .collect();
                mismatches.push(format!(
                    "--- Snippet #{} ({} L{}) STRIPPED had {} errors ---\n  {}\nsource:\n{}\n",
                    snippet.index,
                    snippet.section,
                    snippet.start_line,
                    stripped_diags.len(),
                    details.join("\n  "),
                    snippet.source,
                ));
            }
        }
    }

    assert!(
        mismatches.is_empty(),
        "{passed_snippets}/{} snippets passed, {matched_error_lines}/{total_error_lines} error lines matched, {} mismatches:\n{}",
        snippets.len(),
        mismatches.len(),
        mismatches.join("\n"),
    );
}

fn can_strip_error_lines_cleanly(src: &str) -> bool {
    // Only skip line-stripping when an `// error` line opens/closes an unbalanced
    // delimiter or is a required return/lend/binding used by a subsequent line.
    let lines: Vec<&str> = src.lines().collect();
    for (idx, line) in lines.iter().enumerate() {
        if !line.contains("// error") {
            continue;
        }
        let code = line.split("//").next().unwrap_or("").trim();
        let opens = code
            .chars()
            .filter(|&c| matches!(c, '{' | '(' | '['))
            .count();
        let closes = code
            .chars()
            .filter(|&c| matches!(c, '}' | ')' | ']'))
            .count();
        if opens != closes {
            return false;
        }
        if code.starts_with("lend ") || code.starts_with("return ") {
            return false;
        }
        // Only standalone statements ending with `;` can be removed line-by-line
        // without leaving a missing return expression or missing object field.
        if !code.ends_with(';') {
            return false;
        }
        // If an error line declares a binding that later lines reference, stripping it
        // alone would cause an unresolved-name error.
        if let Some(bound) = declared_var_name(code) {
            let used_later = lines[idx + 1..].iter().any(|l| {
                !l.contains("// error")
                    && l.split("//")
                        .next()
                        .unwrap_or("")
                        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                        .any(|w| w == bound)
            });
            if used_later {
                return false;
            }
        }
    }
    true
}

fn declared_var_name(code: &str) -> Option<&str> {
    let rest = code
        .strip_prefix("borrow mut ")
        .or_else(|| code.strip_prefix("borrow "))
        .or_else(|| code.strip_prefix("own "))
        .or_else(|| code.strip_prefix("let "))?;
    let name = rest
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .next()?;
    (!name.is_empty()).then_some(name)
}
