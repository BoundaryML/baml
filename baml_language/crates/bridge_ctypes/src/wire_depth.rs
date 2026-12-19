use crate::baml_bridge::cffi::{
    BamlTy, BamlValueMedia, BamlValuePromptAst, BamlValuePromptAstSimple, InboundMapEntry,
    InboundValue, baml_ty::Ty, baml_value_media, baml_value_prompt_ast,
    baml_value_prompt_ast_simple, inbound_map_entry, inbound_value::Value,
};

fn entry_depth(entry: &InboundMapEntry) -> usize {
    let key = usize::from(matches!(
        entry.key,
        Some(inbound_map_entry::Key::EnumKey(_))
    ));
    entry
        .value
        .as_ref()
        .map_or(0, |v| 1 + inbound_value_depth(v))
        .max(key)
}

pub const WIRE_NESTING_LIMIT: usize = 100;

pub const ARGUMENT_DEPTH: usize = 2;

pub const RESULT_DEPTH: usize = 1;

pub fn inbound_value_depth(value: &InboundValue) -> usize {
    let statement = value
        .value_type
        .as_ref()
        .map_or(0, |ty| 1 + baml_ty_depth(ty));
    let payload = match &value.value {
        None
        | Some(
            Value::StringValue(_)
            | Value::IntValue(_)
            | Value::FloatValue(_)
            | Value::BoolValue(_)
            | Value::Uint8arrayValue(_)
            | Value::BigintValue(_)
            | Value::JsNumberValue(_),
        ) => 0,
        Some(Value::EnumValue(_) | Value::Handle(_)) => 1,
        Some(Value::ListValue(list)) => {
            1 + list
                .values
                .iter()
                .map(|item| 1 + inbound_value_depth(item))
                .max()
                .unwrap_or(0)
        }
        Some(Value::MapValue(map)) => {
            1 + map
                .entries
                .iter()
                .map(|entry| 1 + entry_depth(entry))
                .max()
                .unwrap_or(0)
        }
        Some(Value::ClassValue(class)) => {
            1 + class
                .fields
                .iter()
                .map(|entry| 1 + entry_depth(entry))
                .max()
                .unwrap_or(0)
        }
        Some(Value::TyValue(ty)) => 1 + baml_ty_depth(ty),
        Some(Value::MediaValue(media)) => 1 + media_depth(media),
        Some(Value::PromptAstValue(prompt)) => 1 + prompt_depth(prompt),
    };
    statement.max(payload)
}

pub fn baml_ty_depth(ty: &BamlTy) -> usize {
    fn nested(ty: &BamlTy) -> usize {
        1 + baml_ty_depth(ty)
    }
    let deepest = |tys: &[BamlTy]| tys.iter().map(nested).max().unwrap_or(0);
    match &ty.ty {
        None => 0,
        Some(
            Ty::Primitive(_)
            | Ty::Enum(_)
            | Ty::Literal(_)
            | Ty::Unknown(_)
            | Ty::Media(_)
            | Ty::EnumVariant(_)
            | Ty::MetaType(_)
            | Ty::Resource(_)
            | Ty::PromptAst(_)
            | Ty::TypeVar(_)
            | Ty::Never(_),
        ) => 1,
        Some(Ty::ClassTy(class)) => 1 + deepest(&class.type_args),
        Some(Ty::TypeAlias(alias)) => 1 + deepest(&alias.type_args),
        Some(Ty::List(list)) => 1 + list.item.as_ref().map_or(0, |ty| nested(ty)),
        Some(Ty::Tuple(tuple)) => 1 + deepest(&tuple.items),
        Some(Ty::Map(map)) => {
            1 + map
                .key
                .as_ref()
                .map_or(0, |ty| nested(ty))
                .max(map.value.as_ref().map_or(0, |ty| nested(ty)))
        }
        Some(Ty::Optional(optional)) => 1 + optional.inner.as_ref().map_or(0, |ty| nested(ty)),
        Some(Ty::Union(union)) => 1 + deepest(&union.options),
        Some(Ty::Interface(interface)) => {
            1 + deepest(&interface.type_args).max(
                interface
                    .bindings
                    .iter()
                    .map(|binding| 1 + binding.ty.as_ref().map_or(0, nested))
                    .max()
                    .unwrap_or(0),
            )
        }
        Some(Ty::Function(function)) => {
            1 + function
                .params
                .iter()
                .map(|param| 1 + param.ty.as_ref().map_or(0, nested))
                .max()
                .unwrap_or(0)
                .max(function.ret.as_ref().map_or(0, |ty| nested(ty)))
                .max(function.throws.as_ref().map_or(0, |ty| nested(ty)))
        }
        Some(Ty::Future(future)) => {
            1 + future
                .value
                .as_ref()
                .map_or(0, |ty| nested(ty))
                .max(future.error.as_ref().map_or(0, |ty| nested(ty)))
        }
        Some(Ty::AssociatedTypeProjection(projection)) => {
            1 + projection
                .base
                .as_ref()
                .map_or(0, |ty| nested(ty))
                .max(projection.interface.as_ref().map_or(0, |ty| nested(ty)))
        }
    }
}

