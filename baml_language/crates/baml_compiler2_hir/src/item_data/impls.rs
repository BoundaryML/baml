use text_size::TextRange;

use crate::{
    item_data::common::{
        AssociatedTypeBindingData, AssociatedTypeBindingSourceMap, GenericParamData,
        InterfaceFieldLinkData, InterfaceFieldLinkSourceMap, lower_generic_params,
    },
    loc::{FunctionLoc, ImplLoc},
    type_ref::{TypeRefBuilder, TypeRefId, TypeRefSourceMap, TypeRefStore},
};

#[derive(Debug, Clone, PartialEq, Eq, salsa::SalsaValue)]
pub struct ImplBlockData<'db> {
    pub for_target: TypeRefId,
    pub generics: Vec<GenericParamData>,
    pub origin: baml_compiler2_ast::ImplOrigin,
    pub type_refs: TypeRefStore,
    pub interface_target: TypeRefId,
    pub field_links: Vec<InterfaceFieldLinkData>,
    pub associated_type_bindings: Vec<AssociatedTypeBindingData>,
    pub methods: Vec<FunctionLoc<'db>>,
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImplBlockSourceMap {
    pub span: TextRange,
    pub type_refs: TypeRefSourceMap,
    pub field_links: Vec<InterfaceFieldLinkSourceMap>,
    pub associated_type_bindings: Vec<AssociatedTypeBindingSourceMap>,
}

pub fn impl_enclosing_class<'db>(
    db: &'db dyn crate::Db,
    block: ImplLoc<'db>,
) -> Option<crate::loc::ClassLoc<'db>> {
    super::enumeration::impl_class(db, block)
}

pub fn impl_declared_generics<'db>(
    db: &'db dyn crate::Db,
    block: ImplLoc<'db>,
) -> (&'db [GenericParamData], &'db crate::type_ref::TypeRefStore) {
    let data = impl_block_data(db, block);
    (&data.generics, &data.type_refs)
}

firewall_queries!("one `implements` block": ImplLoc => impl_block_data -> ImplBlockData<'db>, impl_block_source_map -> ImplBlockSourceMap);

fn lower<'db>(
    db: &'db dyn crate::Db,
    block: ImplLoc<'db>,
) -> (ImplBlockData<'db>, ImplBlockSourceMap) {
    let file = block.file(db);
    let item_tree = crate::file_item_tree(db, file);
    let data = &item_tree.impls[&block.id(db)];
    let mut type_refs = TypeRefBuilder::new();
    let for_target = type_refs.lower(&data.for_target);
    let generics = lower_generic_params(&data.generics, &mut type_refs);
    let interface_target = type_refs.lower(&data.interface_target);

    let associated_type_bindings = data
        .associated_type_bindings
        .iter()
        .map(|binding| AssociatedTypeBindingData {
            name: binding.name.clone(),
            type_ref: binding.type_expr.as_ref().map(|te| type_refs.lower(te)),
        })
        .collect();

    let (store, spans) = type_refs.finish();

    (
        ImplBlockData {
            for_target,
            generics,
            origin: data.origin,
            type_refs: store,
            interface_target,
            field_links: data
                .field_links
                .iter()
                .map(|link| InterfaceFieldLinkData {
                    interface_field: link.interface_field.clone(),
                    class_field: link.class_field.clone(),
                })
                .collect(),
            associated_type_bindings,
            methods: data
                .methods
                .iter()
                .map(|method| FunctionLoc::new(db, file, *method))
                .collect(),
            docstring: data.docstring.clone(),
        },
        ImplBlockSourceMap {
            span: data.span,
            type_refs: spans,
            field_links: data
                .field_links
                .iter()
                .map(|link| InterfaceFieldLinkSourceMap {
                    span: link.span,
                    interface_field_span: link.interface_field_span,
                    class_field_span: link.class_field_span,
                })
                .collect(),
            associated_type_bindings: data
                .associated_type_bindings
                .iter()
                .map(|binding| AssociatedTypeBindingSourceMap {
                    span: binding.span,
                    name_span: binding.name_span,
                })
                .collect(),
        },
    )
}
