use bridge_ctypes::{
    ProtoHead,
    baml_bridge::cffi::{
        BamlHandle, BamlHandleType, BamlTy, InboundClassValue, InboundEnumValue, InboundListValue,
        InboundMapEntry, InboundMapValue, InboundValue, inbound_map_entry::Key,
        inbound_value::Value,
    },
    baml_ty_depth, wire_ty_to_proto_ty,
};
use num_bigint::BigInt;

use crate::{
    host::{Host, HostValue, LeafWire, Owner, Scalar, StatedTy},
    plan::{KeyNode, Node},
};

pub(crate) fn depth<V>(node: &Node<'_, V, StatedTy>) -> usize {
    let statement =
        |ty: &StatedTy| 1 + baml_ty_depth(&wire_ty_to_proto_ty(ty, &mut |_| ProtoHead::Live(1)));
    match node {
        Node::Null | Node::Scalar { .. } => 0,
        Node::EnumVariant { .. } | Node::Leaf { .. } => 1,
        Node::Callable { signature, .. } => statement(signature).max(1),
        Node::List { ty, items } => {
            statement(ty).max(1 + items.iter().map(|item| 1 + depth(item)).max().unwrap_or(0))
        }
        Node::Map { ty, entries } => statement(ty).max(
            1 + entries
                .iter()
                .map(|(_, item)| 2 + depth(item))
                .max()
                .unwrap_or(0),
        ),
        Node::Class { ty, fields, .. } => statement(ty).max(
            1 + fields
                .iter()
                .map(|(_, item)| 2 + depth(item))
                .max()
                .unwrap_or(0),
        ),
    }
}

pub(crate) fn commit<V: HostValue, H: Host<V>>(
    node: &Node<'_, V, StatedTy>,
    host: &H,
    created: &mut Vec<Owner>,
) -> Result<InboundValue, V::Error> {
    match node {
        Node::Null => Ok(InboundValue::default()),
        Node::Scalar { value, scalar } => Ok(InboundValue {
            value_type: None,
            value: Some(match scalar {
                Scalar::Bool(bool) => Value::BoolValue(*bool),
                Scalar::Int(int) => Value::IntValue(*int),
                Scalar::BigInt(big) => Value::BigintValue(hex(big)),
                Scalar::Float(float) => Value::FloatValue(*float),
                Scalar::String => Value::StringValue(value.value.text()?.into_owned()),
                Scalar::Bytes => Value::Uint8arrayValue(value.value.bytes()?.into_owned()),
            }),
        }),
        Node::EnumVariant {
            enumeration,
            variant,
        } => Ok(InboundValue {
            value_type: None,
            value: Some(Value::EnumValue(InboundEnumValue {
                name: enumeration.render_dotted(false),
                value: variant.clone(),
            })),
        }),
        Node::Leaf { value, kind } => {
            let (wire, owner) = host.leaf(&value.value, *kind)?;
            created.extend(owner);
            Ok(InboundValue {
                value_type: None,
                value: Some(match wire {
                    LeafWire::Handle(handle) => Value::Handle(handle),
                    LeafWire::Media(media) => Value::MediaValue(media),
                    LeafWire::Prompt(prompt) => Value::PromptAstValue(prompt),
                    LeafWire::TypeValue(ty) => Value::TyValue(referenced(&ty, host, created)?),
                }),
            })
        }
        Node::Callable { value, signature } => {
            let key = host.register(&value.value, signature)?;
            created.push(Owner::Callable(key));
            Ok(InboundValue {
                value_type: Some(referenced(signature, host, created)?),
                value: Some(Value::Handle(BamlHandle {
                    key: key.get(),
                    handle_type: BamlHandleType::HostValueCallable as i32,
                })),
            })
        }
        Node::List { ty, items } => {
            let values = items
                .iter()
                .map(|item| commit(item, host, created))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(InboundValue {
                value_type: Some(referenced(ty, host, created)?),
                value: Some(Value::ListValue(InboundListValue { values })),
            })
        }
        Node::Map { ty, entries } => {
            let entries = entries
                .iter()
                .map(|(key, item)| {
                    let key = match key {
                        KeyNode::String(tree) => Key::StringKey(tree.value.text()?.into_owned()),
                    };
                    Ok(InboundMapEntry {
                        key: Some(key),
                        value: Some(commit(item, host, created)?),
                    })
                })
                .collect::<Result<Vec<_>, V::Error>>()?;
            Ok(InboundValue {
                value_type: Some(referenced(ty, host, created)?),
                value: Some(Value::MapValue(InboundMapValue { entries })),
            })
        }
        Node::Class { ty, fields, .. } => {
            let fields = fields
                .iter()
                .map(|(name, item)| {
                    Ok(InboundMapEntry {
                        key: Some(Key::StringKey(name.clone())),
                        value: Some(commit(item, host, created)?),
                    })
                })
                .collect::<Result<Vec<_>, V::Error>>()?;
            Ok(InboundValue {
                value_type: Some(referenced(ty, host, created)?),
                value: Some(Value::ClassValue(InboundClassValue { fields })),
            })
        }
    }
}

pub(crate) fn referenced<V: HostValue, H: Host<V>>(
    ty: &StatedTy,
    host: &H,
    created: &mut Vec<Owner>,
) -> Result<BamlTy, V::Error> {
    let referenced = ty.try_map_live(&mut |declaration| {
        let reference = host.reference(declaration)?;
        created.push(Owner::Handle(reference));
        Ok(reference)
    })?;
    Ok(wire_ty_to_proto_ty(&referenced, &mut |key| {
        ProtoHead::Live(key.get())
    }))
}

fn hex(value: &BigInt) -> String {
    format!("{value:x}")
}
