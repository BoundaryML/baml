use borsh::{BorshDeserialize, BorshSerialize};

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub enum DeclarationName {
    Declared(crate::TypeName),
    Anonymous(crate::Name),
}

impl DeclarationName {
    #[must_use]
    pub fn declared(&self) -> Option<&crate::TypeName> {
        match self {
            Self::Declared(qtn) => Some(qtn),
            Self::Anonymous(_) => None,
        }
    }

    #[must_use]
    pub fn item_name(&self) -> &crate::Name {
        match self {
            Self::Declared(qtn) => qtn.name(),
            Self::Anonymous(name) => name,
        }
    }

    #[must_use]
    pub fn display_name(&self) -> crate::Name {
        match self {
            Self::Declared(qtn) => qtn.display_name(),
            Self::Anonymous(name) => name.clone(),
        }
    }
}

impl std::fmt::Display for DeclarationName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Declared(qtn) => qtn.fmt(f),
            Self::Anonymous(name) => name.fmt(f),
        }
    }
}
