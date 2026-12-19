use indexmap::IndexMap;

use crate::{HeapPtr, RealizedTy};

#[derive(Clone, Debug)]
pub struct InterfaceWitness {
    pub interface_ptr: HeapPtr,
    pub interface_ty: RealizedTy,
    pub field_links: IndexMap<baml_type::Name, baml_type::Name>,
}
