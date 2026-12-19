use std::{collections::HashMap, rc::Rc};

use baml_type::{ClassCrossing, Literal, Name, ParamTy, WireHead};
use bridge_ctypes::Bounded;
use indexmap::IndexMap;

use crate::{
    error::{EncodeError, EncodeErrorKind, FaultKind, PathSegment, UnfitKind},
    facts::{Facts, first_type_var, mentions_type_var, substitute},
    host::{Head, HostValue, LeafKind, Scalar, Shape, SlotTy, StatedTy},
    read::Tree,
    rules::{Answer, ScalarSlot},
};

pub(crate) const FUEL: usize = 1 << 24;

pub(crate) enum Node<'t, V, T = SlotTy> {
    Null,
    Scalar {
        value: &'t Tree<V>,
        scalar: Scalar,
    },
    EnumVariant {
        enumeration: Head,
        variant: String,
    },
    Leaf {
        value: &'t Tree<V>,
        kind: LeafKind,
    },
    Callable {
        value: &'t Tree<V>,
        signature: T,
    },
    List {
        ty: T,
        items: Vec<Child<'t, V, T>>,
    },
    Map {
        ty: T,
        entries: Vec<(KeyNode<'t, V>, Child<'t, V, T>)>,
    },
    Class {
        ty: T,
        fields: Vec<(String, Child<'t, V, T>)>,
        omitted: usize,
    },
}

pub(crate) type Child<'t, V, T = SlotTy> = Rc<Node<'t, V, T>>;

pub(crate) enum KeyNode<'t, V> {
    String(&'t Tree<V>),
}

impl<V> Clone for KeyNode<'_, V> {
    fn clone(&self) -> Self {
        match self {
            KeyNode::String(tree) => KeyNode::String(tree),
        }
    }
}

impl<V, T> Node<'_, V, T> {
    pub(crate) fn omissions(&self) -> usize {
        match self {
            Node::Null
            | Node::Scalar { .. }
            | Node::EnumVariant { .. }
            | Node::Leaf { .. }
            | Node::Callable { .. } => 0,
            Node::List { items, .. } => items.iter().map(|item| item.omissions()).sum(),
            Node::Map { entries, .. } => entries.iter().map(|(_, item)| item.omissions()).sum(),
            Node::Class {
                fields, omitted, ..
            } => {
                omitted
                    + fields
                        .iter()
                        .map(|(_, item)| item.omissions())
                        .sum::<usize>()
            }
        }
    }
}

impl<V> Node<'_, V> {
    pub(crate) fn ty(&self) -> SlotTy {
        match self {
            Node::Null => SlotTy::Null,
            Node::Scalar { scalar, .. } => scalar_ty(scalar),
            Node::EnumVariant { enumeration, .. } => {
                SlotTy::Enum(WireHead::Static(enumeration.clone()))
            }
            Node::Leaf { kind, .. } => match kind {
                LeafKind::Handle => opaque(),
                LeafKind::Media(kind) => media_slot(*kind),
                LeafKind::Prompt => SlotTy::PromptAst,
                LeafKind::TypeValue => SlotTy::Type,
            },
            Node::Callable { signature, .. } => signature.clone(),
            Node::List { ty, .. } | Node::Map { ty, .. } | Node::Class { ty, .. } => ty.clone(),
        }
    }
}

pub(crate) enum Step<'t, V> {
    Field(String),
    Index(usize),
    Key(&'t Tree<V>),
    Entry(&'t Tree<V>),
}

impl<V> Clone for Step<'_, V> {
    fn clone(&self) -> Self {
        match self {
            Step::Field(name) => Step::Field(name.clone()),
            Step::Index(index) => Step::Index(*index),
            Step::Key(key) => Step::Key(key),
            Step::Entry(key) => Step::Entry(key),
        }
    }
}

pub(crate) struct Failure<'t, V: HostValue> {
    pub steps: Vec<Step<'t, V>>,
    pub kind: FailKind<'t, V>,
}

pub(crate) enum FailKind<'t, V: HostValue> {
    Unfit(UnfitKind<&'t Tree<V>>),
    Fault(FaultKind),
    Host(V::Error),
}

impl<'t, V: HostValue> Failure<'t, V> {
    fn unfit(kind: UnfitKind<&'t Tree<V>>) -> Box<Self> {
        Box::new(Failure {
            steps: Vec::new(),
            kind: FailKind::Unfit(kind),
        })
    }

    fn fault(kind: FaultKind) -> Box<Self> {
        Box::new(Failure {
            steps: Vec::new(),
            kind: FailKind::Fault(kind),
        })
    }

    fn host(error: V::Error) -> Box<Self> {
        Box::new(Failure {
            steps: Vec::new(),
            kind: FailKind::Host(error),
        })
    }

    fn at(mut self: Box<Self>, step: Step<'t, V>) -> Box<Self> {
        self.steps.push(step);
        self
    }

    fn is_unfit(&self) -> bool {
        matches!(self.kind, FailKind::Unfit(_))
    }

    pub(crate) fn into_error(self, root: PathSegment) -> crate::error::Error<V::Error> {
        let mut path = vec![root];
        for step in self.steps.into_iter().rev() {
            path.push(match step {
                Step::Field(name) => PathSegment::Field(Bounded::text(name)),
                Step::Index(index) => PathSegment::Index(index),
                Step::Key(key) => PathSegment::Key(Bounded::text(key.value.describe())),
                Step::Entry(key) => PathSegment::Field(Bounded::text(
                    key.value
                        .text()
                        .map_or_else(|_| key.value.describe(), std::borrow::Cow::into_owned),
                )),
            });
        }
        match self.kind {
            FailKind::Host(error) => crate::error::Error::Host(error),
            FailKind::Unfit(kind) => crate::error::Error::Value(EncodeError {
                path,
                kind: Box::new(EncodeErrorKind::Unfit(
                    kind.map_found(|tree| Bounded::text(tree.value.describe())),
                )),
            }),
            FailKind::Fault(kind) => crate::error::Error::Value(EncodeError {
                path,
                kind: Box::new(EncodeErrorKind::Fault(kind)),
            }),
        }
    }
}

type Planned<'t, V> = Result<Rc<Node<'t, V>>, Box<Failure<'t, V>>>;

pub(crate) type Decided<'t, V> = Result<Rc<Node<'t, V, StatedTy>>, Box<Failure<'t, V>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    Identity,
    Natural,
    Open,
    Conversion,
}

type MemoKey = (usize, SlotTy);

pub(crate) struct Planner<'f, 't, V: HostValue> {
    facts: &'f Facts,
    fuel: usize,
    memo: HashMap<MemoKey, Memo<'t, V>>,
}

enum Memo<'t, V> {
    Fit(Rc<Node<'t, V>>),
    Unfit(Vec<Step<'t, V>>, UnfitKind<&'t Tree<V>>),
}

impl<'f, 't, V: HostValue> Planner<'f, 't, V> {
    pub(crate) fn new(facts: &'f Facts) -> Self {
        Planner {
            facts,
            fuel: FUEL,
            memo: HashMap::new(),
        }
    }

