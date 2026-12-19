use std::{
    borrow::Cow,
    collections::{HashMap, hash_map},
};

use indexmap::IndexMap;

use super::{ParsingContext, ScopeStep, VisitedType};
use crate::{
    baml_value::{BamlClass, BamlValue},
    deserializer::{
        coercer::{
            ParsingError, TypeCoercer, array_helper, match_string::matches_string_to_string,
        },
        deserialize_flags::{DeserializerConditions, Flag},
        types::{BamlValueWithFlags, DeserializerMeta, ValueWithFlags},
    },
    jsonish::{self, CompletionState},
    sap_model::{ClassTy, DefaultValue, TyResolvedRef, TypeIdent},
};

impl<'s, 'v, 't, N: TypeIdent> TypeCoercer<'s, 'v, 't, N> for ClassTy<'t, N>
where
    't: 's,
    's: 'v,
{
    fn try_cast(
        ctx: &ParsingContext<'s, 'v, 't, N>,
        class_ty: &'t Self,
        value: &'v crate::jsonish::Value<'s>,
    ) -> Option<ValueWithFlags<'s, 'v, 't, BamlClass<'s, 'v, 't, N>, N>> {
        let name = &class_ty.name;

        let crate::jsonish::Value::Object(obj, completion_state) = value else {
            return None;
        };

        let flags = match completion_state {
            CompletionState::Incomplete if class_ty.stream_done => return None,
            CompletionState::Incomplete => {
                DeserializerConditions::new().with_flag(Flag::Incomplete)
            }
            CompletionState::Complete => DeserializerConditions::new(),
        };

        let ctx = {
            let visited = VisitedType::Class(name);

            if ctx.is_visiting(&visited, value, false) {
                return None;
            }

            &ctx.visit(visited, value, false)
        };

        let mut obj: HashMap<&str, &jsonish::Value<'s>> =
            obj.iter().map(|(k, v)| (k.as_ref(), v)).collect();

        let mut field_data = IndexMap::new();
        for field in &class_ty.fields {
            let ty = ctx.db.resolve(&field.ty).ok()?;

            let matched_key = obj.keys().find(|k| field.key_matches(k)).copied();
            let Some(key) = matched_key else {
                return None;
            };

            let value = obj.remove(key).unwrap();
            if field.stream_done && value.completion_state() == &CompletionState::Incomplete {
                return None;
            }
            let value = TyResolvedRef::try_cast(ctx, ty, value)?;
            field_data.insert(&*field.name, value);
        }
        if !obj.is_empty() {
            return None;
        }

        Some(ValueWithFlags::new(
            BamlClass {
                name: &class_ty.name,
                value: field_data,
            },
            DeserializerMeta {
                flags,
                ty: TyResolvedRef::Class(class_ty),
            },
        ))
    }

    fn coerce(
        ctx: &ParsingContext<'s, 'v, 't, N>,
        class_ty: &'t Self,
        value: &'v crate::jsonish::Value<'s>,
    ) -> Result<Option<ValueWithFlags<'s, 'v, 't, BamlClass<'s, 'v, 't, N>, N>>, ParsingError> {

        let visited = VisitedType::Class(&class_ty.name);

        if ctx.is_visiting(&visited, value, true) {
            return Err(ctx.error_circular_reference(&class_ty.name.to_string(), value));
        }

        let nested_ctx = Some(ctx.visit(visited, value, true));

        let ctx = nested_ctx.as_ref().unwrap_or(ctx);

        match value {
            jsonish::Value::Object(_, CompletionState::Incomplete) if class_ty.stream_done => {
                Ok(None)
            }
            jsonish::Value::Object(obj, c) => {
                let is_incomplete = c == &CompletionState::Incomplete;
                let mut flags = DeserializerConditions::new();
                if is_incomplete {
                    flags.add_flag(Flag::Incomplete);
                }
                let mut extra_keys = IndexMap::new();
                let mut entries = HashMap::new();
                for (key, v) in obj {
                    let Some(field) = class_ty.fields.iter().find(|f| {
                        if f.aliases.is_empty() {
                            matches_string_to_string(ctx, key, &f.name)
                        } else {
                            f.aliases
                                .iter()
                                .any(|a| matches_string_to_string(ctx, key, a))
                        }
                    }) else {
                        extra_keys.insert(key.clone(), v);
                        continue;
                    };

                    let entry = if field.stream_done
                        && v.completion_state() == &CompletionState::Incomplete
                    {
                        FieldEntry::Held(v)
                    } else {
                        let scope = ctx.enter_scope(ScopeStep::Field {
                            name: field.name.to_string(),
                            key: key.to_string(),
                        });
                        let resolved = scope
                            .db
                            .resolve(&field.ty)
                            .map_err(|ident| scope.error_type_resolution(ident));
                        match resolved
                            .and_then(|resolved| TyResolvedRef::coerce(&scope, resolved, v))
                        {
                            Ok(Some(parsed)) => FieldEntry::Parsed(parsed),
                            Ok(None) => FieldEntry::Held(v),
                            Err(e) => FieldEntry::Failed(e),
                        }
                    };

                    match entries.entry(field.name.clone()) {
                        hash_map::Entry::Occupied(_) => {}
                        hash_map::Entry::Vacant(slot) => {
                            slot.insert(entry);
                        }
                    }
                }

                if entries.is_empty()
                    && !extra_keys.is_empty()
                    && let [field] = class_ty.fields.as_slice()
                {
                    let scope = ctx.enter_scope(ScopeStep::Implied(Some(field.name.to_string())));
                    let resolved = scope
                        .db
                        .resolve(&field.ty)
                        .map_err(|ident| scope.error_type_resolution(ident));
                    let parsed = resolved
                        .and_then(|resolved| TyResolvedRef::coerce(&scope, resolved, value))
                        .map(|v| v.map(|v| v.with_flag(Flag::ImpliedKey(field.name.clone()))));

                    if let Ok(Some(parsed_value)) = parsed {
                        entries.insert(field.name.clone(), FieldEntry::Parsed(parsed_value));
                    } else {
                        for (key, v) in extra_keys {
                            flags.add_flag(Flag::ExtraKey(key, Cow::Borrowed(v)));
                        }
                    }
                } else {
                    for (key, v) in extra_keys {
                        flags.add_flag(Flag::ExtraKey(key, Cow::Borrowed(v)));
                    }
                }
                class_from_entries(ctx, class_ty, is_incomplete, entries, flags)
            }
            jsonish::Value::Array(items, c) => {
                let mut completed = Vec::new();
                if let [field] = class_ty.fields.as_slice()
                    && let scope = ctx.enter_scope(ScopeStep::Implied(Some(field.name.to_string())))
                    && let Ok(Some(mut parsed)) = scope
                        .db
                        .resolve(&field.ty)
                        .map_err(|ident| scope.error_type_resolution(ident))
                        .and_then(|resolved| TyResolvedRef::coerce(&scope, resolved, value))
                {
                    let mut flags = DeserializerConditions::new();
                    if c == &CompletionState::Incomplete {
                        flags.add_flag(Flag::Incomplete);
                    }
                    parsed.add_flag(Flag::ImpliedKey(field.name.clone()));
                    flags.add_flag(Flag::InferedObject(Cow::Borrowed(value)));
                    let mut entries = IndexMap::new();
                    entries.insert(&*field.name, parsed);

                    let cls_value = BamlClass {
                        name: &class_ty.name,
                        value: entries,
                    };
                    let cls_meta = DeserializerMeta::new(TyResolvedRef::Class(class_ty));
                    completed.push(Ok(ValueWithFlags::new(
                        BamlValue::Class(cls_value),
                        cls_meta,
                    )
                    .with_flags(flags.flags)));
                }

                let singular = array_helper::coerce_array_to_singular(
                    ctx,
                    TyResolvedRef::Class(class_ty),
                    items.iter(),
                    &|value| {
                        Self::coerce(ctx, class_ty, value)
                            .map(|v| v.map(|v| v.map_value(BamlValue::Class)))
                    },
                );
                match singular {
                    Ok(Some(v)) => completed.push(Ok(v)),
                    Ok(None) => {}
                    Err(e) => completed.push(Err(e)),
                }

                if completed.is_empty() {
                    Err(ctx.error_unexpected_type(class_ty, value))
                } else {
                    array_helper::pick_best(
                        ctx,
                        TyResolvedRef::Class(class_ty),
                        completed.into_iter().map(|r| r.map(Some)).collect(),
                    )
                    .map_err(|e| ctx.error_unexpected_type(class_ty, value).with_cause(e))
                    .map(|v| {
                        v.map(|v| {
                            v.map_value(|v| match v {
                                BamlValue::Class(cls) => cls,
                                _ => unreachable!("We just wrapped it in a BamlValue::Class"),
                            })
                        })
                    })
                }
            }
            x if class_ty.fields.len() == 1 => {
                let mut flags = DeserializerConditions::new();
                if x.completion_state() == &CompletionState::Incomplete {
                    flags.add_flag(Flag::Incomplete);
                }
                let field = &class_ty.fields[0];
                let scope = ctx.enter_scope(ScopeStep::Implied(Some(field.name.to_string())));
                let field_ty = scope
                    .db
                    .resolve(&field.ty)
                    .map_err(|ident| scope.error_type_resolution(ident))?;
                match TyResolvedRef::coerce(&scope, field_ty, x) {
                    Ok(Some(mut field_value)) => {
                        field_value
                            .meta
                            .flags
                            .add_flag(Flag::ImpliedKey(field.name.clone()));
                        flags.add_flag(Flag::InferedObject(Cow::Borrowed(x)));

                        let mut entries = IndexMap::new();
                        entries.insert(&*field.name, field_value);
                        let cls_value = BamlClass {
                            name: &class_ty.name,
                            value: entries,
                        };
                        let cls_meta = DeserializerMeta::new(TyResolvedRef::Class(class_ty));
                        Ok(Some(
                            ValueWithFlags::new(cls_value, cls_meta).with_flags(flags.flags),
                        ))
                    }
                    Ok(None) => Err(ctx.error_unexpected_type(class_ty, x)),
                    Err(e) => Err(e),
                }
            }
            _ => Err(ctx.error_unexpected_type(class_ty, value)),
        }
    }
}

