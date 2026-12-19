use baml_base::{AttributePosition, Name, SchemaAttributeArguments, SchemaAttributeSpec};
use baml_compiler_diagnostics::{diagnostic::DiagnosticId, runtime_type::SerializedKeyContainer};
use baml_compiler2_ast::{ast, parse_string_attr_value};
use rustc_hash::FxHashMap;
use text_size::TextRange;

use crate::{
    diagnostic::Hir2Diagnostic,
    item_tree::{ClassAttrs, ClassFieldAttrs, EnumAttrs, EnumVariantAttrs, SchemaAttrs},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AttributeValue {
    Flag,
    Text(String),
}

pub(crate) trait AttributeCarrier: Default {
    const POSITION: AttributePosition;

    fn record(&mut self, spec: &SchemaAttributeSpec, value: AttributeValue);
}

pub(crate) fn lower_attributes<C: AttributeCarrier>(
    raw: &[ast::RawAttribute],
    diagnostics: &mut Vec<Hir2Diagnostic>,
) -> C {
    let mut carrier = C::default();
    lower_into(raw, C::POSITION, diagnostics, &mut |spec, value| {
        carrier.record(spec, value);
    });
    carrier
}

pub(crate) fn reject_attributes(
    raw: &[ast::RawAttribute],
    position: AttributePosition,
    diagnostics: &mut Vec<Hir2Diagnostic>,
) {
    lower_into(raw, position, diagnostics, &mut |spec, _| {
        unreachable!(
            "the attribute table allows `{}` on {} but the position has no carrier",
            spec.name,
            position.describe()
        )
    });
}

fn lower_into(
    raw: &[ast::RawAttribute],
    position: AttributePosition,
    diagnostics: &mut Vec<Hir2Diagnostic>,
    record: &mut dyn FnMut(&SchemaAttributeSpec, AttributeValue),
) {
    let mut sites: Vec<(&'static str, Vec<TextRange>)> = Vec::new();
    for attr in raw {
        let Some(spec) = baml_base::schema_attribute_spec(attr.name.as_str()) else {
            diagnostics.push(Hir2Diagnostic::UnknownAttribute {
                attr_name: attr.name.clone(),
                position,
                span: attr.span,
            });
            continue;
        };
        if !spec.allows(position) {
            diagnostics.push(Hir2Diagnostic::AttributeNotAllowedHere {
                attr_name: attr.name.clone(),
                position,
                allowed: spec.positions,
                span: attr.span,
            });
            continue;
        }
        if !spec.repeatable {
            match sites.iter_mut().find(|(name, _)| *name == spec.name) {
                Some((_, spans)) => spans.push(attr.span),
                None => sites.push((spec.name, vec![attr.span])),
            }
        }
        if let Some(value) = parse_argument(spec, attr, position, diagnostics) {
            record(spec, value);
        }
    }
    for (attr_name, sites) in sites {
        if sites.len() >= 2 {
            diagnostics.push(Hir2Diagnostic::DuplicateAttribute {
                attr_name: attr_name.to_string(),
                sites,
            });
        }
    }
}

fn parse_argument(
    spec: &SchemaAttributeSpec,
    attr: &ast::RawAttribute,
    position: AttributePosition,
    diagnostics: &mut Vec<Hir2Diagnostic>,
) -> Option<AttributeValue> {
    let spelled = format!("{}{}", position.sigil(), spec.name);
    match spec.arguments {
        SchemaAttributeArguments::None => {
            if attr.args.is_empty() {
                return Some(AttributeValue::Flag);
            }
            diagnostics.push(Hir2Diagnostic::DiagnosticMessage {
                diagnostic_id: DiagnosticId::UnexpectedAttributeArg,
                message: format!("`{spelled}` does not take any arguments"),
                span: attr.span,
            });
            None
        }
        SchemaAttributeArguments::String { .. } => {
            let [arg] = attr.args.as_slice() else {
                diagnostics.push(Hir2Diagnostic::DiagnosticMessage {
                    diagnostic_id: DiagnosticId::InvalidAttributeArg,
                    message: format!("`{spelled}` expects exactly one string argument"),
                    span: attr.span,
                });
                return None;
            };
            match parse_string_attr_value(&arg.value) {
                Some(text) => Some(AttributeValue::Text(text)),
                None => {
                    diagnostics.push(Hir2Diagnostic::DiagnosticMessage {
                        diagnostic_id: DiagnosticId::InvalidAttributeArg,
                        message: format!(
                            "`{spelled}` argument must be a string literal, got `{}`",
                            arg.value
                        ),
                        span: arg.span,
                    });
                    None
                }
            }
        }
    }
}

fn record_schema(
    schema: &mut SchemaAttrs,
    spec: &SchemaAttributeSpec,
    value: AttributeValue,
) -> Option<AttributeValue> {
    match (spec.name, value) {
        ("description", AttributeValue::Text(text)) => {
            schema.description = Some(text);
            None
        }
        ("alias", AttributeValue::Text(text)) => {
            schema.alias = Some(text);
            None
        }
        (_, value) => Some(value),
    }
}

fn drift(spec: &SchemaAttributeSpec, position: AttributePosition) -> ! {
    unreachable!(
        "the attribute table allows `{}` on {} but its carrier has no field for it",
        spec.name,
        position.describe()
    )
}

impl AttributeCarrier for ClassFieldAttrs {
    const POSITION: AttributePosition = AttributePosition::ClassField;

    fn record(&mut self, spec: &SchemaAttributeSpec, value: AttributeValue) {
        let Some(value) = record_schema(&mut self.schema, spec, value) else {
            return;
        };
        match (spec.name, value) {
            ("skip", AttributeValue::Flag) => self.skip = true,
            ("stream.done", AttributeValue::Flag) => self.stream_done = true,
            ("stream.must_exist", AttributeValue::Flag) => self.must_exist = true,
            ("json.rename", AttributeValue::Text(key)) => self.json_rename = Some(key),
            ("json.flatten", AttributeValue::Flag) => self.json_flatten = true,
            ("json.fallback", AttributeValue::Flag) => self.json_fallback = true,
            ("trace.redact", AttributeValue::Flag) => self.redact = true,
            _ => drift(spec, Self::POSITION),
        }
    }
}

impl AttributeCarrier for EnumVariantAttrs {
    const POSITION: AttributePosition = AttributePosition::EnumVariant;

    fn record(&mut self, spec: &SchemaAttributeSpec, value: AttributeValue) {
        let Some(value) = record_schema(&mut self.schema, spec, value) else {
            return;
        };
        match (spec.name, value) {
            ("skip", AttributeValue::Flag) => self.skip = true,
            ("json.rename", AttributeValue::Text(key)) => self.json_rename = Some(key),
            _ => drift(spec, Self::POSITION),
        }
    }
}

impl AttributeCarrier for ClassAttrs {
    const POSITION: AttributePosition = AttributePosition::Class;

    fn record(&mut self, spec: &SchemaAttributeSpec, value: AttributeValue) {
        let Some(value) = record_schema(&mut self.schema, spec, value) else {
            return;
        };
        match (spec.name, value) {
            ("stream.done", AttributeValue::Flag) => self.stream_done = true,
            ("json.omit_nulls", AttributeValue::Flag) => self.json_omit_nulls = true,
            ("trace.redact", AttributeValue::Flag) => self.redact = true,
            _ => drift(spec, Self::POSITION),
        }
    }
}

impl AttributeCarrier for EnumAttrs {
    const POSITION: AttributePosition = AttributePosition::Enum;

    fn record(&mut self, spec: &SchemaAttributeSpec, value: AttributeValue) {
        if let Some(_unstored) = record_schema(&mut self.schema, spec, value) {
            drift(spec, Self::POSITION);
        }
    }
}

pub(crate) struct SerializedMember<'a> {
    pub(crate) name: &'a Name,
    pub(crate) name_span: TextRange,
    pub(crate) alias: Option<&'a str>,
    pub(crate) skip: bool,
    pub(crate) json_rename: Option<&'a str>,
    pub(crate) has_json_key: bool,
}

pub(crate) fn check_member_keys(
    members: &[SerializedMember<'_>],
    container: SerializedKeyContainer,
    diagnostics: &mut Vec<Hir2Diagnostic>,
) {
    let schema = members
        .iter()
        .map(|m| (m.name, m.name_span, m.alias, m.skip));
    check_serialized_keys(schema, container, diagnostics);
    if members.iter().any(|m| m.json_rename.is_some()) {
        for aliased in [false, true] {
            let json = members.iter().filter(|m| m.has_json_key).map(|m| {
                let key = m.json_rename.or(m.alias.filter(|_| aliased));
                (m.name, m.name_span, key, aliased && m.skip)
            });
            check_serialized_keys(json, container, diagnostics);
        }
    }
}

fn check_serialized_keys<'a>(
    members: impl Iterator<Item = (&'a Name, TextRange, Option<&'a str>, bool)>,
    container: SerializedKeyContainer,
    diagnostics: &mut Vec<Hir2Diagnostic>,
) {
    let mut buckets: FxHashMap<String, Vec<(Name, TextRange)>> = FxHashMap::default();
    for (name, name_span, alias, skip) in members {
        if skip {
            continue;
        }
        let key = alias.map_or_else(|| name.as_str().to_string(), str::to_string);
        buckets
            .entry(key)
            .or_default()
            .push((name.clone(), name_span));
    }

    for (key, members) in buckets {
        let distinct = members.iter().any(|(name, _)| name != &members[0].0);
        if members.len() >= 2 && distinct {
            let sites = members.into_iter().map(|(_, span)| span).collect();
            diagnostics.push(Hir2Diagnostic::DuplicateFieldAlias {
                key,
                sites,
                container,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value_for(spec: &SchemaAttributeSpec) -> AttributeValue {
        match spec.arguments {
            SchemaAttributeArguments::None => AttributeValue::Flag,
            SchemaAttributeArguments::String { .. } => AttributeValue::Text("x".to_string()),
        }
    }

    fn exercise<C: AttributeCarrier>() {
        let mut carrier = C::default();
        for spec in baml_base::schema_attribute_specs_at(C::POSITION) {
            carrier.record(spec, value_for(spec));
        }
    }

    #[test]
    fn every_carrier_stores_what_the_table_allows() {
        exercise::<ClassFieldAttrs>();
        exercise::<EnumVariantAttrs>();
        exercise::<ClassAttrs>();
        exercise::<EnumAttrs>();
    }

    #[test]
    fn carrier_less_positions_admit_nothing() {
        for position in [
            AttributePosition::InterfaceField,
            AttributePosition::Interface,
            AttributePosition::Function,
        ] {
            assert!(
                baml_base::schema_attribute_specs_at(position)
                    .next()
                    .is_none(),
                "{position:?} admits an attribute but has no carrier"
            );
        }
    }
}