    pub(crate) fn plan_root(&mut self, tree: &'t Tree<V>, slot: &SlotTy) -> Decided<'t, V> {
        let node = self.plan(tree, slot)?;
        let engine_binds = matches!(
            *node,
            Node::Leaf {
                kind: LeafKind::Handle,
                ..
            }
        );
        if !engine_binds && has_open(&node.ty()) && mentions_type_var(slot) {
            return Err(Failure::unfit(UnfitKind::UnboundTypeArgs {
                var: first_type_var(slot)
                    .map_or_else(|| "T".to_string(), |param| param.name().to_string()),
            }));
        }
        self.decide(&node).map_err(Failure::fault)
    }

    fn decide(&self, node: &Node<'t, V>) -> Result<Rc<Node<'t, V, StatedTy>>, FaultKind> {
        let state = |ty: &SlotTy| {
            let ty = self.facts.stated_form(ty.clone());
            StatedTy::try_from(&ty).map_err(|_| FaultKind::Undecided {
                ty: Bounded::ty(ty.to_string()),
            })
        };
        Ok(Rc::new(match node {
            Node::Null => Node::Null,
            Node::Scalar { value, scalar } => Node::Scalar {
                value,
                scalar: scalar.clone(),
            },
            Node::EnumVariant {
                enumeration,
                variant,
            } => Node::EnumVariant {
                enumeration: enumeration.clone(),
                variant: variant.clone(),
            },
            Node::Leaf { value, kind } => Node::Leaf { value, kind: *kind },
            Node::Callable { value, signature } => Node::Callable {
                value,
                signature: state(signature)?,
            },
            Node::List { ty, items } => Node::List {
                ty: state(ty)?,
                items: items
                    .iter()
                    .map(|item| self.decide(item))
                    .collect::<Result<_, _>>()?,
            },
            Node::Map { ty, entries } => Node::Map {
                ty: state(ty)?,
                entries: entries
                    .iter()
                    .map(|(key, item)| Ok((key.clone(), self.decide(item)?)))
                    .collect::<Result<_, FaultKind>>()?,
            },
            Node::Class {
                ty,
                fields,
                omitted,
            } => Node::Class {
                ty: state(ty)?,
                fields: fields
                    .iter()
                    .map(|(name, item)| Ok((name.clone(), self.decide(item)?)))
                    .collect::<Result<_, FaultKind>>()?,
                omitted: *omitted,
            },
        }))
    }

    fn spend(&mut self, steps: usize) -> Result<(), Box<Failure<'t, V>>> {
        match self.fuel.checked_sub(steps) {
            Some(left) => {
                self.fuel = left;
                Ok(())
            }
            None => Err(Failure::fault(FaultKind::TooMuchPlanning { budget: FUEL })),
        }
    }

    fn plan(&mut self, tree: &'t Tree<V>, slot: &SlotTy) -> Planned<'t, V> {
        self.spend(1)?;
        let key = (std::ptr::from_ref(tree) as usize, slot.clone());
        match self.memo.get(&key) {
            Some(Memo::Fit(node)) => return Ok(Rc::clone(node)),
            Some(Memo::Unfit(steps, kind)) => {
                return Err(Box::new(Failure {
                    steps: steps.clone(),
                    kind: FailKind::Unfit(kind.clone()),
                }));
            }
            None => {}
        }
        let planned = self.plan_uncached(tree, slot);
        match &planned {
            Ok(node) => {
                self.memo.insert(key, Memo::Fit(Rc::clone(node)));
            }
            Err(failure) => {
                if let FailKind::Unfit(kind) = &failure.kind {
                    self.memo
                        .insert(key, Memo::Unfit(failure.steps.clone(), kind.clone()));
                }
            }
        }
        planned
    }

    fn plan_uncached(&mut self, tree: &'t Tree<V>, slot: &SlotTy) -> Planned<'t, V> {
        let slot = self.facts.unfold(slot);
        if let Shape::Leaf(kind) = tree.shape {
            return self.leaf_in(tree, kind, slot);
        }
        match slot {
            SlotTy::Unknown | SlotTy::Interface(..) => {
                let node = self.natural(tree)?;
                let ty = fill(&node.ty(), &SlotTy::Unknown);
                Ok(restate(node, ty))
            }
            SlotTy::TypeVar(_) => self.natural(tree),
            SlotTy::Union(members) => {
                let members = self.facts.flatten(members);
                self.union(tree, &members)
            }
            SlotTy::Null => match tree.shape {
                Shape::Null => Ok(Rc::new(Node::Null)),
                _ => Err(mismatch(tree, slot)),
            },
            SlotTy::Int => Self::scalar(tree, slot, ScalarSlot::Int),
            SlotTy::Bigint => Self::scalar(tree, slot, ScalarSlot::Bigint),
            SlotTy::Float => Self::scalar(tree, slot, ScalarSlot::Float),
            SlotTy::Bool => Self::scalar(tree, slot, ScalarSlot::Bool),
            SlotTy::String => Self::scalar(tree, slot, ScalarSlot::String),
            SlotTy::Uint8Array => Self::scalar(tree, slot, ScalarSlot::Bytes),
            SlotTy::Literal(literal, _) => Self::literal(tree, slot, literal),
            SlotTy::Enum(WireHead::Static(name)) => self.enumeration(tree, slot, name, None),
            SlotTy::EnumVariant(WireHead::Static(name), variant) => {
                self.enumeration(tree, slot, name, Some(variant.as_str()))
            }
            SlotTy::List(inner) => self.list(tree, slot, inner),
            SlotTy::Tuple(elements) => self.tuple(tree, slot, elements),
            SlotTy::Map { key, value } => self.map(tree, slot, key, value),
            SlotTy::Class(WireHead::Static(name), args) => self.class(tree, slot, name, args),
            SlotTy::Enum(WireHead::Live(_) | WireHead::Anonymous(_))
            | SlotTy::EnumVariant(WireHead::Live(_) | WireHead::Anonymous(_), _)
            | SlotTy::Class(WireHead::Live(_) | WireHead::Anonymous(_), _) => {
                Err(Failure::unfit(UnfitKind::RuntimeDeclaration { found: tree }))
            }
            SlotTy::Function { .. } => Self::callable(tree, slot),
            SlotTy::PromptAst
            | SlotTy::Type
            | SlotTy::Resource
            | SlotTy::Future(..)
            | SlotTy::Never
            | SlotTy::AssociatedTypeProjection { .. }
            | SlotTy::TypeAlias(_) => Err(mismatch(tree, slot)),
        }
    }

    fn natural(&mut self, tree: &'t Tree<V>) -> Planned<'t, V> {
        let node = match &tree.shape {
            Shape::Null => Node::Null,
            Shape::Scalar(scalar) => match V::RULES.fit(scalar, ScalarSlot::Open) {
                Answer::AsIs(scalar) | Answer::Converted(scalar) => Node::Scalar {
                    value: tree,
                    scalar,
                },
                Answer::No => return Err(Failure::unfit(UnfitKind::NoBamlType { found: tree })),
            },
            Shape::EnumMember {
                enumeration,
                variant,
            } => {
                if let Some(facts) = self.facts.enumeration(enumeration)
                    && !facts.variants.contains(variant)
                {
                    return Err(Failure::unfit(UnfitKind::UnknownVariant {
                        enumeration: enumeration.clone(),
                        variant: Bounded::text(variant),
                    }));
                }
                Node::EnumVariant {
                    enumeration: enumeration.clone(),
                    variant: variant.clone(),
                }
            }
            Shape::List(items) => {
                let mut nodes = Vec::with_capacity(items.len());
                for (index, item) in items.iter().enumerate() {
                    nodes.push(
                        self.natural(item)
                            .map_err(|failure| failure.at(Step::Index(index)))?,
                    );
                }
                self.spend(nodes.len())?;
                let element = join(&mut nodes);
                Node::List {
                    ty: SlotTy::List(Box::new(element)),
                    items: nodes,
                }
            }
            Shape::Tuple { items, .. } => return self.natural_tuple(tree, items),
            Shape::Map(entries) => {
                let mut keys = Vec::with_capacity(entries.len());
                let mut nodes = Vec::with_capacity(entries.len());
                for (key, item) in entries {
                    keys.push(self.key(key, &SlotTy::String)?);
                    nodes.push(
                        self.natural(item)
                            .map_err(|failure| failure.at(Step::Entry(key)))?,
                    );
                }
                self.spend(nodes.len())?;
                let value = join(&mut nodes);
                Node::Map {
                    ty: SlotTy::Map {
                        key: Box::new(SlotTy::String),
                        value: Box::new(value),
                    },
                    entries: keys.into_iter().zip(nodes).collect(),
                }
            }
            Shape::Instance {
                class,
                type_args,
                fields,
            } => match self.facts.class(class) {
                Some(facts) if !facts.crossing.host_builds() => {
                    return Err(Failure::unfit(UnfitKind::ByReference {
                        class: class.clone(),
                    }));
                }
                Some(facts) => {
                    let facts = facts.clone();
                    let fixed: Vec<Option<SlotTy>> = match type_args {
                        Some(args) => self
                            .host_type_args(&facts, args)?
                            .into_iter()
                            .map(Some)
                            .collect(),
                        None => vec![None; facts.generic_params.len()],
                    };
                    let present: Vec<(String, &'t Tree<V>)> = fields
                        .iter()
                        .map(|(name, field)| (name.clone(), field))
                        .collect();
                    return self.fields(&facts, &fixed, &present, FieldSource::Instance);
                }
                None => {
                    let args: Vec<SlotTy> = match type_args {
                        Some(args) => args.iter().map(|arg| self.host_stated(arg)).collect(),
                        None => Vec::new(),
                    };
                    let mut nodes = Vec::with_capacity(fields.len());
                    for (name, field) in fields {
                        let node = self
                            .natural(field)
                            .map_err(|failure| failure.at(Step::Field(name.clone())))?;
                        let ty = fill(&node.ty(), &SlotTy::Unknown);
                        nodes.push((name.clone(), restate(node, ty)));
                    }
                    Node::Class {
                        ty: SlotTy::Class(WireHead::Static(class.clone()), args.into()),
                        fields: nodes,
                        omitted: 0,
                    }
                }
            },
            Shape::Callable => {
                return Err(Failure::unfit(UnfitKind::UntypedCallable { found: tree }));
            }
            Shape::Leaf(kind) => Node::Leaf {
                value: tree,
                kind: *kind,
            },
            Shape::Other => return Err(Failure::unfit(UnfitKind::NoBamlType { found: tree })),
        };
        Ok(Rc::new(node))
    }

    fn key(
        &mut self,
        key: &'t Tree<V>,
        slot: &SlotTy,
    ) -> Result<KeyNode<'t, V>, Box<Failure<'t, V>>> {
        let node = self.plan(key, slot).map_err(|failure| {
            let failure = failure.at(Step::Key(key));
            match failure.kind {
                FailKind::Unfit(UnfitKind::Mismatch { expected, found }) => Box::new(Failure {
                    steps: failure.steps,
                    kind: FailKind::Unfit(UnfitKind::MapKey { expected, found }),
                }),
                FailKind::Unfit(_) | FailKind::Fault(_) | FailKind::Host(_) => failure,
            }
        })?;
        match &*node {
            Node::Scalar {
                scalar: Scalar::String,
                ..
            } => Ok(KeyNode::String(key)),
            Node::Null
            | Node::Scalar { .. }
            | Node::EnumVariant { .. }
            | Node::Leaf { .. }
            | Node::Callable { .. }
            | Node::List { .. }
            | Node::Map { .. }
            | Node::Class { .. } => Err(Failure::unfit(UnfitKind::MapKey {
                expected: slot.clone(),
                found: key,
            })
            .at(Step::Key(key))),
        }
    }

    fn natural_tuple(&mut self, tree: &'t Tree<V>, items: &'t [Tree<V>]) -> Planned<'t, V> {
        let known = self.known_slots(tree)?;
        let mut nodes = Vec::with_capacity(items.len());
        for (index, item) in items.iter().enumerate() {
            let node = match &known {
                Some(known) => self.plan(item, &known[index]),
                None => self.natural(item),
            };
            nodes.push(node.map_err(|failure| failure.at(Step::Index(index)))?);
        }
        let ty = match known {
            Some(known) => SlotTy::Tuple(known.into()),
            None => SlotTy::Tuple(nodes.iter().map(|node| node.ty()).collect()),
        };
        Ok(Rc::new(Node::List { ty, items: nodes }))
    }

    fn host_stated(&self, ty: &StatedTy) -> SlotTy {
        self.facts.stated_form(SlotTy::from(ty))
    }

    fn host_type_args(
        &self,
        class: &crate::facts::ClassFacts,
        args: &[StatedTy],
    ) -> Result<Vec<SlotTy>, Box<Failure<'t, V>>> {
        if args.len() != class.generic_params.len() {
            return Err(Failure::fault(FaultKind::ClassArity {
                class: class.name.clone(),
                declared: class.generic_params.len(),
                stated: args.len(),
            }));
        }
        Ok(args.iter().map(|arg| self.host_stated(arg)).collect())
    }

    fn known_slots(&self, tree: &'t Tree<V>) -> Result<Option<Vec<SlotTy>>, Box<Failure<'t, V>>> {
        let Shape::Tuple {
            slots: Some(slots),
            items,
        } = &tree.shape
        else {
            return Ok(None);
        };
        let known: Vec<SlotTy> = slots.iter().map(|slot| self.host_stated(slot)).collect();
        if known.len() != items.len() {
            return Err(mismatch(tree, &SlotTy::Tuple(known.into())));
        }
        Ok(Some(known))
    }

    fn union<'m>(&mut self, tree: &'t Tree<V>, members: &[&'m SlotTy]) -> Planned<'t, V> {
        let mut ranked: Vec<(Rank, &'m SlotTy)> = members
            .iter()
            .filter_map(|member| self.rank(tree, member).map(|rank| (rank, *member)))
            .collect();
        ranked.sort_by_key(|(rank, _)| *rank);
        let mut inner: Option<Box<Failure<'t, V>>> = None;
        let mut index = 0;
        while index < ranked.len() {
            let rank = ranked[index].0;
            let mut fits = Vec::new();
            while index < ranked.len() && ranked[index].0 == rank {
                let member = ranked[index].1;
                index += 1;
                match self.plan(tree, member) {
                    Ok(node) => fits.push((member, node)),
                    Err(failure) if failure.is_unfit() => {
                        if !failure.steps.is_empty() {
                            inner = match inner {
                                None => Some(failure),
                                Some(_) => Some(Failure::unfit(UnfitKind::NoMember {
                                    members: members.iter().map(|m| (*m).clone()).collect(),
                                    found: tree,
                                })),
                            };
                        }
                    }
                    Err(failure) => return Err(failure),
                }
            }
            if !fits.is_empty() {
                return self.tiebreak(tree, fits);
            }
        }
        match inner {
            Some(failure)
                if !matches!(failure.kind, FailKind::Unfit(UnfitKind::NoMember { .. })) =>
            {
                Err(failure)
            }
            _ => Err(Failure::unfit(UnfitKind::NoMember {
                members: members.iter().map(|m| (*m).clone()).collect(),
                found: tree,
            })),
        }
    }

    fn tiebreak<'m>(
        &mut self,
        tree: &'t Tree<V>,
        mut fits: Vec<(&'m SlotTy, Rc<Node<'t, V>>)>,
    ) -> Planned<'t, V> {
        let as_tuple = match &tree.shape {
            Shape::List(items) if !V::RULES.lists_are_not_tuples() => {
                let is_tuple =
                    |member: &SlotTy| matches!(self.facts.unfold(member), SlotTy::Tuple(_));
                if fits.iter().any(|(member, _)| is_tuple(member)) {
                    fits.retain(|(member, _)| is_tuple(member));
                    Some(items)
                } else {
                    None
                }
            }
            _ => None,
        };
        let mut distinct: Vec<(SlotTy, usize)> = Vec::new();
        for (index, (_, node)) in fits.iter().enumerate() {
            let ty = node.ty();
            if !distinct.iter().any(|(seen, _)| equivalent(seen, &ty)) {
                distinct.push((ty, index));
            }
        }
        let chosen = match distinct.as_slice() {
            [] => unreachable!("tiebreak is called with at least one fit"),
            [(_, index)] => *index,
            _ => {
                let natural = match as_tuple {
                    Some(items) => self.natural_tuple(tree, items),
                    None => self.natural(tree),
                };
                let natural = match natural {
                    Ok(node) => Some(node.ty()),
                    Err(failure) => match failure.kind {
                        FailKind::Unfit(_) => None,
                        FailKind::Fault(_) | FailKind::Host(_) => return Err(failure),
                    },
                };
                match natural
                    .and_then(|natural| distinct.iter().find(|(ty, _)| equivalent(ty, &natural)))
                {
                    Some((_, index)) => *index,
                    None => {
                        let cheapest = distinct
                            .iter()
                            .map(|(_, index)| fits[*index].1.omissions())
                            .min()
                            .unwrap_or(0);
                        let mut cheapest_fits = distinct
                            .iter()
                            .filter(|(_, index)| fits[*index].1.omissions() == cheapest);
                        match (cheapest_fits.next(), cheapest_fits.next()) {
                            (Some((_, index)), None) => *index,
                            _ => {
                                return Err(Failure::unfit(UnfitKind::Ambiguous {
                                    members: distinct
                                        .iter()
                                        .map(|(_, index)| fits[*index].0.clone())
                                        .collect(),
                                    found: tree,
                                }));
                            }
                        }
                    }
                }
            }
        };
        Ok(fits.swap_remove(chosen).1)
    }

    fn rank(&self, tree: &Tree<V>, member: &SlotTy) -> Option<Rank> {
        let member = self.facts.unfold(member);
        if matches!(
            member,
            SlotTy::Unknown | SlotTy::Interface(..) | SlotTy::TypeVar(_)
        ) {
            return Some(Rank::Open);
        }
        match (&tree.shape, member) {
            (Shape::Null, SlotTy::Null) => Some(Rank::Identity),
            (Shape::Null, _) => None,
            (Shape::Scalar(scalar), member) => scalar_rank::<V>(scalar, member),
            (Shape::EnumMember { enumeration, .. }, SlotTy::Enum(WireHead::Static(name)))
            | (
                Shape::EnumMember { enumeration, .. },
                SlotTy::EnumVariant(WireHead::Static(name), _),
            ) if enumeration == name => Some(Rank::Identity),
            (Shape::EnumMember { .. }, _) => None,
            (Shape::List(_), SlotTy::List(_)) => Some(Rank::Natural),
            (Shape::List(items), SlotTy::Tuple(elements)) if items.len() == elements.len() => {
                Some(Rank::Natural)
            }
            (Shape::List(_), _) => None,
            (
                Shape::Tuple {
                    slots: Some(slots),
                    items,
                },
                SlotTy::Tuple(elements),
            ) if slots.len() == items.len()
                && equivalent(
                    &SlotTy::Tuple(slots.iter().map(|slot| self.host_stated(slot)).collect()),
                    member,
                ) =>
            {
                debug_assert_eq!(elements.len(), items.len());
                Some(Rank::Identity)
            }
            (Shape::Tuple { items, .. }, SlotTy::Tuple(elements))
                if items.len() == elements.len() =>
            {
                Some(Rank::Natural)
            }
            (Shape::Tuple { .. }, SlotTy::List(_)) => Some(Rank::Natural),
            (Shape::Tuple { .. }, _) => None,
            (Shape::Map(_), SlotTy::Map { .. }) => Some(Rank::Natural),
            (Shape::Map(_), SlotTy::Class(..)) => Some(Rank::Conversion),
            (Shape::Map(_), _) => None,
            (Shape::Instance { class, .. }, SlotTy::Class(WireHead::Static(name), _))
                if class == name =>
            {
                Some(Rank::Identity)
            }
            (Shape::Instance { .. }, _) => None,
            (Shape::Callable, SlotTy::Function { .. }) => Some(Rank::Natural),
            (Shape::Callable, _) => None,
            (Shape::Leaf(LeafKind::Handle), _) => Some(Rank::Open),
            (Shape::Leaf(LeafKind::Media(_)), SlotTy::Interface(WireHead::Static(name), ..))
                if name.render_dotted(false) == baml_type::MediaKind::INTERFACE_NAME =>
            {
                Some(Rank::Identity)
            }
            (Shape::Leaf(LeafKind::Media(kind)), SlotTy::Class(WireHead::Static(name), args))
                if args.is_empty()
                    && self.facts.class(name).is_some_and(|class| {
                        matches!(
                            class.crossing,
                            ClassCrossing::Media(wrapper) if wrapper == *kind
                        )
                    }) =>
            {
                Some(Rank::Identity)
            }
            (Shape::Leaf(LeafKind::Prompt), SlotTy::PromptAst)
            | (Shape::Leaf(LeafKind::TypeValue), SlotTy::Type) => Some(Rank::Identity),
            (Shape::Leaf(LeafKind::Prompt), SlotTy::Class(WireHead::Static(name), args))
                if args.is_empty()
                    && self
                        .facts
                        .class(name)
                        .is_some_and(|class| class.crossing == ClassCrossing::Prompt) =>
            {
                Some(Rank::Identity)
            }
            (Shape::Leaf(_), _) => None,
            (Shape::Other, _) => None,
        }
    }

    fn scalar(tree: &'t Tree<V>, slot: &SlotTy, kind: ScalarSlot) -> Planned<'t, V> {
        let Shape::Scalar(scalar) = &tree.shape else {
            return Err(mismatch(tree, slot));
        };
        match V::RULES.fit(scalar, kind) {
            Answer::AsIs(scalar) | Answer::Converted(scalar) => Ok(Rc::new(Node::Scalar {
                value: tree,
                scalar,
            })),
            Answer::No => Err(mismatch(tree, slot)),
        }
    }

    fn literal(tree: &'t Tree<V>, slot: &SlotTy, literal: &Literal) -> Planned<'t, V> {
        let Shape::Scalar(scalar) = &tree.shape else {
            return Err(mismatch(tree, slot));
        };
        let kind = match literal {
            Literal::Int(_) => ScalarSlot::Int,
            Literal::Bigint(_) => ScalarSlot::Bigint,
            Literal::Float(_) => {
                return Err(Failure::unfit(UnfitKind::LiteralMismatch {
                    expected: slot.clone(),
                    found: tree,
                }));
            }
            Literal::String(_) => ScalarSlot::String,
            Literal::Bool(_) => ScalarSlot::Bool,
        };
        let scalar = match V::RULES.fit(scalar, kind) {
            Answer::AsIs(scalar) | Answer::Converted(scalar) => scalar,
            Answer::No => return Err(mismatch(tree, slot)),
        };
        let equal = match (literal, &scalar) {
            (Literal::Int(expected), Scalar::Int(found)) => expected == found,
            (Literal::Bigint(expected), Scalar::BigInt(found)) => expected == found,
            (Literal::Bool(expected), Scalar::Bool(found)) => expected == found,
            (Literal::String(expected), Scalar::String) => {
                let text = tree.value.text().map_err(Failure::host)?;
                *expected == *text
            }
            (
                Literal::Int(_)
                | Literal::Bigint(_)
                | Literal::Float(_)
                | Literal::String(_)
                | Literal::Bool(_),
                _,
            ) => {
                debug_assert!(false, "a rule answered a {kind:?} slot with {scalar:?}");
                false
            }
        };
        if !equal {
            return Err(Failure::unfit(UnfitKind::LiteralMismatch {
                expected: slot.clone(),
                found: tree,
            }));
        }
        Ok(Rc::new(Node::Scalar {
            value: tree,
            scalar,
        }))
    }

    fn enumeration(
        &mut self,
        tree: &'t Tree<V>,
        slot: &SlotTy,
        name: &Head,
        only: Option<&str>,
    ) -> Planned<'t, V> {
        let Some(facts) = self.facts.enumeration(name) else {
            return Err(Failure::fault(FaultKind::UnknownEnum(name.clone())));
        };
        let variant: String = match &tree.shape {
            Shape::EnumMember {
                enumeration,
                variant,
            } if enumeration == name => variant.clone(),
            Shape::Scalar(Scalar::String) => tree.value.text().map_err(Failure::host)?.into_owned(),
            _ => return Err(mismatch(tree, slot)),
        };
        if !facts.variants.contains(&variant) {
            return Err(Failure::unfit(UnfitKind::UnknownVariant {
                enumeration: name.clone(),
                variant: Bounded::text(variant),
            }));
        }
        if only.is_some_and(|only| only != variant) {
            return Err(Failure::unfit(UnfitKind::LiteralMismatch {
                expected: slot.clone(),
                found: tree,
            }));
        }
        Ok(Rc::new(Node::EnumVariant {
            enumeration: name.clone(),
            variant,
        }))
    }

    fn list(&mut self, tree: &'t Tree<V>, slot: &SlotTy, inner: &SlotTy) -> Planned<'t, V> {
        let Some(items) = sequence(&tree.shape) else {
            return Err(mismatch(tree, slot));
        };
        let inner = if mentions_type_var(inner) {
            let mut found = Distinct::default();
            for (index, item) in items.iter().enumerate() {
                let ty = self
                    .plan(item, inner)
                    .map_err(|failure| failure.at(Step::Index(index)))?
                    .ty();
                found.push(ty);
            }
            self.spend(items.len())?;
            let mut solved = Solution::for_template(inner);
            solved.learn(inner, &evidence(found));
            holes_for_vars(&solved.apply(inner))
        } else {
            inner.clone()
        };
        let mut nodes = Vec::with_capacity(items.len());
        for (index, item) in items.iter().enumerate() {
            nodes.push(
                self.plan(item, &inner)
                    .map_err(|failure| failure.at(Step::Index(index)))?,
            );
        }
        Ok(Rc::new(Node::List {
            ty: SlotTy::List(Box::new(inner)),
            items: nodes,
        }))
    }

    fn tuple(&mut self, tree: &'t Tree<V>, slot: &SlotTy, elements: &[SlotTy]) -> Planned<'t, V> {
        let Some(items) = sequence(&tree.shape) else {
            return Err(mismatch(tree, slot));
        };
        if items.len() != elements.len() {
            return Err(mismatch(tree, slot));
        }
        let known = self.known_slots(tree)?;
        let mut nodes = Vec::with_capacity(items.len());
        let mut tys = Vec::with_capacity(items.len());
        for (index, (item, element)) in items.iter().zip(elements).enumerate() {
            let known = known
                .as_ref()
                .map(|known| &known[index])
                .filter(|_| mentions_type_var(element));
            let node = self
                .plan(item, known.unwrap_or(element))
                .map_err(|failure| failure.at(Step::Index(index)))?;
            tys.push(known.cloned().unwrap_or_else(|| node.ty()));
            nodes.push(node);
        }
        let ty = if mentions_type_var(slot) {
            SlotTy::Tuple(tys.into())
        } else {
            slot.clone()
        };
        Ok(Rc::new(Node::List { ty, items: nodes }))
    }

    fn map(
        &mut self,
        tree: &'t Tree<V>,
        slot: &SlotTy,
        key_slot: &SlotTy,
        value_slot: &SlotTy,
    ) -> Planned<'t, V> {
        let Shape::Map(entries) = &tree.shape else {
            return Err(mismatch(tree, slot));
        };
        let value_slot = if mentions_type_var(value_slot) {
            let mut found = Distinct::default();
            for (key, item) in entries {
                let ty = self
                    .plan(item, value_slot)
                    .map_err(|failure| failure.at(Step::Entry(key)))?
                    .ty();
                found.push(ty);
            }
            self.spend(entries.len())?;
            let mut solved = Solution::for_template(value_slot);
            solved.learn(value_slot, &evidence(found));
            holes_for_vars(&solved.apply(value_slot))
        } else {
            value_slot.clone()
        };
        let key_slot = if mentions_type_var(key_slot) {
            SlotTy::String
        } else {
            key_slot.clone()
        };
        let mut nodes = Vec::with_capacity(entries.len());
        for (key, item) in entries {
            let key_node = self.key(key, &key_slot)?;
            let node = self
                .plan(item, &value_slot)
                .map_err(|failure| failure.at(Step::Entry(key)))?;
            nodes.push((key_node, node));
        }
        Ok(Rc::new(Node::Map {
            ty: SlotTy::Map {
                key: Box::new(key_slot),
                value: Box::new(value_slot),
            },
            entries: nodes,
        }))
    }

    fn class(
        &mut self,
        tree: &'t Tree<V>,
        slot: &SlotTy,
        name: &Head,
        slot_args: &[SlotTy],
    ) -> Planned<'t, V> {
        let Some(facts) = self.facts.class(name) else {
            return Err(Failure::fault(FaultKind::UnknownClass(name.clone())));
        };
        if !facts.crossing.host_builds() {
            return Err(Failure::unfit(UnfitKind::ByReference {
                class: name.clone(),
            }));
        }
        let facts = facts.clone();
        if slot_args.len() != facts.generic_params.len() {
            return Err(Failure::fault(FaultKind::ClassArity {
                class: name.clone(),
                declared: facts.generic_params.len(),
                stated: slot_args.len(),
            }));
        }
        let fixed: Vec<Option<SlotTy>> = slot_args
            .iter()
            .map(|arg| (!mentions_type_var(arg)).then(|| arg.clone()))
            .collect();
        match &tree.shape {
            Shape::Instance {
                class,
                type_args,
                fields,
            } => {
                if class != name {
                    return Err(mismatch(tree, slot));
                }
                let fixed = match type_args {
                    Some(args) => {
                        let args = self.host_type_args(&facts, args)?;
                        let agree = args.iter().zip(&fixed).all(|(arg, fixed)| {
                            fixed.as_ref().is_none_or(|fixed| equivalent(fixed, arg))
                        });
                        if !agree {
                            return Err(mismatch(tree, slot));
                        }
                        args.into_iter().map(Some).collect()
                    }
                    None => fixed,
                };
                let present: Vec<(String, &'t Tree<V>)> = fields
                    .iter()
                    .map(|(name, field)| (name.clone(), field))
                    .collect();
                self.fields(&facts, &fixed, &present, FieldSource::Instance)
            }
            Shape::Map(entries) => {
                let mut fields = Vec::with_capacity(entries.len());
                for (key, item) in entries {
                    let Shape::Scalar(Scalar::String) = key.shape else {
                        return Err(Failure::unfit(UnfitKind::MapKey {
                            expected: SlotTy::String,
                            found: key,
                        })
                        .at(Step::Key(key)));
                    };
                    let text = key.value.text().map_err(Failure::host)?;
                    fields.push((text.into_owned(), item));
                }
                self.fields(&facts, &fixed, &fields, FieldSource::Mapping)
            }
            _ => Err(mismatch(tree, slot)),
        }
    }

    fn fields(
        &mut self,
        class: &crate::facts::ClassFacts,
        fixed: &[Option<SlotTy>],
        fields: &[(String, &'t Tree<V>)],
        source: FieldSource,
    ) -> Planned<'t, V> {
        debug_assert_eq!(fixed.len(), class.generic_params.len());
        if let FieldSource::Mapping = source
            && let Some((unknown, _)) = fields
                .iter()
                .find(|(name, _)| !class.fields.iter().any(|(declared, _)| declared == name))
        {
            return Err(Failure::unfit(UnfitKind::UnknownField {
                class: class.name.clone(),
                field: Bounded::text(unknown),
            }));
        }
        let args: Vec<SlotTy> = if fixed.iter().all(Option::is_some) {
            fixed.iter().flatten().cloned().collect()
        } else {
            let known = |param: &ParamTy| {
                usize::try_from(param.index())
                    .ok()
                    .and_then(|index| fixed.get(index).cloned().flatten())
            };
            let mut solved = Solution::new(class.generic_params.len());
            for (name, declared) in &class.fields {
                let Some((_, value)) = fields.iter().find(|(field, _)| field == name) else {
                    continue;
                };
                let template = substitute(declared, &known);
                let found = self
                    .plan(value, &template)
                    .map_err(|failure| failure.at(Step::Field(name.clone())))?
                    .ty();
                solved.learn(&template, &found);
            }
            let mut args = Vec::with_capacity(class.generic_params.len());
            for (index, (fixed, param)) in fixed.iter().zip(&class.generic_params).enumerate() {
                if let Some(fixed) = fixed {
                    args.push(fixed.clone());
                    continue;
                }
                if solved.conflicts(index) {
                    return Err(Failure::unfit(UnfitKind::TypeArgConflict {
                        class: class.name.clone(),
                        param: param.as_str().to_string(),
                    }));
                }
                match solved.binding(index) {
                    Some(ty) if !has_open(&ty) => args.push(ty),
                    Some(_) | None => {
                        return Err(Failure::unfit(UnfitKind::MissingTypeArgs(
                            class.name.clone(),
                        )));
                    }
                }
            }
            args
        };
        let resolve = |param: &ParamTy| {
            usize::try_from(param.index())
                .ok()
                .filter(|index| *index < class.generic_params.len())
                .and_then(|index| args.get(index).cloned())
        };
        let mut nodes = Vec::with_capacity(class.fields.len());
        let mut omitted = 0;
        for (name, declared) in &class.fields {
            let slot = substitute(declared, &resolve);
            let node = match fields.iter().find(|(field, _)| field == name) {
                Some((_, value)) => self
                    .plan(value, &slot)
                    .map_err(|failure| failure.at(Step::Field(name.clone())))?,
                None => {
                    let nullable = match self.facts.unfold(&slot) {
                        SlotTy::Null => true,
                        SlotTy::Union(members) => {
                            self.facts.flatten(members).iter().any(|m| m.is_null())
                        }
                        _ => false,
                    };
                    if nullable {
                        omitted += 1;
                        Rc::new(Node::Null)
                    } else {
                        return Err(Failure::unfit(UnfitKind::MissingField {
                            class: class.name.clone(),
                            field: name.clone(),
                        })
                        .at(Step::Field(name.clone())));
                    }
                }
            };
            nodes.push((name.clone(), node));
        }
        Ok(Rc::new(Node::Class {
            ty: SlotTy::Class(WireHead::Static(class.name.clone()), args.into()),
            fields: nodes,
            omitted,
        }))
    }

    fn callable(tree: &'t Tree<V>, slot: &SlotTy) -> Planned<'t, V> {
        if !matches!(tree.shape, Shape::Callable) {
            return Err(mismatch(tree, slot));
        }
        Ok(Rc::new(Node::Callable {
            value: tree,
            signature: holes_for_vars(&callable_signature(slot)),
        }))
    }

    fn leaf_in(&mut self, tree: &'t Tree<V>, kind: LeafKind, slot: &SlotTy) -> Planned<'t, V> {
        if let SlotTy::Union(members) = slot {
            let members = self.facts.flatten(members);
            return self.union(tree, &members);
        }
        if self.rank(tree, slot).is_some() {
            Ok(Rc::new(Node::Leaf { value: tree, kind }))
        } else {
            Err(mismatch(tree, slot))
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum FieldSource {
    Instance,
    Mapping,
}

#[derive(Debug, Clone, Default)]
enum Binding {
    #[default]
    Unbound,
    Absorbed,
    Bound(SlotTy),
    Conflict(SlotTy),
}

#[derive(Debug)]
struct Solution {
    bindings: Vec<Binding>,
}

impl Solution {
    fn new(arity: usize) -> Self {
        Solution {
            bindings: vec![Binding::Unbound; arity],
        }
    }

    fn for_template(template: &SlotTy) -> Self {
        let mut arity = 0;
        visit_vars(template, &mut |param| {
            if let Ok(index) = usize::try_from(param.index())
                && !is_sentinel(param)
            {
                arity = arity.max(index + 1);
            }
        });
        Self::new(arity)
    }

    fn learn(&mut self, template: &SlotTy, found: &SlotTy) {
        match template {
            SlotTy::TypeVar(param) => {
                let Some(binding) = self.slot(param) else {
                    return;
                };
                *binding = match std::mem::take(binding) {
                    Binding::Unbound | Binding::Absorbed => Binding::Bound(found.clone()),
                    Binding::Bound(bound) if equivalent(&bound, found) => Binding::Bound(bound),
                    Binding::Bound(bound) if has_open(&bound) && !has_open(found) => {
                        Binding::Bound(found.clone())
                    }
                    Binding::Bound(bound) if has_open(found) => Binding::Bound(bound),
                    Binding::Bound(bound) | Binding::Conflict(bound) => Binding::Conflict(bound),
                };
            }
            SlotTy::List(inner) => {
                if let SlotTy::List(found) = found {
                    self.learn(inner, found);
                }
            }
            SlotTy::Tuple(elements) => {
                if let SlotTy::Tuple(found) = found
                    && found.len() == elements.len()
                {
                    for (element, found) in elements.iter().zip(found.iter()) {
                        self.learn(element, found);
                    }
                }
            }
            SlotTy::Map { key, value } => {
                if let SlotTy::Map {
                    key: found_key,
                    value: found_value,
                } = found
                {
                    self.learn(key, found_key);
                    self.learn(value, found_value);
                }
            }
            SlotTy::Class(name, args) => {
                if let SlotTy::Class(found_name, found_args) = found
                    && found_name == name
                    && found_args.len() == args.len()
                {
                    for (arg, found) in args.iter().zip(found_args.iter()) {
                        self.learn(arg, found);
                    }
                }
            }
            SlotTy::Union(members) => {
                let (open, fixed): (Vec<&SlotTy>, Vec<&SlotTy>) =
                    members.iter().partition(|member| mentions_type_var(member));
                let [open] = open[..] else {
                    return;
                };
                let rest: Vec<SlotTy> = match found {
                    SlotTy::Union(found) => found
                        .iter()
                        .filter(|member| !fixed.iter().any(|fixed| equivalent(fixed, member)))
                        .cloned()
                        .collect(),
                    other if fixed.iter().any(|fixed| equivalent(fixed, other)) => Vec::new(),
                    other => vec![other.clone()],
                };
                match rest.len() {
                    0 => self.absorb(open),
                    1 => self.learn(open, &rest[0]),
                    _ => self.learn(open, &SlotTy::Union(rest.into())),
                }
            }
            SlotTy::Function {
                params,
                ret,
                throws,
            } => {
                if let SlotTy::Function {
                    params: found_params,
                    ret: found_ret,
                    throws: found_throws,
                } = found
                    && params.len() == found_params.len()
                {
                    for (param, found) in params.iter().zip(found_params.iter()) {
                        self.learn(&param.ty, &found.ty);
                    }
                    self.learn(ret, found_ret);
                    self.learn(throws, found_throws);
                }
            }
            SlotTy::Future(value, error) => {
                if let SlotTy::Future(found_value, found_error) = found {
                    self.learn(value, found_value);
                    self.learn(error, found_error);
                }
            }
            SlotTy::Int
            | SlotTy::Bigint
            | SlotTy::Float
            | SlotTy::String
            | SlotTy::Bool
            | SlotTy::Null
            | SlotTy::Uint8Array
            | SlotTy::Literal(..)
            | SlotTy::Enum(_)
            | SlotTy::EnumVariant(..)
            | SlotTy::TypeAlias(_)
            | SlotTy::Interface(..)
            | SlotTy::AssociatedTypeProjection { .. }
            | SlotTy::Type
            | SlotTy::Resource
            | SlotTy::PromptAst
            | SlotTy::Unknown
            | SlotTy::Never => {}
        }
    }

    fn absorb(&mut self, open: &SlotTy) {
        visit_vars(open, &mut |param| {
            if let Some(binding) = self.slot(param)
                && matches!(binding, Binding::Unbound)
            {
                *binding = Binding::Absorbed;
            }
        });
    }

    fn slot(&mut self, param: &ParamTy) -> Option<&mut Binding> {
        if is_sentinel(param) {
            return None;
        }
        usize::try_from(param.index())
            .ok()
            .and_then(|index| self.bindings.get_mut(index))
    }

    fn binding(&self, index: usize) -> Option<SlotTy> {
        match self.bindings.get(index)? {
            Binding::Unbound => None,
            Binding::Absorbed => Some(SlotTy::Never),
            Binding::Bound(ty) | Binding::Conflict(ty) => Some(ty.clone()),
        }
    }

    fn conflicts(&self, index: usize) -> bool {
        matches!(self.bindings.get(index), Some(Binding::Conflict(_)))
    }

    fn apply(&self, template: &SlotTy) -> SlotTy {
        substitute(template, &|param| {
            usize::try_from(param.index())
                .ok()
                .and_then(|index| self.binding(index))
        })
    }
}

fn visit_vars(ty: &SlotTy, f: &mut impl FnMut(&ParamTy)) {
    if let SlotTy::TypeVar(param) = ty {
        f(param);
    }
    ty.visit_children(&mut |child| visit_vars(child, f));
}

const HOLE_INDEX: u32 = u32::MAX;
const OPAQUE_INDEX: u32 = u32::MAX - 1;

fn is_sentinel(param: &ParamTy) -> bool {
    param.index() == HOLE_INDEX || param.index() == OPAQUE_INDEX
}

fn hole() -> SlotTy {
    SlotTy::TypeVar(ParamTy::new(HOLE_INDEX, Name::new("_")))
}

fn opaque() -> SlotTy {
    SlotTy::TypeVar(ParamTy::new(OPAQUE_INDEX, Name::new("?")))
}

fn is_hole(ty: &SlotTy) -> bool {
    matches!(ty, SlotTy::TypeVar(param) if param.index() == HOLE_INDEX)
}

fn is_open(ty: &SlotTy) -> bool {
    matches!(ty, SlotTy::TypeVar(param) if is_sentinel(param))
}

fn has_open(ty: &SlotTy) -> bool {
    if is_open(ty) {
        return true;
    }
    let mut found = false;
    ty.visit_children(&mut |child| found = found || has_open(child));
    found
}

fn fill(ty: &SlotTy, with: &SlotTy) -> SlotTy {
    if is_open(ty) {
        return with.clone();
    }
    match ty.map_children(&mut |child| fill(child, with)) {
        SlotTy::Union(members) if members.contains(&SlotTy::Unknown) => SlotTy::Unknown,
        other => other,
    }
}

fn holes_for_vars(ty: &SlotTy) -> SlotTy {
    substitute(ty, &|param: &ParamTy| {
        if is_sentinel(param) {
            None
        } else {
            Some(hole())
        }
    })
}

fn fills(holey: &SlotTy, target: &SlotTy) -> bool {
    if is_hole(holey) {
        return true;
    }
    match (holey, target) {
        (SlotTy::List(holey), SlotTy::List(target)) => fills(holey, target),
        (SlotTy::Tuple(holey), SlotTy::Tuple(target)) => {
            holey.len() == target.len() && holey.iter().zip(target.iter()).all(|(h, t)| fills(h, t))
        }
        (
            SlotTy::Map {
                key: holey_key,
                value: holey_value,
            },
            SlotTy::Map { key, value },
        ) => fills(holey_key, key) && fills(holey_value, value),
        (SlotTy::Class(holey_name, holey_args), SlotTy::Class(name, args)) => {
            holey_name == name
                && holey_args.len() == args.len()
                && holey_args.iter().zip(args.iter()).all(|(h, t)| fills(h, t))
        }
        _ => equivalent(holey, target),
    }
}

fn restate<V>(node: Rc<Node<'_, V>>, target: SlotTy) -> Rc<Node<'_, V>> {
    let own = node.ty();
    if !has_open(&own) {
        return node;
    }
    let ty = if fills(&own, &target) {
        target
    } else if let SlotTy::Union(members) = &target
        && let Some(member) = members.iter().find(|member| fills(&own, member))
    {
        member.clone()
    } else {
        fill(&own, &SlotTy::Unknown)
    };
    match (&*node, &ty) {
        (Node::List { items, .. }, SlotTy::List(inner)) => {
            let items = items
                .iter()
                .map(|item| restate(Rc::clone(item), (**inner).clone()))
                .collect();
            Rc::new(Node::List { ty, items })
        }
        (Node::List { items, .. }, SlotTy::Tuple(slots)) if items.len() == slots.len() => {
            let items = items
                .iter()
                .zip(slots.iter())
                .map(|(item, slot)| restate(Rc::clone(item), slot.clone()))
                .collect();
            Rc::new(Node::List { ty, items })
        }
        (Node::Map { entries, .. }, SlotTy::Map { value, .. }) => {
            let entries = entries
                .iter()
                .map(|(key, item)| {
                    let key = match key {
                        KeyNode::String(tree) => KeyNode::String(tree),
                    };
                    (key, restate(Rc::clone(item), (**value).clone()))
                })
                .collect();
            Rc::new(Node::Map { ty, entries })
        }
        (Node::Callable { value, .. }, _) => Rc::new(Node::Callable {
            value,
            signature: ty,
        }),
        (Node::List { .. } | Node::Map { .. }, _) => {
            debug_assert!(false, "a {own} restated as {ty}");
            restate(node, fill(&own, &SlotTy::Unknown))
        }
        (
            Node::Class { .. }
            | Node::Null
            | Node::Scalar { .. }
            | Node::EnumVariant { .. }
            | Node::Leaf { .. },
            _,
        ) => node,
    }
}

fn join<V>(nodes: &mut [Rc<Node<'_, V>>]) -> SlotTy {
    let tys: Vec<SlotTy> = nodes.iter().map(|node| node.ty()).collect();
    let (element, restated) = merge(&tys);
    for (node, ty) in nodes.iter_mut().zip(restated) {
        if let Some(ty) = ty {
            *node = restate(Rc::clone(node), ty);
        }
    }
    element
}

fn evidence(found: Distinct) -> SlotTy {
    merge(&found.into_vec()).0
}

#[derive(Default)]
struct Distinct(IndexMap<SlotTy, SlotTy>);

impl Distinct {
    fn push(&mut self, ty: SlotTy) {
        self.0.entry(canonical(&ty)).or_insert(ty);
    }

    fn into_vec(self) -> Vec<SlotTy> {
        self.0.into_values().collect()
    }
}

fn merge(tys: &[SlotTy]) -> (SlotTy, Vec<Option<SlotTy>>) {
    let mut members = Distinct::default();
    for ty in tys {
        if !has_open(ty) {
            members.push(ty.clone());
        }
    }
    let mut restated = vec![None; tys.len()];
    for (index, ty) in tys.iter().enumerate() {
        if !has_open(ty) {
            continue;
        }
        match members.0.values().find(|target| fills(ty, target)) {
            Some(target) => restated[index] = Some(target.clone()),
            None => members.push(ty.clone()),
        }
    }
    let element = if members.0.contains_key(&SlotTy::Unknown) {
        SlotTy::Unknown
    } else {
        let mut members = members.into_vec();
        match members.len() {
            0 => hole(),
            1 => members.pop().expect("one element"),
            _ => SlotTy::Union(members.into()),
        }
    };
    (element, restated)
}

fn canonical(ty: &SlotTy) -> SlotTy {
    match ty.map_children(&mut canonical) {
        SlotTy::Union(members) => {
            let mut distinct: Vec<SlotTy> = Vec::with_capacity(members.len());
            for member in &members {
                if !distinct.contains(member) {
                    distinct.push(member.clone());
                }
            }
            distinct.sort_by_cached_key(ToString::to_string);
            match distinct.len() {
                1 => distinct.pop().expect("one member"),
                _ => SlotTy::Union(distinct.into()),
            }
        }
        other => other,
    }
}

fn equivalent(a: &SlotTy, b: &SlotTy) -> bool {
    a == b || canonical(a) == canonical(b)
}

fn sequence<C>(shape: &Shape<C>) -> Option<&[C]> {
    match shape {
        Shape::List(items) | Shape::Tuple { items, .. } => Some(items),
        _ => None,
    }
}

fn mismatch<'t, V: HostValue>(tree: &'t Tree<V>, slot: &SlotTy) -> Box<Failure<'t, V>> {
    Failure::unfit(UnfitKind::Mismatch {
        expected: slot.clone(),
        found: tree,
    })
}

fn scalar_rank<V: HostValue>(scalar: &Scalar, member: &SlotTy) -> Option<Rank> {
    let kind = match member {
        SlotTy::Int => ScalarSlot::Int,
        SlotTy::Bigint => ScalarSlot::Bigint,
        SlotTy::Float => ScalarSlot::Float,
        SlotTy::Bool => ScalarSlot::Bool,
        SlotTy::String => ScalarSlot::String,
        SlotTy::Uint8Array => ScalarSlot::Bytes,
        SlotTy::Literal(literal, _) => match literal {
            Literal::Int(_) => ScalarSlot::Int,
            Literal::Bigint(_) => ScalarSlot::Bigint,
            Literal::Float(_) => return None,
            Literal::String(_) => ScalarSlot::String,
            Literal::Bool(_) => ScalarSlot::Bool,
        },
        SlotTy::Enum(_) | SlotTy::EnumVariant(..) => {
            return matches!(scalar, Scalar::String).then_some(Rank::Conversion);
        }
        _ => return None,
    };
    match V::RULES.fit(scalar, kind) {
        Answer::AsIs(_) => Some(Rank::Identity),
        Answer::Converted(_) => Some(Rank::Conversion),
        Answer::No => None,
    }
}

fn scalar_ty(scalar: &Scalar) -> SlotTy {
    match scalar {
        Scalar::Int(_) => SlotTy::Int,
        Scalar::BigInt(_) => SlotTy::Bigint,
        Scalar::Float(_) => SlotTy::Float,
        Scalar::Bool(_) => SlotTy::Bool,
        Scalar::String => SlotTy::String,
        Scalar::Bytes => SlotTy::Uint8Array,
    }
}

pub(crate) fn callable_signature(slot: &SlotTy) -> SlotTy {
    match slot {
        SlotTy::Function {
            params,
            ret,
            throws,
        } if mentions_type_var(throws) => SlotTy::Function {
            params: params.clone(),
            ret: ret.clone(),
            throws: Box::new(SlotTy::Unknown),
        },
        other => other.clone(),
    }
}

fn media_slot(kind: baml_type::ConcreteMediaKind) -> SlotTy {
    SlotTy::Class(
        WireHead::Static(baml_type::TypeName::from_dotted_path(
            kind.wrapper_class_name(),
        )),
        Box::new([]),
    )
}
