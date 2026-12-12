//! Compiles every program of the native AOT end-to-end tests
//! (`cranelift_e2e.rs`: its inline BAML sources and its `baml_src` suites)
//! with the WebAssembly backend, `baml_wasm::compile`.
//!
//! Each module is validated by `baml_wasm::compile` itself. This test also
//! checks every module's imports against the runtime import table, and
//! prints how many programs compile with the failure reasons grouped. It
//! fails on an import mismatch or a panic inside the backend; constructs the
//! backend does not support yet are reported, not failed.

use std::{collections::BTreeMap, panic::AssertUnwindSafe, path::Path};

use baml_bcu::mir::OptLevel;
use baml_native_plan::{CompileRoots, runtime_imports::RUNTIME_IMPORTS};
use baml_wasm::{CompileError, CompileOptions, ModuleBases, PackMode, WasmObject};

#[path = "common/aot_link.rs"]
mod aot_link;

use aot_link::{find_root_func, link_baml_src_suite, link_single_package};

/// A program to compile.
enum Program {
    Inline {
        index: usize,
        source: String,
    },
    Suite {
        name: String,
        files: Vec<String>,
        excludes: Vec<String>,
    },
}

impl Program {
    fn label(&self) -> String {
        match self {
            Program::Inline { index, source } => {
                let first_fn = source
                    .lines()
                    .find(|l| l.trim_start().starts_with("function "))
                    .unwrap_or("")
                    .trim();
                format!("inline #{index} ({first_fn})")
            }
            Program::Suite { name, .. } => format!("suite {name}"),
        }
    }
}

/// The contents of each raw string literal (`r#"…"#` or `r##"…"##`) in `src`.
fn raw_strings(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = src;
    while let Some(i) = rest.find("r#\"").or_else(|| rest.find("r##\"")) {
        let (open, close) = if rest[i..].starts_with("r##\"") {
            ("r##\"", "\"##")
        } else {
            ("r#\"", "\"#")
        };
        // Prefer whichever opener comes first.
        let j = rest.find("r##\"").filter(|&j| j < i);
        let (i, open, close) = match j {
            Some(j) => (j, "r##\"", "\"##"),
            None => (i, open, close),
        };
        let body_start = i + open.len();
        let Some(end) = rest[body_start..].find(close) else {
            break;
        };
        out.push(rest[body_start..body_start + end].to_string());
        rest = &rest[body_start + end + close.len()..];
    }
    out
}

/// The BAML string literals in a `&[ … ]` list.
fn string_list(s: &str) -> Vec<String> {
    s.split('"')
        .enumerate()
        .filter(|(i, _)| i % 2 == 1)
        .map(|(_, v)| v.to_string())
        .collect()
}

/// A `format!` template with only `{{`/`}}` escapes, unescaped; `None` if it
/// has placeholders.
fn unescape_format(s: &str) -> Option<String> {
    let stripped = s.replace("{{", "").replace("}}", "");
    if stripped.contains('{') || stripped.contains('}') {
        return None;
    }
    Some(s.replace("{{", "{").replace("}}", "}"))
}

fn collect_programs() -> (Vec<Program>, usize) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cranelift_e2e.rs");
    let text = std::fs::read_to_string(&path).expect("read cranelift_e2e.rs");
    let mut programs = Vec::new();
    let mut skipped_templates = 0usize;
    for (index, s) in raw_strings(&text).into_iter().enumerate() {
        if !s.contains("function ") {
            continue;
        }
        let source = if s.contains("{{") {
            match unescape_format(&s) {
                Some(u) => u,
                None => {
                    skipped_templates += 1;
                    continue;
                }
            }
        } else {
            s
        };
        programs.push(Program::Inline { index, source });
    }
    let marker = "run_baml_src_test_suite(";
    let mut rest = text.as_str();
    while let Some(i) = rest.find(marker) {
        rest = &rest[i + marker.len()..];
        // Skip the function definition itself.
        if rest.starts_with("suite_name") {
            continue;
        }
        let Some(close) = rest.find(");") else {
            break;
        };
        let call = &rest[..close];
        let mut parts = call.splitn(2, ',');
        let name = string_list(parts.next().unwrap_or(""));
        let lists: Vec<&str> = parts
            .next()
            .unwrap_or("")
            .split("&[")
            .skip(1)
            .map(|l| l.split(']').next().unwrap_or(""))
            .collect();
        if let (Some(name), Some(files)) = (name.first(), lists.first()) {
            programs.push(Program::Suite {
                name: name.clone(),
                files: string_list(files),
                excludes: lists.get(1).map(|l| string_list(l)).unwrap_or_default(),
            });
        }
    }
    (programs, skipped_templates)
}

fn bases() -> ModuleBases {
    ModuleBases {
        data_base: 64 * 1024,
        table_base: 1,
        site_base: 1,
    }
}

