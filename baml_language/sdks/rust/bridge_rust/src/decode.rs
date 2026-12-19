use prost::Message as _;

use crate::{
    BamlValue, Error, SdkError,
    error::ThrownValue,
    wire::{
        self, BamlLiteralValue, baml_literal_value::Literal, baml_outbound_value::Value as Out,
    },
};

pub fn unwrap(v: wire::BamlOutboundValue) -> wire::BamlOutboundValue {
    match v.value {
        Some(Out::UnionVariantValue(variant)) => match variant.value {
            Some(inner) => unwrap(*inner),
            None => wire::BamlOutboundValue { value: None },
        },
        Some(Out::LiteralValue(lit)) => literal_to_plain(lit),
        _ => v,
    }
}

pub fn union_selected(
    v: wire::BamlOutboundValue,
) -> Result<(Option<wire::BamlTy>, wire::BamlOutboundValue), crate::DecodeError> {
    match v.value {
        Some(Out::UnionVariantValue(variant)) => {
            let selected_type = match variant.selected_option_index {
                None => None,
                Some(index) => {
                    let options = variant
                        .self_type
                        .as_ref()
                        .and_then(|ty| ty.ty.as_ref())
                        .and_then(|ty| match ty {
                            wire::baml_ty::Ty::Union(union) => Some(&union.options),
                            _ => None,
                        })
                        .ok_or(crate::DecodeError::InvalidUnionOptionIndex {
                            union: "wire self_type",
                            index,
                            arm_count: 0,
                        })?;
                    Some(options.get(index as usize).cloned().ok_or(
                        crate::DecodeError::InvalidUnionOptionIndex {
                            union: "wire self_type",
                            index,
                            arm_count: options.len(),
                        },
                    )?)
                }
            };
            Ok((
                selected_type,
                variant.value.map(|inner| *inner).unwrap_or_default(),
            ))
        }
        _ => Ok((None, v)),
    }
}

pub fn selected_type_matches(expected: &wire::BamlTy, selected: &wire::BamlTy) -> bool {
    if expected == selected {
        return true;
    }
    match selected.ty.as_ref() {
        Some(wire::baml_ty::Ty::Optional(optional)) => optional
            .inner
            .as_deref()
            .is_some_and(|inner| selected_type_matches(expected, inner)),
        _ => false,
    }
}

fn literal_to_plain(lit: BamlLiteralValue) -> wire::BamlOutboundValue {
    let value = lit.literal.map(|l| match l {
        Literal::StringValue(s) => Out::StringValue(s),
        Literal::IntValue(i) => Out::IntValue(i),
        Literal::BoolValue(b) => Out::BoolValue(b),
        Literal::BigintValue(s) => Out::BigintValue(s),
        Literal::FloatValue(s) => match s.parse::<f64>() {
            Ok(f) => Out::FloatValue(f),
            Err(_) => Out::StringValue(s),
        },
    });
    wire::BamlOutboundValue { value }
}

pub fn decode_result<R: BamlValue, E: BamlValue>(bytes: &[u8]) -> Result<R, Error<E>> {
    let envelope = wire::BamlOutboundResult::decode(bytes)
        .map_err(|e| Error::Sdk(SdkError::new(format!("malformed result envelope: {e}"))))?;
    match envelope.result {
        Some(wire::baml_outbound_result::Result::Ok(value)) => {
            let _pins = crate::outbound::Pins::of([&value]);
            R::from_baml(value).map_err(Error::Decode)
        }
        Some(wire::baml_outbound_result::Result::Error(err)) => {
            let value = err.value.unwrap_or_default();
            let class_name = class_fqn(&value);
            let message = render_message(&value);
            let thrown = ThrownValue::new(value);
            match thrown.value().decode::<E>() {
                Ok(declared) => Err(Error::Thrown {
                    value: Box::new(declared),
                    trace: err.trace,
                    thrown,
                }),
                Err(_) => Err(Error::Runtime {
                    class_name,
                    message,
                    trace: err.trace,
                    thrown,
                }),
            }
        }
        Some(wire::baml_outbound_result::Result::Panic(panic)) => {
            if panic.is_exit_panic {
                #[expect(clippy::exit, reason = "exit panics terminate the process by contract")]
                std::process::exit(i32::try_from(panic.exit_code).unwrap_or(1));
            }
            let value = panic.value.unwrap_or_default();
            Err(Error::Panic {
                class_name: class_fqn(&value),
                message: render_message(&value),
                trace: panic.trace,
                thrown: ThrownValue::new(value),
            })
        }
        None => Err(Error::Sdk(SdkError::new("empty result envelope"))),
    }
}

