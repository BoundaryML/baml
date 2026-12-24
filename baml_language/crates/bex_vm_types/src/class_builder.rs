//! A `reflect.class.Builder`'s state: the class it is defining, field by
//! field, until `build` freezes it.

use indexmap::IndexMap;

use crate::RetainedFootprint;

/// A runtime class being defined. Plain data: a field's type is a root the
/// builder's own `_roots` holds, named here by its index.
pub struct BuilderState {
    /// The builder's identity within its recursive group.
    pub id: u64,
    /// The name the class will have.
    pub name: String,
    /// The fields so far, in order.
    pub fields: Vec<BuilderField>,
    /// Whether `build` has frozen the builder.
    pub frozen: bool,
}

/// A field of a class being defined.
#[derive(Clone)]
pub struct BuilderField {
    pub name: String,
    /// The position of the field's type in the builder's `_roots`.
    pub root_index: usize,
    /// Optional metadata copied from another class via `fields_from`.
    pub alias: Option<String>,
    pub description: Option<String>,
    pub docstring: Option<String>,
    pub other: IndexMap<String, String>,
    /// `@sap.Skip`, set only when `fields_from` copies another class's fields.
    pub skip: bool,
    /// The `@baml.json.*` attributes, set only when `fields_from` copies another class's fields.
    pub json: JsonAttrs,
    /// `@trace.Redact`, set the same way: a copied field stays redacted.
    pub redact: bool,
    /// `(class_root_idx, builder_root_idx)` pairs into the builder's GC-traced
    /// `_roots` array for tags copied from another class via `fields_from`.
    pub tag_root_pairs: Vec<(usize, usize)>,
}

/// A field's `@json` attributes, as a class declares them.
#[derive(Clone, Default)]
pub struct JsonAttrs {
    pub rename: Option<String>,
    pub flatten: bool,
    pub fallback: bool,
    pub omit_null: bool,
}

impl RetainedFootprint for BuilderState {
    fn retained_bytes(&self) -> usize {
        self.name.capacity()
            + self.fields.capacity() * size_of::<BuilderField>()
            + self
                .fields
                .iter()
                .map(|field| {
                    field.name.capacity()
                        + field.alias.as_ref().map_or(0, String::capacity)
                        + field.description.as_ref().map_or(0, String::capacity)
                        + field.docstring.as_ref().map_or(0, String::capacity)
                        + field
                            .other
                            .iter()
                            .map(|(k, v)| k.capacity() + v.capacity())
                            .sum::<usize>()
                        + field.tag_root_pairs.capacity() * size_of::<(usize, usize)>()
                })
                .sum::<usize>()
    }
}
