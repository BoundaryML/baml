use crate::{Name, RealizedTy, TypeName};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WireHead<L> {
    Static(TypeName),
    Live(L),
    Anonymous(Name),
}

impl<L> WireHead<L> {
    pub fn map_live<M>(self, map: impl FnOnce(L) -> M) -> WireHead<M> {
        match self {
            Self::Static(name) => WireHead::Static(name),
            Self::Live(live) => WireHead::Live(map(live)),
            Self::Anonymous(label) => WireHead::Anonymous(label),
        }
    }

    pub fn try_map_live<M, E>(self, map: impl FnOnce(L) -> Result<M, E>) -> Result<WireHead<M>, E> {
        Ok(match self {
            Self::Static(name) => WireHead::Static(name),
            Self::Live(live) => WireHead::Live(map(live)?),
            Self::Anonymous(label) => WireHead::Anonymous(label),
        })
    }
}

impl<L> From<TypeName> for WireHead<L> {
    fn from(name: TypeName) -> Self {
        Self::Static(name)
    }
}

impl<L: std::fmt::Debug> crate::HeadDisplay for WireHead<L> {
    fn head_display_name(&self) -> String {
        match self {
            Self::Static(name) => name.display_name().to_string(),
            Self::Live(_) => "<runtime declaration>".to_string(),
            Self::Anonymous(label) => label.to_string(),
        }
    }
}

impl<L: std::fmt::Debug> std::fmt::Display for WireHead<L> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Static(name) => write!(f, "{name}"),
            Self::Live(_) => f.write_str("<runtime declaration>"),
            Self::Anonymous(label) => write!(f, "{label}"),
        }
    }
}

pub type WireTy<L> = RealizedTy<WireHead<L>>;

impl<L: Clone> RealizedTy<WireHead<L>> {
    pub fn static_class(name: &str) -> Self {
        RealizedTy::Class(WireHead::Static(TypeName::local(name.into())), Box::new([]))
    }

    pub fn static_class_with_args(name: TypeName, args: Box<[Self]>) -> Self {
        RealizedTy::Class(WireHead::Static(name), args)
    }

    pub fn static_interface(name: TypeName) -> Self {
        RealizedTy::Interface(WireHead::Static(name), Box::new([]), Box::new([]))
    }

    pub fn map_live<M: Clone>(&self, map: &mut impl FnMut(&L) -> M) -> RealizedTy<WireHead<M>> {
        self.map_heads(&mut |head: &WireHead<L>| head.clone().map_live(|live| map(&live)))
    }

    pub fn try_map_live<M: Clone, E>(
        &self,
        map: &mut impl FnMut(&L) -> Result<M, E>,
    ) -> Result<RealizedTy<WireHead<M>>, E> {
        self.try_map_heads(&mut |head: &WireHead<L>| head.clone().try_map_live(|live| map(&live)))
    }
}

impl RealizedTy<WireHead<std::convert::Infallible>> {
    pub fn as_stated<L: Clone>(&self) -> WireTy<L> {
        self.map_live(&mut |never: &std::convert::Infallible| match *never {})
    }
}

impl RealizedTy<TypeName> {
    pub fn into_wire<L: Clone>(self) -> WireTy<L> {
        self.map_heads(&mut |name: &TypeName| WireHead::Static(name.clone()))
    }
}

impl<L: Clone> WireTy<L> {
    pub fn try_into_named(&self) -> Result<RealizedTy<TypeName>, WireHead<L>> {
        self.try_map_heads(&mut |head: &WireHead<L>| match head {
            WireHead::Static(name) => Ok(name.clone()),
            WireHead::Live(_) | WireHead::Anonymous(_) => Err(head.clone()),
        })
    }
}
