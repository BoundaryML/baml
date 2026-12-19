use borsh::{BorshDeserialize, BorshSerialize};
use indexmap::IndexMap;

use crate::{HeapPtr, ObjectIndex};

#[derive(Debug, Clone, BorshSerialize, BorshDeserialize)]
pub struct InterfaceDef {
    pub path: super::LocalName,
    pub structural_default: Option<StructuralDefault>,

    pub type_tag: baml_type::typetag::TypeTag,
    pub args: Vec<(baml_type::Name, Vec<crate::RuntimeInterface>)>,
    pub requires: Vec<crate::RuntimeInterface>,

    pub assoc: Vec<(baml_type::Name, crate::RuntimeInterface)>,
    pub fields: Vec<InterfaceFieldDef>,
    pub methods: Vec<InterfaceMethodDef>,
    pub in_class_only: bool,

    #[borsh(skip)]
    pub owner: HeapPtr,
}

impl InterfaceDef {
    #[must_use]
    pub fn name(&self) -> crate::DeclarationName {
        super::declaration_name((!self.owner.is_null()).then_some(self.owner), &self.path)
    }
}

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct StructuralDefault {
    pub kind: baml_type::StructuralInterface,
    pub methods: Vec<(baml_type::Name, ObjectIndex)>,
    #[borsh(skip)]
    pub method_ptrs: Vec<(baml_type::Name, HeapPtr)>,
}

impl StructuralDefault {
    #[must_use]
    pub fn method_ptr(&self, method: &str) -> Option<HeapPtr> {
        self.method_ptrs
            .iter()
            .find_map(|(name, ptr)| (name.as_str() == method).then_some(*ptr))
    }
}

#[derive(Debug, Clone, BorshSerialize, BorshDeserialize)]
pub struct InterfaceFieldDef {
    pub name: baml_type::Name,
    pub ty: crate::RuntimeTy,
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, BorshSerialize, BorshDeserialize)]
pub struct InterfaceMethodDef {
    pub name: baml_type::Name,
    pub args: Vec<crate::RuntimeTy>,
    pub kwargs: Vec<(baml_type::Name, crate::RuntimeTy)>,
    pub returns: crate::RuntimeTy,
    pub errors: crate::RuntimeTy,
    pub default: Option<ObjectIndex>,
    #[borsh(skip)]
    pub default_fn: HeapPtr,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct InterfaceBound {
    pub interface: crate::TypeHead,
    pub args: Vec<crate::TyTemplate>,
    pub assoc: Vec<(baml_type::Name, crate::TyTemplate)>,
}

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct MethodImpl {
    pub fqn: HeapPtr,
    pub frame: Vec<crate::TyTemplate>,
}

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct RuntimeImplRule {
    pub interface_head: HeapPtr,
    pub for_ty_pattern: crate::TyTemplate,
    pub generic_param_bounds: Vec<Vec<InterfaceBound>>,
    pub interface_args: Vec<crate::TyTemplate>,
    pub interface_assoc: Vec<(baml_type::Name, crate::TyTemplate)>,
    pub methods: IndexMap<baml_type::Name, MethodImpl>,
    pub field_links: Box<[u32]>,
}
