//! The mistakes `@json` attributes make possible, as compile errors.
//!
//! The attributes describe how a class reads and writes JSON, so each of these
//! is a class whose JSON would quietly not be what its declaration says: an
//! override the attributes never reach, a key held by the wrong field, or a
//! union whose members can't be told apart by their tags.

use std::borrow::Cow;

use baml_base::{LangPackage, Literal, Name, SourceRoot};
use baml_compiler2_hir::loc::{ClassLoc, DeclRef};
use baml_type::{
    DeclName, Ty,
    json_tags::{Untagged, tag_tree},
};
use rustc_hash::FxHashSet;
use text_size::TextRange;

use crate::{
    diagnostics::TirTypeError,
    tags::{StdlibTags, checked_class_tags, stdlib_tags},
};

/// The interface each class or enum in `package` overrides, by its name and
/// sorted by it: `baml.ToJson` or `baml.FromJson`, when an impl provides the
/// method, for any instantiation. An impl's own package holds it, since the
/// type's package or the interface's has to.
#[salsa::tracked(returns(ref))]
pub fn json_overrides(
    db: &dyn baml_compiler2_hir::Db,
    package: SourceRoot,
) -> Vec<(DeclName, &'static str)> {
    let mut overrides = Vec::new();
    for &block in crate::impls::package_impl_locs(db, package) {
        let Some(facts) = crate::impls::impl_facts(db, block).resolved() else {
            continue;
        };
        let lang = baml_compiler2_hir::package::lang_roots(db);
        let is = |name| {
            facts
                .interface
                .name
                .is_lang_root_type(lang, LangPackage::Baml, name)
        };
        let (interface, method) = if is("ToJson") {
            ("baml.ToJson", "to_json")
        } else if is("FromJson") {
            ("baml.FromJson", "from_json")
        } else {
            continue;
        };
        let provides = baml_compiler2_hir::item_data::impl_block_data(db, block)
            .methods
            .iter()
            .any(|&function| {
                baml_compiler2_hir::item_data::function_data(db, function)
                    .name
                    .as_str()
                    == method
            });
        if !provides {
            continue;
        }
        if let Ty::Class(head, _) | Ty::Enum(head) = facts.for_ty_pattern.to_plain() {
            overrides.push((head, interface));
        }
    }
    overrides.sort();
    overrides
}

/// The interface `head` overrides, in [`json_overrides`]' list.
pub fn override_of<'a>(
    overrides: &'a [(DeclName, &'static str)],
    head: &DeclName,
) -> Option<&'a str> {
    let at = overrides.partition_point(|(name, _)| name < head);
    overrides
        .get(at)
        .filter(|(name, _)| name == head)
        .map(|(_, interface)| *interface)
}

/// A class's field, with the stdlib tags it carries.
pub(crate) struct TaggedField<'db> {
    pub(crate) name: &'db Name,
    pub(crate) ty: Cow<'db, Ty>,
    pub(crate) tags: StdlibTags,
}

impl TaggedField<'_> {
    /// Whether the field holds the keys no other field reads.
    fn is_rest(&self) -> bool {
        self.tags.json_flatten || self.tags.json_fallback
    }
}

/// The fields of `class` at `args`, or as declared when `args` is empty.
pub(crate) fn tagged_fields<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
    args: &[Ty],
) -> Vec<TaggedField<'db>> {
    let params = crate::lower::class_generic_frame(db, class);
    let at_args = |ty: &'db Ty| {
        if args.is_empty() {
            return Cow::Borrowed(ty);
        }
        let limit = crate::facts::MAX_PLAIN_TY_NODES;
        crate::facts::bounded_substitute_ty(&params, ty, args, limit)
            .map_or(Cow::Borrowed(ty), Cow::Owned)
    };
    crate::lower::resolve_class_fields(db, class)
        .iter()
        .zip(&checked_class_tags(db, class).field_tags)
        .map(|((name, ty), tags)| TaggedField {
            name,
            ty: at_args(ty),
            tags: stdlib_tags(db, tags),
        })
        .collect()
}

