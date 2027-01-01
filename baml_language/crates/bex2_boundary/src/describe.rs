//! `baml_lib_describe` JSON and the interface digest.
//!
//! Input: [`Program`]. Output: the JSON of `baml_lib.h` (format 5) and its
//! digest.
//!
//! What the SDK runtimes read is written in the form they expect (the same
//! keys, kinds and nesting). What the library knows beyond that is added
//! only as keys those runtimes ignore:
//!
//! | Where | Format 5 | Added |
//! |---|---|---|
//! | function type, whole parameter or result | `params`, `returns`, `throws`, `exact` | |
//! | function type, anywhere else | `{"kind": "function"}` | `signature: {params, returns, throws, exact}` |
//! | future | `{"kind": "future"}` | `of`, `throws` |
//! | interface | `{"kind": "interface", "name"}` | `id` |
//! | type parameter | `{"kind": "erased"}` | `type_param: i` |
//! | instantiated generic class | `{"kind": "class", "id", "name"}` | `args` |
//! | enum variant type | `{"kind": "enum", "id", "name"}` | `variant` |
//! | recursive alias | unrolled body (self-refs `{"kind": "unknown"}`) | `alias` (qualified name, on expanded body and self-ref) |
//! | function | | `type_param_names` (generic only) |
//! | top level | | `not_exported: [{name, reason}]` |
//!
//! (The SDK runtimes key a nested function type as plain `function`; giving
//! it `params` there would change the key they match generated code by.)

use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};

use crate::program::{Function, Lit, Program, Ty, TypeKind};

pub const FORMAT: u32 = 7;

pub fn describe(program: &Program) -> Json {
    let functions: Vec<Json> = program
        .functions
        .iter()
        .enumerate()
        .map(|(id, f)| function_json(program, id, f))
        .collect();
    let types: Vec<Json> = program
        .types
        .iter()
        .enumerate()
        .map(|(id, t)| {
            let mut j = json!({
                "id": id,
                "name": t.name,
                "qualified_name": t.qualified_name,
            });
            match &t.kind {
                TypeKind::Class {
                    fields,
                    constructible,
                    ..
                } => {
                    j["kind"] = json!("class");
                    j["type_params"] = json!(t.type_params);
                    if !constructible {
                        j["constructible"] = json!(false);
                    }
                    j["fields"] = fields
                        .iter()
                        .map(|f| json!({"name": f.name, "type": ty_json(program, &f.ty)}))
                        .collect();
                }
                TypeKind::Enum { variants } => {
                    j["kind"] = json!("enum");
                    j["variants"] = json!(variants);
                }
                TypeKind::Opaque => j["kind"] = json!("opaque"),
                TypeKind::Interface { fields } => {
                    j["kind"] = json!("interface");
                    if t.type_params > 0 {
                        j["type_params"] = json!(t.type_params);
                    }
                    if !fields.is_empty() {
                        j["fields"] = fields
                            .iter()
                            .map(|f| json!({"name": f.name, "type": ty_json(program, &f.ty)}))
                            .collect();
                    }
                }
                TypeKind::HostValue => j["kind"] = json!("host_value"),
            }
            j
        })
        .collect();
    let mut out = json!({"format": FORMAT, "functions": functions, "types": types});
    if !program.not_exported.is_empty() {
        out["not_exported"] = program
            .not_exported
            .iter()
            .map(|n| json!({"name": n.name, "reason": n.reason}))
            .collect();
    }
    out
}

pub fn function_json(program: &Program, id: usize, f: &Function) -> Json {
    let params: Vec<Json> = f
        .params
        .iter()
        .map(|p| {
            let mut j = json!({
                "name": p.name,
                "type": whole_json(program, &p.ty),
                "has_default": p.has_default,
            });
            if let Some(d) = p.default_digest {
                j["default_digest"] = json!(format!("{d:016x}"));
            }
            add_type_param_mark(&mut j, &p.ty);
            j
        })
        .collect();
    let mut j = json!({
        "id": id,
        "name": f.name,
        "qualified_name": f.qualified_name,
        "doc": f.doc,
        "params": params,
        "returns": whole_json(program, &f.returns),
        "throws": ty_json(program, &f.throws),
        "type_params": f.type_params,
        "method_of": f.method_of,
        "may_wait": f.may_wait,
    });
    let mut marks = json!({});
    add_type_param_mark(&mut marks, &f.returns);
    if let Some(i) = marks.get("type_param") {
        j["returns_type_param"] = i.clone();
    }
    j["returns_generic"] = Json::Bool(marks.get("generic").is_some());
    if f.type_params > 0 {
        j["type_param_names"] = json!(f.type_param_names);
    }
    // A method of an `implements` block: its parts, so no SDK parses the
    // name (`<Class as Interface>.method`).
    if let Some(i) = &f.implements {
        let mut iface = ty_json(program, &i.interface);
        iface["args"] = Json::Array(i.args.iter().map(|t| ty_json(program, t)).collect());
        j["class"] = json!(f.method_of);
        j["method"] = json!(i.method);
        j["interface"] = iface;
        if i.default {
            j["default"] = Json::Bool(true);
        }
    }
    if let Some(vm) = &f.virtual_method {
        j["virtual_interface"] = json!({
            "kind": "interface",
            "id": vm.iface_id,
            "name": program.type_def(vm.iface_id).name,
        });
        j["method"] = json!(vm.method);
        j["method_idx"] = json!(vm.method_idx);
    }
    j
}

