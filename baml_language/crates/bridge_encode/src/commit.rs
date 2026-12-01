//! Turning a decided plan into the wire, with every effect exactly once.
//!
//! Commit is the protobuf emitter of a plan ([`Build`]), and the only phase
//! that touches the host for anything but reading:
//! a callable is registered, a handle cloned, a payload copied, each once per
//! node the plan ships. Everything created is recorded for the caller, who
//! releases it if the request never reaches the engine. Before any of that,
//! the plan's own depth is measured so a value the wire cannot carry is
//! refused with nothing created.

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
    build::{Build, build},
    host::{Head, Host, HostValue, LeafKind, LeafWire, Owner, Scalar, StatedTy},
    plan::{KeyNode, Node},
    read::Tree,
};

/// How many wire messages `node` will nest below itself, counted as the
/// decoder counts them, from the plan alone. Exact for everything but a
/// leaf's payload, whose nesting the host produces at commit and the final
/// measure catches; this one refuses the common case before any effect.
pub(crate) fn depth<V>(node: &Node<'_, V, StatedTy>) -> usize {
    // A live head's key does not change how deep the statement nests.
    let statement =
        |ty: &StatedTy| 1 + baml_ty_depth(&wire_ty_to_proto_ty(ty, &mut |_| ProtoHead::Live(1)));
    match node {
        Node::Null | Node::Scalar { .. } => 0,
        // `InboundEnumValue`, `BamlHandle`: one message, no nesting.
        Node::EnumVariant { .. } | Node::Leaf { .. } => 1,
        Node::Callable { signature, .. } => statement(signature).max(1),
        // `InboundListValue` → each `InboundValue`.
        Node::List { ty, items } => {
            statement(ty).max(1 + items.iter().map(|item| 1 + depth(item)).max().unwrap_or(0))
        }
        // `InboundMapValue` → `InboundMapEntry` → `InboundValue`.
        Node::Map { ty, entries } => statement(ty).max(
            1 + entries
                .iter()
                .map(|(_, item)| 2 + depth(item))
                .max()
                .unwrap_or(0),
        ),
        // `InboundClassValue` → `InboundMapEntry` → `InboundValue`.
        Node::Class { ty, fields, .. } => statement(ty).max(
            1 + fields
                .iter()
                .map(|(_, item)| 2 + depth(item))
                .max()
                .unwrap_or(0),
        ),
    }
}

/// Lower `node` to the wire through `host`, recording what was created in
/// `created`. A host failure leaves `created` holding what preceded it, for
/// the caller to release.
pub(crate) fn commit<V: HostValue, H: Host<V>>(
    node: &Node<'_, V, StatedTy>,
    host: &H,
    created: &mut Vec<Owner>,
) -> Result<InboundValue, V::Error> {
    build(node, &mut Wire { host, created })
}

/// The protobuf emitter: each node becomes the [`InboundValue`] the engine
/// decodes, its children first and then its type statement.
struct Wire<'a, H> {
    host: &'a H,
    created: &'a mut Vec<Owner>,
}

