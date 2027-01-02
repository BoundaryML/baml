//! The optional parts of [`json_decode`](crate::json_decode): what only some
//! programs need, and what links type algebra or calls BAML code.
//!
//! Native code always has them. A wasm32 program has them if `baml_wasm` found
//! an override, an enum with its own `Equals`, `@json.flatten`, `@json.fallback` or runtime compilation in it.

use baml_type::{
    HeadDisplay, Literal, RealizedTy, RuntimeTy,
    json_inhabit::{
        JsonClass, JsonDefs, JsonField, JsonInhabitance, JsonNaming, JsonStatus, JsonVariant,
    },
    json_tags::{TagTree, Untagged, tag_tree},
};
use bex2_abi::{OSWorker, enum_variant_to_value, value_layout};
use bex2_heap_types::{
    ClassKind, ClassObject, EnumObject, ObjectLayout, ThinPtr, TypeAliasObject, TypeHead, Value,
};

use crate::{
    json::{
        JsonNode, drop_partial_class_fields, field_json_key, json_alias_head,
        realized_ty_to_type_ptr,
    },
    json_decode::{
        DecodeErr, DecodeExtras, Override, Ty, field_type, fits_literal_kind, has_json_key,
        literal_matches, literal_value, member_fit, new_instance, new_map, new_tuple, store_slot,
    },
    ops::{
        has_custom_hash, is_concrete_media_class, resolve_custom_enum_from_json_hook,
        resolve_custom_from_json_hook,
    },
    owned_value::{OwnedValue, worker_drop_sink},
    reflect::type_context::{RuntimeTypeContext, as_class_ptr, as_enum_ptr, as_type_alias_ref},
    resumable::{defer_override, place_deferred, replace_deferred},
};

pub(crate) static DECODE_EXTRAS: DecodeExtras = DecodeExtras {
    class_override,
    enum_override,
    defer: defer_override,
    place: place_deferred,
    replaced: replace_deferred,
    tagged_member,
    impossible_members,
    has_custom_hash: |w, key| {
        // SAFETY: `key` is live.
        let layout = unsafe { value_layout(key) };
        layout == Some(ObjectLayout::EnumVariant) && has_custom_hash(w, key)
    },
    empty_value: |w, ty| empty_value(w, ty, &mut Vec::new()),
};

fn class_override(w: &OSWorker, class: ThinPtr<ClassObject>, type_args: &[Ty]) -> Option<Override> {
    // SAFETY: class declarations never move.
    let (fn_ptr, frame) = unsafe { resolve_custom_from_json_hook(w, class, type_args) }?;
    Some(Override { fn_ptr, frame })
}

fn enum_override(w: &OSWorker, en: ThinPtr<EnumObject>) -> Option<Override> {
    // SAFETY: enum declarations never move.
    let fn_ptr = unsafe { resolve_custom_enum_from_json_hook(w, en) }?;
    Some(Override {
        fn_ptr,
        frame: Vec::new(),
    })
}

// ============================================================================
// Fields JSON leaves out
// ============================================================================

