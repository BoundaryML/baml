//! Native handlers for the `baml.json` namespace: `parse` and the `_`-prefixed
//! natives behind `decode<T>`, `from`, `stringify`, `to<T>`, and the
//! structural decode that `OpenAI` structured outputs use.
//!
//! No path goes through a `serde_json::Value`: `text` reads JSON text into
//! VM values, `decode_text` reads it straight into a declared type,
//! `decode` decodes `json` values into one, and `encode` writes VM values
//! as text or as `json` values.
//!
//! The generic natives read their type-arg `T` from
//! `vm.current_call_type_args()`, populated by the call-instruction handler
//! from the leading `LoadType` operand. See `BexVm::pending_call_type_args`.

mod decode;
mod decode_text;
mod encode;
mod plan;
mod serde_bridge;
mod text;
mod union;

use std::sync::Arc;

use baml_type::ConcreteMediaKind;
use bex_heap::TlabHolder;
use bex_vm_types::{
    BexStr, HeapPtr, RealizedTy, TypeHead, Value, ValueKind,
    types::{Array, Map, Object},
};
pub use decode::DecodeCache;
use decode::{Decoder, Lookups, Root};
use encode::{Finish, WriteOptions};
pub(crate) use serde_bridge::json_value_to_serde;
pub(super) use serde_bridge::serde_to_value;
use sys_types::JsonNaming;

use super::{BamlNamespaceJson, NativeCallResult, PackageBamlImpl};
use crate::{
    BexVm,
    errors::{VmInternalError, VmRustFnError},
};

/// The runtime type of an untyped `json` value: the recursive `baml.json.json`
/// alias (`null | bool | int | bigint | float | string | json[] | map<string, json>`).
/// Recursive aliases stay opaque in `RealizedTy`, so this is the most precise
/// element/value type available for containers parsed from untyped JSON.
pub(super) fn json_alias_ty(vm: &BexVm) -> RealizedTy {
    let head = vm
        .stdlib_heads()
        .json_alias()
        .unwrap_or_else(|| unreachable!("`baml.json.json` is declared by the stdlib"));
    RealizedTy::TypeAlias(head)
}

const STRING_MAP_REQUIRED: &str = "JSON object keys must be string, int, bigint, bool, or enum";

/// The error for a JSON object or array that contains itself: the walks
/// refuse it where they meet it again instead of descending forever.
const CYCLIC_JSON: &str = "cyclic json value: the document contains itself";

const JSON_PARSE_ERROR: baml_base::LangItem = crate::lang_items::BAML_JSON_PARSE_ERROR;
const JSON_DECODE_ERROR: baml_base::LangItem = crate::lang_items::BAML_JSON_DECODE_ERROR;
const JSON_SERIALIZATION_ERROR: baml_base::LangItem =
    crate::lang_items::BAML_JSON_SERIALIZATION_ERROR;

// ─── Trait implementation ─────────────────────────────────────────────────────

/// The call's type argument `T`.
fn type_arg(vm: &BexVm, native: &str) -> Result<RealizedTy, VmRustFnError> {
    vm.current_call_type_args().first().cloned().ok_or_else(|| {
        VmRustFnError::InternalError(VmInternalError::MissingNativeFunction {
            name: format!("baml.json.{native}: missing type argument"),
        })
    })
}

impl BamlNamespaceJson for PackageBamlImpl {
    fn parse(vm: &mut BexVm, s: &bex_str::BexStr) -> Result<Value, VmRustFnError> {
        let s = s.as_str();
        text::parse(vm, s).map_err(|text::Stop| text::syntax_error(vm, s))
    }

    fn _decode(vm: &mut BexVm, s: &bex_str::BexStr, aliased: bool) -> NativeCallResult {
        let ty = match type_arg(vm, "_decode") {
            Ok(ty) => ty,
            Err(error) => return NativeCallResult::Error(error),
        };
        let s = s.as_str();
        let normalized = match text::normalize_tuples(s) {
            Ok(normalized) => normalized,
            Err(text::Stop) => return NativeCallResult::Error(text::syntax_error(vm, s)),
        };
        let s = normalized.as_ref();
        let naming = JsonNaming::new(aliased);
        let mut lookups = Lookups::take(vm, naming);
        // With no override in reach, `T` reads the text in one pass.
        if !lookups.reaches_override(vm, &ty)
            && let Some(value) = decode_text::decode(vm, s, &ty, &mut lookups.plans)
        {
            lookups.store(vm);
            return NativeCallResult::Done(value);
        }
        // `to<T>(parse(s))`: the text decode failed, or an override can run.
        match text::parse(vm, s) {
            Ok(json) => Decoder::new(naming).run(vm, json, &ty, Root::Dispatch, lookups),
            Err(text::Stop) => {
                lookups.store(vm);
                NativeCallResult::Error(text::syntax_error(vm, s))
            }
        }
    }

    fn _from(vm: &mut BexVm, value: &Value, aliased: bool, omit_nulls: bool) -> NativeCallResult {
        let options = WriteOptions {
            naming: JsonNaming::new(aliased),
            omit_nulls,
        };
        encode::render_json(vm, *value, options, Finish::Json)
    }

