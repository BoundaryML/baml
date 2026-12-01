//! Walking a decided plan, for whatever an emitter makes of it.
//!
//! A plan says what each value becomes, never how it is written down. An
//! emitter implements [`Build`] and [`build`] walks the plan bottom-up: the
//! children of a list, map or class first, in the plan's order, then the
//! container from what its children became. The protobuf wire is one emitter
//! (the commit behind [`encode`](crate::encode)); any other reads the same
//! plan, so which member of a union a value is, which conversion it takes and
//! what is refused are decided once, by the planner, for every emitter.

use crate::{
    host::{Head, LeafKind, Scalar, StatedTy},
    plan::{KeyNode, Node},
    read::Tree,
};

/// What an emitter does at each node of a plan.
///
/// A plan shares sub-plans through `Rc`: a node planned once under a slot is
/// the same node wherever that plan is reused. The output does not share:
/// [`build`] visits every occurrence, and each call here makes one
/// occurrence, so an effect an emitter performs (registering a callable,
/// cloning a handle) happens once per occurrence, as the wire needs it.
pub trait Build<'t, V> {
    /// What one node becomes.
    type Out;
    /// What one map key becomes.
    type Key;
    type Error;

    fn null(&mut self) -> Result<Self::Out, Self::Error>;

    /// A scalar; a string's or bytes' payload is still in `value`.
    fn scalar(&mut self, value: &'t Tree<V>, scalar: &Scalar) -> Result<Self::Out, Self::Error>;

    fn enum_variant(&mut self, enumeration: &Head, variant: &str)
    -> Result<Self::Out, Self::Error>;

    /// A value the host writes itself: a handle, media, a prompt, a type.
    fn leaf(&mut self, value: &'t Tree<V>, kind: LeafKind) -> Result<Self::Out, Self::Error>;

    /// A host function, to be called under `signature`.
    fn callable(
        &mut self,
        value: &'t Tree<V>,
        signature: &StatedTy,
    ) -> Result<Self::Out, Self::Error>;

    /// A list stating `ty`, from its items in order.
    fn list(&mut self, ty: &StatedTy, items: Vec<Self::Out>) -> Result<Self::Out, Self::Error>;

    /// One map key, made just before its entry's value.
    fn key(&mut self, key: &KeyNode<'t, V>) -> Result<Self::Key, Self::Error>;

    /// A map stating `ty`, from its entries in the host's order.
    fn map(
        &mut self,
        ty: &StatedTy,
        entries: Vec<(Self::Key, Self::Out)>,
    ) -> Result<Self::Out, Self::Error>;

    /// A class stating `ty`, from its fields by wire name, in the plan's
    /// order.
    fn class(
        &mut self,
        ty: &StatedTy,
        fields: Vec<(&str, Self::Out)>,
    ) -> Result<Self::Out, Self::Error>;
}

/// Walk `node` bottom-up through `builder`, every occurrence of a shared
/// sub-plan once, and stop at the first error.
pub fn build<'t, V, B: Build<'t, V>>(
    node: &Node<'t, V, StatedTy>,
    builder: &mut B,
) -> Result<B::Out, B::Error> {
    match node {
        Node::Null => builder.null(),
        Node::Scalar { value, scalar } => builder.scalar(value, scalar),
        Node::EnumVariant {
            enumeration,
            variant,
        } => builder.enum_variant(enumeration, variant),
        Node::Leaf { value, kind } => builder.leaf(value, *kind),
        Node::Callable { value, signature } => builder.callable(value, signature),
        Node::List { ty, items } => {
            let items = items
                .iter()
                .map(|item| build(item, builder))
                .collect::<Result<_, _>>()?;
            builder.list(ty, items)
        }
        Node::Map { ty, entries } => {
            let entries = entries
                .iter()
                .map(|(key, item)| Ok::<_, B::Error>((builder.key(key)?, build(item, builder)?)))
                .collect::<Result<_, _>>()?;
            builder.map(ty, entries)
        }
        Node::Class { ty, fields, .. } => {
            let fields = fields
                .iter()
                .map(|(name, item)| Ok::<_, B::Error>((name.as_str(), build(item, builder)?)))
                .collect::<Result<_, _>>()?;
            builder.class(ty, fields)
        }
    }
}
