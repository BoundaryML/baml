use std::{collections::BTreeMap, fmt::Write as _};

use crate::{emit::EmittedSymbol, leaf::LeafBody, py_string, routing::LeafPath};

pub(crate) fn render_typemap_module(
    bodies: &BTreeMap<LeafPath, LeafBody>,
    descriptor: &str,
) -> String {
    let mut classes: Vec<(String, String, String)> = Vec::new();
    let mut enums: Vec<(String, String, String)> = Vec::new();
    let mut aliases: Vec<(String, String, String)> = Vec::new();
    let mut module_constants: Vec<(String, String)> = Vec::new();

    for (leaf, body) in bodies {
        let mut module_constant = None;
        for (sym, _) in &body.symbols {
            let (entries, source, py_name) = match sym {
                EmittedSymbol::Class(c) => (&mut classes, &c.source, &c.py_name),
                EmittedSymbol::Enum(e) => (&mut enums, &e.source, &e.py_name),
                EmittedSymbol::TypeAlias(a) => (&mut aliases, &a.source, &a.py_name),
                EmittedSymbol::Function(_) => continue,
            };
            let module_constant = module_constant.get_or_insert_with(|| {
                let constant = format!("_M{}", module_constants.len());
                module_constants.push((constant.clone(), module_path_expression(leaf)));
                constant
            });
            entries.push((source.to_string(), module_constant.clone(), py_name.clone()));
        }
    }
    classes.sort();
    enums.sort();
    aliases.sort();

    let mut out = String::new();
    out.push_str("from __future__ import annotations\n\n");
    out.push_str("from baml_bridge import BamlTypeMap\n\n");
    out.push_str(
        "# Module paths start at this SDK's own package, so the SDK imports under\n\
         # any name and location.\n",
    );
    writeln!(out, "{SDK_PACKAGE} = __name__.rpartition(\".\")[0]").unwrap();
    for (constant, module_path) in &module_constants {
        writeln!(out, "{constant} = {module_path}").unwrap();
    }
    out.push('\n');

    write_entries(&mut out, "_CLASS_ENTRIES", &classes);
    out.push('\n');
    write_entries(&mut out, "_ENUM_ENTRIES", &enums);
    out.push('\n');
    write_entries(&mut out, "_ALIAS_ENTRIES", &aliases);
    out.push('\n');

    debug_assert!(
        descriptor.is_ascii() && !descriptor.contains(['"', '\\', '\n']),
        "an embedded descriptor is single-line base64 and needs no escaping"
    );
    out.push_str(
        "# The program's declared surface: every callable's signature and the\n\
         # declarations those reach. The bridge decodes it natively and encodes\n\
         # arguments against the types it declares.\n",
    );
    writeln!(out, "_DESCRIPTOR: bytes = b\"{descriptor}\"").unwrap();
    out.push('\n');

    out.push_str(
        "_TYPE_MAP = BamlTypeMap.from_lazy_entries(\n    \
         classes=_CLASS_ENTRIES,\n    \
         enums=_ENUM_ENTRIES,\n    \
         type_aliases=_ALIAS_ENTRIES,\n    \
         descriptor=_DESCRIPTOR,\n)\n",
    );

    out
}

pub(crate) const SDK_PACKAGE: &str = "_SDK_PACKAGE";

pub(crate) fn module_path_expression(leaf: &LeafPath) -> String {
    if leaf.segments.is_empty() {
        SDK_PACKAGE.to_string()
    } else {
        format!(
            "{SDK_PACKAGE} + {}",
            py_string(&format!(".{}", leaf.segments.join(".")))
        )
    }
}

fn write_entries(out: &mut String, name: &str, entries: &[(String, String, String)]) {
    if entries.is_empty() {
        writeln!(out, "{name} = {{}}").unwrap();
        return;
    }
    writeln!(out, "{name} = {{").unwrap();
    for (fqn, module_constant, py_name) in entries {
        writeln!(
            out,
            "    {}: ({module_constant}, {}),",
            py_string(fqn),
            py_string(py_name),
        )
        .unwrap();
    }
    out.push_str("}\n");
}