fn media_depth(media: &BamlValueMedia) -> usize {
    match &media.value {
        None | Some(baml_value_media::Value::Url(_) | baml_value_media::Value::Base64(_)) => 0,
        Some(baml_value_media::Value::FileContent(_)) => 1,
    }
}

fn prompt_depth(prompt: &BamlValuePromptAst) -> usize {
    match &prompt.value {
        None => 0,
        Some(baml_value_prompt_ast::Value::Simple(simple)) => 1 + simple_depth(simple),
        Some(baml_value_prompt_ast::Value::Message(message)) => {
            1 + message
                .content
                .as_ref()
                .map_or(0, |content| 1 + simple_depth(content))
        }
        Some(baml_value_prompt_ast::Value::Multiple(multiple)) => {
            1 + multiple
                .items
                .iter()
                .map(|item| 1 + prompt_depth(item))
                .max()
                .unwrap_or(0)
        }
    }
}

fn simple_depth(simple: &BamlValuePromptAstSimple) -> usize {
    match &simple.value {
        None | Some(baml_value_prompt_ast_simple::Value::String(_)) => 0,
        Some(baml_value_prompt_ast_simple::Value::Media(media)) => 1 + media_depth(media),
        Some(baml_value_prompt_ast_simple::Value::Multiple(multiple)) => {
            1 + multiple
                .items
                .iter()
                .map(|item| 1 + simple_depth(item))
                .max()
                .unwrap_or(0)
        }
    }
}

#[cfg(test)]
mod tests {
    use prost::Message;

    use super::*;
    use crate::baml_bridge::cffi::{InboundListValue, InboundMapEntry, InboundMapValue};

    fn nested_list(levels: usize) -> InboundValue {
        let mut value = InboundValue {
            value_type: None,
            value: Some(Value::IntValue(1)),
        };
        for _ in 0..levels {
            value = InboundValue {
                value_type: None,
                value: Some(Value::ListValue(InboundListValue {
                    values: vec![value],
                })),
            };
        }
        value
    }

    #[test]
    fn the_measure_is_the_decoders() {
        let at_limit = nested_list(50);
        assert_eq!(inbound_value_depth(&at_limit), WIRE_NESTING_LIMIT);
        InboundValue::decode(at_limit.encode_to_vec().as_slice())
            .expect("a value at the limit decodes");
        let past = nested_list(51);
        assert_eq!(inbound_value_depth(&past), WIRE_NESTING_LIMIT + 2);
        InboundValue::decode(past.encode_to_vec().as_slice())
            .expect_err("a value past the limit is refused");
    }

    #[test]
    fn a_callback_result_is_one_message_below_the_completion() {
        use crate::baml_bridge::cffi::{HostCallCompletion, host_call_completion::Outcome};
        let completion = |levels: usize| HostCallCompletion {
            outcome: Some(Outcome::Returned(nested_list(levels))),
        };
        let fits = completion(49);
        assert_eq!(
            RESULT_DEPTH + inbound_value_depth(&nested_list(49)),
            WIRE_NESTING_LIMIT - 1
        );
        HostCallCompletion::decode(fits.encode_to_vec().as_slice())
            .expect("a completion whose value fits decodes");
        let past = completion(50);
        assert_eq!(
            RESULT_DEPTH + inbound_value_depth(&nested_list(50)),
            WIRE_NESTING_LIMIT + 1
        );
        HostCallCompletion::decode(past.encode_to_vec().as_slice())
            .expect_err("a value that fits a standalone root does not fit under the completion");
    }

    #[test]
    fn a_too_deep_payloads_refusal_is_bounded() {
        let error = InboundValue::decode(nested_list(400).encode_to_vec().as_slice())
            .expect_err("400 levels is far past the limit");
        let prost_rendering = error.to_string();
        let message = crate::CtypesError::from(error).to_string();
        assert!(prost_rendering.len() > 1000, "{}", prost_rendering.len());
        assert!(message.len() < 200, "{message}");
        assert!(
            message.starts_with("Protobuf decode error: recursion limit reached (at `"),
            "{message}"
        );
    }

    #[test]
    fn statements_and_entries_count() {
        let stated = InboundValue {
            value_type: Some(crate::runtime_ty_to_proto_ty(&baml_type::RealizedTy::List(
                Box::new(baml_type::RealizedTy::Int),
            ))),
            value: Some(Value::ListValue(InboundListValue { values: vec![] })),
        };
        assert_eq!(inbound_value_depth(&stated), 4);
        let map = InboundValue {
            value_type: None,
            value: Some(Value::MapValue(InboundMapValue {
                entries: vec![InboundMapEntry {
                    key: None,
                    value: Some(nested_list(1)),
                }],
            })),
        };
        assert_eq!(inbound_value_depth(&map), 5);
    }
}
