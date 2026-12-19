use std::borrow::Cow;

use baml_type::TypeName;
use num_bigint::BigInt;

use crate::{
    host::{HostShape, HostValue, LeafKind, Scalar, StatedTy},
    rules::Rules,
};

#[derive(Debug, Clone, PartialEq)]
pub enum JsKind {
    Null,
    Bool(bool),
    Number(f64),
    BigInt(BigInt),
    String,
    Array,
    Bytes,
    Function,
    PlainObject,
    Instance(TypeName),
    Leaf(LeafKind),
    Other,
}

pub type JsElements<'a, J> = Box<dyn Iterator<Item = Result<J, <J as JsView>::Error>> + 'a>;

pub type JsEntries<'a, J> =
    Box<dyn Iterator<Item = Result<(String, J), <J as JsView>::Error>> + 'a>;

pub trait JsView: Sized {
    type Error;

    fn kind(&self) -> Result<JsKind, Self::Error>;

    fn elements(&self) -> Result<JsElements<'_, Self>, Self::Error>;

    fn entries(&self) -> Result<JsEntries<'_, Self>, Self::Error>;

    fn type_args(&self) -> Result<Option<Vec<StatedTy>>, Self::Error>;

    fn tuple_slots(&self) -> Result<Option<Vec<StatedTy>>, Self::Error>;

    fn text(&self) -> Result<Cow<'_, str>, Self::Error>;

    fn bytes(&self) -> Result<Cow<'_, [u8]>, Self::Error>;

    fn describe(&self) -> String;

    #[must_use]
    fn string(&self, value: String) -> Self;
}

pub struct Js<J>(pub J);

impl<J: JsView> HostValue for Js<J> {
    type Error = J::Error;

    const RULES: Rules = Rules::JavaScript;

    fn shape(&self) -> Result<HostShape<'_, Self>, J::Error> {
        Ok(match self.0.kind()? {
            JsKind::Null => HostShape::Null,
            JsKind::Bool(bool) => HostShape::Scalar(Scalar::Bool(bool)),
            JsKind::Number(number) => HostShape::Scalar(Scalar::Float(number)),
            JsKind::BigInt(big) => HostShape::Scalar(Scalar::BigInt(big)),
            JsKind::String => HostShape::Scalar(Scalar::String),
            JsKind::Bytes => HostShape::Scalar(Scalar::Bytes),
            JsKind::Array => {
                let items = Box::new(self.0.elements()?.map(|item| item.map(Js)));
                match self.0.tuple_slots()? {
                    Some(slots) => HostShape::Tuple {
                        slots: Some(slots),
                        items,
                    },
                    None => HostShape::List(items),
                }
            }
            JsKind::PlainObject => {
                HostShape::Map(Box::new(self.0.entries()?.map(|entry| {
                    entry.map(|(key, value)| (Js(self.0.string(key)), Js(value)))
                })))
            }
            JsKind::Instance(class) => {
                let type_args = self.0.type_args()?;
                let fields = self
                    .0
                    .entries()?
                    .filter(|entry| !matches!(entry, Ok((name, _)) if name == "$types"))
                    .map(|entry| entry.map(|(name, value)| (name, Js(value))));
                HostShape::Instance {
                    class,
                    type_args,
                    fields: Box::new(fields),
                }
            }
            JsKind::Function => HostShape::Callable,
            JsKind::Leaf(kind) => HostShape::Leaf(kind),
            JsKind::Other => HostShape::Other,
        })
    }

    fn text(&self) -> Result<Cow<'_, str>, J::Error> {
        self.0.text()
    }

    fn bytes(&self) -> Result<Cow<'_, [u8]>, J::Error> {
        self.0.bytes()
    }

    fn describe(&self) -> String {
        self.0.describe()
    }
}