/// `"type_param": i` (the whole type is type parameter `i`) and/or
/// `"generic": true` (a type parameter is somewhere in it), as format 5.
fn add_type_param_mark(j: &mut Json, ty: &Ty) {
    if let Ty::TypeParam(i) = ty {
        j["type_param"] = json!(i);
        j["generic"] = Json::Bool(true);
    } else if mentions_type_param(ty) {
        j["generic"] = Json::Bool(true);
    }
}

fn mentions_type_param(t: &Ty) -> bool {
    match t {
        Ty::TypeParam(_) => true,
        Ty::List(i) | Ty::Optional(i) | Ty::Alias(_, i) => mentions_type_param(i),
        Ty::Map(k, v) | Ty::Future(k, v) => mentions_type_param(k) || mentions_type_param(v),
        Ty::Tuple(ts) | Ty::Union(ts) | Ty::Generic(_, ts) => ts.iter().any(mentions_type_param),
        Ty::Interface(_, args, assoc) => {
            args.iter().any(mentions_type_param)
                || assoc.iter().any(|(_, t)| mentions_type_param(t))
        }
        Ty::Function(f) => {
            f.params.iter().any(mentions_type_param)
                || mentions_type_param(&f.ret)
                || mentions_type_param(&f.throws)
        }
        _ => false,
    }
}

/// The type of a whole parameter or result: a function type in full,
/// `{"kind": "function", "params", "returns", "throws", "exact"}`.
pub fn whole_json(program: &Program, ty: &Ty) -> Json {
    match ty {
        Ty::Function(f) => json!({
            "kind": "function",
            "params": f.params.iter().map(|t| ty_json(program, t)).collect::<Vec<_>>(),
            "returns": ty_json(program, &f.ret),
            "throws": ty_json(program, &f.throws),
            "exact": f.exact(),
        }),
        other => ty_json(program, other),
    }
}

pub fn ty_json(program: &Program, ty: &Ty) -> Json {
    ty_json_inner(program, ty, false)
}

/// The description of a `reflect.Type` value: the form `ty_json` writes and
/// `baml_lib_instantiate` reads, except that a recursive alias is named
/// (`{"kind": "alias", "qualified_name"}`), not unrolled, so the type comes
/// back as the alias. Classes and enums carry their id and name.
pub fn type_value_json(program: &Program, ty: &Ty) -> Json {
    ty_json_inner(program, ty, true)
}

