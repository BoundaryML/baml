use std::collections::HashMap;

use baml_type::{Name, ParamTy};
use bridge_ctypes::{
    ARGUMENT_DEPTH, RESULT_DEPTH, WIRE_NESTING_LIMIT,
    baml_bridge::cffi::{InboundMapEntry, InboundValue, inbound_map_entry::Key},
    inbound_value_depth,
};

mod commit;
mod completion;
mod error;
mod facts;
mod host;
pub mod js;
mod plan;
mod read;
mod rules;

pub use completion::{Encoded, bridge_failure, raised};
pub use error::{
    EncodeError, EncodeErrorKind, Error, FactsError, FaultKind, PathSegment, Root, UnfitKind,
};
pub use facts::{ClassFacts, EnumFacts, Facts, FunctionSig, Param};
pub use host::{
    Children, Entries, Fields, Head, Host, HostShape, HostValue, LeafKind, LeafWire, Owner, Scalar,
    Shape, SlotTy, StatedTy,
};
pub use rules::Rules;

use crate::{
    error::EncodeErrorKind as Kind,
    plan::{Node, Planner},
    read::NODE_BUDGET,
};

#[must_use = "an encode's owners are released when this is dropped; call `keep` once the engine has the request"]
pub struct Owners<'h, V: HostValue, H: Host<V>> {
    host: &'h H,
    created: Vec<Owner>,
    _value: std::marker::PhantomData<V>,
}

impl<'h, V: HostValue, H: Host<V>> Owners<'h, V, H> {
    pub fn new(host: &'h H) -> Self {
        Owners {
            host,
            created: Vec::new(),
            _value: std::marker::PhantomData,
        }
    }

    pub fn keep(mut self) {
        self.created.clear();
    }

    pub fn created(&self) -> usize {
        self.created.len()
    }
}

impl<V: HostValue, H: Host<V>> Drop for Owners<'_, V, H> {
    fn drop(&mut self) {
        for owner in self.created.drain(..) {
            self.host.release(owner);
        }
    }
}

pub fn state_type_args<V: HostValue, H: Host<V>>(
    type_args: &[(String, StatedTy)],
    owners: &mut Owners<'_, V, H>,
) -> Result<Vec<bridge_ctypes::baml_bridge::cffi::BamlTyArg>, V::Error> {
    type_args
        .iter()
        .map(|(name, ty)| {
            Ok(bridge_ctypes::baml_bridge::cffi::BamlTyArg {
                type_var: name.clone(),
                type_value: Some(commit::referenced(ty, owners.host, &mut owners.created)?),
            })
        })
        .collect()
}

pub fn encode_arguments<V: HostValue, H: Host<V>>(
    facts: &Facts,
    signature: &FunctionSig,
    type_args: &HashMap<Name, StatedTy>,
    arguments: Vec<(String, V)>,
    owners: &mut Owners<'_, V, H>,
) -> Result<Vec<InboundMapEntry>, Error<V::Error>> {
    let resolve = |param: &ParamTy| {
        type_args
            .get(&Name::new(param.as_str()))
            .map(|ty| facts.stated_form(SlotTy::from(ty)))
    };
    let mut budget = NODE_BUDGET;
    let mut trees = Vec::with_capacity(arguments.len());
    for (name, value) in arguments {
        let slot = signature
            .params
            .iter()
            .find(|param| param.name == name)
            .map_or(SlotTy::Unknown, |param| {
                facts::substitute(&param.ty, &resolve)
            });
        let tree = read::read(PathSegment::Argument(name.clone()), value, &mut budget)?;
        trees.push((name, slot, tree));
    }
    let mut planner = Planner::new(facts);
    let mut nodes = Vec::with_capacity(trees.len());
    for (name, slot, tree) in &trees {
        let node = planner
            .plan_root(tree, slot)
            .map_err(|failure| failure.into_error(PathSegment::Argument(name.clone())))?;
        nodes.push((name, node));
    }
    nodes
        .into_iter()
        .map(|(name, node)| {
            let value = ship(&node, ARGUMENT_DEPTH, owners)
                .map_err(|error| rooted(error, PathSegment::Argument(name.clone())))?;
            Ok(InboundMapEntry {
                key: Some(Key::StringKey(name.clone())),
                value: Some(value),
            })
        })
        .collect()
}

fn rooted<E>(error: Error<E>, segment: PathSegment) -> Error<E> {
    match error {
        Error::Value(mut error) if error.path.is_empty() => {
            error.path.push(segment);
            Error::Value(error)
        }
        other => other,
    }
}

pub fn encode<V: HostValue, H: Host<V>>(
    facts: &Facts,
    value: V,
    slot: &SlotTy,
    root: Root,
    owners: &mut Owners<'_, V, H>,
) -> Result<InboundValue, Error<V::Error>> {
    let depth = match root {
        Root::Argument(_) => ARGUMENT_DEPTH,
        Root::Result => RESULT_DEPTH,
    };
    let segment = PathSegment::from(root);
    let mut budget = NODE_BUDGET;
    let tree = read::read(segment.clone(), value, &mut budget)?;
    let mut planner = Planner::new(facts);
    let node = planner
        .plan_root(&tree, slot)
        .map_err(|failure| failure.into_error(segment.clone()))?;
    ship(&node, depth, owners).map_err(|error| rooted(error, segment))
}

fn ship<V: HostValue, H: Host<V>>(
    node: &Node<'_, V, StatedTy>,
    enclosing: usize,
    owners: &mut Owners<'_, V, H>,
) -> Result<InboundValue, Error<V::Error>> {
    let too_deep = || {
        Error::Value(EncodeError {
            path: Vec::new(),
            kind: Box::new(Kind::Fault(FaultKind::TooDeep {
                limit: WIRE_NESTING_LIMIT,
            })),
        })
    };
    if enclosing + commit::depth(node) > WIRE_NESTING_LIMIT {
        return Err(too_deep());
    }
    let value = commit::commit(node, owners.host, &mut owners.created).map_err(Error::Commit)?;
    if enclosing + inbound_value_depth(&value) > WIRE_NESTING_LIMIT {
        return Err(too_deep());
    }
    Ok(value)
}

#[derive(Debug)]
pub enum Completion<E> {
    Wire(InboundValue),
    ContractViolation(EncodeError),
    HostError(E),
    BridgeFailure(BridgeFault<E>),
}

#[derive(Debug)]
pub enum BridgeFault<E> {
    Value(EncodeError),
    Host(E),
}

impl<E> From<Result<InboundValue, Error<E>>> for Completion<E> {
    fn from(result: Result<InboundValue, Error<E>>) -> Self {
        match result {
            Ok(value) => Completion::Wire(value),
            Err(Error::Host(error)) => Completion::HostError(error),
            Err(Error::Commit(error)) => Completion::BridgeFailure(BridgeFault::Host(error)),
            Err(Error::Value(error)) => match &*error.kind {
                Kind::Unfit(
                    UnfitKind::Ambiguous { .. }
                    | UnfitKind::MissingTypeArgs(_)
                    | UnfitKind::UnboundTypeArgs { .. }
                    | UnfitKind::UntypedCallable { .. },
                ) => Completion::BridgeFailure(BridgeFault::Value(error)),
                Kind::Unfit(_) => Completion::ContractViolation(error),
                Kind::Fault(_) => Completion::BridgeFailure(BridgeFault::Value(error)),
            },
        }
    }
}

#[cfg(test)]
mod tests;
