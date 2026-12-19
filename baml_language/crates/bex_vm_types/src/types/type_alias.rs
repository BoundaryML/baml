use borsh::{BorshDeserialize, BorshSerialize};

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct TypeAliasDef {
    pub path: super::LocalName,

    pub type_tag: baml_type::typetag::TypeTag,

    pub definition: crate::RealizedTy,

    #[borsh(skip)]
    pub owner: crate::HeapPtr,
}

impl TypeAliasDef {
    #[must_use]
    pub fn name(&self) -> crate::DeclarationName {
        super::declaration_name((!self.owner.is_null()).then_some(self.owner), &self.path)
    }
}

impl std::fmt::Display for TypeAliasDef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<type {}>", self.name())
    }
}
