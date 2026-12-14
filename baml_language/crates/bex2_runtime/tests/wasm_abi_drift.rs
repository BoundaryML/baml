//! Checks every runtime import in `baml_native_plan::runtime_imports` against
//! the Rust definition of the same symbol, lowered under the wasm32 C ABI.
//!
//! The emitter declares each import from the table: `Ptr`, `Usize`, `I32`, and
//! `I8` become `i32`, `I64` becomes `i64`, `F64` becomes `f64`, a `Value`
//! parameter becomes two `i64`s, and a `Value` result becomes a hidden first
//! `i32` pointer (the C ABI's indirect return). A Rust definition that lowers to
//! anything else fails to link or corrupts arguments on wasm32, while still
//! working on 64-bit targets where `usize` and `u64` coincide.
//!
//! The test reads source text rather than linking both crates, so it needs no
//! dependency edge between the planner and the runtime. Definitions that are
//! compiled out of stackless builds (`cfg(not(stackless))`, the naked
//! stack-switching stubs, the native CLI entry point) are not checked.

use std::{
    fs,
    path::{Path, PathBuf},
};

/// Source files whose definitions never build for wasm32.
const NATIVE_ONLY_FILES: &[&str] = &[
    "bex2_scheduler/src/switch.rs",
    "bex2_runtime/src/cli_entry.rs",
];

/// Imports that only the native executable's entry point uses; a wasm module
/// starts through the embedding API instead.
const NATIVE_ONLY_IMPORTS: &[&str] = &["baml_rt_main"];

#[derive(Debug)]
struct Import {
    name: String,
    params: Vec<String>,
    results: Vec<String>,
}

#[derive(Debug)]
struct Definition {
    file: String,
    params: Vec<String>,
    ret: String,
}

fn crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates directory")
        .to_path_buf()
}

fn split_list(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut cur = String::new();
    for c in s.chars() {
        match c {
            '<' | '(' | '[' => depth += 1,
            '>' | ')' | ']' => depth -= 1,
            _ => {}
        }
        if c == ',' && depth == 0 {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out.into_iter()
        .map(|p| p.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|p| !p.is_empty())
        .collect()
}

fn parse_imports() -> Vec<Import> {
    let path = crates_dir().join("baml_native_plan/src/runtime_imports.rs");
    let text = fs::read_to_string(&path).expect("runtime_imports.rs");
    // Entries are `Id = "symbol" (params) -> (results), EFFECTS, Reach;` and may
    // wrap across lines.
    let body = text
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(" ");
    let mut out = Vec::new();
    for stmt in body.split(';') {
        let line = stmt.trim();
        let line = line.rsplit(['{', '}']).next().unwrap_or(line).trim();
        let Some(eq) = line.find(" = \"baml_rt_") else {
            continue;
        };
        if !line[..eq].chars().all(|c| c.is_alphanumeric() || c == '_') {
            continue;
        }
        let rest = &line[eq + 4..];
        let name_end = rest.find('"').expect("closing quote");
        let name = rest[..name_end].to_string();
        let rest = &rest[name_end + 1..];
        let (params, rest) = parenthesized(rest).expect("parameter list");
        let rest = rest.trim_start().strip_prefix("->").expect("->");
        let (results, _) = parenthesized(rest).expect("result list");
        out.push(Import {
            name,
            params: split_list(params),
            results: split_list(results),
        });
    }
    assert!(out.len() > 100, "parsed only {} imports", out.len());
    out
}

/// Returns the contents of the first balanced `( ... )` in `s` and the text after it.
fn parenthesized(s: &str) -> Option<(&str, &str)> {
    let start = s.find('(')?;
    let mut depth = 0;
    for (i, c) in s[start..].char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((&s[start + 1..start + i], &s[start + i + 1..]));
                }
            }
            _ => {}
        }
    }
    None
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The attribute block directly above the item starting at `pos`.
fn attributes_before(text: &str, pos: usize) -> &str {
    let before = &text[..pos];
    let item_start = before.rfind('\n').map_or(0, |i| i + 1);
    let mut start = item_start;
    for line in before[..item_start].lines().rev() {
        let t = line.trim();
        if t.starts_with("#[") || t.starts_with("///") || t.starts_with("//") || t.ends_with(")]") {
            start -= line.len() + 1;
        } else {
            break;
        }
    }
    &text[start.min(item_start)..item_start]
}

fn builds_for_wasm(attrs: &str) -> bool {
    !(attrs.contains("cfg(not(stackless))")
        || attrs.contains("cfg(not(target_family = \"wasm\"))")
        || (attrs.contains("target_arch") && !attrs.contains("wasm")))
}