    fn _stringify(
        vm: &mut BexVm,
        value: &Value,
        aliased: bool,
        indent: &Value,
        omit_nulls: bool,
    ) -> NativeCallResult {
        let indent = match indent_text(vm, *indent) {
            Ok(indent) => indent,
            Err(e) => return NativeCallResult::Error(e),
        };
        let options = WriteOptions {
            naming: JsonNaming::new(aliased),
            omit_nulls,
        };
        encode::render_json(vm, *value, options, Finish::Text { indent })
    }

    fn _to(vm: &mut BexVm, j: &Value, aliased: bool) -> NativeCallResult {
        match type_arg(vm, "_to") {
            Ok(ty) => {
                let naming = JsonNaming::new(aliased);
                let lookups = Lookups::take(vm, naming);
                Decoder::new(naming).run(vm, *j, &ty, Root::Dispatch, lookups)
            }
            Err(error) => NativeCallResult::Error(error),
        }
    }
}

/// Entry point for `baml._to_json_default`: `from` with the default options.
pub(super) fn render_to_json_honoring_overrides(vm: &mut BexVm, value: Value) -> NativeCallResult {
    encode::render_json(vm, value, WriteOptions::DEFAULT, Finish::Json)
}

pub(super) use encode::structural_json_text;

/// Reads the target type `T` from the call's type-args and decodes `j` as it,
/// the root structurally — the `baml._from_json_structural_default` native,
/// the body every implicit `baml.FromJson` implementation runs. The root's
/// own rule is not consulted (it IS this body); its fields, elements and
/// values honor theirs.
pub(super) fn json_to_structural_default(vm: &mut BexVm, j: Value) -> NativeCallResult {
    match type_arg(vm, "to") {
        Ok(ty) => {
            let lookups = Lookups::take(vm, JsonNaming::Declared);
            Decoder::new(JsonNaming::Declared).run(vm, j, &ty, Root::Structural, lookups)
        }
        Err(error) => NativeCallResult::Error(error),
    }
}

/// The widest indent `stringify` takes, in spaces or characters per level:
/// JavaScript's `JSON.stringify` stops at the same width. Without a cap, a huge
/// count would ask the allocator for the whole indent string up front.
const MAX_INDENT: usize = 10;

/// The text `baml.json.stringify` writes for one nesting level, from its
/// `indent` argument: that many spaces for an `int`, the string itself for a
/// `string`. A negative count, anything wider than [`MAX_INDENT`], or a string
/// holding anything other than JSON whitespace (which would make the text
/// invalid JSON), is refused.
fn indent_text(vm: &mut BexVm, indent: Value) -> Result<String, VmRustFnError> {
    let refused = match (indent.as_int(), indent.kind()) {
        (Some(count), _) => match usize::try_from(count) {
            Ok(count) if count <= MAX_INDENT => return Ok(" ".repeat(count)),
            Ok(_) => format!("indent must be at most {MAX_INDENT} spaces, got {count}"),
            Err(_) => format!("indent must not be negative, got {count}"),
        },
        (None, ValueKind::Object(ptr)) => match vm.get_object(ptr) {
            Object::String(text) => {
                let width = text.as_str().chars().count();
                if width > MAX_INDENT {
                    format!("indent must be at most {MAX_INDENT} characters, got {width}")
                } else if text
                    .as_str()
                    .chars()
                    .all(|c| matches!(c, ' ' | '\t' | '\n' | '\r'))
                {
                    return Ok(text.to_string());
                } else {
                    format!(
                        "indent must hold only spaces, tabs, and line breaks, got {:?}",
                        text.as_str()
                    )
                }
            }
            _ => unreachable!("`indent` is statically `int | string`"),
        },
        _ => unreachable!("`indent` is statically `int | string`"),
    };
    Err(raise_serialize(vm, refused, "", "indent"))
}

// ─── JSON objects ────────────────────────────────────────────────────────────

/// Whether `ty` is a valid JSON map key type for decoding (`string`, `unknown`,
/// `never`, `int`, `bigint`, `bool`, `enum`, `enum variant`, literals of
/// `string`/`int`/`bigint`/`bool`, type aliases, or non-empty unions thereof).
fn is_json_map_key_decodable(ty: &RealizedTy, vm: &BexVm) -> bool {
    let mut within = Vec::new();
    is_json_map_key_decodable_inner(ty, vm, &mut within)
}

fn enum_has_custom_equals(vm: &BexVm, head: bex_vm_types::TypeHead) -> bool {
    let Some(equals_head) = vm.lang_head(crate::lang_items::BAML_OPS_EQUALS) else {
        return false;
    };
    let owner = match vm.get_object(head.ptr()) {
        Object::Enum(enum_def) => enum_def
            .owner
            .package()
            .and_then(|owner| vm.runtime_owner(owner)),
        _ => None,
    };
    let resolver = match owner {
        Some(owner) => crate::package_baml::resolve::ImplResolver::for_package(vm, owner),
        None => crate::package_baml::resolve::ImplResolver::new(vm),
    };
    let ty = RealizedTy::Enum(head);
    let Some((rule, _)) = resolver.resolve_implements_rule(&ty, equals_head, &[]) else {
        return false;
    };
    resolver
        .rule_method_impl(&rule, "eq")
        .is_ok_and(|resolved| !resolved.is_default)
        || resolver
            .rule_method_impl(&rule, "hash")
            .is_ok_and(|resolved| !resolved.is_default)
}

