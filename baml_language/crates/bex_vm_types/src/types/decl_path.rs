use baml_base::Name;
use baml_type::{PathName, wire::EdgePath};
use borsh::{BorshDeserialize, BorshSerialize};

use crate::types::LocalName;

pub type ItemPath = LocalName;

#[derive(Clone, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum FnPath {
    Free(ItemPath),
    Method { class: ItemPath, name: Name },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct InterfaceKey {
    pub package: EdgePath,
    pub path: ItemPath,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum BodyKey {
    Default { interface: ItemPath, method: Name },
    ImplMethod(Box<ImplBodyKey>),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct ImplBodyKey {
    pub interface: InterfaceKey,
    pub coherence: ImplBodyCoherence,
    pub method: Name,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct ImplBodyCoherence {
    pub for_ty_pattern: baml_type::TyTemplate<PathName>,
    pub interface_args: Vec<baml_type::TyTemplate<PathName>>,
    pub generic_param_bounds: Vec<Vec<SpelledBound>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct SpelledBound {
    pub interface: PathName,
    pub args: Vec<baml_type::TyTemplate<PathName>>,
    pub assoc: Vec<(Name, baml_type::TyTemplate<PathName>)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum DeclPath {
    Class(ItemPath),
    Enum(ItemPath),
    Interface(ItemPath),
    TypeAlias(ItemPath),
    Let(ItemPath),
    Function(FnPath),
    InterfaceBody(BodyKey),
}

impl DeclPath {
    #[must_use]
    pub fn is_type(&self) -> bool {
        matches!(
            self,
            Self::Class(_) | Self::Enum(_) | Self::Interface(_) | Self::TypeAlias(_)
        )
    }

    #[must_use]
    pub fn owns_global_slot(&self) -> bool {
        matches!(
            self,
            Self::Let(_) | Self::Function(_) | Self::InterfaceBody(_)
        )
    }

    #[must_use]
    pub fn owns_object(&self) -> bool {
        match self {
            Self::Class(_)
            | Self::Enum(_)
            | Self::Interface(_)
            | Self::TypeAlias(_)
            | Self::Function(_)
            | Self::InterfaceBody(_) => true,
            Self::Let(_) => false,
        }
    }
}

impl std::fmt::Display for DeclPath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Class(path) => write!(f, "class {path}"),
            Self::Enum(path) => write!(f, "enum {path}"),
            Self::Interface(path) => write!(f, "interface {path}"),
            Self::TypeAlias(path) => write!(f, "type alias {path}"),
            Self::Let(path) => write!(f, "let {path}"),
            Self::Function(FnPath::Free(path)) => write!(f, "function {path}"),
            Self::Function(FnPath::Method { class, name }) => {
                write!(f, "method {class}.{name}")
            }
            Self::InterfaceBody(BodyKey::Default { interface, method }) => {
                write!(f, "default body {interface}.{method}")
            }
            Self::InterfaceBody(BodyKey::ImplMethod(body)) => write!(
                f,
                "impl body <(_ as {}.{})>.{}",
                body.interface.package, body.interface.path, body.method
            ),
        }
    }
}
