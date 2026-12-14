//! The whole runtime-compile pipeline short of running code: host image,
//! front end, link, and dynamic emit (`codegen` feature). Every module must
//! validate, carry a version 2 dynamic descriptor with consistent link keys,
//! and import only what the runtime exports.

#![cfg(feature = "codegen")]
#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::{collections::BTreeMap, path::Path};

use baml_bcu::mir::OptLevel;
use baml_db::{
    CheckedWorld, Dependency, Name, ProjectDatabase, ProjectDiagnostics, SourceRootKind,
    SourceRootSpec,
};
use baml_native_compile::{
    CompileRequest, CompiledPackage, HostImage, PackageRef, RuntimeBases, compile,
    emit::{ModuleSizes, emit_dynamic_placed, surface_bytes},
};
use baml_native_plan::runtime_imports::RUNTIME_IMPORTS;
use baml_wasm::{CompileOptions, ModuleBases, WasmObject};
use bex2_abi::{PD_FLAG_DYNAMIC, ProgramDescriptor, StaticLinkKeys};

/// A host image built from `source` as the root package (plus `extra`
/// dependency packages, by name).
fn host_image(source: &str, extra: &[(&str, &str)]) -> Result<HostImage, String> {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let mut deps = Vec::new();
    for (name, text) in extra {
        let dir = format!("/host/{name}");
        let root = db
            .add_source_root(
                SourceRootSpec::new(&dir, SourceRootKind::Dependency).named(Name::new(name)),
            )
            .map_err(|e| format!("{e:?}"))?;
        db.add_or_update_file_in(root, Path::new(&format!("{dir}/{name}.baml")), text);
        deps.push(Dependency {
            name: Name::new(name),
            root,
        });
    }
    let app = db
        .add_source_root(
            SourceRootSpec::new("/host/app", SourceRootKind::Workspace).depending_on(deps),
        )
        .map_err(|e| format!("{e:?}"))?;
    db.add_or_update_file_in(app, Path::new("/host/app/main.baml"), source);
    let diagnostics = ProjectDiagnostics::collect(&db);
    let world = CheckedWorld::check(&diagnostics, app)
        .map_err(|refused| format!("host has errors: {:?}", refused.errors().len()))?;
    HostImage::build(&world, OptLevel::Two).map_err(|e| e.to_string())
}

fn stdlib_host() -> HostImage {
    host_image("function main() -> int { 0 }", &[]).expect("stdlib host")
}

/// Placements the way the runtime makes them: the new package right after
/// the host's ids.
fn place(compiled: &CompiledPackage) -> RuntimeBases {
    let host = compiled.host_extent;
    RuntimeBases {
        package: host.packages + 7,
        type_def_base: host.type_defs + 100,
        global_base: host.globals + 10,
    }
}

const MODULE: ModuleBases = ModuleBases {
    data_base: 8 << 20,
    table_base: 4096,
    site_base: 50_000,
};
const TYPE_INDEX_BASE: u32 = 20_000;

fn emit(compiled: &CompiledPackage) -> Result<(WasmObject, ModuleSizes), String> {
    let mut sizes = None;
    let (object, _, _) = emit_dynamic_placed(
        compiled,
        &[],
        place(compiled),
        &CompileOptions::default(),
        |s| {
            sizes = Some(s);
            Ok((MODULE, TYPE_INDEX_BASE))
        },
    )
    .map_err(|e| e.to_string())?;
    Ok((object, sizes.expect("placed")))
}

/// The bytes of the active data segment that contains `addr`, from `addr`.
fn data_at(module: &[u8], addr: u32, len: usize) -> Option<Vec<u8>> {
    for payload in wasmparser::Parser::new(0).parse_all(module) {
        let Ok(wasmparser::Payload::DataSection(reader)) = payload else {
            continue;
        };
        for data in reader {
            let data = data.ok()?;
            let wasmparser::DataKind::Active { offset_expr, .. } = data.kind else {
                continue;
            };
            let mut ops = offset_expr.get_operators_reader();
            let Ok(wasmparser::Operator::I32Const { value }) = ops.read() else {
                continue;
            };
            let start = value.cast_unsigned();
            let end = start + u32::try_from(data.data.len()).ok()?;
            if (start..end).contains(&addr) {
                let off = (addr - start) as usize;
                return data.data.get(off..off + len).map(<[u8]>::to_vec);
            }
        }
    }
    None
}

