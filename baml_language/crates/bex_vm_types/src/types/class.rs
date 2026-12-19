use borsh::{BorshDeserialize, BorshSerialize};
use indexmap::IndexMap;

use crate::{HeapPtr, ObjectIndex, RuntimeTy, types::TypeValue};

#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "one independent flag per attribute the source can write; no combination is invalid"
)]
pub struct ClassField {
    pub name: String,
    pub field_type: RuntimeTy,
    pub field_template: crate::TyTemplate,
    pub description: Option<String>,
    pub alias: Option<String>,
    pub docstring: Option<String>,
    pub other: IndexMap<String, String>,
    pub skip: bool,
    pub stream_done: bool,
    pub must_exist: bool,
    pub json_rename: Option<String>,
    pub json_flatten: bool,
    pub json_fallback: bool,
    pub json_omit_null: bool,
    pub redact: bool,

    #[borsh(skip)]
    pub runtime_type: Option<TypeValue>,
}

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub enum ClassBody {
    Fields(Vec<ClassField>),
    RustType(baml_base::RustPayloadKind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unbuildable {
    RustType(baml_base::RustPayloadKind),
    RuntimeOwned(baml_type::ClassCrossing),
}

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct Class {
    pub path: super::LocalName,

    pub body: ClassBody,

    pub description: Option<String>,

    pub alias: Option<String>,

    pub docstring: Option<String>,
    pub other: IndexMap<String, String>,

    pub stream_done: bool,

    pub redact: bool,

    pub is_panic: bool,

    pub declared_crossing: baml_type::ClassCrossing,

    pub media: Option<baml_type::MediaKind>,

    pub type_tag: baml_type::typetag::TypeTag,

    pub cleanup: Option<ClassMethodDef>,

    pub generic_param_count: usize,

    #[borsh(skip)]
    pub owner: super::Owner,

    pub methods: IndexMap<baml_type::Name, ClassMethodDef>,

    #[borsh(skip)]
    pub telemetry_definition: btel_types::DefinitionCell,
}

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct ClassMethodDef {
    pub function: ObjectIndex,
    #[borsh(skip)]
    pub function_ptr: HeapPtr,
}

impl Class {
    #[must_use]
    pub fn crossing(&self) -> baml_type::ClassCrossing {
        if self.type_tag.is_dynamic() {
            baml_type::ClassCrossing::Opaque
        } else {
            self.declared_crossing
        }
    }

    pub fn buildable_fields(&self) -> Result<&[ClassField], Unbuildable> {
        match &self.body {
            ClassBody::RustType(kind) => Err(Unbuildable::RustType(*kind)),
            ClassBody::Fields(_) if self.declared_crossing.runtime_owned() => {
                Err(Unbuildable::RuntimeOwned(self.declared_crossing))
            }
            ClassBody::Fields(fields) => Ok(fields),
        }
    }

    pub fn declared_fields(&self) -> &[ClassField] {
        match &self.body {
            ClassBody::Fields(fields) => fields,
            ClassBody::RustType(_) => &[],
        }
    }

    #[track_caller]
    pub fn instance_fields(&self) -> &[ClassField] {
        match &self.body {
            ClassBody::Fields(fields) => fields,
            ClassBody::RustType(kind) => panic!(
                "`{}` is a `rust class` of kind `{}`, which has no `Instance`s",
                self.path,
                kind.spelling().unwrap_or("Foreign"),
            ),
        }
    }

    #[must_use]
    pub fn name(&self) -> crate::DeclarationName {
        self.owner.name_of(&self.path)
    }

    #[must_use]
    pub fn cleanup(&self) -> Option<HeapPtr> {
        self.cleanup.as_ref().map(|method| method.function_ptr)
    }
}

impl std::fmt::Display for Class {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<class {}>", self.name())
    }
}
