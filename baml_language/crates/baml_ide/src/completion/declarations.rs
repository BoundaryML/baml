use std::collections::HashSet;

use baml_base::{AttributePosition, Name, SourceFile};
use baml_compiler2_hir::{
    contributions::Definition, file_package::file_package, package::package_items,
};
use baml_compiler2_hir_ty::tags::{TagPosition, class_implements_tag, mounted_tag_classes};
use baml_type::DeclName;
use baml_words::GLOBAL;

use super::{completions::Completions, context::ItemContainer};
use crate::symbols;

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
    ("test", "test \"${1:name}\" {\n\t$0\n}"),
    ("testset", "testset \"${1:name}\" {\n\t$0\n}"),
];

const CLASS_BODY: &[(&str, &str)] = &[
    ("function", "function ${1:name}(${2:self}) -> $3 {\n\t$0\n}"),
    ("implements", "implements ${1:Interface} {\n\t$0\n}"),
];

/// Declarations the grammar accepts inside an `interface` body. The method
/// skeleton is the REQUIRED (bodyless) form, and it spells the `throws`
/// clause because interface signatures must declare one (E0170) — the
/// snippet teaches the rule instead of leaving the reader to hit it.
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
    if let ItemContainer::TopLevel = container {
        out.add_declaration(GLOBAL, &format!("{GLOBAL} ${{1:name}} = $0;"));
    }
}

fn tag_position_for(position: AttributePosition) -> Option<TagPosition> {
    match position {
        AttributePosition::Class => Some(TagPosition::Class),
        AttributePosition::ClassField => Some(TagPosition::Field),
        AttributePosition::Enum => Some(TagPosition::Enum),
        AttributePosition::EnumVariant => Some(TagPosition::Variant),
        AttributePosition::Function => Some(TagPosition::Function),
        AttributePosition::Interface | AttributePosition::InterfaceField => None,
    }
}

fn is_hidden_namespace(ns: &[Name]) -> bool {
    ns.iter()
        .any(|seg| seg.as_str() == "internal" || seg.as_str().starts_with('_'))
}

fn format_qualified(prefix: &str, ns: &[Name], name: &Name) -> String {
    let mut parts = Vec::with_capacity(ns.len() + 2);
    parts.push(prefix);
    for seg in ns {
        parts.push(seg.as_str());
    }
    parts.push(name.as_str());
    parts.join(".")
}

pub(crate) fn complete_attributes(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    positions: &[AttributePosition],
    out: &mut Completions<'_>,
) {
    let mut seen: HashSet<String> = HashSet::new();
    for tag_pos in positions.iter().copied().filter_map(tag_position_for) {
        complete_tags(db, file, tag_pos, &mut seen, out);
    }
}

fn complete_tags(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    tag_pos: TagPosition,
    seen: &mut HashSet<String>,
    out: &mut Completions<'_>,
) {
    let pkg_info = file_package(db, file);

    let own_items = package_items(db, pkg_info.root);
    for (ns_path, ns_items) in &own_items.namespaces {
        for (name, def) in &ns_items.types {
            if !matches!(def, Definition::Class(_))
                || !symbols::offered_in_completion(db, name, *def)
            {
                continue;
            }
            let head = DeclName::in_root(pkg_info.root, ns_path.clone(), name.clone());
            if !class_implements_tag(db, &head, tag_pos) {
                continue;
            }
            let label = if ns_path == &pkg_info.namespace_path {
                name.to_string()
            } else {
                format_qualified(baml_compiler2_hir::package::ROOT_SEGMENT, ns_path, name)
            };
            if seen.insert(label.clone()) {
                out.add_attribute(&label);
            }
        }
    }

    for dep in pkg_info.root.dependencies(db) {
        let dep_items = package_items(db, dep.root);
        for (ns_path, ns_items) in &dep_items.namespaces {
            if is_hidden_namespace(ns_path) {
                continue;
            }
            for (name, def) in &ns_items.types {
                if !matches!(def, Definition::Class(_))
                    || !symbols::offered_in_completion(db, name, *def)
                {
                    continue;
                }
                let head = DeclName::in_root(dep.root, ns_path.clone(), name.clone());
                if !class_implements_tag(db, &head, tag_pos) {
                    continue;
                }
                let label = format_qualified(dep.name.as_str(), ns_path, name);
                if seen.insert(label.clone()) {
                    out.add_attribute(&label);
                }
            }
        }

        for (ns_path, name) in mounted_tag_classes(db, dep.root, tag_pos) {
            let label = format_qualified(dep.name.as_str(), &ns_path, &name);
            if seen.insert(label.clone()) {
                out.add_attribute(&label);
            }
        }
    }
}