/// The empty value of `ty` (`0`, `""`, `[]`, the first variant, a class of
/// empty fields), or `None` if it has none. `within` holds the declarations
/// being looked at: a type that must contain itself has no empty value.
fn empty_value(w: &mut OSWorker, ty: &Ty, within: &mut Vec<usize>) -> Option<Value> {
    Some(match ty {
        Ty::Null | Ty::Unknown => Value::NULL,
        Ty::Int => Value::int(0),
        Ty::Bigint => w.alloc_bigint_val(&[0]),
        Ty::Float => Value::float(0.0),
        Ty::Bool => Value::boolean(false),
        Ty::String => w.alloc_string_val(""),
        Ty::Uint8Array => w.alloc_bytes_val(&[]),
        Ty::Literal(lit, _) => literal_value(w, lit),
        Ty::List(element) => {
            let element = realized_ty_to_type_ptr(w, element);
            w.alloc_array_val(0, element)
        }
        Ty::Map { key, value } => new_map(w, 0, key, value),
        Ty::Tuple(elements) => {
            let mark = w.root_mark();
            for element in elements {
                let Some(value) = empty_value(w, element, within) else {
                    let count = w.root_mark() - mark;
                    for j in (0..count).rev() {
                        let elem = w.get_root(mark + j);
                        OwnedValue::new(elem).drop_with(&mut worker_drop_sink(w));
                    }
                    w.pop_roots_to(mark);
                    return None;
                };
                w.push_root(value);
            }
            let tuple = new_tuple(w, mark, elements);
            w.pop_roots_to(mark);
            tuple
        }
        Ty::Enum(head) => {
            // SAFETY: enum declarations and their variants never move.
            unsafe {
                let en = head.declaration().cast::<EnumObject>();
                let variants = en.as_ref().variants();
                enum_variant_to_value(*variants.iter().find(|v| !v.as_ref().attrs.skip)?)
            }
        }
        Ty::EnumVariant(head, name) => {
            // SAFETY: as above.
            unsafe {
                let en = head.declaration().cast::<EnumObject>();
                let variants = en.as_ref().variants();
                enum_variant_to_value(*variants.iter().find(|v| *v.as_ref().name == **name)?)
            }
        }
        Ty::Union(members) if members.iter().any(RealizedTy::is_null) => Value::NULL,
        Ty::Union(members) => members.iter().find_map(|m| empty_value(w, m, within))?,
        Ty::TypeAlias(head) => {
            let addr = head.declaration().addr().as_ptr() as usize;
            if within.contains(&addr) {
                return None;
            }
            // SAFETY: alias declarations never move.
            let alias = unsafe { head.declaration().cast::<TypeAliasObject>().as_ref() };
            within.push(addr);
            let value = empty_value(w, &alias.definition, within);
            within.pop();
            value?
        }
        Ty::Class(head, type_args) => {
            // SAFETY: class declarations never move.
            let class = unsafe { head.declaration().cast::<ClassObject>() };
            // SAFETY: as above.
            let cls = unsafe { class.as_ref() };
            let addr = class.addr().as_ptr() as usize;
            if within.contains(&addr)
                || cls.kind().contains(ClassKind::RUST)
                || is_concrete_media_class(cls)
            {
                return None;
            }
            within.push(addr);
            let mark = w.root_mark();
            let root = new_instance(w, class, type_args);
            for (i, field) in cls.fields().iter().enumerate() {
                let ty = field_type(w, &field.ty, type_args);
                let Some(value) = empty_value(w, &ty, within) else {
                    let partial = w.get_root(root);
                    unsafe { drop_partial_class_fields(w, class, partial) };
                    w.pop_roots_to(mark);
                    within.pop();
                    return None;
                };
                store_slot(w, root, usize::from(*cls.type_args()) + i, value);
            }
            let instance = w.get_root(root);
            w.pop_roots_to(mark);
            within.pop();
            instance
        }
        Ty::Interface(..)
        | Ty::Function { .. }
        | Ty::Future(..)
        | Ty::Resource
        | Ty::PromptAst
        | Ty::Type
        | Ty::Never => return None,
    })
}

// ============================================================================
// Members no JSON can hold
// ============================================================================

/// The program's declarations, as [`JsonInhabitance`] reads them.
struct Declarations<'a>(&'a RuntimeTypeContext<'a>);

