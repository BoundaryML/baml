use std::{borrow::Cow, collections::VecDeque};

use indexmap::IndexMap;

use super::{ParsingContext, ParsingError, ScopeStep, TypeCoercer};
use crate::{
    baml_value::BamlMap,
    deserializer::{
        deserialize_flags::{DeserializerConditions, Flag},
        types::{BamlValueWithFlags, DeserializerMeta, ValueWithFlags},
    },
    jsonish,
    jsonish::CompletionState,
    sap_model::{MapTy, Ty, TyResolved, TyResolvedRef, TypeIdent},
};

impl<'s, 'v, 't, N: TypeIdent> TypeCoercer<'s, 'v, 't, N> for MapTy<'t, N>
where
    't: 's,
    's: 'v,
{
    fn try_cast(
        ctx: &ParsingContext<'s, 'v, 't, N>,
        map_ty: &'t Self,
        value: &'v crate::jsonish::Value<'s>,
    ) -> Option<ValueWithFlags<'s, 'v, 't, Self::Value, N>> {
        let crate::jsonish::Value::Object(obj, completion_state) = value else {
            return None;
        };

        let mut flags = match completion_state {
            CompletionState::Incomplete => {
                DeserializerConditions::new().with_flag(Flag::Incomplete)
            }
            CompletionState::Complete => DeserializerConditions::new(),
        };

        flags.add_flag(Flag::ObjectToMap(Cow::Borrowed(value)));

        if obj.is_empty() {
            return Some(ValueWithFlags::new(
                BamlMap {
                    value: IndexMap::new(),
                },
                DeserializerMeta {
                    flags,
                    ty: TyResolvedRef::Map(map_ty),
                },
            ));
        }

        let value_ty = ctx.db.resolve(&map_ty.value).ok()?;
        let key_ty = ctx.db.resolve(&map_ty.key).ok()?;

        let items: IndexMap<Cow<'s, str>, BamlValueWithFlags<'s, 'v, 't, N>> = obj
            .iter()
            .map(|(key, value)| {
                let key_as_jsonish = crate::jsonish::Value::String(
                    key.clone().into_owned().into(),
                    crate::jsonish::CompletionState::Complete,
                );
                TyResolvedRef::try_cast(ctx, key_ty, &key_as_jsonish)?;
                TyResolvedRef::try_cast(ctx, value_ty, value)
                    .map(|cast_value| (key.clone(), cast_value))
            })
            .collect::<Option<_>>()?;

        let map = BamlMap { value: items };
        Some(ValueWithFlags::new(
            map,
            DeserializerMeta {
                flags,
                ty: TyResolvedRef::Map(map_ty),
            },
        ))
    }

    fn coerce(
        ctx: &ParsingContext<'s, 'v, 't, N>,
        target: &'t Self,
        value: &'v crate::jsonish::Value<'s>,
    ) -> Result<Option<ValueWithFlags<'s, 'v, 't, Self::Value, N>>, ParsingError> {
        if matches!(value, crate::jsonish::Value::Null) {
            return Err(ctx.error_unexpected_null(target));
        }

        let key_type = ctx
            .db
            .resolve(&target.key)
            .map_err(|ident| ctx.error_type_resolution(ident))?;
        let value_type = ctx
            .db
            .resolve(&target.value)
            .map_err(|ident| ctx.error_type_resolution(ident))?;

        match key_type {
            TyResolvedRef::String(_) | TyResolvedRef::Enum(_) | TyResolvedRef::LiteralString(_) => {
            }

            TyResolvedRef::Union(sub_union) => {
                let mut queue = VecDeque::from_iter(&sub_union.variants);
                while let Some(item) = queue.pop_front() {
                    match item {
                        Ty::ResolvedRef(TyResolvedRef::LiteralString(_))
                        | Ty::Resolved(TyResolved::LiteralString(_)) => continue,
                        Ty::ResolvedRef(TyResolvedRef::Union(nested)) => {
                            queue.extend(&nested.variants);
                        }
                        Ty::Resolved(TyResolved::Union(nested)) => {
                            queue.extend(&nested.variants);
                        }
                        _ => return Err(ctx.error_map_must_have_supported_key(item)),
                    }
                }
            }

            other => return Err(ctx.error_map_must_have_supported_key(&other)),
        }

        let mut flags = DeserializerConditions::new();
        flags.add_flag(Flag::ObjectToMap(Cow::Borrowed(value)));

        let ret = match value {
            jsonish::Value::Object(obj, completion_state) => {
                let mut items = IndexMap::new();
                for (idx, (key, value)) in obj.iter().enumerate() {
                    let coerced_value = match TyResolvedRef::coerce(
                        &ctx.enter_scope(ScopeStep::Key(key.to_string())),
                        value_type,
                        value,
                    ) {
                        Ok(Some(v)) => v,
                        Ok(None) => {
                            continue;
                        }
                        Err(e) => {
                            flags.add_flag(Flag::MapValueParseError(key.clone(), e));
                            continue;
                        }
                    };

                    let key_as_jsonish = jsonish::Value::String(
                        key.clone().into_owned().into(),
                        CompletionState::Complete,
                    );
                    match TyResolvedRef::coerce(ctx, key_type, &key_as_jsonish) {
                        Ok(None) => {
                            unreachable!("key_as_jsonish is defined to be complete");
                        }
                        Ok(Some(_)) => {
                            items.insert(key.clone(), coerced_value);
                        }
                        Err(e) => flags.add_flag(Flag::MapKeyParseError(idx, e)),
                    }
                }
                if *completion_state == CompletionState::Incomplete {
                    flags.add_flag(Flag::Incomplete);
                }
                BamlMap { value: items }
            }
            _ => return Err(ctx.error_unexpected_type(target, value)),
        };

        Ok(Some(
            ValueWithFlags::new(ret, DeserializerMeta::new(TyResolvedRef::Map(target)))
                .with_flags(flags.flags),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sap_model::{NullTy, PrimitiveTy, StringTy, TypeRefDb};

    #[test]
    fn test_empty_map() {
        let target_ty: MapTy<'_, &'static str> = MapTy::new(
            PrimitiveTy::String(StringTy).into(),
            PrimitiveTy::Null(NullTy).into(),
        );
        let db = TypeRefDb::new();

        let ctx = ParsingContext::new(&db);

        let parsed = jsonish::Value::Object(vec![], CompletionState::Complete);
        let casted = MapTy::try_cast(&ctx, &target_ty, &parsed).unwrap();
        assert_eq!(casted.value.value.len(), 0);
    }
}
