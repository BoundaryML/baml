use rustc_hash::FxHashMap;
use text_size::TextRange;

use crate::ids::{
    ClassMarker, EnumMarker, FunctionMarker, InterfaceMarker, LocalItemId, TypeAliasMarker,
};

#[derive(Debug, Clone, Default)]
pub struct ItemTreeSourceMap {
    pub class_name_spans: FxHashMap<LocalItemId<ClassMarker>, TextRange>,
    pub class_field_spans: FxHashMap<LocalItemId<ClassMarker>, Vec<TextRange>>,
    pub enum_name_spans: FxHashMap<LocalItemId<EnumMarker>, TextRange>,
    pub enum_variant_spans: FxHashMap<LocalItemId<EnumMarker>, Vec<TextRange>>,
    pub function_name_spans: FxHashMap<LocalItemId<FunctionMarker>, TextRange>,
    pub interface_name_spans: FxHashMap<LocalItemId<InterfaceMarker>, TextRange>,
    pub interface_field_spans: FxHashMap<LocalItemId<InterfaceMarker>, Vec<TextRange>>,
    pub interface_method_spans: FxHashMap<LocalItemId<InterfaceMarker>, Vec<TextRange>>,
    pub type_alias_name_spans: FxHashMap<LocalItemId<TypeAliasMarker>, TextRange>,
}
