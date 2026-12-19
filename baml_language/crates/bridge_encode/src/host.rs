use std::borrow::Cow;

use baml_type::{ConcreteMediaKind, TypeName};
use bridge_ctypes::{
    Handle, HostKey, TableKey,
    baml_bridge::cffi::{BamlHandle, BamlValueMedia, BamlValuePromptAst},
};
use num_bigint::BigInt;

use crate::rules::Rules;

pub type Head = TypeName;

pub type StatedTy = bridge_ctypes::WireTy;

pub type SlotTy = baml_type::RuntimeTy<baml_type::WireHead<Handle>>;

pub trait HostValue: Sized {
    type Error;

    const RULES: Rules;

    fn shape(&self) -> Result<HostShape<'_, Self>, Self::Error>;

    fn text(&self) -> Result<Cow<'_, str>, Self::Error>;

    fn bytes(&self) -> Result<Cow<'_, [u8]>, Self::Error>;

    fn describe(&self) -> String;
}

pub type Children<'a, V> = Box<dyn Iterator<Item = Result<V, <V as HostValue>::Error>> + 'a>;

pub type Entries<'a, V> = Box<dyn Iterator<Item = Result<(V, V), <V as HostValue>::Error>> + 'a>;

pub type Fields<'a, V> =
    Box<dyn Iterator<Item = Result<(String, V), <V as HostValue>::Error>> + 'a>;

pub enum HostShape<'a, V: HostValue> {
    Null,
    Scalar(Scalar),
    EnumMember {
        enumeration: Head,
        variant: String,
    },
    List(Children<'a, V>),
    Tuple {
        slots: Option<Vec<StatedTy>>,
        items: Children<'a, V>,
    },
    Map(Entries<'a, V>),
    Instance {
        class: Head,
        type_args: Option<Vec<StatedTy>>,
        fields: Fields<'a, V>,
    },
    Callable,
    Leaf(LeafKind),
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Shape<C> {
    Null,
    Scalar(Scalar),
    EnumMember {
        enumeration: Head,
        variant: String,
    },
    List(Vec<C>),
    Tuple {
        slots: Option<Vec<StatedTy>>,
        items: Vec<C>,
    },
    Map(Vec<(C, C)>),
    Instance {
        class: Head,
        type_args: Option<Vec<StatedTy>>,
        fields: Vec<(String, C)>,
    },
    Callable,
    Leaf(LeafKind),
    Other,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Scalar {
    Bool(bool),
    Int(i64),
    BigInt(BigInt),
    Float(f64),
    String,
    Bytes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeafKind {
    Handle,
    Media(ConcreteMediaKind),
    Prompt,
    TypeValue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    Callable(HostKey),
    Handle(TableKey),
}

#[derive(Debug, Clone, PartialEq)]
pub enum LeafWire {
    Handle(BamlHandle),
    Media(BamlValueMedia),
    Prompt(BamlValuePromptAst),
    TypeValue(StatedTy),
}

pub trait Host<V: HostValue> {
    fn register(&self, callable: &V, signature: &StatedTy) -> Result<HostKey, V::Error>;

    fn leaf(&self, leaf: &V, kind: LeafKind) -> Result<(LeafWire, Option<Owner>), V::Error>;

    fn reference(&self, declaration: &Handle) -> Result<TableKey, V::Error>;

    fn release(&self, owner: Owner);
}