/// Every import is a runtime-table entry with the wasm32 signature the
/// backend derives for it, or a BEP-092 `rust function`.
fn check_imports(label: &str, obj: &WasmObject, errors: &mut Vec<String>) {
    for imp in &obj.imports {
        if imp.name == "baml_rt_main" {
            errors.push(format!("{label}: imports native-only `baml_rt_main`"));
            continue;
        }
        match RUNTIME_IMPORTS.iter().find(|e| e.symbol == imp.name) {
            Some(e) => {
                let (params, results) = baml_wasm::runtime_import_signature(e.id);
                if params != imp.params || results != imp.results {
                    errors.push(format!(
                        "{label}: `{}` imported as {:?} -> {:?}, table says {:?} -> {:?}",
                        imp.name, imp.params, imp.results, params, results
                    ));
                }
            }
            None if imp.name.starts_with("baml_rt_") => {
                errors.push(format!(
                    "{label}: `{}` is not in the runtime import table",
                    imp.name
                ));
            }
            None => {}
        }
    }
}

#[test]
fn wasm_compiles_cranelift_e2e_programs() {
    let (programs, skipped_templates) = collect_programs();
    let options = CompileOptions::default();
    let opt = OptLevel::Two;
    let mut ok = 0usize;
    let mut attempted = 0usize;
    let mut fixture_errors = Vec::new();
    let mut failures: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut panics = Vec::new();
    let mut import_errors = Vec::new();
    let mut bytes_total = 0usize;
    let mut sizes = Vec::new();

    for p in &programs {
        let label = p.label();
        let linked = std::panic::catch_unwind(AssertUnwindSafe(|| match p {
            Program::Inline { source, .. } => link_single_package(source, opt),
            Program::Suite {
                name,
                files,
                excludes,
            } => {
                let files: Vec<&str> = files.iter().map(String::as_str).collect();
                let excludes: Vec<&str> = excludes.iter().map(String::as_str).collect();
                link_baml_src_suite(name, &files, &excludes, opt)
            }
        }));
        let Ok(program) = linked else {
            fixture_errors.push(label);
            continue;
        };
        attempted += 1;
        let roots = CompileRoots::root_package(&program);
        // Pack the first root as the entry point, as the native tests pack
        // their entry function.
        let pack = (!roots.funcs.is_empty()).then(|| PackMode::Single {
            func_index: 0,
            display_name: "entry".to_string(),
        });
        let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
            baml_wasm::compile(&program, &roots, pack.as_ref(), bases(), &options)
        }));
        match result {
            Err(e) => {
                let msg = e
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| e.downcast_ref::<&str>().map(|s| (*s).to_string()))
                    .unwrap_or_default();
                panics.push(format!("{label}: {msg}"));
            }
            Ok(Ok(obj)) => {
                ok += 1;
                bytes_total += obj.bytes.len();
                sizes.push((
                    obj.bytes.len(),
                    obj.data_len,
                    obj.defined_functions,
                    obj.site_count,
                ));
                check_imports(&label, &obj, &mut import_errors);
            }
            Ok(Err(CompileError::UnsupportedMir(u))) => {
                failures
                    .entry(format!("UnsupportedMir {}", u.construct))
                    .or_default()
                    .push(format!("{label}: {} ({})", u.function, u.detail));
            }
            Ok(Err(e)) => {
                let key = format!("{e}");
                let key = key.split(':').next().unwrap_or("").to_string();
                failures
                    .entry(format!("Error {key}"))
                    .or_default()
                    .push(format!("{label}: {e}"));
            }
        }
    }

    println!("== wasm compile coverage ==");
    println!(
        "{ok} of {attempted} programs compile ({} inline sources and suites found, {} not standalone, {skipped_templates} format! templates skipped)",
        programs.len(),
        fixture_errors.len()
    );
    if !sizes.is_empty() {
        let n = sizes.len();
        let max = sizes.iter().map(|s| s.0).max().unwrap_or(0);
        let funcs: usize = sizes.iter().map(|s| s.2).sum();
        let sites: u32 = sizes.iter().map(|s| s.3).sum();
        let data: u32 = sizes.iter().map(|s| s.1).sum();
        println!(
            "module bytes: mean {} max {max}; defined functions mean {}; sites mean {}; data mean {}",
            bytes_total / n,
            funcs / n,
            sites / u32::try_from(n).unwrap_or(1),
            data / u32::try_from(n).unwrap_or(1)
        );
    }
    let mut groups: Vec<_> = failures.iter().collect();
    groups.sort_by_key(|(_, v)| std::cmp::Reverse(v.len()));
    for (k, v) in groups {
        println!("-- {} x {k}", v.len());
        for e in v.iter().take(3) {
            println!("     {e}");
        }
    }
    for f in &fixture_errors {
        println!("-- not standalone: {f}");
    }
    for p in &panics {
        println!("-- PANIC {p}");
    }
    for e in &import_errors {
        println!("-- IMPORT {e}");
    }
    assert!(
        panics.is_empty(),
        "baml_wasm::compile panicked on {} program(s)",
        panics.len()
    );
    assert!(
        import_errors.is_empty(),
        "{} import mismatch(es)",
        import_errors.len()
    );
}