fn is_json_map_key_decodable_inner(ty: &RealizedTy, vm: &BexVm, within: &mut Vec<HeapPtr>) -> bool {
    match ty {
        RealizedTy::String
        | RealizedTy::Unknown
        | RealizedTy::Never
        | RealizedTy::Int
        | RealizedTy::Bigint
        | RealizedTy::Bool
        | RealizedTy::Literal(
            baml_type::Literal::String(_)
            | baml_type::Literal::Int(_)
            | baml_type::Literal::Bigint(_)
            | baml_type::Literal::Bool(_),
            _,
        ) => true,
        RealizedTy::Enum(head) | RealizedTy::EnumVariant(head, _) => {
            !enum_has_custom_equals(vm, *head)
        }
        RealizedTy::TypeAlias(head) => {
            let ptr = head.ptr();
            if within.contains(&ptr) {
                return false;
            }
            let Object::TypeAlias(decl) = vm.get_object(ptr) else {
                return false;
            };
            within.push(ptr);
            let ok = is_json_map_key_decodable_inner(&decl.definition, vm, within);
            within.pop();
            ok
        }
        RealizedTy::Union(members) => {
            !members.is_empty()
                && members
                    .iter()
                    .all(|m| is_json_map_key_decodable_inner(m, vm, within))
        }
        _ => false,
    }
}

/// Whether `ty` can hold at least one valid JSON map key type for serialization.
fn is_json_map_key_serializable(ty: &RealizedTy, vm: &BexVm) -> bool {
    let mut within = Vec::new();
    is_json_map_key_serializable_inner(ty, vm, &mut within)
}

fn is_json_map_key_serializable_inner(
    ty: &RealizedTy,
    vm: &BexVm,
    within: &mut Vec<HeapPtr>,
) -> bool {
    match ty {
        RealizedTy::String
        | RealizedTy::Unknown
        | RealizedTy::Never
        | RealizedTy::Int
        | RealizedTy::Bigint
        | RealizedTy::Bool
        | RealizedTy::Enum(_)
        | RealizedTy::EnumVariant(..)
        | RealizedTy::Literal(
            baml_type::Literal::String(_)
            | baml_type::Literal::Int(_)
            | baml_type::Literal::Bigint(_)
            | baml_type::Literal::Bool(_),
            _,
        ) => true,
        RealizedTy::TypeAlias(head) => {
            let ptr = head.ptr();
            if within.contains(&ptr) {
                return false;
            }
            let Object::TypeAlias(decl) = vm.get_object(ptr) else {
                return false;
            };
            within.push(ptr);
            let ok = is_json_map_key_serializable_inner(&decl.definition, vm, within);
            within.pop();
            ok
        }
        RealizedTy::Union(members) => members
            .iter()
            .any(|m| is_json_map_key_serializable_inner(m, vm, within)),
        _ => false,
    }
}

/// Whether `map`'s declared key type admits JSON object keys.
fn string_keyed(vm: &BexVm, map: &Map) -> bool {
    matches!(
        *map.key_ty,
        RealizedTy::String
            | RealizedTy::Unknown
            | RealizedTy::Int
            | RealizedTy::Bigint
            | RealizedTy::Bool
    ) || is_json_map_key_serializable(&map.key_ty, vm)
}

/// Encodes a runtime VM map key `Value` into its JSON object key string.
fn encode_json_map_key(
    vm: &BexVm,
    mut key: Value,
    naming: JsonNaming,
) -> Result<String, (&'static str, String)> {
    while let Some(ptr) = key.as_object_ptr() {
        if let Object::Cell(cell) = vm.get_object(ptr) {
            key = cell.load();
        } else {
            break;
        }
    }
    match key.kind() {
        ValueKind::Int(i) => Ok(i.to_string()),
        ValueKind::Bool(b) => Ok(if b { "true" } else { "false" }.to_owned()),
        ValueKind::Object(ptr) => match vm.get_object(ptr) {
            Object::String(s) => Ok(s.to_string()),
            Object::Int(i) => Ok(i.to_string()),
            Object::Bigint(bi) => Ok(bi.to_string()),
            Object::Variant(var) => {
                let Object::Enum(e) = vm.get_object(var.enm) else {
                    return Err(("map_key", STRING_MAP_REQUIRED.to_owned()));
                };
                let Some(v) = e.variants.get(var.index) else {
                    return Err(("map_key", STRING_MAP_REQUIRED.to_owned()));
                };
                if !naming.shows(v.skip) {
                    return Err((
                        "enum",
                        format!(
                            "enum variant `{}` is `@sap.Skip`, so JSON has no name for it",
                            v.name
                        ),
                    ));
                }
                Ok(naming
                    .key(&v.name, v.alias.as_deref(), v.json_rename.as_deref())
                    .to_owned())
            }
            _ => Err(("map_key", STRING_MAP_REQUIRED.to_owned())),
        },
        _ => Err(("map_key", STRING_MAP_REQUIRED.to_owned())),
    }
}

/// Parses a JSON object key string into a typed VM `Value` according to `key`.
fn parse_json_map_key(
    vm: &mut BexVm,
    written: &str,
    key: &RealizedTy,
    naming: JsonNaming,
) -> Result<Value, String> {
    let mut within = Vec::new();
    parse_json_map_key_inner(vm, written, key, naming, &mut within)
}