enum FieldEntry<'s, 'v, 't, N: TypeIdent>
where
    's: 'v,
{
    Parsed(BamlValueWithFlags<'s, 'v, 't, N>),
    Failed(ParsingError),
    Held(&'v jsonish::Value<'s>),
}

fn class_from_entries<'s, 'v, 't, N: TypeIdent>(
    ctx: &ParsingContext<'s, 'v, 't, N>,
    class_ty: &'t ClassTy<'t, N>,
    is_incomplete: bool,
    mut entries: HashMap<Cow<'s, str>, FieldEntry<'s, 'v, 't, N>>,
    flags: DeserializerConditions<'s, 'v, 't, N>,
) -> Result<Option<ValueWithFlags<'s, 'v, 't, BamlClass<'s, 'v, 't, N>, N>>, ParsingError>
where
    't: 's,
    's: 'v,
{
    let mut field_data = IndexMap::new();
    let mut err_unparsed = Vec::new();
    let mut err_missing = Vec::new();
    for field in &class_ty.fields {
        let ty = ctx
            .db
            .resolve(&field.ty)
            .map_err(|ident| ctx.error_type_resolution(ident))?;
        let field_entry = match entries.remove(field.name.as_ref()) {
            Some(FieldEntry::Parsed(parsed)) => parsed,
            Some(FieldEntry::Failed(e)) => {
                err_unparsed.push((&field.name, e));
                continue;
            }
            Some(FieldEntry::Held(had)) => {
                debug_assert!(
                    is_incomplete,
                    "a complete object holds only complete values"
                );
                let default = ctx
                    .db
                    .field_default(field)
                    .map_err(|ident| ctx.error_type_resolution(ident))?;
                match &*default {
                    DefaultValue::Never => return Ok(None),
                    default => ValueWithFlags::new(
                        ty.from_literal(default, ctx)?,
                        DeserializerMeta::new(ty),
                    )
                    .with_flag(Flag::DefaultFromInProgress(Cow::Borrowed(had))),
                }
            }
            None if is_incomplete => {
                let default = ctx
                    .db
                    .field_default(field)
                    .map_err(|ident| ctx.error_type_resolution(ident))?;
                match &*default {
                    DefaultValue::Never => return Ok(None),
                    default => ValueWithFlags::new(
                        ty.from_literal(default, ctx)?,
                        DeserializerMeta::new(ty),
                    )
                    .with_flag(Flag::Pending),
                }
            }
            None => match ctx
                .db
                .missing_default(&field.ty)
                .map_err(|ident| ctx.error_type_resolution(ident))?
            {
                DefaultValue::Never => {
                    err_missing.push(field.name.clone());
                    continue;
                }
                default => {
                    let flag = if ty.is_optional(ctx.db) {
                        Flag::OptionalDefaultFromNoValue
                    } else {
                        Flag::DefaultFromNoValue
                    };
                    ValueWithFlags::new(ty.from_literal(&default, ctx)?, DeserializerMeta::new(ty))
                        .with_flag(flag)
                }
            },
        };
        field_data.insert(&*field.name, field_entry);
    }
    if !err_unparsed.is_empty() || !err_missing.is_empty() {
        return Err(ctx.error_missing_required_field(err_unparsed, err_missing, None));
    }

    Ok(Some(ValueWithFlags::new(
        BamlClass {
            name: &class_ty.name,
            value: field_data,
        },
        DeserializerMeta {
            flags,
            ty: TyResolvedRef::Class(class_ty),
        },
    )))
}