/// The compile errors of `class`'s own `@json` attributes, at the field or
/// class name they are about.
pub fn class_errors<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
    head: &DeclName,
    overrides: &[(DeclName, &'static str)],
) -> Vec<(TextRange, TirTypeError)> {
    let data = baml_compiler2_hir::item_data::class_data(db, class);
    let source_map = baml_compiler2_hir::item_data::class_source_map(db, class);
    let fields = tagged_fields(db, class, &[]);
    let spanned = || {
        fields
            .iter()
            .zip(source_map.field_name_spans.iter().copied())
    };
    let mut errors = Vec::new();

    let mut held_rest = false;
    for (field, span) in spanned().filter(|(field, _)| field.is_rest()) {
        let tags = &field.tags;
        let attribute = if tags.json_fallback {
            "@baml.json.Fallback"
        } else {
            "@baml.json.Flatten"
        };
        let mut report = |error| errors.push((span, error));
        if !is_json_object(db, &field.ty) {
            report(TirTypeError::JsonRestFieldType {
                attribute,
                field: field.name.clone(),
            });
        }
        if tags.json_rename.is_some() {
            report(TirTypeError::JsonRestRenamed {
                attribute,
                field: field.name.clone(),
            });
        }
        if tags.skip {
            report(TirTypeError::JsonAttributeSkipped {
                field: field.name.clone(),
            });
        }
        if held_rest || (tags.json_flatten && tags.json_fallback) {
            report(TirTypeError::JsonRestRepeated {
                class: data.name.clone(),
            });
        }
        held_rest = true;
    }

    if fields.iter().any(|field| field.tags.json_fallback) {
        let mut has_tag = false;
        for (field, span) in spanned().filter(|(field, _)| !field.is_rest()) {
            if literal_of(db, &field.ty).is_none() {
                errors.push((
                    span,
                    TirTypeError::JsonFallbackFieldNotLiteral {
                        class: data.name.clone(),
                        field: field.name.clone(),
                    },
                ));
            } else if field.tags.skip {
                errors.push((
                    span,
                    TirTypeError::JsonAttributeSkipped {
                        field: field.name.clone(),
                    },
                ));
            } else {
                has_tag = true;
            }
        }
        if !has_tag {
            errors.push((
                source_map.name_span,
                TirTypeError::JsonFallbackNoTag {
                    class: data.name.clone(),
                },
            ));
        }
    }

    let uses_attributes = stdlib_tags(db, &checked_class_tags(db, class).class_tags)
        .json_omit_nulls
        || fields
            .iter()
            .any(|field| field.tags.json_rename.is_some() || field.is_rest());
    if uses_attributes && let Some(interface) = override_of(overrides, head) {
        errors.push((
            source_map.name_span,
            TirTypeError::JsonAttributesWithOverride {
                name: data.name.clone(),
                interface: interface.to_string(),
            },
        ));
    }
    errors
}

/// The alias `ty` applies and what it stands for, with `on_arg` applied to its
/// arguments. `None` when `ty` is no alias, or stays one: `json`, an alias
/// already in `unfolding`, or one with no definition.
///
/// The arguments are read before the caller enters the alias, so nested
/// applications like `Id<Id<"TAG">>` unwrap both layers without tripping the
/// cycle guard.
fn unfold<'a>(
    db: &dyn baml_compiler2_hir::Db,
    ty: &'a Ty,
    unfolding: &mut Vec<DeclName>,
    on_arg: impl Fn(&Ty, &mut Vec<DeclName>) -> Ty,
) -> Option<(&'a DeclName, Ty)> {
    match ty {
        Ty::TypeAlias(head) if !is_json(db, ty) && !unfolding.contains(head) => {
            let alias = crate::layout::alias_ref_of(db, head)?;
            Some((head, crate::layout::alias_value(db, alias)))
        }
        Ty::GenericTypeAlias(head, args) if !unfolding.contains(head) => {
            let args: Vec<Ty> = args.iter().map(|arg| on_arg(arg, unfolding)).collect();
            let value = crate::facts::uncached_generic_alias_def(db, head, &args)?;
            Some((head, value))
        }
        _ => None,
    }
}

/// `ty`, or the type an alias of it resolves to.
fn resolved(db: &dyn baml_compiler2_hir::Db, ty: &Ty) -> Ty {
    fn go(db: &dyn baml_compiler2_hir::Db, ty: &Ty, unfolding: &mut Vec<DeclName>) -> Ty {
        let Some((head, value)) = unfold(db, ty, unfolding, |arg, active| go(db, arg, active))
        else {
            return ty.clone();
        };
        unfolding.push(head.clone());
        let result = go(db, &value, unfolding);
        unfolding.pop();
        result
    }
    go(db, ty, &mut Vec::new())
}