fn parse_json_map_key_inner(
    vm: &mut BexVm,
    written: &str,
    key: &RealizedTy,
    naming: JsonNaming,
    within: &mut Vec<HeapPtr>,
) -> Result<Value, String> {
    match key {
        RealizedTy::String | RealizedTy::Unknown => Ok(Value::object(vm.alloc_string(written))),
        RealizedTy::Int => written
            .parse::<i64>()
            .map(|i| vm.int_value(i))
            .map_err(|e| format!("map key does not match declared key type: expected int: {e}")),
        RealizedTy::Bigint => parse_decimal_bigint(written)
            .ok_or_else(|| {
                format!("map key does not match declared key type: expected bigint, got `{written}`")
            })
            .and_then(|bi| {
                vm.try_alloc_bigint(Arc::new(bi)).map_err(|_| {
                    format!("map key does not match declared key type: bigint `{written}` exceeds maximum size")
                })
            }),
        RealizedTy::Bool => match written {
            "true" => Ok(Value::bool(true)),
            "false" => Ok(Value::bool(false)),
            _ => Err(format!(
                "map key does not match declared key type: expected bool (`true`/`false`), got `{written}`"
            )),
        },
        RealizedTy::Enum(head) => match variant_named(vm, *head, written, naming) {
            Ok(Some(idx)) => Ok(Value::object(vm.alloc_variant(head.ptr(), idx))),
            _ => Err(format!(
                "map key does not match declared key type: unknown enum variant `{written}`"
            )),
        },
        RealizedTy::EnumVariant(head, expected) => {
            match variant_written_as(vm, *head, expected, written, naming) {
                Some(idx) => Ok(Value::object(vm.alloc_variant(head.ptr(), idx))),
                None => Err(format!(
                    "map key does not match declared key type: expected enum variant `{expected}`, got `{written}`"
                )),
            }
        }
        RealizedTy::Literal(lit, _) => match lit {
            baml_type::Literal::String(expected) => {
                if written == expected {
                    Ok(Value::object(vm.alloc_string(written)))
                } else {
                    Err(format!(
                        "map key does not match declared key type: expected \"{expected}\", got \"{written}\""
                    ))
                }
            }
            baml_type::Literal::Int(expected) => match written.parse::<i64>() {
                Ok(v) if v == *expected => Ok(vm.int_value(v)),
                _ => Err(format!(
                    "map key does not match declared key type: expected `{expected}`, got `{written}`"
                )),
            },
            baml_type::Literal::Bigint(expected) => match parse_decimal_bigint(written) {
                Some(v) if v == *expected => vm.try_alloc_bigint(Arc::new(v)).map_err(|_| {
                    format!("map key does not match declared key type: bigint `{written}` exceeds maximum size")
                }),
                _ => Err(format!(
                    "map key does not match declared key type: expected `{expected}`, got `{written}`"
                )),
            },
            baml_type::Literal::Bool(expected) => {
                let parsed = match written {
                    "true" => Some(true),
                    "false" => Some(false),
                    _ => None,
                };
                if parsed == Some(*expected) {
                    Ok(Value::bool(*expected))
                } else {
                    Err(format!(
                        "map key does not match declared key type: expected `{expected}`, got `{written}`"
                    ))
                }
            }
            baml_type::Literal::Float(_) => Err(STRING_MAP_REQUIRED.to_owned()),
        },
        RealizedTy::TypeAlias(head) => {
            let ptr = head.ptr();
            if within.contains(&ptr) {
                return Err("cyclic type alias in JSON map key".to_owned());
            }
            let Object::TypeAlias(decl) = vm.get_object(ptr) else {
                return Err(STRING_MAP_REQUIRED.to_owned());
            };
            let def = decl.definition.clone();
            within.push(ptr);
            let res = parse_json_map_key_inner(vm, written, &def, naming, within);
            within.pop();
            res
        }
        RealizedTy::Union(members) => {
            if members.is_empty() {
                return Err(STRING_MAP_REQUIRED.to_owned());
            }
            let mut last_err = String::new();
            for m in members {
                match parse_json_map_key_inner(vm, written, m, naming, within) {
                    Ok(v) => return Ok(v),
                    Err(e) => last_err = e,
                }
            }
            Err(last_err)
        }
        _ => Err(STRING_MAP_REQUIRED.to_owned()),
    }
}

/// Computes the exact VM `MapData` key hash for any JSON primitive map key
/// (`string`, `int`, `bigint`, `bool`, `enum`), matching `hashing.rs`.
fn json_map_key_hash(vm: &BexVm, key: Value) -> u64 {
    use std::hash::Hasher;
    fn hash_framed(tag: u8, payload: &[u8]) -> u64 {
        let mut h = bex_vm_types::map_key_hasher();
        h.write(&[tag]);
        h.write(&(payload.len() as u64).to_le_bytes());
        h.write(payload);
        h.finish()
    }
    match key.kind() {
        ValueKind::Int(v) => bex_vm_types::map_int_hash(v),
        ValueKind::Bool(b) => {
            let mut h = bex_vm_types::map_key_hasher();
            h.write(&[2, u8::from(b)]);
            h.finish()
        }
        ValueKind::Object(ptr) => match vm.get_object(ptr) {
            Object::Int(v) => bex_vm_types::map_int_hash(*v),
            Object::String(s) => bex_vm_types::map_string_hash(s.as_str()),
            Object::Bigint(bi) => hash_framed(4, &bi.to_signed_bytes_le()),
            Object::Variant(var) => {
                let Object::Enum(enm) = vm.get_object(var.enm) else {
                    return 0;
                };
                let mut h = bex_vm_types::map_key_hasher();
                let tag_bytes = enm.type_tag.as_i64().to_le_bytes();
                h.write(&[10]);
                h.write(&(tag_bytes.len() as u64).to_le_bytes());
                h.write(&tag_bytes);
                h.write(&(var.index as u64).to_le_bytes());
                h.finish()
            }
            _ => 0,
        },
        _ => 0,
    }
}

