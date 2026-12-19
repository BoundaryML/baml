pub mod builder;
mod classes;
mod common;
mod enums;
mod functions;
mod interfaces;
mod lets;
mod source_map;
mod type_aliases;

use std::ops::Index;

use baml_compiler2_ast as ast;
pub use classes::*;
pub use common::*;
pub use enums::*;
pub use functions::*;
pub use interfaces::*;
pub use lets::*;
use rustc_hash::FxHashMap;
pub use source_map::*;
pub use type_aliases::*;

use crate::ids::{
    ClassMarker, EnumMarker, FunctionMarker, ImplMarker, InterfaceMarker, LetMarker, LocalItemId,
    TypeAliasMarker,
};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ItemTree {
    pub functions: FxHashMap<LocalItemId<FunctionMarker>, Function>,
    pub classes: FxHashMap<LocalItemId<ClassMarker>, Class>,
    pub enums: FxHashMap<LocalItemId<EnumMarker>, Enum>,
    pub interfaces: FxHashMap<LocalItemId<InterfaceMarker>, Interface>,
    pub type_aliases: FxHashMap<LocalItemId<TypeAliasMarker>, TypeAlias>,
    pub lets: FxHashMap<LocalItemId<LetMarker>, Let>,

    pub impls: FxHashMap<LocalItemId<ImplMarker>, ImplBlock>,
    pub impl_order: Vec<LocalItemId<ImplMarker>>,

    pub method_to_iface_target: FxHashMap<LocalItemId<FunctionMarker>, ast::TypeExpr>,
    pub method_to_iface_associated_type_bindings:
        FxHashMap<LocalItemId<FunctionMarker>, Vec<ast::AssociatedTypeBindingDef>>,

    pub method_owners: FxHashMap<LocalItemId<FunctionMarker>, MethodOwner>,
}

impl ItemTree {
    pub fn enclosing_type_generic_params(
        &self,
        method: LocalItemId<FunctionMarker>,
    ) -> &[GenericParam] {
        match self.method_owners.get(&method) {
            Some(MethodOwner::Class(id)) => &self[*id].generic_params,
            Some(MethodOwner::Interface(id)) => &self[*id].generic_params,
            Some(MethodOwner::Impl(_)) | None => &[],
        }
    }
}

impl Index<LocalItemId<FunctionMarker>> for ItemTree {
    type Output = Function;
    fn index(&self, id: LocalItemId<FunctionMarker>) -> &Function {
        &self.functions[&id]
    }
}

impl Index<LocalItemId<ClassMarker>> for ItemTree {
    type Output = Class;
    fn index(&self, id: LocalItemId<ClassMarker>) -> &Class {
        &self.classes[&id]
    }
}

impl Index<LocalItemId<EnumMarker>> for ItemTree {
    type Output = Enum;
    fn index(&self, id: LocalItemId<EnumMarker>) -> &Enum {
        &self.enums[&id]
    }
}

impl Index<LocalItemId<InterfaceMarker>> for ItemTree {
    type Output = Interface;
    fn index(&self, id: LocalItemId<InterfaceMarker>) -> &Interface {
        &self.interfaces[&id]
    }
}

impl Index<LocalItemId<TypeAliasMarker>> for ItemTree {
    type Output = TypeAlias;
    fn index(&self, id: LocalItemId<TypeAliasMarker>) -> &TypeAlias {
        &self.type_aliases[&id]
    }
}

impl Index<LocalItemId<LetMarker>> for ItemTree {
    type Output = Let;
    fn index(&self, id: LocalItemId<LetMarker>) -> &Let {
        &self.lets[&id]
    }
}
