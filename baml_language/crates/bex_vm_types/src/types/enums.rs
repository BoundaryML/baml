use borsh::{BorshDeserialize, BorshSerialize};
use indexmap::IndexMap;

use crate::HeapPtr;

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct EnumVariant {
    pub name: String,
    pub description: Option<String>,
    pub alias: Option<String>,
    pub docstring: Option<String>,
    pub other: IndexMap<String, String>,
    pub skip: bool,
    pub json_rename: Option<String>,
}

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct Enum {
    pub path: super::LocalName,

    pub type_tag: baml_type::typetag::TypeTag,

    pub variants: Vec<EnumVariant>,

    pub description: Option<String>,

    pub alias: Option<String>,

    pub docstring: Option<String>,
    pub other: IndexMap<String, String>,

    #[borsh(skip)]
    pub owner: super::Owner,

    #[borsh(skip)]
    pub telemetry_definition: btel_types::DefinitionCell,

    #[borsh(skip)]
    pub shared_variants: Box<[HeapPtr]>,
}

impl Enum {
    #[must_use]
    pub fn name(&self) -> crate::DeclarationName {
        self.owner.name_of(&self.path)
    }
}

impl std::fmt::Display for Enum {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<enum {}>", self.name())
    }
}

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct Variant {
    pub enm: HeapPtr,

    pub index: usize,
}

impl std::fmt::Display for Variant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<variant of {:p}>", self.enm.as_ptr())
    }
}