/// Value equality for JSON primitive map keys (`string`, `int`, `bigint`, `bool`, `enum`).
fn json_map_keys_eq(vm: &BexVm, a: Value, b: Value) -> bool {
    let as_int = |v: Value| match v.kind() {
        ValueKind::Int(i) => Some(i),
        ValueKind::Object(p) => match vm.get_object(p) {
            Object::Int(i) => Some(*i),
            _ => None,
        },
        _ => None,
    };
    if let (Some(ia), Some(ib)) = (as_int(a), as_int(b)) {
        return ia == ib;
    }
    match (a.kind(), b.kind()) {
        (ValueKind::Bool(ba), ValueKind::Bool(bb)) => ba == bb,
        (ValueKind::Object(pa), ValueKind::Object(pb)) => {
            match (vm.get_object(pa), vm.get_object(pb)) {
                (Object::String(sa), Object::String(sb)) => sa == sb,
                (Object::Bigint(ba), Object::Bigint(bb)) => ba == bb,
                (Object::Variant(va), Object::Variant(vb)) => {
                    va.enm == vb.enm && va.index == vb.index
                }
                _ => false,
            }
        }
        _ => false,
    }
}

/// Inserts or overwrites `(key, value)` in `data` using VM map key hashing & equality.
fn map_data_set_json_key(vm: &BexVm, data: &mut bex_vm_types::MapData, key: Value, value: Value) {
    let hash = json_map_key_hash(vm, key);
    let epoch = data.epoch();
    let existing = data
        .find_hashed(hash, |cand| Some(json_map_keys_eq(vm, *cand, key)))
        .ok()
        .flatten();
    let _ = data.set_if_epoch(epoch, existing, hash, key, value);
}

/// The value under `key` (whose map hash is `hash`) in the string-keyed map
/// at `ptr`.
fn object_get(vm: &BexVm, ptr: HeapPtr, hash: u64, key: &str) -> Option<Value> {
    let Object::Map(map) = vm.get_object(ptr) else {
        return None;
    };
    map.lock().get_hashed(hash, |candidate| {
        vm.as_string(candidate)
            .is_ok_and(|candidate| candidate.as_str() == key)
    })
}

/// The `map<string, json>` a [`plan::Rest`] field of `plan` holds, read from
/// the object at `ptr`: a `json` copy, so the instance owns all of it, or why
/// it can't be copied, as [`copy_json`] refuses.
fn rest_value(
    vm: &mut BexVm,
    ptr: HeapPtr,
    plan: &plan::ClassPlan,
    rest: plan::Rest,
) -> Result<Value, (&'static str, String)> {
    let Object::Map(map) = vm.get_object(ptr) else {
        unreachable!("a class decodes from a JSON object")
    };
    let mut data = bex_vm_types::MapData::new();
    for (key, value) in map.snapshot_entries() {
        let Ok(text) = vm.as_string(&key).map(BexStr::as_str) else {
            continue;
        };
        let claimed = rest == plan::Rest::Unclaimed
            && plan
                .fields
                .iter()
                .any(|field| field.shown && field.key == text);
        if !claimed {
            data.insert_hashed(bex_vm_types::map_string_hash(text), key, value);
        }
    }
    let json_ty = json_alias_ty(vm);
    let kept = Value::object(vm.alloc(Object::Map(Map::new(RealizedTy::String, json_ty, data))));
    copy_json(vm, kept)
}

/// Whether `value` is of `literal`'s JSON kind, and that kind's name.
fn tag_kind(vm: &BexVm, value: Value, literal: &RealizedTy) -> (bool, &'static str) {
    use baml_type::Literal;
    let kind = decode::kind_of(vm, value);
    match literal {
        RealizedTy::Literal(Literal::Bool(_), _) => (kind == union::Kind::Bool, "boolean"),
        RealizedTy::Literal(Literal::Bigint(_), _) => (
            matches!(kind, union::Kind::Number | union::Kind::String),
            "number",
        ),
        RealizedTy::Literal(Literal::Int(_) | Literal::Float(_), _) => {
            (kind == union::Kind::Number, "number")
        }
        _ => (kind == union::Kind::String, "string"),
    }
}

/// Why the object at `ptr` is not a `@json.fallback` class of `plan`, and the
/// key that is about when the object holds it: the object has to hold each key
/// the class's literal fields name, the union's tag, as the JSON kind of its
/// literal. The value itself is whatever the server sent.
fn fallback_tag_error(
    vm: &BexVm,
    ptr: HeapPtr,
    plan: &plan::ClassPlan,
) -> Option<(String, Option<String>)> {
    plan.fields.iter().find_map(|field| {
        if !matches!(field.ty, RealizedTy::Literal(..)) {
            return None;
        }
        let Some(value) = object_get(vm, ptr, field.hash(), &field.key) else {
            return Some((format!("missing required field `{}`", field.key), None));
        };
        let (fits, kind) = tag_kind(vm, value, &field.ty);
        (!fits).then(|| (format!("expected {kind}"), Some(field.key.clone())))
    })
}