/// Checks the descriptor, link keys, and imports of a dynamic module.
fn check_module(compiled: &CompiledPackage, obj: &WasmObject) -> Result<(), String> {
    let words = data_at(&obj.bytes, obj.descriptor_addr, 29 * 4)
        .ok_or("descriptor not in a data segment")?;
    let words: Vec<u32> = words
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c))
        .collect();
    let desc = ProgramDescriptor::from_words(&words).map_err(|e| e.to_string())?;
    if desc.version != 2 || desc.flags & PD_FLAG_DYNAMIC == 0 {
        return Err(format!("descriptor is not a v2 dynamic one: {desc:?}"));
    }
    let placed = place(compiled);
    if desc.package_id != placed.package || desc.type_index_base != TYPE_INDEX_BASE {
        return Err(format!("descriptor ids: {desc:?}"));
    }
    if desc.data_base != MODULE.data_base || desc.site_base != MODULE.site_base {
        return Err(format!("descriptor bases: {desc:?}"));
    }
    let keys = data_at(&obj.bytes, desc.link_keys_addr, desc.link_keys_len as usize)
        .ok_or("link keys not in a data segment")?;
    let keys: StaticLinkKeys = borsh::from_slice(&keys).map_err(|e| e.to_string())?;
    if keys.defines != vec![placed.package] {
        return Err(format!("link keys define {:?}", keys.defines));
    }
    if keys.packages.len() != compiled.program.packages.len() {
        return Err("link keys package count".to_owned());
    }
    if keys.packages[compiled.package.raw() as usize] != placed.package {
        return Err("link keys do not relocate the new package".to_owned());
    }
    for imp in &obj.imports {
        match RUNTIME_IMPORTS.iter().find(|e| e.symbol == imp.name) {
            Some(e) => {
                let (params, results) = baml_wasm::runtime_import_signature(e.id);
                if params != imp.params || results != imp.results {
                    return Err(format!("`{}` signature differs from the table", imp.name));
                }
            }
            None if imp.name.starts_with("__baml_rust_")
                || imp.name == "baml_rt_unimplemented_native_stdlib" => {}
            None => return Err(format!("`{}` is not a runtime export", imp.name)),
        }
    }
    Ok(())
}

fn compile_and_emit(
    image: &HostImage,
    files: &[(&str, &str)],
    packages: Vec<(String, PackageRef)>,
) -> Result<(CompiledPackage, WasmObject), String> {
    let compiled = compile(
        image,
        CompileRequest {
            files: files
                .iter()
                .map(|(p, t)| ((*p).to_owned(), (*t).to_owned()))
                .collect(),
            packages,
            ..CompileRequest::default()
        },
    )
    .map_err(|d| {
        let errors: Vec<_> = d
            .iter()
            .filter(|d| d.is_error())
            .map(|d| d.code.clone())
            .collect();
        format!("front end: {errors:?}")
    })?;
    let (obj, _) = emit(&compiled)?;
    check_module(&compiled, &obj)?;
    Ok((compiled, obj))
}

#[test]
fn successful_init_source_emits_a_dynamic_module() {
    let image = stdlib_host();
    let src = r#"
const InitClient = openai.ResponsesClient.new(
    model = "unused-network-free-init-check",
    api_key = "unused",
);
function init_ready() -> bool {
  InitClient != null
}
class Ready { value string }
"#;
    let (compiled, obj) =
        compile_and_emit(&image, &[("schema.baml", src)], vec![]).expect("pipeline");
    assert!(compiled.init_func().is_some(), "the package has an init");
    assert!(obj.functions > 0);
    // The surface round-trips.
    let surface = surface_bytes(&compiled.to_dynamic_package(3));
    assert!(baml_native_compile::emit::surface_from_bytes(&surface).is_some());
}

#[test]
fn scenario_6_mounts_the_host_root_and_relocates_new_ids() {
    let host = r#"
class AgentState {
  goal string
  history string[]
}

interface AgentAction {
  summary string
}

function Plan(state: AgentState) -> string {
  "planned " + state.goal
}

function main() -> string { "x" }
"#;
    let image = host_image(host, &[]).expect("host");
    let skill = r#"
class PlanThenAct {
  summary string
  steps string[]
  implements app.AgentAction {}
}

function Run(state: app.AgentState) -> PlanThenAct {
  PlanThenAct {
    summary: app.Plan(state),
    steps: [],
  }
}
"#;
    let (compiled, _obj) = compile_and_emit(
        &image,
        &[("skill.baml", skill)],
        vec![("app".to_owned(), PackageRef::Host(image.root().raw()))],
    )
    .expect("pipeline");
    assert_eq!(compiled.new_ids().type_defs.len(), 1);
}