/// BAML programs whose functions the mock runtime (`baml_wasm/tests/
/// run_mir.mjs`) can run: integer arithmetic, control flow, direct calls,
/// exceptions, and a suspending call in a loop.
const MOCK_PROGRAM: &str = r#"
function fib(n: int) -> int throws never {
    if (n <= 1) {
        n
    } else {
        fib(n - 1) + fib(n - 2)
    }
}

function sum_mod(n: int) -> int throws never {
    let s = 0;
    let i = 0;
    while (i < n) {
        s += (i * 7) % 5;
        i += 1;
    }
    s
}

function pick(x: int) -> int throws never {
    match (x) {
        0 => 10,
        1 => 11,
        2 => 12,
        3 => 13,
        _ => 99,
    }
}

function div_by(a: int, b: int) -> int {
    a / b
}

function check(n: int) -> int throws int {
    if (n > 3) {
        throw n
    }
    n * 2
}

function guarded(n: int) -> int throws never {
    check(n) catch (_) {
        _ => -1,
    }
}

function nap_loop(n: int) -> int {
    let i = 0;
    while (i < n) {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
        i += 1;
    }
    i
}
"#;

#[test]
fn wasm_mock_runtime_runs_mir_programs() {
    use serde_json::json;

    let program = link_single_package(MOCK_PROGRAM, OptLevel::Two);
    let roots = CompileRoots::root_package(&program);
    let options = CompileOptions {
        export_functions: true,
        ..CompileOptions::default()
    };
    let bases = ModuleBases {
        data_base: (3 << 20) + (256 << 10),
        table_base: 1,
        site_base: 1,
    };
    let obj = baml_wasm::compile(&program, &roots, None, bases, &options)
        .unwrap_or_else(|e| panic!("compile: {e}"));

    let dir = tempfile::tempdir().expect("tempdir");
    let wasm = dir.path().join("mock.wasm");
    std::fs::write(&wasm, &obj.bytes).expect("write wasm");
    let layout = baml_wasm::worker_layout();
    let calls = [
        ("fib", vec![10], json!(["55"]), None),
        ("sum_mod", vec![10], json!(["20"]), None),
        ("pick", vec![2], json!(["12"]), None),
        ("pick", vec![7], json!(["99"]), None),
        ("guarded", vec![2], json!(["4"]), None),
        ("guarded", vec![9], json!(["-1"]), None),
        ("check", vec![9], json!([]), Some("9")),
        ("div_by", vec![7, 0], json!([]), Some("1000000007")),
        ("nap_loop", vec![3], json!(["3"]), None),
    ];
    let manifest = json!({
        "layout": {
            "stack_limit": layout.stack_limit,
            "top_fp": layout.top_fp,
            "status": layout.status,
            "resume_value": layout.resume_value,
        },
        "worker_offsets": { "thrown_value": bex2_abi::OS_WORKER_THROWN_VALUE_OFFSET },
        "cases": [{
            "wasm": wasm,
            "descriptor_addr": obj.descriptor_addr,
            "site_table_word": bex2_abi::PD_SITE_TABLE_ADDR,
            "site_base": bases.site_base,
            "table_size": obj.table_len + bases.table_base,
            "calls": calls.iter().map(|(f, args, _, _)| json!({
                "export": format!("__baml_fn_{}", find_root_func(&program, f).raw()),
                "args": args.iter().map(|a| json!(["i64", a.to_string()])).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        }],
    });
    let mpath = dir.path().join("manifest.json");
    std::fs::write(&mpath, manifest.to_string()).expect("write manifest");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../baml_wasm/tests/run_mir.mjs");
    let out = std::process::Command::new("node")
        .arg(&script)
        .arg(&mpath)
        .output()
        .expect("run node (version 22 or later must be on PATH)");
    assert!(
        out.status.success(),
        "node failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("node output is JSON");
    let outcomes = &v["outcomes"][0];
    let mut errors = Vec::new();
    for (i, (f, args, want, exc)) in calls.iter().enumerate() {
        let o = &outcomes[i];
        let ok =
            o.get("error").is_none() && o["results"] == *want && o["exception"].as_str() == *exc;
        if !ok {
            errors.push(format!(
                "{f}{args:?}: want {want} exception {exc:?}, got {o}"
            ));
        }
    }
    assert!(
        errors.is_empty(),
        "mock runtime mismatches:\n{}",
        errors.join("\n")
    );
    // The loop suspends once per iteration and resumes in place.
    assert_eq!(outcomes[8]["stats"]["suspends"], 3, "{}", outcomes[8]);
}