pub struct ClassFields {
    class: &'static str,
    fields: std::collections::HashMap<String, wire::BamlOutboundValue>,
}

impl ClassFields {
    pub fn new(
        v: wire::BamlOutboundValue,
        expected_fqn: &'static str,
    ) -> Result<Self, crate::DecodeError> {
        let v = unwrap(v);
        match v.value {
            Some(Out::ClassValue(class)) => {
                if class.name != expected_fqn {
                    class
                        .fields
                        .into_iter()
                        .filter_map(|entry| entry.value)
                        .for_each(release);
                    return Err(crate::DecodeError::FqnMismatch {
                        expected: expected_fqn,
                        got: class.name,
                    });
                }
                Ok(Self {
                    class: expected_fqn,
                    fields: class
                        .fields
                        .into_iter()
                        .map(|entry| (entry.key, entry.value.unwrap_or_default()))
                        .collect(),
                })
            }
            _ => {
                let error = crate::DecodeError::WrongType {
                    expected: expected_fqn,
                    got: crate::baml_value::wire_variant_kind(&v),
                };
                release(v);
                Err(error)
            }
        }
    }

    pub fn take<T: BamlValue>(&mut self, field: &'static str) -> Result<T, crate::DecodeError> {
        match self.fields.remove(field) {
            Some(value) => T::from_baml(value),
            None => T::from_baml(wire::BamlOutboundValue { value: None }).map_err(|_| {
                crate::DecodeError::MissingField {
                    class: self.class,
                    field,
                }
            }),
        }
    }
}

impl Drop for ClassFields {
    fn drop(&mut self) {
        self.fields.drain().for_each(|(_, value)| release(value));
    }
}

pub fn enum_variant(
    v: wire::BamlOutboundValue,
    expected_fqn: &'static str,
) -> Result<String, crate::DecodeError> {
    let v = unwrap(v);
    match v.value {
        Some(Out::EnumValue(e)) => {
            if e.name != expected_fqn {
                return Err(crate::DecodeError::FqnMismatch {
                    expected: expected_fqn,
                    got: e.name,
                });
            }
            Ok(e.value)
        }
        _ => Err(crate::DecodeError::WrongType {
            expected: expected_fqn,
            got: crate::baml_value::wire_variant_kind(&v),
        }),
    }
}

pub fn no_union_arm(expected: &'static str, v: &wire::BamlOutboundValue) -> crate::DecodeError {
    crate::DecodeError::WrongType {
        expected,
        got: crate::baml_value::wire_variant_kind(v),
    }
}

pub fn refuse_union(expected: &'static str, v: wire::BamlOutboundValue) -> crate::DecodeError {
    let error = no_union_arm(expected, &v);
    release(v);
    error
}

pub fn release(v: wire::BamlOutboundValue) {
    crate::outbound::release(v);
}

pub fn trial<T: BamlValue>(v: &wire::BamlOutboundValue) -> Option<T> {
    let mut encoder = crate::encode::Encoder::new();
    let copy = crate::outbound::clone(v, &mut encoder).ok()?;
    encoder.commit();
    T::from_baml(copy).ok()
}

fn class_fqn(v: &wire::BamlOutboundValue) -> Option<String> {
    match &v.value {
        Some(Out::ClassValue(class)) => Some(class.name.clone()),
        _ => None,
    }
}

fn render_message(v: &wire::BamlOutboundValue) -> String {
    match &v.value {
        Some(Out::ClassValue(class)) => class
            .fields
            .iter()
            .find(|f| f.key == "message")
            .and_then(|f| f.value.clone())
            .map(unwrap)
            .and_then(|value| match value.value {
                Some(Out::StringValue(s)) => Some(s),
                _ => None,
            })
            .unwrap_or_else(|| format!("<{}>", class.name)),
        Some(Out::StringValue(s)) => s.clone(),
        Some(_) => "<non-class error value>".to_string(),
        None => "<null error value>".to_string(),
    }
}