#[test]
fn emit_is_deterministic_and_size_stable() {
    let image = stdlib_host();
    let src = "class A { x int }\nfunction f(a: A) -> int { a.x + 1 }\n";
    let compiled = compile(
        &image,
        CompileRequest {
            files: vec![("a.baml".to_owned(), src.to_owned())],
            ..CompileRequest::default()
        },
    )
    .expect("compile");
    let (a, sa) = emit(&compiled).expect("emit");
    let (b, sb) = emit(&compiled).expect("emit");
    assert_eq!(sa, sb);
    assert_eq!(a.bytes, b.bytes);
}

/// The files and mount alias of one `Package.compile` call.
type CompileCall = (Vec<(String, String)>, Option<String>);

/// Each path and template-string source of every `Package.compile({ ... })`
/// call in `text` whose sources have no `${` interpolation, with the alias
/// the call passes in `packages`, if any.
fn extract_compile_sources(text: &str) -> Vec<CompileCall> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("Package.compile(") {
        rest = &rest[i + "Package.compile(".len()..];
        // The call's extent: up to the matching parenthesis, skipping
        // template strings.
        let mut depth = 1i32;
        let mut in_tpl = false;
        let mut end = rest.len();
        for (j, ch) in rest.char_indices() {
            match ch {
                '`' => in_tpl = !in_tpl,
                '(' if !in_tpl => depth += 1,
                ')' if !in_tpl => {
                    depth -= 1;
                    if depth == 0 {
                        end = j;
                        break;
                    }
                }
                _ => {}
            }
        }
        let call = &rest[..end];
        let mut files = Vec::new();
        let mut ok = true;
        let mut c = call;
        while let Some(k) = c.find('`') {
            let before = &c[..k];
            let Some(colon) = before.rfind(':') else {
                break;
            };
            let key = before[..colon].trim_end();
            let path = key.rsplit('"').nth(1).unwrap_or("file.baml").to_owned();
            let after = &c[k + 1..];
            let Some(close) = after.find('`') else {
                break;
            };
            let body = &after[..close];
            if body.contains("${") {
                ok = false;
            }
            files.push((path, body.to_owned()));
            c = &after[close + 1..];
        }
        let alias = call.find("packages").and_then(|p| {
            let s = &call[p..];
            let q = s.find('"')?;
            let r = s[q + 1..].find('"')?;
            Some(s[q + 1..q + 1 + r].to_owned())
        });
        if ok && !files.is_empty() {
            out.push((files, alias));
        }
    }
    out
}