/// The entries of the JSON-object map at `ptr`, in order, with each key
/// converted to its JSON key string.
fn string_entries(vm: &BexVm, ptr: HeapPtr) -> Vec<(BexStr, Value)> {
    let Object::Map(map) = vm.get_object(ptr) else {
        return Vec::new();
    };
    map.snapshot_entries()
        .into_iter()
        .filter_map(|(key, value)| {
            if let Ok(s) = vm.as_string(&key) {
                Some((s.clone(), value))
            } else {
                encode_json_map_key(vm, key, JsonNaming::new(false))
                    .ok()
                    .map(|k| (BexStr::from(k), value))
            }
        })
        .collect()
}

/// `json` copied as a `json` value, as it has always been copied into a
/// `json` or `unknown` target: every array and map is new, leaves are shared
/// (a float that is not finite too, as `from` keeps it), a bigint that fits
/// `int` is an `int`, an enum variant is its declared name, and a value with
/// no JSON form is `null`. A container met again inside itself, or a map
/// whose keys are not strings, is refused: its message and its path inside
/// `json`.
fn copy_json(vm: &mut BexVm, json: Value) -> Result<Value, (&'static str, String)> {
    /// A container being copied: what it holds and what it has so far.
    struct Copying {
        ptr: HeapPtr,
        /// Each child, with its key in a map.
        children: Vec<(Option<(u64, Value)>, Value)>,
        copied: Vec<Value>,
        is_map: bool,
    }
    let path = |open: &[Copying], vm: &BexVm| {
        use std::fmt::Write;
        let mut path = String::new();
        for copying in open {
            match copying.children.get(copying.copied.len()) {
                Some((Some((_, key)), _)) => {
                    let key = vm
                        .as_string(key)
                        .map(bex_vm_types::BexStr::as_str)
                        .unwrap_or_default();
                    let _ = write!(path, "[{key:?}]");
                }
                Some((None, _)) => {
                    let _ = write!(path, "[{}]", copying.copied.len());
                }
                None => {}
            }
        }
        path
    };
    let json_ty = json_alias_ty(vm);
    let mut open: Vec<Copying> = Vec::new();
    let mut inside = OpenSet::default();
    let mut next = Some(json);
    loop {
        if let Some(value) = next.take() {
            let copied = match value.kind() {
                ValueKind::Null | ValueKind::OmittedArg => Some(Value::NULL),
                ValueKind::Bool(_) | ValueKind::Int(_) | ValueKind::Float(_) => Some(value),
                ValueKind::Object(ptr) => {
                    let children = match vm.get_object(ptr) {
                        Object::Array(array) => Some((
                            array
                                .to_vec()
                                .into_iter()
                                .map(|v| (None, v))
                                .collect::<Vec<_>>(),
                            false,
                        )),
                        Object::Map(map) => {
                            if inside.contains(ptr) {
                                return Err((CYCLIC_JSON, path(&open, vm)));
                            }
                            if !string_keyed(vm, map) {
                                return Err((STRING_MAP_REQUIRED, path(&open, vm)));
                            }
                            let snapshot = map.snapshot_entries();
                            let mut keyed = Vec::with_capacity(snapshot.len());
                            for (key, v) in snapshot {
                                if let Ok(s) = vm.as_string(&key) {
                                    let hash = bex_vm_types::map_string_hash(s.as_str());
                                    keyed.push((Some((hash, key)), v));
                                } else {
                                    let k_str =
                                        encode_json_map_key(vm, key, JsonNaming::new(false))
                                            .map_err(|_| (STRING_MAP_REQUIRED, path(&open, vm)))?;
                                    let hash = bex_vm_types::map_string_hash(&k_str);
                                    let str_val = Value::object(vm.alloc_string(k_str));
                                    keyed.push((Some((hash, str_val)), v));
                                }
                            }
                            Some((keyed, true))
                        }
                        _ => None,
                    };
                    match children {
                        Some((children, is_map)) => {
                            if inside.contains(ptr) {
                                return Err((CYCLIC_JSON, path(&open, vm)));
                            }
                            inside.insert(ptr);
                            open.push(Copying {
                                ptr,
                                copied: Vec::with_capacity(children.len()),
                                children,
                                is_map,
                            });
                            None
                        }
                        None => Some(copy_leaf(vm, value, ptr)),
                    }
                }
            };
            if let Some(copied) = copied {
                match open.last_mut() {
                    Some(parent) => parent.copied.push(copied),
                    None => return Ok(copied),
                }
            }
        }
        let Some(copying) = open.last() else {
            unreachable!("the copy is inside a container until it returns")
        };
        if let Some((_, child)) = copying.children.get(copying.copied.len()) {
            next = Some(*child);
            continue;
        }
        let copying = open
            .pop()
            .unwrap_or_else(|| unreachable!("the container was just read"));
        inside.remove(copying.ptr);
        let copied = if copying.is_map {
            let mut data = bex_vm_types::MapData::new();
            for ((key, _), value) in copying.children.into_iter().zip(copying.copied) {
                let (_, key) = key.unwrap_or_else(|| unreachable!("map children have keys"));
                map_data_set_json_key(vm, &mut data, key, value);
            }
            vm.alloc(Object::Map(Map::new(
                RealizedTy::String,
                json_ty.clone(),
                data,
            )))
        } else {
            vm.alloc(Object::Array(Array::new(json_ty.clone(), copying.copied)))
        };
        match open.last_mut() {
            Some(parent) => parent.copied.push(Value::object(copied)),
            None => return Ok(Value::object(copied)),
        }
    }
}

