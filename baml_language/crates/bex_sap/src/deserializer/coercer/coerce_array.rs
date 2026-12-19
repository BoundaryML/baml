use super::{ParsingContext, ParsingError, ScopeStep, TypeCoercer, VisitedType};
use crate::{
    baml_value::BamlArray,
    deserializer::{
        deserialize_flags::{DeserializerConditions, Flag},
        types::{BamlValueWithFlags, DeserializerMeta, ValueWithFlags},
    },
    jsonish::CompletionState,
    sap_model::{ArrayTy, TyResolvedRef, TypeIdent},
};

fn extract_union_winner_index<N: TypeIdent>(
    value: &BamlValueWithFlags<'_, '_, '_, N>,
) -> Option<usize> {
    value
        .conditions()
        .flags()
        .iter()
        .rev()
        .find_map(|flag| match flag {
            Flag::UnionMatch(idx, _) => Some(*idx),
            _ => None,
        })
}

impl<'s, 'v, 't, N: TypeIdent> TypeCoercer<'s, 'v, 't, N> for ArrayTy<'t, N>
where
    't: 's,
    's: 'v,
{
    fn try_cast(
        ctx: &ParsingContext<'s, 'v, 't, N>,
        target: &'t Self,
        value: &'v crate::jsonish::Value<'s>,
    ) -> Option<ValueWithFlags<'s, 'v, 't, Self::Value, N>> {
        let element_type = ctx.db.resolve(&target.ty).ok()?;

        let crate::jsonish::Value::Array(arr, completion_state) = value else {
            return None;
        };

        let flags = match completion_state {
            CompletionState::Incomplete => {
                DeserializerConditions::new().with_flag(Flag::Incomplete)
            }
            CompletionState::Complete => DeserializerConditions::new(),
        };

        if arr.is_empty() {
            return Some(ValueWithFlags::new(
                BamlArray { value: Vec::new() },
                DeserializerMeta {
                    flags,
                    ty: TyResolvedRef::Array(target),
                },
            ));
        }

        let mut items = Vec::with_capacity(arr.len());
        let mut last_union_hint: Option<usize> = None;
        for (i, item) in arr.iter().enumerate() {
            let child_ctx = ctx.enter_scope_with_hint(ScopeStep::Index(i), last_union_hint);
            let v = TyResolvedRef::try_cast(&child_ctx, element_type, item)?;

            last_union_hint = extract_union_winner_index(&v);
            items.push(v);
        }

        Some(ValueWithFlags::new(
            BamlArray { value: items },
            DeserializerMeta {
                flags,
                ty: TyResolvedRef::Array(target),
            },
        ))
    }

    fn coerce(
        ctx: &ParsingContext<'s, 'v, 't, N>,
        target: &'t Self,
        value: &'v crate::jsonish::Value<'s>,
    ) -> Result<Option<ValueWithFlags<'s, 'v, 't, Self::Value, N>>, ParsingError> {
        let element_type = ctx
            .db
            .resolve(&target.ty)
            .map_err(|ident| ctx.error_type_resolution(ident))?;

        let mut items = vec![];
        let mut flags = DeserializerConditions::new();

        match value {
            crate::jsonish::Value::Array(arr, c) => {
                if matches!(c, CompletionState::Incomplete) {
                    flags.add_flag(Flag::Incomplete);
                }

                let mut last_union_hint: Option<usize> = None;
                for (i, item) in arr.iter().enumerate() {
                    let child_ctx = ctx.enter_scope_with_hint(ScopeStep::Index(i), last_union_hint);
                    match TyResolvedRef::coerce(&child_ctx, element_type, item) {
                        Ok(Some(v)) => {
                            last_union_hint = extract_union_winner_index(&v);
                            items.push(v);
                        }
                        Ok(None) => {
                        }
                        Err(e) => flags.add_flag(Flag::ArrayItemParseError(i, e)),
                    }
                }
            }
            v => {
                let visited = VisitedType::Array(::core::ptr::from_ref(target).cast());
                if ctx.is_visiting(&visited, v, true) {
                    return Ok(None);
                }
                flags.add_flag(Flag::SingleToArray);
                let ctx = ctx
                    .visit(visited, v, true)
                    .enter_scope(ScopeStep::Implied(None));
                match TyResolvedRef::coerce(&ctx, element_type, v) {
                    Ok(Some(v)) => items.push(v),
                    Ok(None) => return Ok(None),
                    Err(e) => flags.add_flag(Flag::ArrayItemParseError(0, e)),
                }
            }
        }

        let ret = BamlArray { value: items };

        Ok(Some(ValueWithFlags::new(
            ret,
            DeserializerMeta {
                flags,
                ty: TyResolvedRef::Array(target),
            },
        )))
    }
}