/// Whether `ty` is `map<string, json>`, through any aliases.
fn is_json_object(db: &dyn baml_compiler2_hir::Db, ty: &Ty) -> bool {
    match resolved(db, ty) {
        Ty::Map { key, value } => {
            matches!(resolved(db, &key), Ty::String) && is_json(db, &resolved(db, &value))
        }
        _ => false,
    }
}

fn is_json(db: &dyn baml_compiler2_hir::Db, ty: &Ty) -> bool {
    matches!(ty, Ty::TypeAlias(head) if crate::impls::is_json_alias(db, head))
}

/// The literal `ty` is, through any aliases.
fn literal_of(db: &dyn baml_compiler2_hir::Db, ty: &Ty) -> Option<Literal> {
    match resolved(db, ty) {
        Ty::Literal(literal, _) => Some(literal),
        _ => None,
    }
}

/// Whether a field of type `ty` is optional: its type is a union with a `null`
/// member, through any aliases. `json` holds `null` as a value.
pub fn is_optional(db: &dyn baml_compiler2_hir::Db, ty: &Ty) -> bool {
    let resolved = resolved(db, ty);
    let mut members = Vec::new();
    members_of(
        db,
        &resolved,
        &mut Vec::new(),
        &mut FxHashSet::default(),
        &mut members,
    );
    matches!(resolved, Ty::Union(_)) && members.contains(&Ty::Null)
}

/// The first union in `ty` that can't pick a member by tag: it has a
/// `@json.fallback` member, and a member the tags can't tell apart.
pub fn union_error(db: &dyn baml_compiler2_hir::Db, ty: &Ty) -> Option<TirTypeError> {
    match ty {
        Ty::Union(members) => fallback_union_error(db, &flat_members(db, ty))
            .or_else(|| members.iter().find_map(|member| union_error(db, member))),
        Ty::List(element) => union_error(db, element),
        Ty::Map { value, .. } => union_error(db, value),
        Ty::Class(_, args) => args.iter().find_map(|arg| union_error(db, arg)),
        _ => None,
    }
}

/// The non-alias members of `ty`, unions flattened. `json` stays one member.
pub fn flat_members(db: &dyn baml_compiler2_hir::Db, ty: &Ty) -> Vec<Ty> {
    let mut flat = Vec::new();
    members_of(
        db,
        ty,
        &mut Vec::new(),
        &mut FxHashSet::default(),
        &mut flat,
    );
    flat
}

/// [`flat_members`], without the aliases in `unfolding`.
///
/// `done` holds the plain aliases whose members `out` has, or will once the
/// ones being read are finished: aliases that share others would otherwise be
/// read once for each path to them. It serves one list of applied generic
/// aliases, since those decide what `unfold` leaves out.
fn members_of(
    db: &dyn baml_compiler2_hir::Db,
    ty: &Ty,
    unfolding: &mut Vec<DeclName>,
    done: &mut FxHashSet<DeclName>,
    out: &mut Vec<Ty>,
) {
    // An argument is flattened too, since `Id<Id<Fallback> | Other>` would
    // otherwise reach the inner `Id` inside the outer one.
    let flat_arg = |arg: &Ty, unfolding: &mut Vec<DeclName>| {
        let mut flat = Vec::new();
        members_of(db, arg, unfolding, &mut FxHashSet::default(), &mut flat);
        match flat.len() {
            0 => arg.clone(),
            1 => flat.remove(0),
            _ => Ty::Union(flat.into_boxed_slice()),
        }
    };
    if let Ty::TypeAlias(head) = ty
        && !done.insert(head.clone())
    {
        return;
    }
    if let Ty::Union(members) = ty {
        for member in members {
            members_of(db, member, unfolding, done, out);
        }
    } else if let Some((head, value)) = unfold(db, ty, unfolding, flat_arg) {
        unfolding.push(head.clone());
        match ty {
            Ty::TypeAlias(_) => members_of(db, &value, unfolding, done, out),
            _ => members_of(db, &value, unfolding, &mut FxHashSet::default(), out),
        }
        unfolding.pop();
    } else if (!matches!(ty, Ty::TypeAlias(_) | Ty::GenericTypeAlias(..)) || is_json(db, ty))
        && !out.contains(ty)
    {
        out.push(ty.clone());
    }
}