fn ty_json_inner(program: &Program, ty: &Ty, keep_alias: bool) -> Json {
    let named =
        |kind: &str, id: u32| json!({"kind": kind, "id": id, "name": program.type_def(id).name});
    match ty {
        Ty::Null => json!({"kind": "null"}),
        Ty::Bool => json!({"kind": "bool"}),
        Ty::Int => json!({"kind": "int"}),
        Ty::Float => json!({"kind": "float"}),
        Ty::String => json!({"kind": "string"}),
        Ty::Bytes => json!({"kind": "bytes"}),
        Ty::Bigint => json!({"kind": "bigint"}),
        Ty::Literal(l) => match l {
            Lit::Int(i) => json!({"kind": "literal", "value": i}),
            Lit::Bigint(b) => json!({"kind": "literal", "value": b, "bigint": true}),
            Lit::Float(f) => json!({"kind": "literal", "value": f.parse::<f64>().unwrap_or(0.0)}),
            Lit::String(s) => json!({"kind": "literal", "value": &**s}),
            Lit::Bool(b) => json!({"kind": "literal", "value": b}),
        },
        // An opaque class is a class where a type names it; the type list
        // says `"kind": "opaque"`.
        Ty::Class(id) | Ty::Opaque(id) => named("class", *id),
        Ty::Generic(id, args) => {
            let mut j = named("class", *id);
            j["args"] = args
                .iter()
                .map(|t| ty_json_inner(program, t, keep_alias))
                .collect();
            j
        }
        Ty::Enum(id) => named("enum", *id),
        Ty::EnumVariant(id, v) => {
            let mut j = named("enum", *id);
            j["variant"] = json!(v);
            j
        }
        Ty::Interface(id, args, assoc) => {
            let mut j = named("interface", *id);
            if !args.is_empty() {
                j["args"] = args
                    .iter()
                    .map(|t| ty_json_inner(program, t, keep_alias))
                    .collect();
            }
            if !assoc.is_empty() {
                j["associated_types"] = assoc
                    .iter()
                    .map(|(n, t)| json!([n, ty_json_inner(program, t, keep_alias)]))
                    .collect();
            }
            j
        }
        Ty::List(t) => json!({"kind": "list", "of": ty_json_inner(program, t, keep_alias)}),
        Ty::Map(k, v) => {
            json!({"kind": "map", "key": ty_json_inner(program, k, keep_alias), "value": ty_json_inner(program, v, keep_alias)})
        }
        Ty::Tuple(items) => {
            json!({"kind": "tuple", "items": items.iter().map(|t| ty_json_inner(program, t, keep_alias)).collect::<Vec<_>>()})
        }
        Ty::Optional(t) => json!({"kind": "optional", "of": ty_json_inner(program, t, keep_alias)}),
        // Members in their canonical order: a member's number on the wire
        // is its position here.
        Ty::Union(ms) => {
            let members: Vec<Json> = program
                .canonical_order(ms)
                .into_iter()
                .map(|i| ty_json_inner(program, &ms[i], keep_alias))
                .collect();
            json!({"kind": "union", "members": members})
        }
        // A function value here is issued under this type, so `exact` says
        // whether a host can call it (README, "Handles").
        Ty::Function(f) => json!({
            "kind": "function",
            "signature": {
                "params": f.params.iter().map(|t| ty_json_inner(program, t, keep_alias)).collect::<Vec<_>>(),
                "returns": ty_json_inner(program, &f.ret, keep_alias),
                "throws": ty_json_inner(program, &f.throws, keep_alias),
                "exact": f.exact(),
            },
        }),
        Ty::Future(v, e) => {
            json!({"kind": "future", "of": ty_json_inner(program, v, keep_alias), "throws": ty_json_inner(program, e, keep_alias)})
        }
        Ty::HostValue => json!({"kind": "host_value"}),
        Ty::Unknown => json!({"kind": "unknown"}),
        Ty::Never => json!({"kind": "never"}),
        Ty::Erased | Ty::Projection(..) => json!({"kind": "erased"}),
        Ty::TypeParam(i) => json!({"kind": "erased", "type_param": i}),
        Ty::Type => json!({"kind": "type"}),
        // A recursive alias as the export table has it: unrolled once,
        // `unknown` at its self-references.
        // A `reflect.Type` value keeps a recursive alias by name (the form
        // `ty_from_describe` reads back); elsewhere it is unrolled once.
        Ty::Alias(i, _) | Ty::AliasRef(i) if keep_alias => {
            json!({"kind": "alias", "qualified_name": program.alias_name(*i)})
        }
        Ty::Alias(i, body) => {
            let mut j = ty_json_inner(program, body, false);
            if let Some(obj) = j.as_object_mut() {
                obj.insert("alias".to_string(), json!(program.alias_name(*i)));
            }
            j
        }
        Ty::AliasRef(i) => json!({"kind": "unknown", "alias": program.alias_name(*i)}),
    }
}

/// Stable digest of everything a host relies on: the `describe` document
/// without its doc comments (ids, names, types, field order, defaults,
/// flags): SHA-256 of the compact JSON with every `"doc"` key removed, at
/// any depth.
pub fn interface_digest(describe: &Json) -> [u8; 32] {
    fn strip(v: &Json) -> Json {
        match v {
            Json::Object(m) => Json::Object(
                m.iter()
                    .filter(|(k, _)| k.as_str() != "doc")
                    .map(|(k, v)| (k.clone(), strip(v)))
                    .collect(),
            ),
            Json::Array(a) => Json::Array(a.iter().map(strip).collect()),
            other => other.clone(),
        }
    }
    let canonical = serde_json::to_vec(&strip(describe)).unwrap_or_default();
    Sha256::digest(&canonical).into()
}