fn parse_definitions() -> Vec<(String, Definition)> {
    let crates = crates_dir();
    let mut files = Vec::new();
    for entry in fs::read_dir(&crates).expect("crates").flatten() {
        let src = entry.path().join("src");
        if src.is_dir() {
            rust_files(&src, &mut files);
        }
    }
    let mut out = Vec::new();
    for file in files {
        let rel = file
            .strip_prefix(&crates)
            .expect("under crates")
            .to_string_lossy()
            .replace('\\', "/");
        if NATIVE_ONLY_FILES.contains(&rel.as_str()) {
            continue;
        }
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        let needle = "extern \"C\" fn baml_rt_";
        let mut from = 0;
        while let Some(off) = text[from..].find(needle) {
            let pos = from + off;
            from = pos + needle.len();
            let name_start = pos + needle.len() - "baml_rt_".len();
            let name_len = text[name_start..]
                .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .expect("name end");
            let name = text[name_start..name_start + name_len].to_string();
            let Some((params, rest)) = parenthesized(&text[name_start + name_len..]) else {
                continue;
            };
            let rest = rest.trim_start();
            let ret = rest.strip_prefix("->").map_or(String::new(), |r| {
                let end = r.find(['{', ';']).unwrap_or(r.len());
                let r = &r[..end];
                let r = r.split(" where").next().unwrap_or(r);
                r.split_whitespace().collect::<Vec<_>>().join(" ")
            });
            if !builds_for_wasm(attributes_before(&text, pos)) {
                continue;
            }
            let params = split_list(params)
                .into_iter()
                .filter(|p| !p.starts_with('#'))
                .map(|p| {
                    p.split_once(':')
                        .map_or(p.clone(), |(_, t)| t.trim().to_string())
                })
                .collect();
            out.push((
                name,
                Definition {
                    file: rel.clone(),
                    params,
                    ret,
                },
            ));
        }
    }
    out
}

/// Lowers a Rust parameter or result type under the wasm32 C ABI.
fn lower_rust(ty: &str) -> Result<&'static str, String> {
    let ty = ty.trim();
    let pointer_like = ty.starts_with('*')
        || ty.starts_with('&')
        || ty.starts_with("NonNull")
        || ty.starts_with("extern ")
        || ty.starts_with("unsafe extern ")
        || ty.starts_with("Option<unsafe extern")
        || ty.starts_with("Option<extern")
        || ty.ends_with("Fn>")
        || ty.starts_with("Option<") && ty.ends_with("Fn>");
    if pointer_like {
        return Ok("i32");
    }
    match ty {
        "usize" | "isize" | "u32" | "i32" | "u16" | "i16" | "u8" | "i8" | "bool" | "c_int"
        | "core::ffi::c_int" | "std::ffi::c_int" => Ok("i32"),
        "u64" | "i64" => Ok("i64"),
        "f64" => Ok("f64"),
        "f32" => Ok("f32"),
        other => Err(format!("`{other}` has no scalar wasm32 lowering")),
    }
}

fn lower_table(ty: &str) -> &'static [&'static str] {
    match ty {
        "Ptr" | "Usize" | "I32" | "I8" => &["i32"],
        "I64" => &["i64"],
        "F64" => &["f64"],
        "Value" => &["i64", "i64"],
        other => panic!("unknown AbiType {other}"),
    }
}

#[test]
fn runtime_imports_match_wasm32_definitions() {
    let imports = parse_imports();
    let defs = parse_definitions();
    let mut problems = Vec::new();
    for import in imports
        .iter()
        .filter(|i| !NATIVE_ONLY_IMPORTS.contains(&i.name.as_str()))
    {
        let mut expected: Vec<&str> = Vec::new();
        let value_result = import.results == ["Value"];
        if value_result {
            expected.push("i32");
        }
        for p in &import.params {
            expected.extend_from_slice(lower_table(p));
        }
        let expected_ret: Vec<&str> = if value_result {
            Vec::new()
        } else {
            import
                .results
                .iter()
                .flat_map(|r| lower_table(r).iter().copied())
                .collect()
        };

        let candidates: Vec<&Definition> = defs
            .iter()
            .filter(|(n, _)| *n == import.name)
            .map(|(_, d)| d)
            .collect();
        if candidates.is_empty() {
            problems.push(format!("{}: no definition builds for wasm32", import.name));
            continue;
        }
        for def in candidates {
            let mut got = Vec::new();
            let mut ret = Vec::new();
            let mut error = None;
            if value_result {
                if def.ret.ends_with("ValueParts") {
                    got.push("i32");
                } else {
                    error = Some(format!(
                        "returns `{}`; a `Value` result must be `ValueParts`",
                        def.ret
                    ));
                }
            } else if !def.ret.is_empty() && def.ret != "()" {
                match lower_rust(&def.ret) {
                    Ok(t) => ret.push(t),
                    Err(e) => error = Some(format!("result: {e}")),
                }
            }
            for p in &def.params {
                match lower_rust(p) {
                    Ok(t) => got.push(t),
                    Err(e) => error = Some(format!("parameter: {e}")),
                }
            }
            if let Some(e) = error {
                problems.push(format!("{} ({}): {e}", import.name, def.file));
            } else if got != expected || ret != expected_ret {
                problems.push(format!(
                    "{} ({}): wasm32 signature {got:?} -> {ret:?}, table wants {expected:?} -> {expected_ret:?}",
                    import.name, def.file
                ));
            }
        }
    }
    assert!(problems.is_empty(), "ABI drift:\n{}", problems.join("\n"));
}