/// Each literal field among `fields`, by its JSON key under declared or
/// aliased names.
fn literals(
    db: &dyn baml_compiler2_hir::Db,
    fields: &[TaggedField<'_>],
    aliased: bool,
) -> Vec<(String, Literal)> {
    fields
        .iter()
        .filter(|field| !field.tags.skip)
        .filter_map(|field| {
            let alias = field.tags.alias.as_deref().filter(|_| aliased);
            let key = field
                .tags
                .json_rename
                .as_deref()
                .or(alias)
                .unwrap_or(field.name.as_str());
            Some((key.to_string(), literal_of(db, &field.ty)?))
        })
        .collect()
}

/// Why the union of `members` can't pick by tag, under either naming:
/// `baml.json` reads aliased names when a call asks it to.
fn fallback_union_error(db: &dyn baml_compiler2_hir::Db, members: &[Ty]) -> Option<TirTypeError> {
    let lang = baml_compiler2_hir::package::lang_roots(db);
    let mut fallback: Option<(&DeclName, Vec<TaggedField<'_>>)> = None;
    let mut tagged: Vec<(&Ty, Vec<TaggedField<'_>>)> = Vec::new();
    let mut untagged: Vec<&Ty> = Vec::new();
    for member in members {
        match member {
            // Media reads its own tagged object, with nothing to match on.
            Ty::Class(head, _)
                if baml_type::compiler_aliases::media_class(lang, head).is_some() =>
            {
                untagged.push(member);
            }
            Ty::Class(head, args) => {
                // A class this check can't see, one from a package served from
                // its interface, is taken at its word.
                let Some(DeclRef::Source(class)) = crate::layout::class_ref_of(db, head) else {
                    continue;
                };
                let fields = tagged_fields(db, class, args);
                if !fields.iter().any(|field| field.tags.json_fallback) {
                    tagged.push((member, fields));
                } else if fallback.is_none() {
                    fallback = Some((head, fields));
                } else {
                    untagged.push(member);
                }
            }
            // Each reads any object, with nothing to match on.
            Ty::Map { .. } | Ty::Unknown | Ty::Interface(..) | Ty::TypeVar(_) => {
                untagged.push(member);
            }
            member if is_json(db, member) => untagged.push(member),
            _ => {}
        }
    }
    let (head, fallback) = fallback?;
    let untagged_member = |member: &Ty| TirTypeError::JsonFallbackUntaggedMember {
        fallback: head.name().clone(),
        member: member.clone(),
    };
    if let Some(member) = untagged.first() {
        return Some(untagged_member(member));
    }
    [false, true].into_iter().find_map(|aliased| {
        let literal_sets: Vec<_> = tagged
            .iter()
            .map(|(_, fields)| literals(db, fields, aliased))
            .collect();
        match tag_tree(&literal_sets, &literals(db, &fallback, aliased)) {
            Ok(_) | Err(Untagged::NoTag) => None,
            Err(Untagged::Member(index)) => Some(untagged_member(tagged[index].0)),
            Err(Untagged::Overlap(first, second)) => Some(TirTypeError::JsonFallbackOverlap {
                first: tagged[first].0.clone(),
                second: tagged[second].0.clone(),
            }),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each level names both aliases of the one before, so there are 2^60
    /// paths to the first.
    #[test]
    fn members_of_aliases_that_share_aliases_are_read_once() {
        use std::fmt::Write as _;

        let mut src = String::from("type A0 = int | string\ntype B0 = string | null\n");
        for i in 1..=60 {
            let below = i - 1;
            let _ = writeln!(src, "type A{i} = A{below} | B{below}");
            let _ = writeln!(src, "type B{i} = A{below} | B{below} | bool");
        }
        let (db, root) = crate::test_heads::make_test_db(&src);
        let ty = Ty::TypeAlias(DeclName::in_root(root, Vec::new(), Name::new("A60")));
        assert!(is_optional(&db, &ty));
        assert!(union_error(&db, &ty).is_none());
    }
}