impl JsonDefs<TypeHead> for Declarations<'_> {
    type Error = String;

    fn class(
        &self,
        head: &TypeHead,
        args: &[RuntimeTy<TypeHead>],
    ) -> Result<JsonClass<TypeHead>, Self::Error> {
        let Some(cls_ptr) = as_class_ptr(*head) else {
            return Err(format!("unknown class `{}`", head.head_display_name()));
        };
        // SAFETY: class declarations never move.
        let cls = unsafe { cls_ptr.as_ref() };
        if cls.kind().contains(ClassKind::RUST) {
            return Ok(JsonClass::RuntimeOwned);
        }
        let realized_args: Vec<Ty> = args
            .iter()
            .map(|a| Ty::try_from(a).unwrap_or(Ty::Unknown))
            .collect();
        let mut fields = Vec::with_capacity(cls.fields().len());
        for f in cls.fields() {
            let fty =
                f.ty.substitute(&realized_args, self.0)
                    .map_err(|_| format!("failed to realize field `{}`", &*f.name))?;
            fields.push(JsonField {
                name: (*f.name).to_owned(),
                alias: f.attrs.alias.as_deref().map(str::to_owned),
                skip: f.attrs.skip,
                ty: fty.as_runtime_ty().clone(),
            });
        }
        Ok(JsonClass::Fields(fields))
    }

    fn variants(&self, head: &TypeHead) -> Result<Vec<JsonVariant>, Self::Error> {
        let Some(en_ptr) = as_enum_ptr(*head) else {
            return Err(format!("unknown enum `{}`", head.head_display_name()));
        };
        // SAFETY: enum declarations and their variants never move.
        let en = unsafe { en_ptr.as_ref() };
        Ok(en
            .variants()
            .iter()
            .map(|v| {
                // SAFETY: as above.
                let vr = unsafe { v.as_ref() };
                JsonVariant {
                    name: (*vr.name).to_owned(),
                    skip: vr.attrs.skip,
                }
            })
            .collect())
    }

    fn alias_target(&self, head: &TypeHead) -> Result<RuntimeTy<TypeHead>, Self::Error> {
        let Some(alias) = as_type_alias_ref(*head) else {
            return Err(format!("unknown type alias `{}`", head.head_display_name()));
        };
        Ok(alias.definition.as_runtime_ty().clone())
    }

    fn opaque(&self, _ty: &RuntimeTy<TypeHead>) -> Result<JsonStatus, Self::Error> {
        Ok(JsonStatus::Json)
    }
}

fn impossible_members(w: &OSWorker, members: &[Ty], aliased: bool) -> Vec<(usize, String)> {
    let ctx = RuntimeTypeContext::from_worker(w);
    let Ok(analysis) = JsonInhabitance::of_all(
        members.iter().map(RealizedTy::as_runtime_ty),
        &Declarations(&ctx),
        JsonNaming::new(aliased),
    ) else {
        return Vec::new();
    };
    members
        .iter()
        .enumerate()
        .filter(|(_, m)| analysis.status(m.as_runtime_ty()) != JsonStatus::Json)
        .map(|(index, m)| {
            let named = format!("`{m}`");
            let reason = analysis.witness(m.as_runtime_ty()).reason();
            let reason = match reason.strip_prefix(&named) {
                Some(rest) => format!("it{rest}"),
                None => reason,
            };
            (index, format!("{named} is not possible here: {reason}"))
        })
        .collect()
}

// ============================================================================
// Unions told apart by a tag (`@json.fallback`)
// ============================================================================

/// Appends the members of `ty`, seen through nested unions and aliases.
fn flatten_members(w: &OSWorker, ty: &Ty, within: &mut Vec<usize>, out: &mut Vec<Ty>) {
    match ty {
        Ty::Union(members) => {
            for m in members {
                flatten_members(w, m, within, out);
            }
        }
        Ty::TypeAlias(head) if json_alias_head(w).is_none_or(|json| json != *head) => {
            let addr = head.declaration().addr().as_ptr() as usize;
            if !within.contains(&addr) {
                // SAFETY: alias declarations never move.
                let alias = unsafe { head.declaration().cast::<TypeAliasObject>().as_ref() };
                within.push(addr);
                flatten_members(w, &alias.definition, within, out);
                within.pop();
            }
        }
        _ => out.push(ty.clone()),
    }
}

/// A field's JSON key, the literal it must hold and whether errors show it.
type LiteralTag = (String, Literal, bool);

