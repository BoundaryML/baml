use baml_type::RealizedTy;

use crate::{ObjectHeader, ObjectLayout, PackageObject, SharedStr, ThinPtr, TypeHead, TypeTag};

/// Static recursive type alias declaration living inside a [`PackageArena`](crate::PackageArena).
///
/// Only recursive aliases survive MIR lowering as `Ty::TypeAlias`; non-recursive
/// aliases are expanded inline. Storing the declaration in the package arena lets
/// `RealizedTy::TypeAlias(TypeHead)` dereference its definition directly without
/// any side-table lookup.
#[derive(crate::Bake)]
#[bake(object_layout = TypeAlias)]
#[repr(C, align(16))]
pub struct TypeAliasObject {
    pub(crate) header: ObjectHeader,
    pub type_tag: TypeTag,
    pub name: SharedStr,
    /// The owning package, or `None` if anonymous.
    pub package: Option<ThinPtr<PackageObject>>,
    /// `None` if empty (root namespace).
    pub namespace_path: Option<SharedStr>,
    pub definition: RealizedTy<TypeHead>,
}

impl TypeAliasObject {
    pub const fn new(
        type_tag: TypeTag,
        name: SharedStr,
        package: Option<ThinPtr<PackageObject>>,
        namespace_path: Option<SharedStr>,
        definition: RealizedTy<TypeHead>,
    ) -> Self {
        Self {
            header: ObjectHeader::new(ObjectLayout::TypeAlias),
            type_tag,
            name,
            package,
            namespace_path,
            definition,
        }
    }
}
