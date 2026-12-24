//! Class and enum definitions ([`sys_types::ClassDefinition`],
//! [`sys_types::EnumDefinition`]) and class parse schemas ([`ParseClass`])
//! read out of heap declarations.
//!
//! The one reader behind every definition table: the engine's program-wide
//! tables, its per-call runtime-type and runtime-package overlays, and
//! schema-aligned parsing. A class definition keeps every field with its
//! `skip` flag, and each consumer (output-format rendering, the JSON schema)
//! leaves skipped fields out itself; a parse schema holds only the fields the
//! parser reads, typed at one instantiation. An enum leaves out skipped
//! variants, which no consumer reads.

use bex_sap::sap_model::{ParseClass, ParseClassFields, ParseField, ParseTy};
use bex_vm_types::{Class, Enum, RealizedTy, RuntimeTy, TyTemplate, TypeHead};
use sys_types::{
    ClassDefinition, ClassDefinitionBody, ClassFieldDefinition, EnumDefinition,
    EnumVariantDefinition, SapTy, SapTyTemplate,
};

/// The definition of `class`, every field included.
#[must_use]
pub fn class_definition(class: &Class) -> ClassDefinition {
    ClassDefinition {
        name: class.name().display_name().to_string(),
        description: class.description.clone(),
        docstring: class.docstring.clone(),
        alias: class.alias.clone(),
        stream_done: class.stream_done,
        media: class.media,
        body: match class.buildable_fields() {
            Err(_) => ClassDefinitionBody::RuntimeOwned,
            Ok(fields) => ClassDefinitionBody::Fields(
                fields
                    .iter()
                    .map(|field| ClassFieldDefinition {
                        name: field.name.clone(),
                        field_type: lane_ty(&field.field_type),
                        field_template: Some(lane_template(&field.field_template)),
                        description: field.description.clone(),
                        docstring: field.docstring.clone(),
                        alias: field.alias.clone(),
                        skip: field.skip,
                        json_rename: field.json_rename.clone(),
                        json_flatten: field.json_flatten,
                        json_fallback: field.json_fallback,
                        stream_done: field.stream_done,
                        must_exist: field.must_exist,
                    })
                    .collect(),
            ),
        },
    }
}

/// The parse schema of one instantiation of `class`: the fields the parser
/// reads (not `@skip` ones), typed by `field_types`, which holds every field's
/// type realized at the instantiation's type arguments, in declaration order.
/// `unfillable` names the first `@skip` field whose type has no empty value.
#[must_use]
pub fn parse_class(
    class: &Class,
    field_types: &[RealizedTy],
    unfillable: Option<String>,
) -> ParseClass {
    debug_assert_eq!(
        class.instance_fields().len(),
        field_types.len(),
        "an instantiation of `{}` realizes every field",
        class.name().display_name()
    );
    ParseClass::Fields(ParseClassFields {
        fields: class
            .instance_fields()
            .iter()
            .zip(field_types)
            .filter(|(field, _)| !field.skip)
            .map(|(field, ty)| ParseField {
                name: field.name.clone(),
                ty: lane_realized_ty(ty),
                alias: field.alias.clone(),
                json_rename: field.json_rename.clone(),
                stream_done: field.stream_done,
                must_exist: field.must_exist,
            })
            .collect(),
        stream_done: class.stream_done,
        unfillable,
        media: class.media,
    })
}

/// The definition of `enm`, its skipped variants included and marked.
#[must_use]
pub fn enum_definition(enm: &Enum) -> EnumDefinition {
    EnumDefinition {
        name: enm.name().display_name().to_string(),
        description: enm.description.clone(),
        docstring: enm.docstring.clone(),
        alias: enm.alias.clone(),
        declared_variants: enm
            .variants
            .iter()
            .map(|variant| EnumVariantDefinition {
                name: variant.name.clone(),
                description: variant.description.clone(),
                docstring: variant.docstring.clone(),
                alias: variant.alias.clone(),
                skip: variant.skip,
                json_rename: variant.json_rename.clone(),
            })
            .collect(),
    }
}

