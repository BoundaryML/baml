//! The type model, the exports and `describe`, end to end.
//!
//! Each test packs a fixture with `baml pack --native --shared`, loads the
//! library, and reads `baml_lib_describe` and the interface digest. Several
//! libraries are loaded in this one process, one initialised at a time
//! (init, read, shutdown), which `baml_lib.h` allows (dlopen RTLD_LOCAL,
//! never dlclose).
//!
//! Fixtures:
//! - `types_kinds/`: every kind `describe` writes, methods (one class in a
//!   namespace), generics, an LLM function (left out);
//! - `types_native_sdk/`: a program, with `old_describe.json`, the
//!   `describe` the previous native library gave for it (the form today's
//!   SDK runtimes were written against), and its digest under `_digest`.
//!   This library's `describe` must equal it except for the differences
//!   listed in [`OLD_DIFFERENCES`].
#![cfg(all(unix, not(target_env = "musl")))]
#![allow(
    clippy::unwrap_used,
    clippy::print_stderr,
    clippy::cast_possible_truncation,
    clippy::many_single_char_names,
    clippy::format_collect,
    clippy::doc_markdown,
    clippy::undocumented_unsafe_blocks,
    unsafe_code
)]

mod common;
mod tmpdirs;

use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    process::Command,
    sync::{Mutex, OnceLock},
};

use common::{LibResult, OK, RETURNED, arg, cat, env_path, i64b, workspace_target};
use libloading::Library;
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};

/// A packed and loaded library, with what `pack` wrote about its exports.
struct Packed {
    lib: &'static Library,
    plan: Json,
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// Packs `tests/fixtures/<dir>` (a project) once per key, with `env` set.
fn packed(key: &'static str, dir: &str, env: &[(&str, &str)]) -> &'static Packed {
    static PACKS: OnceLock<Mutex<HashMap<&'static str, &'static Packed>>> = OnceLock::new();
    let mut packs = PACKS.get_or_init(Default::default).lock().unwrap();
    if let Some(p) = packs.get(key) {
        return p;
    }
    let target = workspace_target();
    let cli = env_path("BAML_CLI", target.join("baml-cli"));
    let boundary = env_path("BAML_BOUNDARY_LIB", target.join("libbex2_boundary.a"));
    let std_dir = env_path("BAML_NATIVE_STD_LIB_DIR", target);
    let out_dir = tmpdirs::run_dir(&std::env::temp_dir(), "bex2-boundary-types-");
    let ext = if cfg!(target_os = "macos") {
        "dylib"
    } else {
        "so"
    };
    let out = out_dir.join(format!("lib{key}.{ext}"));
    let plan_path = out_dir.join(format!("{key}.plan.json"));
    let mut cmd = Command::new(&cli);
    cmd.args(["build", "--shared", "--project-dir"])
        .arg(fixture(dir))
        .arg("-o")
        .arg(&out)
        .arg("--boundary-lib")
        .arg(&boundary)
        .arg("--std-lib-dir")
        .arg(&std_dir)
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("CI", "true")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("BAML_BOUNDARY_PLAN_OUT", &plan_path)
        .env_remove("BAML_BOUNDARY_EXPORT_PACKAGES");
    for (k, v) in env {
        cmd.env(k, v);
    }
    let st = cmd.output().expect("run baml-cli");
    assert!(
        st.status.success(),
        "pack {dir} failed:\n{}",
        String::from_utf8_lossy(&st.stderr)
    );
    let plan: Json = serde_json::from_slice(&std::fs::read(&plan_path).unwrap()).unwrap();
    // SAFETY: a library we just built.
    let lib: &'static Library = Box::leak(Box::new(unsafe { Library::new(&out).unwrap() }));
    let p: &'static Packed = Box::leak(Box::new(Packed { lib, plan }));
    packs.insert(key, p);
    p
}

type InitFn = unsafe extern "C" fn(*const u8, *mut u8, usize, *mut usize) -> i32;
type CopyFn = unsafe extern "C" fn(*mut u8, usize) -> usize;
type CallSyncFn =
    unsafe extern "C" fn(u32, u64, *const u8, usize, u64, *mut u8, usize, *mut LibResult) -> i32;

/// Inits the library, runs `f` with its describe, digest and a call
/// function, shuts it down. One library is initialised at a time.
fn with_library<R>(
    p: &Packed,
    f: impl FnOnce(&Json, [u8; 32], &dyn Fn(u64, &[u8]) -> (i32, LibResult, Vec<u8>)) -> R,
) -> R {
    let _turn = common::serial();
    unsafe {
        let init: libloading::Symbol<'_, InitFn> = p.lib.get(b"baml_lib_init").unwrap();
        let shutdown: libloading::Symbol<'_, unsafe extern "C" fn()> =
            p.lib.get(b"baml_lib_shutdown").unwrap();
        let describe: libloading::Symbol<'_, CopyFn> = p.lib.get(b"baml_lib_describe").unwrap();
        let digest: libloading::Symbol<'_, CopyFn> =
            p.lib.get(b"baml_lib_interface_digest").unwrap();
        let call_sync: libloading::Symbol<'_, CallSyncFn> =
            p.lib.get(b"baml_lib_call_sync").unwrap();
        let mut err = vec![0u8; 4096];
        let mut n = 0usize;
        let rc = init(std::ptr::null(), err.as_mut_ptr(), err.len(), &raw mut n);
        assert_eq!(rc, OK, "init: {}", String::from_utf8_lossy(&err[..n]));
        let len = describe(std::ptr::null_mut(), 0);
        let mut buf = vec![0u8; len];
        describe(buf.as_mut_ptr(), buf.len());
        let d: Json = serde_json::from_slice(&buf).unwrap();
        let mut dg = [0u8; 32];
        assert_eq!(digest(dg.as_mut_ptr(), 32), 32);
        let call = |id: u64, args: &[u8]| {
            let mut out = vec![0u8; 1 << 16];
            let mut r = LibResult::default();
            let rc = call_sync(
                0,
                id,
                args.as_ptr(),
                args.len(),
                0,
                out.as_mut_ptr(),
                out.len(),
                &raw mut r,
            );
            out.truncate(r.len as usize);
            (rc, r, out)
        };
        let out = f(&d, dg, &call);
        shutdown();
        out
    }
}

fn kinds() -> &'static Packed {
    packed("kinds", "types_kinds", &[])
}

fn func<'a>(d: &'a Json, name: &str) -> &'a Json {
    d["functions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == name)
        .unwrap_or_else(|| panic!("no function {name}"))
}