/// The fields of the class `member` that a literal type fixes, by JSON key, or
/// `None` if it is no class with fields of its own. The other result says
/// whether it has a `@json.fallback` field.
fn literal_tags(w: &OSWorker, member: &Ty, aliased: bool) -> Option<(Vec<LiteralTag>, bool)> {
    let Ty::Class(head, args) = member else {
        return None;
    };
    // SAFETY: class declarations never move.
    let cls = unsafe { head.declaration().cast::<ClassObject>().as_ref() };
    if cls.kind().contains(ClassKind::RUST) {
        return None;
    }
    let tags = cls
        .fields()
        .iter()
        .filter_map(|f| match &*field_type(w, &f.ty, args) {
            Ty::Literal(lit, _) => Some((
                field_json_key(f, aliased).to_owned(),
                lit.clone(),
                has_json_key(f, aliased),
            )),
            _ => None,
        })
        .collect();
    Some((tags, cls.fields().iter().any(|f| f.attrs.json_fallback)))
}

fn untagged_message(untold: Untagged, tagged: &[Ty]) -> String {
    match untold {
        Untagged::NoTag => "the union's `@json.fallback` class has no literal field".into(),
        Untagged::Member(member) => format!(
            "`{}` lacks the tag of the union's `@json.fallback` class",
            tagged[member]
        ),
        Untagged::Overlap(first, second) => format!(
            "no literal field tells `{}` from `{}`",
            tagged[first], tagged[second]
        ),
    }
}

/// The member of a union with a `@json.fallback` class that the literal fields
/// in `node` select: the fallback itself if none of the others has that tag.
/// `None` if the union has no such class or `node` is no object.
fn tagged_member(
    w: &OSWorker,
    node: &JsonNode,
    members: &[Ty],
    aliased: bool,
) -> Option<Result<Ty, DecodeErr>> {
    let JsonNode::Object(entries) = node else {
        return None;
    };
    let mut flat = Vec::new();
    for member in members {
        flatten_members(w, member, &mut Vec::new(), &mut flat);
    }
    let (fallback, fallback_tags) = flat.iter().find_map(|member| {
        let (tags, true) = literal_tags(w, member, aliased)? else {
            return None;
        };
        let tags: Vec<_> = tags.into_iter().map(|(key, lit, _)| (key, lit)).collect();
        Some((member.clone(), tags))
    })?;

    let mut tagged = Vec::new();
    let mut tags = Vec::new();
    let mut untagged = None;
    for member in flat {
        if member == fallback || member_fit(w, &member, node, &mut Vec::new()).is_none() {
            continue;
        }
        match literal_tags(w, &member, aliased) {
            Some((all, false)) => {
                let shown = all.into_iter().filter(|(_, _, shown)| *shown);
                tags.push(shown.map(|(key, lit, _)| (key, lit)).collect());
                tagged.push(member);
            }
            _ => untagged = Some(member),
        }
    }
    if let Some(member) = untagged {
        return Some(Err(DecodeErr::new(format!(
            "`{member}` has no literal field to tell it from the union's `@json.fallback` member"
        ))));
    }
    let tree = match tag_tree(&tags, &fallback_tags) {
        Ok(tree) => tree,
        Err(untold) => return Some(Err(DecodeErr::new(untagged_message(untold, &tagged)))),
    };

    let mut cursor = &tree;
    loop {
        let (key, arms) = match cursor {
            TagTree::Member(index) => return Some(Ok(tagged.swap_remove(*index))),
            TagTree::Read { key, arms } => (key, arms),
        };
        let Some(value) = JsonNode::object_get(entries, key) else {
            return Some(Err(DecodeErr::new(format!(
                "missing required field `{key}`"
            ))));
        };
        if let Some((_, next)) = arms.iter().find(|(lit, _)| literal_matches(value, lit)) {
            cursor = next;
            continue;
        }
        let fallback_literals = fallback_tags.iter().filter(|(k, _)| k == key);
        let mut fits = false;
        let mut kind = "";
        for lit in arms
            .iter()
            .map(|(lit, _)| lit)
            .chain(fallback_literals.map(|(_, lit)| lit))
        {
            let (lit_fits, lit_kind) = fits_literal_kind(value, lit);
            fits |= lit_fits;
            kind = lit_kind;
        }
        return Some(if fits {
            Ok(fallback)
        } else {
            Err(DecodeErr {
                path: format!(".{key}"),
                ..DecodeErr::new(format!("expected {kind}"))
            })
        });
    }
}