/// A declaration's type with each head as the tagged name it identifies.
///
/// Total by invariant: a live declaration's heads are resolved pointers to
/// declarations, so each yields its identity and its own name.
#[must_use]
pub fn lane_ty(ty: &RuntimeTy) -> SapTy {
    ty.try_map_heads(&mut TypeHead::to_tagged_name)
        .unwrap_or_else(|head| {
            unreachable!("a live declaration's field names a declaration: {head}")
        })
}

/// [`lane_ty`] for a realized type, by the same invariant: schema-aligned
/// parsing's lane, whose types are realized at a parse target's arguments.
#[must_use]
pub fn lane_realized_ty(ty: &RealizedTy) -> ParseTy {
    ty.try_map_heads(&mut TypeHead::to_tagged_name)
        .unwrap_or_else(|head| unreachable!("a live type names a declaration: {head}"))
}

/// [`lane_ty`] for a field's symbolic template, by the same invariant.
#[must_use]
pub fn lane_template(template: &TyTemplate) -> SapTyTemplate {
    template
        .try_map_heads(&mut TypeHead::to_tagged_name)
        .unwrap_or_else(|head| {
            unreachable!("a live declaration's field template names a declaration: {head}")
        })
}

#[cfg(test)]
mod tests {
    use baml_type::{Name, typetag::TypeTag};
    use bex_vm_types::{
        ClassField, EnumVariant,
        types::{LocalName, Owner},
    };
    use indexmap::IndexMap;

    use super::*;

    fn field(
        name: &str,
        field_type: RuntimeTy,
        field_template: TyTemplate,
        skip: bool,
    ) -> ClassField {
        ClassField {
            name: name.to_string(),
            field_type,
            field_template,
            description: None,
            alias: None,
            docstring: None,
            other: IndexMap::new(),
            skip,
            stream_done: false,
            must_exist: false,
            runtime_type: None,
            tags: Vec::new(),
            json_fallback: false,
            json_flatten: false,
            json_rename: None,
            json_omit_null: false,
            redact: false,
        }
    }

    fn variant(name: &str, skip: bool) -> EnumVariant {
        EnumVariant {
            name: name.to_string(),
            description: None,
            alias: None,
            docstring: None,
            other: IndexMap::new(),
            skip,
            json_rename: None,
            tags: Vec::new(),
        }
    }

    #[test]
    fn class_definition_keeps_skipped_fields_flagged() {
        let class = Class {
            is_panic: false,
            declared_crossing: baml_type::ClassCrossing::Fields,
            media: None,
            path: LocalName::new(Vec::new(), Name::new("Person")),
            body: bex_vm_types::ClassBody::Fields(vec![
                field("name", RuntimeTy::String, TyTemplate::String, false),
                field("age", RuntimeTy::Int, TyTemplate::Int, true),
            ]),
            description: None,
            alias: None,
            docstring: None,
            other: IndexMap::new(),
            stream_done: false,
            type_tag: TypeTag::fresh_dynamic(),
            cleanup: None,
            generic_param_count: 0,
            owner: Owner::anonymous(),
            methods: IndexMap::new(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            tags: Vec::new(),
            redact: false,
        };

        let definition = class_definition(&class);
        let ClassDefinitionBody::Fields(definition_fields) = &definition.body else {
            panic!("a class with fields describes its fields");
        };

        let fields: Vec<(&str, bool)> = definition_fields
            .iter()
            .map(|field| (field.name.as_str(), field.skip))
            .collect();
        assert_eq!(fields, [("name", false), ("age", true)]);
        assert_eq!(definition_fields[1].field_type, SapTy::Int);
    }

    #[test]
    fn enum_definition_marks_skipped_variants() {
        let enm = Enum {
            path: LocalName::new(Vec::new(), Name::new("Color")),
            type_tag: TypeTag::fresh_dynamic(),
            variants: vec![variant("Red", false), variant("Hidden", true)],
            description: None,
            alias: None,
            docstring: None,
            other: IndexMap::new(),
            owner: Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            tags: Vec::new(),
            shared_variants: Box::default(),
        };

        let definition = enum_definition(&enm);

        let names: Vec<&str> = definition
            .variants()
            .map(|variant| variant.name.as_str())
            .collect();
        assert_eq!(names, ["Red"]);
        let declared: Vec<&str> = definition
            .declared_variants
            .iter()
            .map(|variant| variant.name.as_str())
            .collect();
        assert_eq!(declared, ["Red", "Hidden"]);
    }
}