fn type_id(d: &Json, qualified: &str) -> u64 {
    d["types"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["qualified_name"] == qualified)
        .unwrap_or_else(|| panic!("no type {qualified}"))["id"]
        .as_u64()
        .unwrap()
}

fn param<'a>(d: &'a Json, f: &str, i: usize) -> &'a Json {
    &func(d, f)["params"][i]["type"]
}

fn class_ref(d: &Json, q: &str) -> Json {
    let id = type_id(d, q);
    json!({"kind": "class", "id": id, "name": d["types"][id as usize]["name"]})
}

#[test]
fn every_kind_is_described() {
    with_library(kinds(), |d, _, _| {
        assert_eq!(d["format"], 5);
        // Scalars.
        let kinds: Vec<&str> = func(d, "Scalars")["params"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["type"]["kind"].as_str().unwrap())
            .collect();
        assert_eq!(kinds, ["int", "float", "bool", "string", "bigint", "bytes"]);
        assert_eq!(func(d, "Scalars")["returns"], json!({"kind": "null"}));
        // Literals, bigint literals in decimal.
        assert_eq!(
            param(d, "Literals", 0),
            &json!({"kind": "literal", "value": "x"})
        );
        assert_eq!(
            param(d, "Literals", 1),
            &json!({"kind": "literal", "value": 3})
        );
        assert_eq!(
            param(d, "Literals", 2),
            &json!({"kind": "literal", "value": true})
        );
        assert_eq!(
            param(d, "Literals", 3),
            &json!({"kind": "literal", "value": "5", "bigint": true})
        );
        assert_eq!(
            param(d, "Literals", 4),
            &json!({"kind": "literal", "value": "-7", "bigint": true})
        );
        // Containers.
        let person = class_ref(d, "Person");
        assert_eq!(
            param(d, "Containers", 1),
            &json!({"kind": "map", "key": {"kind": "string"}, "value": person})
        );
        assert_eq!(
            param(d, "Containers", 2),
            &json!({"kind": "tuple", "items": [{"kind": "int"}, {"kind": "string"}, {"kind": "bool"}]})
        );
        assert_eq!(
            param(d, "Containers", 3),
            &json!({"kind": "list", "of": {"kind": "list", "of": {"kind": "int"}}})
        );
        // Optionals and unions, flat, members in the canonical order.
        assert_eq!(
            param(d, "Optionals", 0),
            &json!({"kind": "optional", "of": {"kind": "int"}})
        );
        let isb = json!({"kind": "optional", "of": {"kind": "union", "members": [
            {"kind": "bool"}, {"kind": "int"}, {"kind": "string"}]}});
        assert_eq!(param(d, "Optionals", 1), &isb);
        assert_eq!(
            func(d, "Unions")["returns"],
            json!({"kind": "union", "members": [{"kind": "bool"}, {"kind": "int"}, {"kind": "string"}]})
        );
        let mood = type_id(d, "Mood");
        assert_eq!(
            param(d, "Unions", 1),
            &json!({"kind": "union", "members": [
                {"kind": "int"}, {"kind": "enum", "id": mood, "name": "Mood"}, person]})
        );
        // Classes with fields in order, enums with variants in order, opaque.
        let p = &d["types"][type_id(d, "Person") as usize];
        assert_eq!(p["kind"], "class");
        assert_eq!(p["type_params"], 0);
        let fields: Vec<&str> = p["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["name"].as_str().unwrap())
            .collect();
        assert_eq!(fields, ["name", "age", "nick", "tags"]);
        assert_eq!(
            d["types"][mood as usize]["variants"],
            json!(["Happy", "Sad", "Meh"])
        );
        let secret = type_id(d, "Secret");
        // A leading underscore means nothing: Secret crosses by its fields.
        assert_eq!(d["types"][secret as usize]["kind"], "class");
        // An opaque class is a class where a type names it.
        assert_eq!(param(d, "Classes", 1)["kind"], "class");
        // Throws.
        assert_eq!(func(d, "Thrower")["throws"], class_ref(d, "Boom"));
        assert_eq!(
            func(d, "ThrowsUnion")["throws"],
            json!({"kind": "union", "members": [{"kind": "string"}, class_ref(d, "Boom")]})
        );
        assert_eq!(func(d, "Scalars")["throws"], json!({"kind": "never"}));
        // Function types: whole parameter and result in full, with `exact`.
        assert_eq!(
            param(d, "Callback", 0),
            &json!({"kind": "function", "params": [{"kind": "int"}, {"kind": "string"}],
                    "returns": {"kind": "bool"}, "throws": class_ref(d, "Boom"), "exact": true})
        );
        assert_eq!(
            param(d, "Callback", 1),
            &json!({"kind": "function", "params": [person],
                    "returns": {"kind": "int"}, "throws": {"kind": "unknown"}, "exact": true})
        );
        assert_eq!(
            func(d, "MakeAdder")["returns"],
            json!({"kind": "function", "params": [{"kind": "int"}],
                   "returns": {"kind": "int"}, "throws": {"kind": "never"}, "exact": true})
        );
        // Elsewhere, format 5's plain `function`, the parts under `signature`.
        assert_eq!(
            param(d, "NestedFn", 0),
            &json!({"kind": "list", "of": {"kind": "function", "signature": {
                "params": [{"kind": "int"}], "returns": {"kind": "int"}, "throws": {"kind": "never"},
                "exact": true}}})
        );
        // Futures, handles, host values, interfaces, unknown.
        assert_eq!(
            func(d, "MakeFuture")["returns"],
            json!({"kind": "future", "of": {"kind": "int"}, "throws": {"kind": "never"}})
        );
        let duration = type_id(d, "baml.time.Duration");
        let token = type_id(d, "baml.spawn.CancelToken");
        // Duration is a plain class with a private field: it crosses by
        // its fields. CancelToken is a `rust class`: a handle.
        assert_eq!(d["types"][duration as usize]["kind"], "class");
        assert_eq!(
            d["types"][duration as usize]["fields"][0]["name"],
            "_nanoseconds"
        );
        assert_eq!(d["types"][token as usize]["kind"], "opaque");
        assert_eq!(
            func(d, "Handles")["returns"],
            class_ref(d, "baml.spawn.CancelToken")
        );
        assert_eq!(param(d, "HostValues", 0), &json!({"kind": "host_value"}));
        assert_eq!(
            d["types"][type_id(d, "baml.host.Value") as usize]["kind"],
            "host_value"
        );
        let shape = type_id(d, "Shape");
        assert_eq!(d["types"][shape as usize]["kind"], "interface");
        assert_eq!(
            param(d, "Area", 0),
            &json!({"kind": "interface", "id": shape, "name": "Shape"})
        );
        assert_eq!(param(d, "Echo", 0), &json!({"kind": "unknown"}));
        // HostCallable is a class with its five fields; the panics are listed.
        let hc = &d["types"][type_id(d, "baml.errors.HostCallable") as usize];
        assert_eq!(hc["kind"], "class");
        assert_eq!(hc["fields"].as_array().unwrap().len(), 5);
        type_id(d, "baml.panics.HostContractViolation");
        // Defaults.
        assert_eq!(func(d, "WithDefault")["params"][1]["has_default"], true);
        assert_eq!(func(d, "WithDefault")["params"][0]["has_default"], false);
    });
}

#[test]
fn methods_are_exported_with_their_class() {
    with_library(kinds(), |d, _, call| {
        let counter = type_id(d, "Counter");
        let point = type_id(d, "geo.Point");
        let zero = func(d, "Counter.zero");
        assert_eq!(zero["qualified_name"], "Counter.zero");
        assert_eq!(zero["method_of"], counter);
        assert_eq!(zero["params"], json!([]));
        let bump = func(d, "Counter.bump");
        assert_eq!(bump["params"][0]["name"], "self");
        assert_eq!(bump["params"][0]["type"], class_ref(d, "Counter"));
        // A class in a namespace: `name` is the class's qualified name and
        // the method, so two classes of one name in two namespaces keep
        // distinct methods.
        let origin = func(d, "geo.Point.origin");
        assert_eq!(origin["qualified_name"], "geo.Point.origin");
        assert_eq!(origin["method_of"], point);
        assert_eq!(func(d, "geo.Shift")["method_of"], Json::Null);
        // The root package's methods follow its free functions (other
        // packages' functions, exported by default, come after them).
        let names: Vec<&str> = d["functions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["name"].as_str().unwrap())
            .filter(|n| !n.starts_with("baml."))
            .collect();
        let first_method = names.iter().position(|n| n.contains("Counter.")).unwrap();
        assert!(
            names[first_method..]
                .iter()
                .all(|n| n.starts_with("Counter.") || n.starts_with("geo.Point."))
        );
        // And they run: `Counter { n: 5 }.bump(2)`.
        let (rc, r, out) = call(
            bump["id"].as_u64().unwrap(),
            &cat(&[arg(i64b(5)), arg(i64b(2))]),
        );
        assert_eq!(
            (rc, r.status),
            (OK, RETURNED),
            "{}",
            String::from_utf8_lossy(&out)
        );
        assert_eq!(out, i64b(7));
    });
}

#[test]
fn exported_and_left_out() {
    let p = kinds();
    with_library(p, |d, _, _| {
        let names: BTreeSet<&str> = d["functions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["name"].as_str().unwrap())
            .collect();
        let want: BTreeSet<&str> = [
            "Scalars",
            "Literals",
            "Containers",
            "Optionals",
            "Unions",
            "Classes",
            "Thrower",
            "ThrowsUnion",
            "Callback",
            "MakeAdder",
            "NestedFn",
            "MakeFuture",
            "Handles",
            "HostValues",
            "Area",
            "Echo",
            "EchoJson",
            "WithDefault",
            "Id",
            "FirstOr",
            "BoxIt",
            "Unbox",
            "SumList",
            "SumMap",
            "Sleeper",
            "geo.Shift",
            "Counter.zero",
            "Counter.bump",
            "geo.Point.origin",
            "geo.Point.norm1",
            // A method of an `implements` block.
            "<Sq as Shape>.area",
            // Every library exports these by default (DEFAULT_OTHER_PACKAGES).
            "baml.spawn.CancelToken.new",
            "baml.spawn.CancelToken.any",
            "baml.spawn.CancelToken.cancel",
            "baml.spawn.CancelToken.is_cancelled",
        ]
        .into_iter()
        .collect();
        assert_eq!(names, want);
        // LLM functions and their helpers are left out, with the reason.
        let left: Vec<(String, String)> = d["not_exported"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| {
                (
                    n["name"].as_str().unwrap().to_string(),
                    n["reason"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        let left_names: Vec<&str> = left.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            left_names,
            [
                "Llm",
                "Llm@build_request",
                "Llm@parse",
                "Llm@render_prompt",
                "Llm@spec",
                "Llm@stream"
            ]
        );
        assert!(left[0].1.contains("LLM function"), "{}", left[0].1);
        assert!(left[1].1.contains("helper"), "{}", left[1].1);
    });
    assert_eq!(p.plan["not_exported"].as_array().unwrap().len(), 6);
}

#[test]
fn other_packages_as_call_targets() {
    let expected_scalars_id = with_library(kinds(), |kd, _, _| func(kd, "Scalars")["id"].clone());
    let p = packed(
        "kinds_std",
        "types_kinds",
        &[("BAML_BOUNDARY_EXPORT_PACKAGES", "baml.spawn,baml.time")],
    );
    with_library(p, |d, _, call| {
        let new = func(d, "baml.spawn.CancelToken.new");
        assert_eq!(new["qualified_name"], "baml.spawn.CancelToken.new");
        assert_eq!(new["method_of"], type_id(d, "baml.spawn.CancelToken"));
        assert_eq!(new["returns"], class_ref(d, "baml.spawn.CancelToken"));
        let secs = func(d, "baml.time.Duration.from_seconds");
        assert_eq!(
            secs["params"][0]["type"],
            json!({"kind": "union", "members": [{"kind": "int"}, {"kind": "bigint"}]})
        );
        assert_eq!(secs["may_wait"], false);
        // Nothing outside the prefixes.
        assert!(d["functions"].as_array().unwrap().iter().all(|f| {
            let n = f["qualified_name"].as_str().unwrap();
            !n.starts_with("baml.") || n.starts_with("baml.spawn.") || n.starts_with("baml.time.")
        }));
        // The root package keeps its ids: it comes first.
        assert_eq!(func(d, "Scalars")["id"], expected_scalars_id);
        // A standard-library method runs: `Duration.from_seconds(2).to_seconds()`
        // needs a handle; `CancelToken.new()` returns one too, so
        // only check that the call is accepted and returns.
        let (rc, r, _) = call(new["id"].as_u64().unwrap(), &[]);
        assert_eq!(rc, OK);
        assert!(r.status == RETURNED || r.status == 6, "status {}", r.status);
    });
}

#[test]
fn may_wait() {
    with_library(kinds(), |d, _, _| {
        let wait = |n: &str| func(d, n)["may_wait"].as_bool().unwrap();
        // A `for` over a list or a map stays on the inline path.
        assert!(!wait("SumList"));
        assert!(!wait("SumMap"));
        // Building a closure does not wait; calling one does.
        assert!(!wait("MakeAdder"));
        assert!(wait("Callback"));
        assert!(wait("Sleeper"));
        assert!(wait("MakeFuture"));
        // An interface call follows every implementation of the method in
        // the program: `Shape.area` has one, `Sq`'s, which does not wait.
        assert!(!wait("Area"));
        assert!(!wait("Scalars"));
    });
}

#[test]
fn generics() {
    with_library(kinds(), |d, _, _| {
        let id = func(d, "Id");
        assert_eq!(id["type_params"], 1);
        assert_eq!(id["type_param_names"], json!(["T"]));
        assert_eq!(
            id["params"][0]["type"],
            json!({"kind": "erased", "type_param": 0})
        );
        assert_eq!(id["params"][0]["type_param"], 0);
        assert_eq!(id["params"][0]["generic"], true);
        assert_eq!(id["returns_type_param"], 0);
        assert_eq!(id["returns_generic"], true);
        let first = func(d, "FirstOr");
        assert_eq!(
            first["params"][0]["type"],
            json!({"kind": "list", "of": {"kind": "erased", "type_param": 0}})
        );
        assert_eq!(first["params"][0]["generic"], true);
        assert!(first["params"][0].get("type_param").is_none());
        assert_eq!(
            first["returns"],
            json!({"kind": "optional", "of": {"kind": "erased", "type_param": 0}})
        );
        // A generic class: its fields over its parameter; an instance with
        // its arguments.
        let bx = type_id(d, "Box");
        let def = &d["types"][bx as usize];
        assert_eq!(def["type_params"], 1);
        assert_eq!(
            def["fields"],
            json!([
                {"name": "value", "type": {"kind": "erased", "type_param": 0}},
                {"name": "others", "type": {"kind": "list", "of": {"kind": "erased", "type_param": 0}}}
            ])
        );
        let mut want = class_ref(d, "Box");
        want["args"] = json!([{"kind": "int"}]);
        assert_eq!(func(d, "BoxIt")["returns"], want);
        let mut unbox = class_ref(d, "Box");
        unbox["args"] = json!([{"kind": "erased", "type_param": 0}]);
        assert_eq!(func(d, "Unbox")["params"][0]["type"], unbox);
        assert_eq!(func(d, "Unbox")["returns_type_param"], 0);
        // Not generic: no marks.
        assert_eq!(func(d, "Scalars")["returns_generic"], false);
        assert!(func(d, "Scalars").get("type_param_names").is_none());
    });
}

/// The old library's definition: SHA-256 of the compact JSON without any
/// `"doc"` key (and without the top-level `"capabilities"`, which says what
/// the library supports, not what the program is).
fn digest_of(d: &Json) -> [u8; 32] {
    fn strip(v: &Json) -> Json {
        match v {
            Json::Object(m) => Json::Object(
                m.iter()
                    .filter(|(k, _)| !matches!(k.as_str(), "doc" | "_digest" | "capabilities"))
                    .map(|(k, v)| (k.clone(), strip(v)))
                    .collect(),
            ),
            Json::Array(a) => Json::Array(a.iter().map(strip).collect()),
            other => other.clone(),
        }
    }
    Sha256::digest(serde_json::to_vec(&strip(d)).unwrap()).into()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn old_describe() -> Json {
    serde_json::from_slice(&std::fs::read(fixture("types_native_sdk/old_describe.json")).unwrap())
        .unwrap()
}

#[test]
fn interface_digest() {
    // The definition reproduces the old library's own digest of its describe.
    let old = old_describe();
    assert_eq!(hex(&digest_of(&old)), old["_digest"].as_str().unwrap());
    // And the new library computes the same definition.
    with_library(kinds(), |d, dg, _| {
        assert_eq!(dg, digest_of(d));
        // Doc comments do not count.
        let mut no_docs = d.clone();
        no_docs["functions"][0]["doc"] = json!("changed");
        assert_eq!(digest_of(&no_docs), dg);
    });
}

/// Differences between the old library's `describe` and the new one for
/// the same sources, each with its reason:
/// - `collect` calls `baml.sys.collect_garbage`, an I/O builtin on this
///   base; the pack-time analysis counts it as able to wait (conservative:
///   the call runs on a worker instead of inline);
/// - `counts` iterates a list: the old library counted the `for` loop's
///   iterator calls as waiting, this one follows them to the standard
///   library's own iterator (sharpened);
/// - `default_digest`: computed from the canonicalized MIR default prologue
///   rather than the old AST token stream, so the hex hash differs from the
///   legacy fixture while still changing on any semantic default edit;
/// - `DurKeeper`, `Holder` and `baml.time.Duration`: the old library sent a
///   class with an underscore field as a handle; now only a `rust class`
///   is a handle and every other class crosses by its fields.
const OLD_DIFFERENCES: &[&str] = &[
    "fn collect.may_wait: false -> true",
    "fn counts.may_wait: true -> false",
    "fn with_default.params[1].default_digest: \"4568c718181caeac\" -> \"f98fcb29eefe5908\"",
    "type DurKeeper.fields: added [{\"name\":\"_f\",\"type\":{\"kind\":\"function\",\"signature\":{\"params\":[{\"kind\":\"int\"}],\"returns\":{\"kind\":\"class\",\"id\":\"baml.time.Duration\",\"name\":\"Duration\"},\"throws\":{\"kind\":\"never\"},\"exact\":true}}}]",
    "type DurKeeper.kind: \"opaque\" -> \"class\"",
    "type DurKeeper.type_params: added 0",
    "type Holder.fields: added [{\"name\":\"_f\",\"type\":{\"kind\":\"function\",\"signature\":{\"params\":[{\"kind\":\"int\"}],\"returns\":{\"kind\":\"int\"},\"throws\":{\"kind\":\"never\"},\"exact\":true}}}]",
    "type Holder.kind: \"opaque\" -> \"class\"",
    "type Holder.type_params: added 0",
    "type baml.panics.Todo: new",
    "type baml.time.Duration.fields: added [{\"name\":\"_nanoseconds\",\"type\":{\"kind\":\"bigint\"}}]",
    "type baml.time.Duration.kind: \"opaque\" -> \"class\"",
    "type baml.time.Duration.type_params: added 0",
    "type ids differ",
];

/// `describe` with type ids replaced by qualified names, functions keyed by
/// name and types by qualified name, so two libraries compare by meaning.
fn diff_describes(old: &Json, new: &Json) -> Vec<String> {
    fn norm(t: &Json, d: &Json) -> Json {
        match t {
            Json::Object(m) => Json::Object(
                m.iter()
                    .map(|(k, v)| {
                        let named = matches!(
                            t.get("kind").and_then(Json::as_str),
                            Some("class" | "enum" | "interface")
                        );
                        if k == "id" && named && v.is_u64() {
                            let q =
                                d["types"][v.as_u64().unwrap() as usize]["qualified_name"].clone();
                            (k.clone(), q)
                        } else {
                            (k.clone(), norm(v, d))
                        }
                    })
                    .collect(),
            ),
            Json::Array(a) => Json::Array(a.iter().map(|x| norm(x, d)).collect()),
            other => other.clone(),
        }
    }
    fn funcs(d: &Json) -> HashMap<String, Json> {
        d["functions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                let mut f = f.clone();
                f.as_object_mut().unwrap().remove("id");
                if let Some(m) = f["method_of"].as_u64() {
                    f["method_of"] = d["types"][m as usize]["qualified_name"].clone();
                }
                (f["name"].as_str().unwrap().to_string(), norm(&f, d))
            })
            .collect()
    }
    fn types(d: &Json) -> HashMap<String, Json> {
        d["types"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| {
                let mut t = t.clone();
                t.as_object_mut().unwrap().remove("id");
                (
                    t["qualified_name"].as_str().unwrap().to_string(),
                    norm(&t, d),
                )
            })
            .collect()
    }
    fn cmp(path: &str, a: &Json, b: &Json, out: &mut Vec<String>) {
        match (a, b) {
            (Json::Object(x), Json::Object(y)) => {
                let keys: BTreeSet<&String> = x.keys().chain(y.keys()).collect();
                for k in keys {
                    match (x.get(k), y.get(k)) {
                        (Some(_), None) => out.push(format!("{path}.{k}: removed")),
                        (None, Some(v)) => out.push(format!("{path}.{k}: added {v}")),
                        (Some(p), Some(q)) => cmp(&format!("{path}.{k}"), p, q, out),
                        (None, None) => {}
                    }
                }
            }
            (Json::Array(x), Json::Array(y)) if x.len() == y.len() => {
                for (i, (p, q)) in x.iter().zip(y).enumerate() {
                    cmp(&format!("{path}[{i}]"), p, q, out);
                }
            }
            _ if a != b => out.push(format!("{path}: {a} -> {b}")),
            _ => {}
        }
    }
    let mut out = Vec::new();
    let (of, nf) = (funcs(old), funcs(new));
    let names: BTreeSet<&String> = of.keys().chain(nf.keys()).collect();
    for n in names {
        match (of.get(n), nf.get(n)) {
            (Some(a), Some(b)) => cmp(&format!("fn {n}"), a, b, &mut out),
            (Some(_), None) => out.push(format!("fn {n}: missing")),
            (None, Some(_)) => out.push(format!("fn {n}: new")),
            (None, None) => {}
        }
    }
    let (ot, nt) = (types(old), types(new));
    let names: BTreeSet<&String> = ot.keys().chain(nt.keys()).collect();
    for n in names {
        match (ot.get(n), nt.get(n)) {
            (Some(a), Some(b)) => cmp(&format!("type {n}"), a, b, &mut out),
            (Some(_), None) => out.push(format!("type {n}: missing")),
            (None, Some(_)) => out.push(format!("type {n}: new")),
            (None, None) => {}
        }
    }
    // Ids: the same order of types and functions.
    let order = |d: &Json, list: &str, key: &str| -> Vec<String> {
        d[list]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x[key].as_str().unwrap().to_string())
            .collect()
    };
    if order(old, "types", "qualified_name") != order(new, "types", "qualified_name") {
        out.push("type ids differ".to_string());
    }
    if order(old, "functions", "name") != order(new, "functions", "name") {
        out.push("function ids differ".to_string());
    }
    if old["format"] != new["format"] {
        out.push("format differs".to_string());
    }
    out
}

#[test]
fn old_sources_describe_as_the_old_library() {
    // The old library exported no other package's functions.
    let p = packed(
        "native_sdk",
        "types_native_sdk",
        &[("BAML_BOUNDARY_EXPORT_PACKAGES", "none")],
    );
    let old = old_describe();
    with_library(p, |d, _, _| {
        let diffs = diff_describes(&old, d);
        assert_eq!(
            diffs, OLD_DIFFERENCES,
            "describe differs from the old library's beyond the listed differences"
        );
    });
}

#[test]
fn standard_library_coverage() {
    let p = kinds();
    let c = &p.plan["coverage"];
    let total = c["rust_functions"].as_u64().unwrap();
    let native = c["native"].as_u64().unwrap();
    let unimplemented = c["unimplemented"].as_u64().unwrap();
    eprintln!(
        "standard library: {total} `rust function`s, {native} run natively, {unimplemented} panic as unimplemented"
    );
    assert!(total > 300, "{c}");
    assert_eq!(native + unimplemented, total);
    let names: Vec<&str> = c["unimplemented_names"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_str().unwrap())
        .collect();
    assert_eq!(names.len() as u64, unimplemented);
    assert!(names.contains(&"reflect.Class.builder"), "{names:?}");
}

/// A type as `union_order.json` writes it: named types by qualified name.
fn norm(d: &Json, t: &Json) -> Json {
    match t {
        Json::Object(m) => {
            let mut out = serde_json::Map::new();
            for (k, v) in m {
                match k.as_str() {
                    "id" => {
                        let q = &d["types"][v.as_u64().unwrap() as usize]["qualified_name"];
                        out.insert("qualified_name".to_string(), q.clone());
                    }
                    "name" | "exact" | "type_param" | "generic" => {}
                    _ => {
                        out.insert(k.clone(), norm(d, v));
                    }
                }
            }
            Json::Object(out)
        }
        Json::Array(a) => Json::Array(a.iter().map(|x| norm(d, x)).collect()),
        other => other.clone(),
    }
}

/// `tests/fixtures/union_order.json`: each union, written in reverse as the
/// type argument of `Id<T>`, comes back from `baml_lib_instantiate` with its
/// members in the canonical order the file lists (README, Union member
/// numbers). A generator that computes the order itself runs the same file.
#[test]
fn union_members_follow_the_canonical_order() {
    type InstFn =
        unsafe extern "C" fn(u64, *const u8, usize, *mut u64, *mut u8, usize, *mut usize) -> i32;
    let file: Json =
        serde_json::from_slice(&std::fs::read(fixture("union_order.json")).unwrap()).unwrap();
    let p = kinds();
    // SAFETY: the signature of `baml_lib.h`.
    let inst: InstFn = unsafe { *p.lib.get(b"baml_lib_instantiate").unwrap() };
    with_library(p, |d, _, _| {
        let id = func(d, "Id")["id"].as_u64().unwrap();
        for case in file["cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let members = case["members"].as_array().unwrap();
            let reversed: Vec<Json> = members.iter().rev().cloned().collect();
            let arg = json!([{"kind": "union", "members": reversed}]).to_string();
            let mut derived = 0u64;
            let mut out = vec![0u8; 1 << 16];
            let mut n = 0usize;
            // SAFETY: valid buffers of the given lengths.
            let rc = unsafe {
                inst(
                    id,
                    arg.as_ptr(),
                    arg.len(),
                    &raw mut derived,
                    out.as_mut_ptr(),
                    out.len(),
                    &raw mut n,
                )
            };
            let text = String::from_utf8_lossy(&out[..n.min(out.len())]).into_owned();
            assert_eq!(rc, OK, "{name}: {text}");
            let entry: Json = serde_json::from_str(&text).unwrap();
            let got = norm(d, &entry["params"][0]["type"]);
            let want = norm(d, &json!({"kind": "union", "members": members}));
            assert_eq!(got, want, "{name}");
        }
    });
}
