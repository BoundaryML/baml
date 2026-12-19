use baml_base::AttributePosition;

use super::{completions::Completions, context::ItemContainer};

const TOP_LEVEL: &[(&str, &str)] = &[
    ("class", "class ${1:Name} {\n\t$0\n}"),
    ("enum", "enum ${1:Name} {\n\t$0\n}"),
    ("interface", "interface ${1:Name} {\n\t$0\n}"),
    ("function", "function ${1:name}($2) -> $3 {\n\t$0\n}"),
    (
        "implement",
        "implement ${1:Interface} for ${2:Type} {\n\t$0\n}",
    ),
    ("type", "type ${1:Name} = $0"),
    ("const", "const ${1:name} = $0;"),
    ("generator", "generator ${1:name} {\n\t$0\n}"),
    ("test", "test \"${1:name}\" {\n\t$0\n}"),
    ("testset", "testset \"${1:name}\" {\n\t$0\n}"),
];

const CLASS_BODY: &[(&str, &str)] = &[
    ("function", "function ${1:name}(${2:self}) -> $3 {\n\t$0\n}"),
    ("implements", "implements ${1:Interface} {\n\t$0\n}"),
];

const INTERFACE_BODY: &[(&str, &str)] = &[
    (
        "function",
        "function ${1:name}(${2:self}) -> $3 throws ${4:never}",
    ),
    ("type", "type ${1:Name}"),
];

const IMPL_BODY: &[(&str, &str)] = &[
    ("function", "function ${1:name}(${2:self}) -> $3 {\n\t$0\n}"),
    ("type", "type ${1:Name} = $0"),
];

pub(crate) fn complete_items(container: ItemContainer, out: &mut Completions<'_>) {
    let declarations = match container {
        ItemContainer::TopLevel => TOP_LEVEL,
        ItemContainer::Class => CLASS_BODY,
        ItemContainer::Interface => INTERFACE_BODY,
        ItemContainer::Impl => IMPL_BODY,
    };
    for (keyword, snippet) in declarations {
        out.add_declaration(keyword, snippet);
    }
}

pub(crate) fn complete_attributes(position: AttributePosition, out: &mut Completions<'_>) {
    for spec in baml_base::schema_attribute_specs_at(position) {
        out.add_attribute(spec.name);
    }
}