/// A heap leaf of a `json` value, copied by [`copy_json`]'s rules.
fn copy_leaf(vm: &mut BexVm, value: Value, ptr: HeapPtr) -> Value {
    let name = match vm.get_object(ptr) {
        Object::Float(_) | Object::Int(_) | Object::String(_) => return value,
        Object::Bigint(b) => {
            return match i64::try_from(&**b) {
                Ok(int) => vm.int_value(int),
                Err(_) => value,
            };
        }
        Object::Variant(variant) => match vm.get_object(variant.enm) {
            Object::Enum(e) => e.variants.get(variant.index).map(|v| v.name.clone()),
            _ => None,
        },
        Object::Tombstone => Object::tombstone_reached(),
        _ => None,
    };
    match name {
        Some(name) => Value::object(vm.alloc_string(name)),
        None => Value::NULL,
    }
}

/// The containers a walk is inside, by pointer: scanned while few, hashed
/// once deep, so a deep value costs no more per level than a shallow one.
#[derive(Default)]
pub(super) struct OpenSet {
    few: Vec<HeapPtr>,
    many: Option<rustc_hash::FxHashSet<HeapPtr>>,
}

/// Containers [`OpenSet`] scans before it hashes.
const OPEN_SCANNED: usize = 32;

impl OpenSet {
    pub(super) fn contains(&self, ptr: HeapPtr) -> bool {
        match &self.many {
            Some(many) => many.contains(&ptr),
            None => self.few.contains(&ptr),
        }
    }

    pub(super) fn insert(&mut self, ptr: HeapPtr) {
        match &mut self.many {
            Some(many) => {
                many.insert(ptr);
            }
            None if self.few.len() < OPEN_SCANNED => self.few.push(ptr),
            None => {
                let mut many: rustc_hash::FxHashSet<HeapPtr> = self.few.drain(..).collect();
                many.insert(ptr);
                self.many = Some(many);
            }
        }
    }

    pub(super) fn remove(&mut self, ptr: HeapPtr) {
        match &mut self.many {
            Some(many) => {
                many.remove(&ptr);
            }
            None => {
                if let Some(position) = self.few.iter().rposition(|open| *open == ptr) {
                    self.few.remove(position);
                }
            }
        }
    }
}

// ─── Shared decode rules ─────────────────────────────────────────────────────

/// Decode signed decimal text without passing through `f64`. Check the size
/// before parsing so untrusted JSON cannot allocate an unbounded integer.
fn parse_decimal_bigint(text: &str) -> Option<num_bigint::BigInt> {
    let (negative, digits) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    if digits.is_empty()
        || digits.len() > baml_type::MAX_BIGINT_DECIMAL_DIGITS
        || !digits.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let magnitude = num_bigint::BigInt::parse_bytes(digits.as_bytes(), 10)?;
    let value = if negative { -magnitude } else { magnitude };
    (value.bits() <= baml_type::MAX_BIGINT_BITS).then_some(value)
}

/// The members a value of `ty` may decode as at one JSON node: with each
/// union flattened and each recursive alias other than `json` replaced by its
/// definition. An alias met again while unfolding contributes nothing: it took
/// no JSON to reach, so it is an unguarded member, which adds no values.
fn alias_members(
    vm: &BexVm,
    ty: &RealizedTy,
    unfolding: &mut Vec<HeapPtr>,
    out: &mut Vec<RealizedTy>,
) {
    match ty {
        RealizedTy::TypeAlias(head) if !vm.stdlib_heads().is_json_alias(*head) => {
            let alias = head.ptr();
            if unfolding.contains(&alias) {
                return;
            }
            let Object::TypeAlias(declaration) = vm.get_object(alias) else {
                unreachable!("a type alias's head is a type alias: {head:?}")
            };
            let definition = declaration.definition.clone();
            unfolding.push(alias);
            alias_members(vm, &definition, unfolding, out);
            unfolding.pop();
        }
        RealizedTy::Union(members) => {
            for member in members {
                alias_members(vm, member, unfolding, out);
            }
        }
        _ => out.push(ty.clone()),
    }
}

/// The variant of the enum at `head` that JSON writes as `written` under
/// `naming`, or `Err` when `head` is not an enum.
fn variant_named(
    vm: &BexVm,
    head: TypeHead,
    written: &str,
    naming: JsonNaming,
) -> Result<Option<usize>, ()> {
    match vm.get_object(head.ptr()) {
        Object::Enum(e) => Ok(e.variants.iter().position(|v| {
            naming.shows(v.skip)
                && naming.key(&v.name, v.alias.as_deref(), v.json_rename.as_deref()) == written
        })),
        _ => Err(()),
    }
}

