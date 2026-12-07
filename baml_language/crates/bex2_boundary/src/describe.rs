//! `baml_lib_describe` JSON and the interface digest.
//!
//! **Seam.** Track A owns this file. Input: [`Program`]. Output: the JSON of
//! `baml_lib.h` (format 5) and its digest.

use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};

use crate::program::{Lit, Program, Ty, TypeKind};

pub const FORMAT: u32 = 5;

pub fn describe(program: &Program) -> Json {
    let functions: Vec<Json> = program
        .functions
        .iter()
        .enumerate()
        .map(|(id, f)| {
            json!({
                "id": id,
                "name": f.name,
                "qualified_name": f.qualified_name,
                "doc": f.doc,
                "params": f.params.iter().map(|p| json!({
                    "name": p.name,
                    "type": ty_json(program, &p.ty),
                    "has_default": p.has_default,
                })).collect::<Vec<_>>(),
                "returns": ty_json(program, &f.returns),
                "throws": ty_json(program, &f.throws),
                "type_params": f.type_params,
                "method_of": f.method_of,
                "may_wait": f.may_wait,
            })
        })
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
                TypeKind::Class { fields } => {
                    j["kind"] = json!("class");
                    j["type_params"] = json!(t.type_params);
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
                TypeKind::Interface => j["kind"] = json!("interface"),
                TypeKind::HostValue => j["kind"] = json!("host_value"),
            }
            j
        })
        .collect();
    json!({"format": FORMAT, "functions": functions, "types": types})
}

pub fn ty_json(program: &Program, ty: &Ty) -> Json {
    let named =
        |kind: &str, id: u32| json!({"kind": kind, "id": id, "name": program.type_def(id).name});
    match ty {
        Ty::Null => json!({"kind": "null"}),
        Ty::Bool => json!({"kind": "bool"}),
        Ty::Int => json!({"kind": "int"}),
        Ty::Float => json!({"kind": "float"}),
        Ty::String => json!({"kind": "string"}),
        Ty::Bytes => json!({"kind": "uint8array"}),
        Ty::Bigint => json!({"kind": "bigint"}),
        Ty::Literal(l) => match l {
            Lit::Int(i) => json!({"kind": "literal", "value": i}),
            Lit::Bigint(b) => json!({"kind": "literal", "value": b, "bigint": true}),
            Lit::Float(f) => json!({"kind": "literal", "value": f.parse::<f64>().unwrap_or(0.0)}),
            Lit::String(s) => json!({"kind": "literal", "value": s}),
            Lit::Bool(b) => json!({"kind": "literal", "value": b}),
        },
        Ty::Class(id) => named("class", *id),
        Ty::Opaque(id) => named("opaque", *id),
        Ty::Enum(id) => named("enum", *id),
        Ty::EnumVariant(id, v) => {
            let mut j = named("enum", *id);
            j["variant"] = json!(v);
            j
        }
        Ty::Interface(id) => named("interface", *id),
        Ty::List(t) => json!({"kind": "list", "of": ty_json(program, t)}),
        Ty::Map(k, v) => {
            json!({"kind": "map", "key": ty_json(program, k), "value": ty_json(program, v)})
        }
        Ty::Tuple(items) => {
            json!({"kind": "tuple", "items": items.iter().map(|t| ty_json(program, t)).collect::<Vec<_>>()})
        }
        Ty::Optional(t) => json!({"kind": "optional", "of": ty_json(program, t)}),
        Ty::Union(ms) => {
            json!({"kind": "union", "members": ms.iter().map(|t| ty_json(program, t)).collect::<Vec<_>>()})
        }
        Ty::Function(f) => json!({
            "kind": "function",
            "params": f.params.iter().map(|t| ty_json(program, t)).collect::<Vec<_>>(),
            "returns": ty_json(program, &f.ret),
            "throws": ty_json(program, &f.throws),
        }),
        Ty::Future(v, e) => {
            json!({"kind": "future", "of": ty_json(program, v), "throws": ty_json(program, e)})
        }
        Ty::HostValue => json!({"kind": "host_value"}),
        Ty::Unknown => json!({"kind": "unknown"}),
        Ty::Never => json!({"kind": "never"}),
        Ty::Erased => json!({"kind": "erased"}),
        Ty::Type => json!({"kind": "type"}),
        // seam change 1: stub, the owner's file wins at merge
        Ty::TypeParam(_) => json!({"kind": "erased"}),
        Ty::Generic(id, _) => named("class", *id),
    }
}

/// SHA-256 of the describe JSON without doc comments.
// TODO(track A): include default-expression digests (from the manifest).
pub fn interface_digest(describe: &Json) -> [u8; 32] {
    let mut d = describe.clone();
    if let Some(fs) = d.get_mut("functions").and_then(Json::as_array_mut) {
        for f in fs {
            if let Some(o) = f.as_object_mut() {
                o.remove("doc");
            }
        }
    }
    Sha256::digest(d.to_string().as_bytes()).into()
}