impl<'t, V: HostValue, H: Host<V>> Build<'t, V> for Wire<'_, H> {
    type Out = InboundValue;
    type Key = Key;
    type Error = V::Error;

    fn null(&mut self) -> Result<InboundValue, V::Error> {
        Ok(InboundValue::default())
    }

    fn scalar(&mut self, value: &'t Tree<V>, scalar: &Scalar) -> Result<InboundValue, V::Error> {
        Ok(InboundValue {
            value_type: None,
            value: Some(match scalar {
                Scalar::Bool(bool) => Value::BoolValue(*bool),
                Scalar::Int(int) => Value::IntValue(*int),
                Scalar::BigInt(big) => Value::BigintValue(hex(big)),
                Scalar::Float(float) => Value::FloatValue(*float),
                Scalar::String => Value::StringValue(value.value.text()?.into_owned()),
                Scalar::Bytes => Value::Uint8arrayValue(value.value.bytes()?.into_owned()),
            }),
        })
    }

    fn enum_variant(
        &mut self,
        enumeration: &Head,
        variant: &str,
    ) -> Result<InboundValue, V::Error> {
        Ok(InboundValue {
            value_type: None,
            value: Some(Value::EnumValue(InboundEnumValue {
                name: enumeration.render_dotted(false),
                value: variant.to_owned(),
            })),
        })
    }

    fn leaf(&mut self, value: &'t Tree<V>, kind: LeafKind) -> Result<InboundValue, V::Error> {
        let (wire, owner) = self.host.leaf(&value.value, kind)?;
        self.created.extend(owner);
        Ok(InboundValue {
            value_type: None,
            value: Some(match wire {
                LeafWire::Handle(handle) => Value::Handle(handle),
                LeafWire::Media(media) => Value::MediaValue(media),
                LeafWire::Prompt(prompt) => Value::PromptAstValue(prompt),
                // The type as the host holds it: no alias is expanded,
                // the value denotes exactly the type it was.
                LeafWire::TypeValue(ty) => Value::TyValue(self.referenced(&ty)?),
            }),
        })
    }

    fn callable(
        &mut self,
        value: &'t Tree<V>,
        signature: &StatedTy,
    ) -> Result<InboundValue, V::Error> {
        let key = self.host.register(&value.value, signature)?;
        self.created.push(Owner::Callable(key));
        Ok(InboundValue {
            value_type: Some(self.referenced(signature)?),
            value: Some(Value::Handle(BamlHandle {
                key: key.get(),
                handle_type: BamlHandleType::HostValueCallable as i32,
            })),
        })
    }

    fn list(&mut self, ty: &StatedTy, values: Vec<InboundValue>) -> Result<InboundValue, V::Error> {
        Ok(InboundValue {
            value_type: Some(self.referenced(ty)?),
            value: Some(Value::ListValue(InboundListValue { values })),
        })
    }

    fn key(&mut self, key: &KeyNode<'t, V>) -> Result<Key, V::Error> {
        Ok(match key {
            KeyNode::String(tree) => Key::StringKey(tree.value.text()?.into_owned()),
        })
    }

    fn map(
        &mut self,
        ty: &StatedTy,
        entries: Vec<(Key, InboundValue)>,
    ) -> Result<InboundValue, V::Error> {
        let entries = entries
            .into_iter()
            .map(|(key, value)| InboundMapEntry {
                key: Some(key),
                value: Some(value),
            })
            .collect();
        Ok(InboundValue {
            value_type: Some(self.referenced(ty)?),
            value: Some(Value::MapValue(InboundMapValue { entries })),
        })
    }

    fn class(
        &mut self,
        ty: &StatedTy,
        fields: Vec<(&str, InboundValue)>,
    ) -> Result<InboundValue, V::Error> {
        let fields = fields
            .into_iter()
            .map(|(name, value)| InboundMapEntry {
                key: Some(Key::StringKey(name.to_owned())),
                value: Some(value),
            })
            .collect();
        Ok(InboundValue {
            value_type: Some(self.referenced(ty)?),
            value: Some(Value::ClassValue(InboundClassValue { fields })),
        })
    }
}

impl<H> Wire<'_, H> {
    fn referenced<V: HostValue>(&mut self, ty: &StatedTy) -> Result<BamlTy, V::Error>
    where
        H: Host<V>,
    {
        referenced::<V, H>(ty, self.host, self.created)
    }
}

/// `ty` on the wire as it is, every runtime declaration it names referenced
/// by a fresh reference of the host's, one per occurrence, each recorded for
/// the caller to release if the request never reaches the engine.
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

/// Bigints cross the wire in base sixteen with a leading minus.
fn hex(value: &BigInt) -> String {
    format!("{value:x}")
}