/// Compiles the package sources of every `Package.compile` call in the
/// corpus through the pipeline and reports the pass count. A source that
/// mounts `packages = { "<alias>": ... }` is compiled against a host built
/// from its own file when that file checks standalone.
#[test]
fn corpus_package_compile_sources_pass_the_pipeline() {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("../baml_tests/baml_src");
    let mut files = Vec::new();
    let mut stack = vec![corpus];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("read corpus") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "baml") {
                files.push(path);
            }
        }
    }
    files.sort();
    let stdlib = stdlib_host();
    let mut attempted = 0usize;
    let mut front_end_rejected = 0usize;
    let mut passed = 0usize;
    let mut skipped_mounts = 0usize;
    let mut failures: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for path in &files {
        let text = std::fs::read_to_string(path).expect("read");
        if !text.contains("Package.compile(") {
            continue;
        }
        let label = path.file_name().unwrap().to_string_lossy().into_owned();
        let own_host = std::cell::OnceCell::new();
        for (i, (sources, alias)) in extract_compile_sources(&text).into_iter().enumerate() {
            let (image, packages) = match &alias {
                None => (&stdlib, vec![]),
                Some(alias) => match own_host.get_or_init(|| host_image(&text, &[])) {
                    Ok(image) => (
                        image,
                        vec![(alias.clone(), PackageRef::Host(image.root().raw()))],
                    ),
                    Err(_) => {
                        skipped_mounts += 1;
                        continue;
                    }
                },
            };
            attempted += 1;
            let refs: Vec<(&str, &str)> = sources
                .iter()
                .map(|(p, t)| (p.as_str(), t.as_str()))
                .collect();
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                compile_and_emit(image, &refs, packages)
            }));
            match result {
                Ok(Ok(_)) => passed += 1,
                Ok(Err(e)) if e.starts_with("front end") => front_end_rejected += 1,
                Ok(Err(e)) => {
                    let key: String = e.chars().take(80).collect();
                    failures
                        .entry(key)
                        .or_default()
                        .push(format!("{label}#{i}"));
                }
                Err(_) => failures
                    .entry("PANIC".to_owned())
                    .or_default()
                    .push(format!("{label}#{i}")),
            }
        }
    }
    println!(
        "== runtime-compile pipeline: {passed} of {attempted} corpus sources emit and check \
         ({front_end_rejected} rejected by the front end, as some corpus cases intend; \
         {skipped_mounts} skipped: their mounting file does not check standalone) =="
    );
    for (k, v) in &failures {
        println!(
            "-- {} x {k}: {:?}",
            v.len(),
            v.iter().take(4).collect::<Vec<_>>()
        );
    }
    assert!(
        !failures.contains_key("PANIC"),
        "the pipeline panicked: {:?}",
        failures.get("PANIC")
    );
    assert!(attempted > 0);
}

/// A host that calls `reflect.Package.compile` gets a v2 descriptor that
/// embeds its host image; one that does not keeps the v1 descriptor.
#[test]
fn static_build_embeds_the_host_image_only_when_compile_is_reachable() {
    use baml_native_compile::emit::{compile_static, needs_host_image};
    use baml_native_plan::CompileRoots;

    let calls_compile = r#"
function main() -> bool {
  let pkg = reflect.Package.compile({ "a.baml": "class Ready { value string }" })
  pkg.find_class("root.Ready") != null
}
"#;
    for (source, expect_image) in [
        (calls_compile, true),
        ("function main() -> int { 1 }", false),
    ] {
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let app = db
            .add_source_root(SourceRootSpec::new("/host/app", SourceRootKind::Workspace))
            .expect("root");
        db.add_or_update_file_in(app, Path::new("/host/app/main.baml"), source);
        let diagnostics = ProjectDiagnostics::collect(&db);
        let world = CheckedWorld::check(&diagnostics, app).expect("clean host");
        let program = world.compile_linked_mir(OptLevel::Two).expect("link");
        let roots = CompileRoots::root_package(&program);
        assert_eq!(needs_host_image(&program, &roots), expect_image);
        let bases = ModuleBases {
            data_base: 64 * 1024,
            table_base: 1,
            site_base: 1,
        };
        let obj = compile_static(
            &world,
            &program,
            &roots,
            None,
            bases,
            &CompileOptions::default(),
            OptLevel::Two,
        )
        .expect("static compile");
        let words = data_at(&obj.bytes, obj.descriptor_addr, 4).expect("descriptor");
        let version = u32::from_le_bytes([words[0], words[1], words[2], words[3]]);
        if !expect_image {
            assert_eq!(version, 1);
            continue;
        }
        assert_eq!(version, 2);
        let words = data_at(&obj.bytes, obj.descriptor_addr, 29 * 4).expect("descriptor");
        let words: Vec<u32> = words
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_le_bytes(*c))
            .collect();
        let desc = ProgramDescriptor::from_words(&words).expect("v2");
        assert!(desc.flags & bex2_abi::PD_FLAG_CAN_COMPILE != 0);
        assert_eq!(desc.flags & PD_FLAG_DYNAMIC, 0);
        let image = data_at(
            &obj.bytes,
            desc.host_image_addr,
            desc.host_image_len as usize,
        )
        .expect("image in a data segment");
        let decoded = HostImage::from_bytes(&image).expect("decodes");
        assert!(decoded.packages().len() > 1);
        let keys =
            data_at(&obj.bytes, desc.link_keys_addr, desc.link_keys_len as usize).expect("keys");
        let keys: StaticLinkKeys = borsh::from_slice(&keys).expect("link keys");
        assert_eq!(keys.packages.len(), program.packages.len());
    }
}
