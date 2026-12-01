//! The wire the protobuf [`Build`] writes is the wire `commit` wrote before
//! it: that commit is kept here as it was, and both run on the same plan
//! against two hosts in the same state must write the same bytes and create
//! the same owners. [`Fixture`] checks this for every value the tests above
//! encode; [`same_wire_for_the_callback_fixture_and_direct_encodes`] for
//! the values encoded without it and for the host-callable fixture program.

use std::cell::Cell;

use bridge_ctypes::baml_bridge::cffi::{
    BamlHandle, BamlHandleType, InboundClassValue, InboundEnumValue, InboundListValue,
    InboundMapEntry, InboundMapValue, InboundValue, inbound_map_entry::Key, inbound_value::Value,
};
use prost::Message;

use super::*;
use crate::{
    commit::{commit, referenced},
    plan::KeyNode,
};

thread_local! {
    static COMPARED: Cell<usize> = const { Cell::new(0) };
}

/// `commit` as it was before it became a [`Build`]: one recursive match.
fn commit_before<V: HostValue, H: Host<V>>(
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
                Scalar::BigInt(big) => Value::BigintValue(format!("{big:x}")),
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
                .map(|item| commit_before(item, host, created))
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
                        value: Some(commit_before(item, host, created)?),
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
                        value: Some(commit_before(item, host, created)?),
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

impl Recording {
    /// A host in the state this one is in, with nothing released.
    pub(super) fn twin(&self) -> Recording {
        Recording {
            registered: RefCell::new(self.registered.borrow().clone()),
            leaves: Cell::new(self.leaves.get()),
            released: RefCell::default(),
            fail_register_at: Cell::new(self.fail_register_at.get()),
            next_key: Cell::new(self.next_key.get()),
        }
    }
}

/// Read and plan `value` against `slot`, then commit the plan both ways, each
/// against its own twin of `host`, and require the same bytes, the same
/// failure, the same owners and the same effects. A value that is not read
/// or not planned has no wire; that is all `false` says. Nothing here
/// renders a refusal, so no value is described.
pub(super) fn same_wire<V>(facts: &Facts, host: &Recording, value: V, slot: &SlotTy) -> bool
where
    V: HostValue<Error = String>,
    Recording: Host<V>,
{
    let mut budget = NODE_BUDGET;
    let Ok(tree) = read(PathSegment::Result, value, &mut budget) else {
        return false;
    };
    let Ok(plan) = Planner::new(facts).plan_root(&tree, slot) else {
        return false;
    };
    let (before_host, after_host) = (host.twin(), host.twin());
    let (mut before_created, mut after_created) = (Vec::new(), Vec::new());
    let before = commit_before(&plan, &before_host, &mut before_created);
    let after = commit(&plan, &after_host, &mut after_created);
    match (before, after) {
        (Ok(before), Ok(after)) => assert_eq!(before.encode_to_vec(), after.encode_to_vec()),
        (Err(before), Err(after)) => assert_eq!(before, after),
        (before, after) => panic!("commit was {before:?} and is {after:?}"),
    }
    assert_eq!(before_created, after_created);
    assert_eq!(
        *before_host.registered.borrow(),
        *after_host.registered.borrow()
    );
    assert_eq!(before_host.leaves.get(), after_host.leaves.get());
    COMPARED.with(|compared| compared.set(compared.get() + 1));
    true
}

#[test]
fn same_wire_for_the_callback_fixture_and_direct_encodes() {
    let compared = || COMPARED.with(Cell::get);
    let start = compared();

    // The values the tests encode without the fixture: a commit that fails
    // part-way, and the arguments of a call with `T = string`.
    let f = Fixture::new();
    let callables = list_ty(fn_ty(StatedTy::Int));
    let three = || Mock::List(vec![Mock::Callable, Mock::Callable, Mock::Callable]);
    f.host.fail_register_at.set(Some(2));
    assert!(same_wire(
        &f.facts,
        &f.host,
        three(),
        &SlotTy::from(&callables)
    ));
    f.host.fail_register_at.set(None);
    assert!(same_wire(
        &f.facts,
        &f.host,
        three(),
        &SlotTy::from(&callables)
    ));
    let mixed = Mock::List(vec![Mock::Callable, Mock::Handle]);
    assert!(same_wire(
        &f.facts,
        &f.host,
        mixed,
        &SlotTy::from(&callables)
    ));
    let signature = f.facts.function("user.f").unwrap();
    let t = |param: &ParamTy| (param.as_str() == "T").then_some(SlotTy::String);
    for (name, value) in [("a", Mock::Int(1)), ("p", Mock::List(vec![Mock::Str("s")]))] {
        let param = signature.params.iter().find(|p| p.name == name).unwrap();
        let slot = facts::substitute(&param.ty, &t);
        assert!(same_wire(&f.facts, &f.host, value, &slot));
    }

    // Every function of the host-callable fixture program, with values
    // that fit and values that only an open slot takes.
    let checked_in = include_str!("../../fixtures/host_callable_program.descriptor").trim();
    let program = ProgramDescriptor::decode_embedded(checked_in.as_bytes()).unwrap();
    let facts = Facts::from_descriptor(&program).unwrap();
    let host = Recording::default();
    let fits = |name: &str| -> Vec<Mock> {
        match name {
            "callback" => vec![Mock::Callable],
            "callbacks" => vec![
                Mock::List(vec![Mock::Callable, Mock::Callable]),
                Mock::List(vec![Mock::Str("a"), Mock::Str("b")]),
                Mock::List(vec![]),
            ],
            "x" => vec![Mock::Int(3)],
            "path" => vec![Mock::Str("/tmp/x")],
            _ => vec![
                Mock::Null,
                Mock::Int(1),
                Mock::Float(1.5),
                Mock::Bool(true),
                Mock::Str("s"),
                Mock::Bytes(vec![1, 2]),
                Mock::List(vec![Mock::Int(1), Mock::Str("a")]),
                Mock::Tuple(vec![Mock::Int(1), Mock::Null]),
                Mock::Map(vec![(Mock::Str("k"), Mock::List(vec![Mock::Float(2.0)]))]),
                Mock::Handle,
                Mock::Media(MediaKind::Image),
            ],
        }
    };
    let mut planned = 0;
    for function in &program.functions {
        let signature = facts.function(&function.fqn).unwrap();
        for param in &signature.params {
            for value in fits(param.name.as_str()) {
                planned += usize::from(same_wire(&facts, &host, value, &param.ty));
            }
        }
    }
    // Everything above plans but the empty list under `UnionCbs` and all
    // three values under `AmbiguousCbs`, which no single member takes.
    assert_eq!(planned, 22);
    assert_eq!(compared() - start, planned + 5);
}