/// The variant JSON writes as `written`, when that is how it writes the
/// variant `name` of the enum at `head`.
fn variant_written_as(
    vm: &BexVm,
    head: TypeHead,
    name: &baml_type::Name,
    written: &str,
    naming: JsonNaming,
) -> Option<usize> {
    let Object::Enum(e) = vm.get_object(head.ptr()) else {
        return None;
    };
    let variant = e.variants.iter().find(|v| v.name == name.as_str())?;
    if !naming.shows(variant.skip)
        || naming.key(
            &variant.name,
            variant.alias.as_deref(),
            variant.json_rename.as_deref(),
        ) != written
    {
        return None;
    }
    variant_named(vm, head, written, naming).ok().flatten()
}

// ─── Media ───────────────────────────────────────────────────────────────────

/// The kind of `head` if it is a `baml.media` class. Its `baml.ToJson` and
/// `baml.FromJson` give its JSON form; a structural read, such as a union's
/// probe of its members, calls no `from_json` and reads that form here.
fn json_media(vm: &BexVm, head: TypeHead) -> Option<ConcreteMediaKind> {
    vm.class_media(head)
        .and_then(baml_type::MediaKind::concrete)
}

/// The string fields of a tagged media object; a field that is absent or not
/// a string is `None`.
#[derive(Default)]
struct MediaFields {
    kind: Option<String>,
    source: Option<String>,
    value: Option<String>,
    mime: Option<String>,
    name: Option<String>,
}

/// The media value of kind `kind` (an instance of the class at `head`) a
/// tagged object describes, or the message saying what is wrong with it.
fn build_media(
    vm: &mut BexVm,
    fields: &MediaFields,
    kind: ConcreteMediaKind,
    head: TypeHead,
) -> Result<Value, String> {
    let tagged_kind = fields
        .kind
        .as_deref()
        .ok_or("media object missing `kind`")?;
    if tagged_kind != kind.tag_str() {
        return Err(format!(
            "media kind mismatch: expected `{}`, got `{tagged_kind}`",
            kind.tag_str()
        ));
    }
    let source = fields
        .source
        .as_deref()
        .ok_or("media object missing `source`")?;
    let value = fields
        .value
        .as_deref()
        .ok_or("media object missing `value`")?;
    let mime = fields.mime.as_deref();
    let media: Arc<bex_vm_types::MediaValue> = match (source, fields.name.as_deref()) {
        ("url", _) => bex_vm_types::MediaValue::from_url(kind, value, mime),
        ("base64" | "inline", Some(name)) => {
            bex_vm_types::MediaValue::from_file_content(kind, name, value.into(), mime)
        }
        ("base64" | "inline", None) => {
            bex_vm_types::MediaValue::from_base64(kind, value.into(), mime)
        }
        // Reading a path out of data would let any JSON name a file to read.
        ("file", _) => {
            return Err(
                "media source `file` is not supported: a file is read when the value \
                        is built (use `from_file`), so JSON carries its content as `base64`"
                    .to_owned(),
            );
        }
        (other, _) => {
            return Err(format!(
                "unknown media source `{other}` (expected url|base64)"
            ));
        }
    };
    debug_assert!(
        json_media(vm, head) == Some(media.kind),
        "the decoded media is of its wrapper's kind"
    );
    Ok(vm.alloc_media(&media))
}

pub(crate) fn read_media_value(vm: &BexVm, value: Value) -> Option<Arc<bex_vm_types::MediaValue>> {
    super::media::read_media(vm.get_instance(value.as_object_ptr()?)?)
}

// ─── Error throwers ───────────────────────────────────────────────────────────

fn throw_json_parse_error(vm: &mut BexVm, message: String) -> Value {
    let class_ptr = vm.lang_object(JSON_PARSE_ERROR);
    let message_val = Value::object(vm.alloc_string(message));
    Value::object(vm.alloc_instance(class_ptr, vec![message_val]))
}

fn throw_json_decode_error(vm: &mut BexVm, message: String, path: &str) -> Value {
    let class_ptr = vm.lang_object(JSON_DECODE_ERROR);
    let message_val = Value::object(vm.alloc_string(message));
    let path_val = Value::object(vm.alloc_string(path.to_string()));
    Value::object(vm.alloc_instance(class_ptr, vec![message_val, path_val]))
}

fn throw_json_serialization_error(
    vm: &mut BexVm,
    message: String,
    path: &str,
    reason: &str,
) -> Value {
    let class_ptr = vm.lang_object(JSON_SERIALIZATION_ERROR);
    let message_val = Value::object(vm.alloc_string(message));
    let path_val = Value::object(vm.alloc_string(path.to_string()));
    let reason_val = Value::object(vm.alloc_string(reason.to_string()));
    Value::object(vm.alloc_instance(class_ptr, vec![message_val, path_val, reason_val]))
}

fn raise_decode(vm: &mut BexVm, message: impl Into<String>, path: &str) -> VmRustFnError {
    VmRustFnError::thrown_fresh(throw_json_decode_error(vm, message.into(), path))
}

fn raise_serialize(
    vm: &mut BexVm,
    message: impl Into<String>,
    path: &str,
    reason: &str,
) -> VmRustFnError {
    VmRustFnError::thrown_fresh(throw_json_serialization_error(
        vm,
        message.into(),
        path,
        reason,
    ))
}
