use std::{collections::BTreeMap, fmt::Write};

use baml_base::RustPayloadKind as RustDataKind;

use crate::{
    rust_ident::{rust_class_type_ident, rust_field_ident, rust_field_value_ident},
    types::{BamlType, NativeBuiltin, NativeClassBody, NativeClassDef, Receiver, VmUsage},
};

fn is_fallible(b: &NativeBuiltin) -> bool {
    matches!(b.vm_usage, VmUsage::MutRef) || !b.throws.is_empty()
}

fn camel_to_snake(s: &str) -> String {
    let mut result = String::new();
    for (i, c) in s.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            result.push('_');
        }
        result.extend(c.to_lowercase());
    }
    result
}

struct BuiltinEntry<'a> {
    builtin: &'a NativeBuiltin,
    baml_method_name: String,
    rust_method_name: String,
}

struct NamespaceNode<'a> {
    free_fns: Vec<BuiltinEntry<'a>>,
    classes: BTreeMap<String, Vec<BuiltinEntry<'a>>>,
    sub_namespaces: BTreeMap<String, NamespaceNode<'a>>,
}

impl NamespaceNode<'_> {
    fn new() -> Self {
        Self {
            free_fns: Vec::new(),
            classes: BTreeMap::new(),
            sub_namespaces: BTreeMap::new(),
        }
    }

    fn get_or_create_namespace(&mut self, segments: &[&str]) -> &mut Self {
        let mut current = self;
        for &seg in segments {
            current = current
                .sub_namespaces
                .entry(seg.to_string())
                .or_insert_with(NamespaceNode::new);
        }
        current
    }
}

struct ClassNamespaceNode<'a> {
    classes: BTreeMap<String, &'a NativeClassDef>,
    sub_namespaces: BTreeMap<String, ClassNamespaceNode<'a>>,
}

impl ClassNamespaceNode<'_> {
    fn new() -> Self {
        Self {
            classes: BTreeMap::new(),
            sub_namespaces: BTreeMap::new(),
        }
    }
}

fn build_class_namespace_tree<'a>(
    class_defs: &'a [NativeClassDef],
    package: &str,
) -> ClassNamespaceNode<'a> {
    let mut root = ClassNamespaceNode::new();
    let prefix = format!("{package}.");
    for def in class_defs {
        let rest = def.namespace_prefix.strip_prefix(&prefix).unwrap_or("");
        if rest.is_empty() {
            root.classes.insert(def.name.clone(), def);
        } else {
            let segments: Vec<&str> = rest.split('.').collect();
            let mut node = &mut root;
            for seg in &segments {
                node = node
                    .sub_namespaces
                    .entry(seg.to_string())
                    .or_insert_with(ClassNamespaceNode::new);
            }
            node.classes.insert(def.name.clone(), def);
        }
    }
    root
}

fn build_namespace_tree<'a>(builtins: &'a [NativeBuiltin], package: &str) -> NamespaceNode<'a> {
    let mut root = NamespaceNode::new();
    let prefix = format!("{package}.");

    for b in builtins {
        let rest = b.path.strip_prefix(&prefix).unwrap_or(&b.path);
        let segments: Vec<&str> = rest.split('.').collect();
        let last_idx = segments.len() - 1;

        let class_idx = segments[..last_idx]
            .iter()
            .position(|s| s.starts_with(|c: char| c.is_uppercase()));

        let (ns_segments, class_name, baml_method_name): (Vec<&str>, Option<&str>, String) =
            match class_idx {
                Some(ci) => (
                    segments[..ci].to_vec(),
                    Some(segments[ci]),
                    segments[ci + 1..].join("."),
                ),
                None => (
                    segments[..last_idx].to_vec(),
                    None,
                    segments[last_idx].to_string(),
                ),
            };

        let entry = BuiltinEntry {
            builtin: b,
            baml_method_name,
            rust_method_name: rust_method_name(segments[last_idx]),
        };

        let node = root.get_or_create_namespace(&ns_segments);

        if let Some(cls) = class_name {
            node.classes.entry(cls.to_string()).or_default().push(entry);
        } else {
            node.free_fns.push(entry);
        }
    }

    root
}

fn rust_method_name(name: &str) -> String {
    let name = camel_to_snake(name);
    if syn::parse_str::<syn::Ident>(&name).is_ok() {
        name
    } else {
        format!("{name}_")
    }
}

fn emit_view_module(out: &mut String, root: &ClassNamespaceNode) {
    out.push_str("#[allow(dead_code, unused_imports, unused_variables)]\n");
    out.push_str("pub mod view {\n");
    out.push_str("    use super::*;\n\n");
    emit_view_namespace_contents(out, root, 1);
    out.push_str("}\n\n");
}

fn emit_view_namespace_contents(out: &mut String, node: &ClassNamespaceNode, depth: usize) {
    let indent = "    ".repeat(depth);

    for (class_name, class_def) in &node.classes {
        emit_view_struct(out, class_name, class_def, depth);
    }

    for (ns_name, sub_node) in &node.sub_namespaces {
        let rust_ns_name = rust_field_ident(ns_name);
        writeln!(out, "{indent}pub mod {rust_ns_name} {{").unwrap();
        write!(out, "{indent}    use super::super::*;\n\n").unwrap();
        emit_view_namespace_contents(out, sub_node, depth + 1);
        writeln!(out, "{indent}}}\n").unwrap();
    }
}

fn emit_view_struct(out: &mut String, class_name: &str, def: &NativeClassDef, depth: usize) {
    let indent = "    ".repeat(depth);
    let inner = "    ".repeat(depth + 1);
    let inner2 = "    ".repeat(depth + 2);

    if let NativeClassBody::RustType(kind) = &def.body {
        emit_rust_view_struct(out, class_name, def, *kind, depth);
        return;
    }

    writeln!(out, "{indent}/// Generated from `{}`", def.source_file).unwrap();
    writeln!(out, "{indent}pub struct {class_name}<'a> {{").unwrap();
    writeln!(out, "{inner}pub instance: &'a InstanceRef,").unwrap();
    writeln!(out, "{indent}}}\n").unwrap();

    writeln!(out, "{indent}impl<'a> {class_name}<'a> {{").unwrap();

    for field in def.fields() {
        let raw_name = &field.name;
        let field_name = rust_field_ident(raw_name);
        match &field.field_type {
            BamlType::Int => {
                writeln!(out, "{inner}pub fn {field_name}(&self) -> i64 {{").unwrap();
                writeln!(out, "{inner2}self.instance.load_int({})", field.index).unwrap();
                writeln!(out, "{inner}}}\n").unwrap();
            }
            BamlType::Float => {
                writeln!(out, "{inner}pub fn {field_name}(&self) -> f64 {{").unwrap();
                writeln!(out, "{inner2}self.instance.load_float({})", field.index).unwrap();
                writeln!(out, "{inner}}}\n").unwrap();
            }
            BamlType::Bool => {
                writeln!(out, "{inner}pub fn {field_name}(&self) -> bool {{").unwrap();
                writeln!(
                    out,
                    "{inner2}self.instance.load_value({}).as_bool()",
                    field.index
                )
                .unwrap();
                writeln!(
                    out,
                    "{inner2}    .unwrap_or_else(|| panic!(\"{class_name}.{raw_name}: expected Bool\"))"
                )
                .unwrap();
                writeln!(out, "{inner}}}\n").unwrap();
            }
            BamlType::String => {
                writeln!(
                    out,
                    "{inner}pub fn {field_name}<'v>(&self, vm: &'v BexVm) -> &'v str {{"
                )
                .unwrap();
                writeln!(
                    out,
                    "{inner2}vm.as_string(&self.instance.load_value({}))",
                    field.index
                )
                .unwrap();
                writeln!(
                    out,
                    "{inner2}    .expect(\"{class_name}.{raw_name}: expected String\")"
                )
                .unwrap();
                writeln!(out, "{inner}}}\n").unwrap();
            }
            BamlType::List(_) => {
                writeln!(
                    out,
                    "{inner}pub fn {field_name}<'v>(&self, vm: &'v BexVm) -> ArrayReadGuard<'v> {{"
                )
                .unwrap();
                writeln!(
                    out,
                    "{inner2}vm.as_array(&self.instance.load_value({}))",
                    field.index
                )
                .unwrap();
                writeln!(
                    out,
                    "{inner2}    .expect(\"{class_name}.{raw_name}: expected Array\")"
                )
                .unwrap();
                writeln!(out, "{inner}}}\n").unwrap();
            }
            BamlType::Map(_, _) => {
                writeln!(
                    out,
                    "{inner}pub fn {field_name}<'v>(&self, vm: &'v BexVm) -> MapReadGuard<'v> {{"
                )
                .unwrap();
                writeln!(
                    out,
                    "{inner2}vm.as_map(&self.instance.load_value({}))",
                    field.index
                )
                .unwrap();
                writeln!(
                    out,
                    "{inner2}    .expect(\"{class_name}.{raw_name}: expected Map\")"
                )
                .unwrap();
                writeln!(out, "{inner}}}\n").unwrap();
            }
            BamlType::Optional(inner_ty) => {
                let (ret_type, some_expr) =
                    view_optional_type_and_expr(class_name, raw_name, inner_ty, field.index);
                writeln!(
                    out,
                    "{inner}pub fn {field_name}<'v>(&self, vm: &'v BexVm) -> {ret_type} {{"
                )
                .unwrap();
                writeln!(
                    out,
                    "{inner2}if self.instance.load_value({}).is_null() {{",
                    field.index
                )
                .unwrap();
                writeln!(out, "{inner2}    None").unwrap();
                writeln!(out, "{inner2}}} else {{").unwrap();
                writeln!(out, "{inner2}    Some({some_expr})").unwrap();
                writeln!(out, "{inner2}}}").unwrap();
                writeln!(out, "{inner}}}\n").unwrap();
            }
            BamlType::Bigint => {
                writeln!(
                    out,
                    "{inner}pub fn {field_name}(&self) -> std::sync::Arc<num_bigint::BigInt> {{"
                )
                .unwrap();
                writeln!(
                    out,
                    "{inner2}match self.instance.load_value({}).as_object_ptr() {{",
                    field.index
                )
                .unwrap();
                writeln!(
                    out,
                    "{inner2}    Some(ptr) => match unsafe {{ ptr.get() }} {{"
                )
                .unwrap();
                writeln!(
                    out,
                    "{inner2}        bex_vm_types::Object::Bigint(b) => b.clone(),"
                )
                .unwrap();
                writeln!(
                    out,
                    "{inner2}        _ => panic!(\"{class_name}.{raw_name}: expected Bigint\"),"
                )
                .unwrap();
                writeln!(out, "{inner2}    }},").unwrap();
                writeln!(
                    out,
                    "{inner2}    None => panic!(\"{class_name}.{raw_name}: expected Bigint\"),"
                )
                .unwrap();
                writeln!(out, "{inner2}}}").unwrap();
                writeln!(out, "{inner}}}\n").unwrap();
            }
            _ => {
                writeln!(
                    out,
                    "{inner}pub fn {field_name}(&self) -> bex_vm_types::Value {{"
                )
                .unwrap();
                writeln!(out, "{inner2}self.instance.load_value({})", field.index).unwrap();
                writeln!(out, "{inner}}}\n").unwrap();
            }
        }
    }

    writeln!(out, "{indent}}}\n").unwrap();
}

fn view_optional_type_and_expr(
    class_name: &str,
    field_name: &str,
    inner: &BamlType,
    field_index: usize,
) -> (String, String) {
    match inner {
        BamlType::Int => (
            "Option<i64>".to_string(),
            format!(
                "self.instance.load_value({field_index}).as_int().unwrap_or_else(|| panic!(\"{class_name}.{field_name}: expected Int\"))"
            ),
        ),
        BamlType::Float => (
            "Option<f64>".to_string(),
            format!(
                "self.instance.load_value({field_index}).as_float().unwrap_or_else(|| panic!(\"{class_name}.{field_name}: expected Float\"))"
            ),
        ),
        BamlType::Bool => (
            "Option<bool>".to_string(),
            format!(
                "self.instance.load_value({field_index}).as_bool().unwrap_or_else(|| panic!(\"{class_name}.{field_name}: expected Bool\"))"
            ),
        ),
        BamlType::String => (
            "Option<&'v str>".to_string(),
            format!(
                "vm.as_string(&self.instance.load_value({field_index})).expect(\"{class_name}.{field_name}: expected String\")"
            ),
        ),
        _ => (
            "Option<bex_vm_types::Value>".to_string(),
            format!("self.instance.load_value({field_index})"),
        ),
    }
}

fn emit_copy_module(out: &mut String, root: &ClassNamespaceNode) {
    out.push_str("#[allow(dead_code, unused_imports, non_snake_case)]\n");
    out.push_str("pub mod copy {\n");
    out.push_str("    use super::*;\n");
    out.push_str("    use std::sync::Arc;\n");
    out.push_str("    use std::any::Any;\n\n");
    emit_copy_namespace_contents(out, root, 1);
    out.push_str("}\n\n");
}

fn emit_copy_namespace_contents(out: &mut String, node: &ClassNamespaceNode, depth: usize) {
    let indent = "    ".repeat(depth);

    for (class_name, class_def) in &node.classes {
        emit_copy_struct(out, class_name, class_def, depth);
    }

    for (ns_name, sub_node) in &node.sub_namespaces {
        let rust_ns_name = rust_field_ident(ns_name);
        writeln!(out, "{indent}pub mod {rust_ns_name} {{").unwrap();
        writeln!(out, "{indent}    use super::super::*;").unwrap();
        writeln!(out, "{indent}    use std::sync::Arc;").unwrap();
        write!(out, "{indent}    use std::any::Any;\n\n").unwrap();
        emit_copy_namespace_contents(out, sub_node, depth + 1);
        writeln!(out, "{indent}}}\n").unwrap();
    }
}

fn emit_rust_view_struct(
    out: &mut String,
    class_name: &str,
    def: &NativeClassDef,
    kind: RustDataKind,
    depth: usize,
) {
    let indent = "    ".repeat(depth);
    let inner = "    ".repeat(depth + 1);
    let inner2 = "    ".repeat(depth + 2);

    writeln!(out, "{indent}/// Generated from `{}`", def.source_file).unwrap();
    writeln!(out, "{indent}pub struct {class_name}<'a> {{").unwrap();
    writeln!(out, "{inner}pub instance: &'a bex_vm_types::RustInstance,").unwrap();
    writeln!(out, "{indent}}}\n").unwrap();
    writeln!(out, "{indent}impl<'a> {class_name}<'a> {{").unwrap();
    writeln!(
        out,
        "{inner}pub fn class_type_args(&self) -> &'a [bex_vm_types::RealizedTy] {{"
    )
    .unwrap();
    writeln!(out, "{inner2}&self.instance.class_type_args").unwrap();
    writeln!(out, "{inner}}}\n").unwrap();
    match kind.spelling() {
        None => {
            writeln!(
                out,
                "{inner}pub fn payload<T: bex_vm_types::BexRustData>(&self) -> &'a T {{"
            )
            .unwrap();
            writeln!(out, "{inner2}match &self.instance.payload {{").unwrap();
            writeln!(
                out,
                "{inner2}    bex_vm_types::RustPayload::Foreign(data) => data"
            )
            .unwrap();
            writeln!(out, "{inner2}        .downcast_ref::<T>()").unwrap();
            writeln!(
                out,
                "{inner2}        .expect(\"{class_name}: payload downcast failed\"),"
            )
            .unwrap();
            writeln!(
                out,
                "{inner2}    other => unreachable!(\"{class_name} holds a {{:?}} payload\", other.kind()),"
            )
            .unwrap();
            writeln!(out, "{inner2}}}").unwrap();
            writeln!(out, "{inner}}}\n").unwrap();
        }
        Some(spelling) => {
            writeln!(
                out,
                "{inner}pub fn payload(&self) -> &'a bex_vm_types::payload::{spelling} {{"
            )
            .unwrap();
            writeln!(out, "{inner2}match &self.instance.payload {{").unwrap();
            writeln!(
                out,
                "{inner2}    bex_vm_types::RustPayload::{spelling}(payload) => payload,"
            )
            .unwrap();
            writeln!(
                out,
                "{inner2}    other => unreachable!(\"{class_name} holds a {{:?}} payload\", other.kind()),"
            )
            .unwrap();
            writeln!(out, "{inner2}}}").unwrap();
            writeln!(out, "{inner}}}\n").unwrap();
        }
    }
    writeln!(out, "{indent}}}\n").unwrap();
}

fn emit_rust_copy_struct(
    out: &mut String,
    class_name: &str,
    def: &NativeClassDef,
    kind: RustDataKind,
    depth: usize,
) {
    let indent = "    ".repeat(depth);
    let inner = "    ".repeat(depth + 1);
    let inner2 = "    ".repeat(depth + 2);
    let class_ident = rust_class_type_ident(class_name);
    let item = crate::lang_item::lang_item_expr(&def.namespace_prefix, &def.name);

    writeln!(out, "{indent}/// Generated from `{}`", def.source_file).unwrap();
    writeln!(out, "{indent}pub struct {class_ident} {{").unwrap();
    match kind.spelling() {
        None => {
            writeln!(
                out,
                "{inner}pub payload: Arc<dyn bex_vm_types::BexRustData>,"
            )
            .unwrap();
        }
        Some(spelling) => {
            writeln!(
                out,
                "{inner}pub payload: bex_vm_types::payload::{spelling},"
            )
            .unwrap();
        }
    }
    writeln!(out, "{indent}}}\n").unwrap();
    writeln!(out, "{indent}impl {class_ident} {{").unwrap();
    let type_args_param = if def.generic_params.is_empty() {
        String::new()
    } else {
        ", class_type_args: bex_vm_types::ThinVec<bex_vm_types::RealizedTy>".to_string()
    };
    writeln!(
        out,
        "{inner}pub fn to_value(self, vm: &mut BexVm{type_args_param}) -> bex_vm_types::Value {{"
    )
    .unwrap();
    writeln!(out, "{inner2}let class_ptr = vm.lang_object({item});").unwrap();
    let type_args = if def.generic_params.is_empty() {
        "bex_vm_types::ThinVec::new()"
    } else {
        "class_type_args"
    };
    let payload = match kind.spelling() {
        None => "bex_vm_types::RustPayload::Foreign(self.payload)".to_string(),
        Some(spelling) => format!("bex_vm_types::RustPayload::{spelling}(self.payload)"),
    };
    writeln!(
        out,
        "{inner2}vm.alloc_rust_instance(class_ptr, {type_args}, {payload})"
    )
    .unwrap();
    writeln!(out, "{inner}}}").unwrap();
    writeln!(out, "{indent}}}\n").unwrap();
}

fn emit_copy_struct(out: &mut String, class_name: &str, def: &NativeClassDef, depth: usize) {
    if let NativeClassBody::RustType(kind) = &def.body {
        emit_rust_copy_struct(out, class_name, def, *kind, depth);
        return;
    }
    let indent = "    ".repeat(depth);
    let inner = "    ".repeat(depth + 1);
    let inner2 = "    ".repeat(depth + 2);

    let class_ident = rust_class_type_ident(class_name);

    writeln!(out, "{indent}/// Generated from `{}`", def.source_file).unwrap();
    writeln!(out, "{indent}pub struct {class_ident} {{").unwrap();
    for field in def.fields() {
        let rust_type = copy_field_type(&field.field_type);
        writeln!(
            out,
            "{inner}pub {}: {rust_type},",
            rust_field_ident(&field.name)
        )
        .unwrap();
    }
    writeln!(out, "{indent}}}\n").unwrap();

    let item = crate::lang_item::lang_item_expr(&def.namespace_prefix, &def.name);
    writeln!(out, "{indent}impl {class_ident} {{").unwrap();
    writeln!(
        out,
        "{inner}pub fn to_value(self, vm: &mut BexVm) -> bex_vm_types::Value {{"
    )
    .unwrap();
    writeln!(out, "{inner2}let class_ptr = vm.lang_object({item});").unwrap();

    for field in def.fields() {
        let value_ident = rust_field_value_ident(&field.name);
        let conversion = copy_field_to_value(
            &rust_field_ident(&field.name).to_string(),
            &field.field_type,
        );
        writeln!(out, "{inner2}let {value_ident} = {conversion};").unwrap();
    }

    write!(
        out,
        "{inner2}bex_vm_types::Value::object(vm.alloc_instance(class_ptr, vec!["
    )
    .unwrap();
    for (i, field) in def.fields().iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        write!(out, "{}", rust_field_value_ident(&field.name)).unwrap();
    }
    out.push_str("]))\n");
    writeln!(out, "{inner}}}").unwrap();
    writeln!(out, "{indent}}}\n").unwrap();
}

fn copy_field_type(ty: &BamlType) -> String {
    match ty {
        BamlType::Int => "i64".to_string(),
        BamlType::Bigint => "Arc<num_bigint::BigInt>".to_string(),
        BamlType::Float => "f64".to_string(),
        BamlType::Bool => "bool".to_string(),
        BamlType::Null => "()".to_string(),
        BamlType::String
        | BamlType::Uint8Array
        | BamlType::List(_)
        | BamlType::Map(_, _)
        | BamlType::Optional(_)
        | BamlType::Generic(_)
        | BamlType::Tuple(_)
        | BamlType::Named(_)
        | BamlType::Enum(_)
        | BamlType::Union(_)
        | BamlType::StringLiteral(_) => "bex_vm_types::Value".to_string(),
    }
}

fn copy_field_to_value(field_name: &str, ty: &BamlType) -> String {
    match ty {
        BamlType::Int => format!("vm.int_value(self.{field_name})"),
        BamlType::Bigint => format!(
            "vm.try_alloc_bigint(self.{field_name}).unwrap_or_else(|p| panic!(\
                \"failed to allocate bigint field `{field_name}`: {{p}}\"))"
        ),
        BamlType::Float => {
            format!("vm.float_value(self.{field_name})")
        }
        BamlType::Bool => format!("bex_vm_types::Value::bool(self.{field_name})"),
        BamlType::Null => "bex_vm_types::Value::NULL".to_string(),
        _ => format!("self.{field_name}"),
    }
}

fn to_pascal_case(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(c) => {
            let mut result = c.to_uppercase().to_string();
            result.push_str(chars.as_str());
            result
        }
    }
}

fn namespace_pascal_case(path: &str) -> String {
    path.split('.').map(to_pascal_case).collect()
}

fn sanitize_ident(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn class_trait_name(namespace_prefix: &str, class_name: &str) -> String {
    let class_name = sanitize_ident(class_name);
    if namespace_prefix.is_empty() {
        format!("BamlClass{class_name}")
    } else {
        let ns_pascal = namespace_pascal_case(namespace_prefix);
        format!("BamlClass{ns_pascal}{class_name}")
    }
}

fn class_dispatch_name(namespace_prefix: &str, class_name: &str) -> String {
    let class_lower = sanitize_ident(&class_name.to_lowercase());
    if namespace_prefix.is_empty() {
        format!("__dispatch_{class_lower}")
    } else {
        format!(
            "__dispatch_{}_{class_lower}",
            sanitize_ident(&namespace_prefix.replace('.', "_"))
        )
    }
}

fn package_trait_name(package: &str) -> String {
    format!("BamlPackage{}", to_pascal_case(package))
}

fn namespace_trait_name(name: &str) -> String {
    let pascal = namespace_pascal_case(name);
    format!("BamlNamespace{pascal}")
}

fn namespace_dispatch_name(name: &str) -> String {
    format!("__dispatch_ns_{}", sanitize_ident(&name.replace('.', "_")))
}

pub fn generate_native_trait(builtins: &[NativeBuiltin], class_defs: &[NativeClassDef]) -> String {
    generate_native_trait_for(baml_builtins2::PACKAGE_BAML, builtins, class_defs)
}

pub fn generate_native_trait_for(
    package: &str,
    builtins: &[NativeBuiltin],
    class_defs: &[NativeClassDef],
) -> String {
    let tree = build_namespace_tree(builtins, package);
    let class_tree = build_class_namespace_tree(class_defs, package);
    let mut out = String::new();

    emit_view_module(&mut out, &class_tree);
    emit_copy_module(&mut out, &class_tree);

    emit_subtree_traits(&mut out, &tree, "");
    emit_root_trait(&mut out, &tree, package);
    emit_entry_module(&mut out, &tree, package);

    out
}

pub struct NativeEntry {
    pub path: String,
    pub arity: usize,
    pub may_yield: bool,
    pub reads_type_args: bool,
}

impl NativeEntry {
    #[must_use]
    pub fn of(b: &NativeBuiltin, package: &str) -> Self {
        let (modules, name) = entry_segments(&b.path, package);
        let path = std::iter::once(format!("bex_vm::package_{package}::builtins"))
            .chain(modules)
            .chain([name])
            .collect::<Vec<_>>()
            .join("::");
        Self {
            path,
            arity: entry_params(b).len(),
            may_yield: b.may_yield,
            reads_type_args: b.may_yield
                || !matches!(b.vm_usage, VmUsage::None)
                || glue_work("Builtin", "builtin", b).contains("current_call_type_args"),
        }
    }
}

fn entry_segments(path: &str, package: &str) -> (Vec<String>, String) {
    let rest = path.strip_prefix(&format!("{package}.")).unwrap_or(path);
    let mut segments: Vec<&str> = rest.split('.').collect();
    let name = segments.pop().unwrap_or(rest);
    let modules = segments
        .iter()
        .map(|segment| {
            let ident = sanitize_ident(segment);
            if syn::parse_str::<syn::Ident>(&ident).is_ok() {
                ident
            } else {
                format!("{ident}_")
            }
        })
        .collect();
    (modules, rust_method_name(name))
}

fn entry_params(b: &NativeBuiltin) -> Vec<String> {
    let receiver = b
        .receiver
        .as_ref()
        .filter(|recv| !recv.receiver_type.is_static())
        .map(receiver_param_name);
    let names: Vec<String> = receiver
        .into_iter()
        .chain(
            b.params
                .iter()
                .map(|param| rust_field_ident(&param.name).to_string()),
        )
        .collect();
    let mut seen = std::collections::HashSet::new();
    let clean = names
        .iter()
        .all(|name| name != "vm" && seen.insert(name.as_str()));
    if clean {
        names
    } else {
        (0..names.len()).map(|i| format!("arg{i}")).collect()
    }
}

fn emit_entry_module(out: &mut String, root: &NamespaceNode, package: &str) {
    let mut modules: BTreeMap<Vec<String>, String> = BTreeMap::new();
    collect_entries(
        &mut modules,
        root,
        "",
        package,
        &package_trait_name(package),
    );
    out.push_str(
        "/// One plain entry point per builtin, at its BAML path: `baml.Array.push` is\n\
         /// `builtins::Array::push`. Each is the builtin's `__entry_*`, whose\n\
         /// body the interpreter's glue runs too.\n",
    );
    out.push_str(
        "#[allow(non_snake_case, clippy::used_underscore_items, clippy::too_many_arguments)]\n",
    );
    out.push_str("pub mod builtins {\n    #[allow(unused_imports)]\n    use super::*;\n");
    emit_entry_tree(out, &modules, &[], 1);
    out.push_str("}\n");
}

fn collect_entries(
    modules: &mut BTreeMap<Vec<String>, String>,
    node: &NamespaceNode,
    namespace_prefix: &str,
    package: &str,
    free_fn_trait: &str,
) {
    for (class_name, entries) in &node.classes {
        let trait_name = class_trait_name(namespace_prefix, class_name);
        for entry in entries {
            push_entry(
                modules,
                entry.builtin,
                package,
                &trait_name,
                &entry.rust_method_name,
            );
        }
    }
    for entry in &node.free_fns {
        push_entry(
            modules,
            entry.builtin,
            package,
            free_fn_trait,
            &entry.rust_method_name,
        );
    }
    for (ns_name, sub_node) in &node.sub_namespaces {
        let child_prefix = if namespace_prefix.is_empty() {
            ns_name.clone()
        } else {
            format!("{namespace_prefix}.{ns_name}")
        };
        let child_trait = namespace_trait_name(&child_prefix);
        collect_entries(modules, sub_node, &child_prefix, package, &child_trait);
    }
}

fn push_entry(
    modules: &mut BTreeMap<Vec<String>, String>,
    b: &NativeBuiltin,
    package: &str,
    trait_name: &str,
    glue_method: &str,
) {
    let (module, name) = entry_segments(&b.path, package);
    let params = entry_params(b);
    let signature = entry_signature(b);
    let call_args = params.iter().fold(String::new(), |mut args, param| {
        write!(args, ", {param}").unwrap();
        args
    });
    let impl_ty = format!("Package{}Impl", to_pascal_case(package));
    let body = modules.entry(module).or_default();
    let array_args = params.join(", ");
    let (result_ty, call) = if b.may_yield {
        (
            "NativeCallResult",
            format!("__entry_{glue_method}(vm{call_args})"),
        )
    } else {
        (
            "NativeFunctionResult",
            format!("__body_{glue_method}(vm, [{array_args}])"),
        )
    };
    writeln!(
        body,
        "/// `{path}`\n#[inline]\npub fn {name}(vm: &mut BexVm{signature}) -> {result_ty} {{\n    \
         <{impl_ty} as {trait_name}>::{call}\n}}",
        path = b.path,
    )
    .unwrap();
}

fn emit_entry_tree(
    out: &mut String,
    modules: &BTreeMap<Vec<String>, String>,
    prefix: &[String],
    depth: usize,
) {
    let indent = "    ".repeat(depth);
    for line in modules
        .get(prefix)
        .into_iter()
        .flat_map(|body| body.lines())
    {
        writeln!(out, "{indent}{line}").unwrap();
    }
    let children: std::collections::BTreeSet<&String> = modules
        .keys()
        .filter(|path| path.len() > prefix.len() && path.starts_with(prefix))
        .map(|path| &path[prefix.len()])
        .collect();
    for child in children {
        let mut path = prefix.to_vec();
        path.push(child.clone());
        writeln!(
            out,
            "{indent}pub mod {child} {{\n{indent}    #[allow(unused_imports)]\n{indent}    use super::*;"
        )
        .unwrap();
        emit_entry_tree(out, modules, &path, depth + 1);
        writeln!(out, "{indent}}}").unwrap();
    }
}

fn emit_subtree_traits(out: &mut String, node: &NamespaceNode, namespace_prefix: &str) {
    for (class_name, entries) in &node.classes {
        let trait_name = class_trait_name(namespace_prefix, class_name);
        let dispatch_name = class_dispatch_name(namespace_prefix, class_name);
        emit_class_trait(out, &trait_name, &dispatch_name, entries);
    }

    for (ns_name, sub_node) in &node.sub_namespaces {
        let child_prefix = if namespace_prefix.is_empty() {
            ns_name.clone()
        } else {
            format!("{namespace_prefix}.{ns_name}")
        };
        emit_subtree_traits(out, sub_node, &child_prefix);
        emit_namespace_trait(out, &child_prefix, sub_node);
    }
}

fn emit_class_trait(
    out: &mut String,
    trait_name: &str,
    dispatch_name: &str,
    entries: &[BuiltinEntry],
) {
    if let Some(first) = entries.first() {
        writeln!(out, "/// Generated from `{}`", first.builtin.source_file).unwrap();
    }
    emit_native_naming_allowance(out);
    writeln!(out, "pub trait {trait_name} {{").unwrap();

    for entry in entries {
        emit_required_method(out, &entry.rust_method_name, entry.builtin);
    }
    out.push('\n');

    for entry in entries {
        emit_glue_method(out, trait_name, &entry.rust_method_name, entry.builtin);
    }

    writeln!(
        out,
        "    fn {dispatch_name}(method: &str) -> Option<NativeFunction> {{"
    )
    .unwrap();
    out.push_str("        match method {\n");
    for entry in entries {
        writeln!(
            out,
            "            {:?} => Some(<Self as {trait_name}>::__glue_{}),",
            entry.baml_method_name, entry.rust_method_name
        )
        .unwrap();
    }
    out.push_str("            _ => None,\n");
    out.push_str("        }\n");
    out.push_str("    }\n");

    out.push_str("}\n\n");
}

fn emit_namespace_trait(out: &mut String, namespace_prefix: &str, node: &NamespaceNode) {
    let trait_name = namespace_trait_name(namespace_prefix);
    let dispatch_name = namespace_dispatch_name(namespace_prefix);

    let mut supertraits: Vec<String> = Vec::new();
    for class_name in node.classes.keys() {
        supertraits.push(class_trait_name(namespace_prefix, class_name));
    }
    for sub_ns in node.sub_namespaces.keys() {
        supertraits.push(namespace_trait_name(&format!(
            "{namespace_prefix}.{sub_ns}"
        )));
    }

    emit_native_naming_allowance(out);
    if supertraits.is_empty() {
        writeln!(out, "pub trait {trait_name} {{").unwrap();
    } else {
        let bounds = supertraits.join(" + ");
        writeln!(out, "pub trait {trait_name}: {bounds} {{").unwrap();
    }

    for entry in &node.free_fns {
        emit_required_method(out, &entry.rust_method_name, entry.builtin);
    }

    if !node.free_fns.is_empty() {
        out.push('\n');
        for entry in &node.free_fns {
            emit_glue_method(out, &trait_name, &entry.rust_method_name, entry.builtin);
        }
    }

    let has_children = !node.classes.is_empty() || !node.sub_namespaces.is_empty();

    writeln!(
        out,
        "    fn {dispatch_name}(rest: &str) -> Option<NativeFunction> {{"
    )
    .unwrap();

    if has_children {
        out.push_str("        match rest.split_once('.') {\n");

        for class_name in node.classes.keys() {
            let child_dispatch = class_dispatch_name(namespace_prefix, class_name);
            writeln!(
                out,
                "            Some(({class_name:?}, method)) => Self::{child_dispatch}(method),"
            )
            .unwrap();
        }

        for sub_ns in node.sub_namespaces.keys() {
            let child_dispatch = namespace_dispatch_name(&format!("{namespace_prefix}.{sub_ns}"));
            writeln!(
                out,
                "            Some(({sub_ns:?}, rest)) => Self::{child_dispatch}(rest),",
            )
            .unwrap();
        }

        if !node.free_fns.is_empty() {
            out.push_str("            None => match rest {\n");
            for entry in &node.free_fns {
                writeln!(
                    out,
                    "                {:?} => Some(<Self as {trait_name}>::__glue_{}),",
                    entry.baml_method_name, entry.rust_method_name
                )
                .unwrap();
            }
            out.push_str("                _ => None,\n");
            out.push_str("            },\n");
        }

        out.push_str("            _ => None,\n");
        out.push_str("        }\n");
    } else {
        out.push_str("        match rest {\n");
        for entry in &node.free_fns {
            let baml_name = &entry.baml_method_name;
            let rust_name = &entry.rust_method_name;
            writeln!(
                out,
                "            {baml_name:?} => Some(<Self as {trait_name}>::__glue_{rust_name}),",
            )
            .unwrap();
        }
        out.push_str("            _ => None,\n");
        out.push_str("        }\n");
    }

    out.push_str("    }\n");
    out.push_str("}\n\n");
}

fn emit_root_trait(out: &mut String, root: &NamespaceNode, package: &str) {
    let trait_name = package_trait_name(package);
    let mut supertraits: Vec<String> = Vec::new();

    for class_name in root.classes.keys() {
        supertraits.push(class_trait_name("", class_name));
    }
    for ns_name in root.sub_namespaces.keys() {
        supertraits.push(namespace_trait_name(ns_name));
    }

    emit_native_naming_allowance(out);
    if supertraits.is_empty() {
        writeln!(out, "pub trait {trait_name} {{").unwrap();
    } else {
        let bounds = supertraits.join(" + ");
        writeln!(out, "pub trait {trait_name}: {bounds} {{").unwrap();
    }

    for entry in &root.free_fns {
        emit_required_method(out, &entry.rust_method_name, entry.builtin);
    }

    if !root.free_fns.is_empty() {
        out.push('\n');
        for entry in &root.free_fns {
            emit_glue_method(out, &trait_name, &entry.rust_method_name, entry.builtin);
        }
    }

    out.push_str("    fn get_native_fn(path: &str) -> Option<NativeFunction> {\n");
    writeln!(
        out,
        "        let rest = path.strip_prefix({:?})?;",
        format!("{package}.")
    )
    .unwrap();
    out.push_str("        match rest.split_once('.') {\n");

    for class_name in root.classes.keys() {
        let dispatch = class_dispatch_name("", class_name);
        writeln!(
            out,
            "            Some(({class_name:?}, method)) => Self::{dispatch}(method),",
        )
        .unwrap();
    }

    for ns_name in root.sub_namespaces.keys() {
        let dispatch = namespace_dispatch_name(ns_name);
        writeln!(
            out,
            "            Some(({ns_name:?}, rest)) => Self::{dispatch}(rest),",
        )
        .unwrap();
    }

    if !root.free_fns.is_empty() {
        out.push_str("            None => match rest {\n");
        for entry in &root.free_fns {
            let baml_name = &entry.baml_method_name;
            let rust_name = &entry.rust_method_name;
            writeln!(
                out,
                "                {baml_name:?} => Some(<Self as {trait_name}>::__glue_{rust_name}),",
            )
            .unwrap();
        }
        out.push_str("                _ => None,\n");
        out.push_str("            },\n");
    }

    out.push_str("            _ => None,\n");
    out.push_str("        }\n");
    out.push_str("    }\n");
    out.push_str("}\n");
}

fn emit_native_naming_allowance(out: &mut String) {
    out.push_str(
        "#[allow(clippy::used_underscore_items, reason = \"native method names preserve BAML internal API names and generated dispatch glue\")]\n",
    );
}

fn emit_required_method(out: &mut String, method_name: &str, b: &NativeBuiltin) {
    if b.may_yield {
        let params = clean_param_list(b);
        writeln!(
            out,
            "    fn {method_name}(vm: &mut BexVm, {params}) -> NativeCallResult;",
        )
        .unwrap();
        return;
    }

    let return_type = clean_return_type(b);
    let params = clean_param_list(b);

    match b.vm_usage {
        VmUsage::None => {
            writeln!(out, "    fn {method_name}({params}) -> {return_type};").unwrap();
        }
        VmUsage::MutRef => writeln!(
            out,
            "    fn {method_name}(vm: &mut BexVm, {params}) -> {return_type};",
        )
        .unwrap(),
    }
}

fn emit_glue_method(out: &mut String, trait_name: &str, method_name: &str, b: &NativeBuiltin) {
    let work = glue_work(trait_name, method_name, b);
    out.push_str(&entry_from_work(&work, trait_name, method_name, "", b));
    emit_glue_adapter(out, trait_name, method_name, "", b);
}

fn entry_signature(b: &NativeBuiltin) -> String {
    entry_params(b)
        .iter()
        .fold(String::new(), |mut signature, param| {
            write!(signature, ", {param}: Value").unwrap();
            signature
        })
}

fn entry_from_work(
    work: &str,
    trait_name: &str,
    method_name: &str,
    suffix: &str,
    b: &NativeBuiltin,
) -> String {
    let (result_ty, ok) = if b.may_yield {
        ("Result<NativeCallResult, VmRustFnError>", "r")
    } else {
        ("NativeFunctionResult", "NativeCallResult::Done(r)")
    };
    let params = entry_params(b);
    let n = params.len();
    format!(
        "    #[inline(always)]\n    #[allow(unused_variables, clippy::inline_always)]\n    \
         fn __body_{method_name}{suffix}(vm: &mut BexVm, args: [Value; {n}]) -> {result_ty} {{\n\
         {work}    }}\n\
         \x20   #[inline]\n    \
         fn __entry_{method_name}{suffix}(vm: &mut BexVm{sig}) -> NativeCallResult {{\n        \
         match <Self as {trait_name}>::__body_{method_name}{suffix}(vm, [{args}]) {{\n            \
         Ok(r) => {ok},\n            \
         Err(e) => NativeCallResult::Error(e),\n        \
         }}\n    \
         }}\n",
        sig = entry_signature(b),
        args = params.join(", "),
    )
}

fn emit_glue_adapter(
    out: &mut String,
    trait_name: &str,
    method_name: &str,
    suffix: &str,
    b: &NativeBuiltin,
) {
    let params = entry_params(b).len();
    if b.may_yield {
        let args = (0..params).fold(String::new(), |mut args, i| {
            write!(args, ", args[{i}]").unwrap();
            args
        });
        writeln!(
            out,
            "    fn __glue_{method_name}{suffix}(vm: &mut BexVm, args: &[Value]) -> NativeCallResult {{\n        \
             <Self as {trait_name}>::__entry_{method_name}{suffix}(vm{args})\n    }}"
        )
        .unwrap();
        return;
    }
    let args = (0..params)
        .map(|i| format!("args[{i}]"))
        .collect::<Vec<_>>()
        .join(", ");
    writeln!(
        out,
        "    fn __glue_{method_name}{suffix}(vm: &mut BexVm, args: &[Value]) -> NativeCallResult {{\n        \
         match <Self as {trait_name}>::__body_{method_name}{suffix}(vm, [{args}]) {{\n            \
         Ok(r) => NativeCallResult::Done(r),\n            \
         Err(e) => NativeCallResult::Error(e),\n        \
         }}\n    }}"
    )
    .unwrap();
}

fn glue_work(trait_name: &str, method_name: &str, b: &NativeBuiltin) -> String {
    let mut work = String::new();
    let out = &mut work;
    let needs_owned = matches!(b.vm_usage, VmUsage::MutRef) || b.may_yield;
    let tuple_return = is_tuple_return(&b.return_type);
    let arraymap_needs_owned = needs_owned
        || (return_type_needs_alloc(&b.return_type) && !tuple_return)
        || reads_multiple_containers(b);

    if b.may_yield {
        emit_arg_extractions_indented(out, b, "            ", needs_owned, arraymap_needs_owned);
        let call_args = call_arg_list(b, needs_owned, arraymap_needs_owned);
        writeln!(
            out,
            "            Ok(<Self as {trait_name}>::{method_name}(vm, {call_args}))"
        )
        .unwrap();
        return work;
    }

    let fallible = is_fallible(b);

    let int_return = int_return_kind(&b.return_type);
    let scoped_result = int_return.is_some() || tuple_return;
    if scoped_result {
        out.push_str("            let result = {\n");
    }

    emit_arg_extractions_indented(out, b, "            ", needs_owned, arraymap_needs_owned);

    let call_args = call_arg_list(b, needs_owned, arraymap_needs_owned);
    let returns_null = matches!(b.return_type, BamlType::Null);

    let binding = if returns_null || scoped_result {
        "            "
    } else {
        "            let result = "
    };
    let suffix = match (fallible, scoped_result) {
        (true, true) => "?\n",
        (true, false) => "?;\n",
        (false, true) => "\n",
        (false, false) => ";\n",
    };

    match b.vm_usage {
        VmUsage::MutRef => {
            write!(
                out,
                "{binding}<Self as {trait_name}>::{method_name}(vm, {call_args}){suffix}"
            )
            .unwrap();
        }
        VmUsage::None => {
            write!(
                out,
                "{binding}<Self as {trait_name}>::{method_name}({call_args}){suffix}"
            )
            .unwrap();
        }
    }

    match int_return {
        Some(IntReturn::Int) => {
            out.push_str("            };\n");
            out.push_str("            Ok(vm.int_value(result))\n");
        }
        Some(IntReturn::Optional) => {
            out.push_str("            };\n");
            out.push_str(
                "            Ok(match result { Some(v) => vm.int_value(v), None => Value::NULL })\n",
            );
        }
        None => {
            if scoped_result {
                out.push_str("            };\n");
            }
            emit_result_conversion_ok(out, b, "            ");
        }
    }

    work
}

fn clean_param_list(b: &NativeBuiltin) -> String {
    let mut parts: Vec<String> = Vec::new();

    let has_instance_receiver = b
        .receiver
        .as_ref()
        .is_some_and(|r| !r.receiver_type.is_static());

    if has_instance_receiver {
        let recv = b.receiver.as_ref().unwrap();
        parts.push(format!(
            "{}: {}",
            receiver_param_name(recv),
            receiver_input_type_with_vm_usage(recv, b.vm_usage)
        ));
    }
    for p in &b.params {
        parts.push(format!(
            "{}: {}",
            rust_field_ident(&p.name),
            baml_type_to_input(&p.ty, false)
        ));
    }

    parts.join(", ")
}

fn clean_return_type(b: &NativeBuiltin) -> String {
    let inner = baml_type_to_output(&b.return_type);
    if is_fallible(b) {
        format!("Result<{inner}, VmRustFnError>")
    } else {
        inner
    }
}

fn emit_single_extraction_indented(
    out: &mut String,
    param: &crate::types::Param,
    idx: usize,
    indent: &str,
    needs_owned: bool,
    arraymap_needs_owned: bool,
) {
    let name = rust_field_ident(&param.name).to_string();
    let rhs = extraction_expr(
        &format!("&args[{idx}]"),
        &param.ty,
        false,
        needs_owned,
        arraymap_needs_owned,
    );
    writeln!(out, "{indent}let {name} = {rhs};").unwrap();
}

fn emit_immut_receiver_extraction_indented(
    out: &mut String,
    name: &str,
    idx: usize,
    recv: &Receiver,
    indent: &str,
    needs_owned: bool,
    arraymap_needs_owned: bool,
) {
    match recv.builtin_name() {
        "Array" => {
            writeln!(
                out,
                "{indent}let __{name}_ty = vm.array_element_ty(&args[{idx}]);"
            )
            .unwrap();
            let data_expr = if arraymap_needs_owned {
                format!("vm.as_array(&args[{idx}])?.to_vec()")
            } else {
                format!("vm.as_array(&args[{idx}])?")
            };
            writeln!(out, "{indent}let __{name}_data = {data_expr};").unwrap();
            writeln!(
                out,
                "{indent}let {name} = ArrayView {{ ty: &__{name}_ty, data: &__{name}_data }};"
            )
            .unwrap();
        }
        "Map" => {
            writeln!(
                out,
                "{indent}let __{name}_kty = vm.map_key_ty(&args[{idx}]);"
            )
            .unwrap();
            writeln!(
                out,
                "{indent}let __{name}_vty = vm.map_value_ty(&args[{idx}]);"
            )
            .unwrap();
            let data_expr = if arraymap_needs_owned {
                format!("(*vm.as_map(&args[{idx}])?).clone()")
            } else {
                format!("vm.as_map(&args[{idx}])?")
            };
            writeln!(out, "{indent}let __{name}_data = {data_expr};").unwrap();
            writeln!(
                out,
                "{indent}let {name} = MapView {{ key_ty: &__{name}_kty, value_ty: &__{name}_vty, data: &__{name}_data }};"
            )
            .unwrap();
        }
        _ if recv.instance_backed && !needs_owned => {
            let view_path = receiver_view_path(recv);
            let (as_instance, borrow) = if recv.rust_type.is_some() {
                ("as_rust_instance", "")
            } else {
                ("as_instance", "&")
            };
            writeln!(
                out,
                "{indent}let __instance = vm.{as_instance}(&args[{idx}])?;"
            )
            .unwrap();
            writeln!(
                out,
                "{indent}let {name} = {view_path} {{ instance: {borrow}__instance }};"
            )
            .unwrap();
        }
        _ => {
            let rhs = receiver_immut_extraction_expr(
                &format!("&args[{idx}]"),
                recv,
                needs_owned,
                arraymap_needs_owned,
            );
            writeln!(out, "{indent}let {name} = {rhs};").unwrap();
        }
    }
}

fn emit_arg_extractions_indented(
    out: &mut String,
    b: &NativeBuiltin,
    indent: &str,
    needs_owned: bool,
    arraymap_needs_owned: bool,
) {
    let receiver = b
        .receiver
        .as_ref()
        .filter(|recv| !recv.receiver_type.is_static());
    if let Some(recv) = receiver {
        if receiver_is_handle(recv, b.vm_usage) {
            writeln!(out, "{indent}let {} = &args[0];", receiver_param_name(recv)).unwrap();
        } else {
            emit_immut_receiver_extraction_indented(
                out,
                &receiver_param_name(recv),
                0,
                recv,
                indent,
                needs_owned,
                arraymap_needs_owned,
            );
        }
    }
    for (i, param) in b.params.iter().enumerate() {
        emit_single_extraction_indented(
            out,
            param,
            i + usize::from(receiver.is_some()),
            indent,
            needs_owned,
            arraymap_needs_owned,
        );
    }
}

fn receiver_is_handle(recv: &Receiver, vm_usage: VmUsage) -> bool {
    matches!(vm_usage, VmUsage::MutRef)
        && matches!(
            recv.builtin_name(),
            "Array" | "Map" | "String" | "Uint8Array"
        )
}

fn receiver_immut_extraction_expr(
    val: &str,
    recv: &Receiver,
    needs_owned: bool,
    arraymap_needs_owned: bool,
) -> String {
    match recv.builtin_name() {
        "Array" => {
            if arraymap_needs_owned {
                format!("vm.as_array({val})?.to_vec()")
            } else {
                format!("vm.as_array({val})?")
            }
        }
        "Map" => {
            if arraymap_needs_owned {
                format!("(*vm.as_map({val})?).clone()")
            } else {
                format!("vm.as_map({val})?")
            }
        }
        "String" => {
            if needs_owned {
                format!("vm.as_string({val})?.clone()")
            } else {
                format!("vm.as_string({val})?")
            }
        }
        "Uint8Array" => {
            if arraymap_needs_owned {
                format!("vm.as_uint8array({val})?.clone()")
            } else {
                format!("vm.as_uint8array({val})?")
            }
        }
        "Int" => format!(
            "{{ \
                let __v = {val}; \
                let Some(i) = __v.as_int() \
                    else {{ return Err(VmInternalError::TypeError {{ expected: Type::Int, got: vm.type_of(__v) }}.into()); }}; \
                i \
            }}"
        ),
        "Float" => format!(
            "{{ \
                let __v = {val}; \
                let Some(f) = __v.as_float() \
                    else {{ return Err(VmInternalError::TypeError {{ expected: Type::Float, got: vm.type_of(__v) }}.into()); }}; \
                f \
            }}"
        ),
        "Bigint" => format!("vm.as_bigint({val})?.clone()"),
        _ => {
            if needs_owned {
                format!("{val}.clone()")
            } else {
                val.to_string()
            }
        }
    }
}

fn extraction_expr(
    val: &str,
    ty: &BamlType,
    is_mut: bool,
    needs_owned: bool,
    arraymap_needs_owned: bool,
) -> String {
    match ty {
        BamlType::String => {
            if is_mut {
                format!("vm.as_string_mut({val})?")
            } else if needs_owned {
                format!("vm.as_string({val})?.clone()")
            } else {
                format!("vm.as_string({val})?")
            }
        }
        BamlType::Int => format!(
            "{{ \
                let __v = {val}; \
                let Some(i) = __v.as_int() \
                    else {{ return Err(VmInternalError::TypeError {{ expected: Type::Int, got: vm.type_of(__v) }}.into()); }}; \
                i \
            }}"
        ),
        BamlType::Bigint => format!("vm.as_bigint({val})?.clone()"),
        BamlType::Float => format!(
            "{{ \
                let __v = {val}; \
                let Some(f) = __v.as_float() \
                    else {{ return Err(VmInternalError::TypeError {{ expected: Type::Float, got: vm.type_of(__v) }}.into()); }}; \
                f \
            }}"
        ),
        BamlType::Bool => format!(
            "{{ \
                let __v = {val}; \
                let Some(b) = __v.as_bool() \
                    else {{ return Err(VmInternalError::TypeError {{ expected: Type::Bool, got: vm.type_of(__v) }}.into()); }}; \
                b \
            }}"
        ),
        BamlType::List(_) => {
            if is_mut {
                format!("vm.as_array_mut({val})?")
            } else if arraymap_needs_owned {
                format!("vm.as_array({val})?.to_vec()")
            } else {
                format!("vm.as_array({val})?")
            }
        }
        BamlType::Map(key, _) if matches!(&**key, BamlType::String) && !is_mut => {
            format!("vm.as_string_map({val})?")
        }
        BamlType::Map(_, _) => {
            if is_mut {
                format!("vm.as_map_mut({val})?")
            } else if arraymap_needs_owned {
                format!("(*vm.as_map({val})?).clone()")
            } else {
                format!("vm.as_map({val})?")
            }
        }
        BamlType::Optional(inner) => {
            let inner_expr =
                extraction_expr("other", inner, false, needs_owned, arraymap_needs_owned);
            format!(
                "{{ let other = {val}; if other.is_null() {{ None }} else {{ Some({inner_expr}) }} }}"
            )
        }
        BamlType::Uint8Array => {
            if is_mut {
                format!("vm.as_uint8array_mut({val})?")
            } else if arraymap_needs_owned {
                format!("vm.as_uint8array({val})?.clone()")
            } else {
                format!("vm.as_uint8array({val})?")
            }
        }
        BamlType::Generic(_) => val.to_string(),
        BamlType::Tuple(_)
        | BamlType::Named(_)
        | BamlType::Enum(_)
        | BamlType::Union(_)
        | BamlType::StringLiteral(_)
        | BamlType::Null => val.to_string(),
    }
}

fn call_arg_list(b: &NativeBuiltin, needs_owned: bool, arraymap_needs_owned: bool) -> String {
    let mut args: Vec<String> = Vec::new();
    let is_ref = !needs_owned;
    let arraymap_is_ref = !arraymap_needs_owned;

    if let Some(recv) = &b.receiver {
        if !recv.receiver_type.is_static() {
            let name = receiver_param_name(recv);
            if receiver_is_handle(recv, b.vm_usage) {
                args.push(name);
            } else if recv.instance_backed && !needs_owned {
                args.push(format!("&{name}"));
            } else if matches!(recv.builtin_name(), "Array" | "Map") {
                args.push(name);
            } else {
                let recv_is_ref = match recv.builtin_name() {
                    "Array" | "Map" | "Uint8Array" => arraymap_is_ref,
                    _ => is_ref,
                };
                args.push(call_arg_for_type(
                    &name,
                    &receiver_baml_type(recv),
                    recv_is_ref,
                ));
            }
        }
    }
    for p in &b.params {
        let p_is_ref = match &p.ty {
            BamlType::List(_) | BamlType::Map(_, _) | BamlType::Uint8Array => arraymap_is_ref,
            _ => is_ref,
        };
        args.push(call_arg_for_type(
            &rust_field_ident(&p.name).to_string(),
            &p.ty,
            p_is_ref,
        ));
    }

    args.join(", ")
}

fn call_arg_for_type(name: &str, ty: &BamlType, is_ref: bool) -> String {
    match ty {
        BamlType::List(_) | BamlType::Map(_, _) | BamlType::Uint8Array => {
            format!("&{name}")
        }
        BamlType::String => {
            if is_ref {
                name.to_string()
            } else {
                format!("&{name}")
            }
        }
        BamlType::Optional(inner) => {
            if is_ref {
                match inner.as_ref() {
                    BamlType::Uint8Array => format!("{name}.as_deref().map(Vec::as_slice)"),
                    BamlType::List(_) => format!("{name}.as_deref().map(Vec::as_slice)"),
                    BamlType::Map(_, _) => format!("{name}.as_deref().map(Box::as_ref)"),
                    _ => name.to_string(),
                }
            } else {
                match inner.as_ref() {
                    BamlType::String => format!("{name}.as_ref()"),
                    BamlType::List(_) => format!("{name}.as_deref()"),
                    BamlType::Uint8Array => format!("{name}.as_deref()"),
                    _ => {
                        if call_arg_needs_ref(inner) {
                            format!("{name}.as_ref()")
                        } else {
                            name.to_string()
                        }
                    }
                }
            }
        }
        BamlType::Int | BamlType::Float | BamlType::Bool | BamlType::Null => name.to_string(),
        BamlType::Bigint => name.to_string(),
        BamlType::Tuple(_)
        | BamlType::Generic(_)
        | BamlType::Named(_)
        | BamlType::Enum(_)
        | BamlType::Union(_)
        | BamlType::StringLiteral(_) => name.to_string(),
    }
}

fn call_arg_needs_ref(ty: &BamlType) -> bool {
    matches!(
        ty,
        BamlType::String | BamlType::Uint8Array | BamlType::List(_) | BamlType::Map(_, _)
    )
}

#[derive(Clone, Copy)]
enum IntReturn {
    Int,
    Optional,
}

fn int_return_kind(ty: &BamlType) -> Option<IntReturn> {
    match ty {
        BamlType::Int => Some(IntReturn::Int),
        BamlType::Optional(inner) if matches!(inner.as_ref(), BamlType::Int) => {
            Some(IntReturn::Optional)
        }
        _ => None,
    }
}

fn is_tuple_return(ty: &BamlType) -> bool {
    match ty {
        BamlType::Tuple(_) => true,
        BamlType::Optional(inner) => is_tuple_return(inner),
        _ => false,
    }
}

fn emit_result_conversion_ok(out: &mut String, b: &NativeBuiltin, indent: &str) {
    if matches!(&b.return_type, BamlType::List(inner) if matches!(inner.as_ref(), BamlType::String))
    {
        writeln!(
            out,
            "{indent}let mut result_values: Vec<Value> = Vec::with_capacity(result.len());"
        )
        .unwrap();
        writeln!(
            out,
            "{indent}for s in result {{ result_values.push(Value::object(vm.alloc_string(s))); }}"
        )
        .unwrap();
        writeln!(
            out,
            "{indent}Ok(Value::object(vm.alloc_array(baml_type::RealizedTy::string(), result_values)))"
        )
        .unwrap();
        return;
    }
    let conversion = result_conversion_expr("result", &b.return_type, &b.generics);
    writeln!(out, "{indent}Ok({conversion})").unwrap();
}

fn return_type_needs_alloc(ty: &BamlType) -> bool {
    match ty {
        BamlType::String
        | BamlType::Uint8Array
        | BamlType::Bigint
        | BamlType::Float
        | BamlType::List(_)
        | BamlType::Map(_, _)
        | BamlType::Tuple(_) => true,
        BamlType::Optional(inner) => return_type_needs_alloc(inner),
        BamlType::Int
        | BamlType::Bool
        | BamlType::Null
        | BamlType::Generic(_)
        | BamlType::Named(_)
        | BamlType::Enum(_)
        | BamlType::Union(_)
        | BamlType::StringLiteral(_) => false,
    }
}

fn reads_multiple_containers(b: &NativeBuiltin) -> bool {
    fn contains_container(ty: &BamlType) -> bool {
        match ty {
            BamlType::List(_) | BamlType::Map(_, _) | BamlType::Uint8Array => true,
            BamlType::Optional(inner) => contains_container(inner),
            _ => false,
        }
    }
    let receiver_containers = usize::from(
        b.receiver
            .as_ref()
            .filter(|r| !r.receiver_type.is_static())
            .is_some_and(|r| matches!(r.builtin_name(), "Array" | "Map" | "Uint8Array")),
    );
    let param_containers = b
        .params
        .iter()
        .filter(|p| contains_container(&p.ty))
        .count();
    receiver_containers + param_containers >= 2
}

fn runtime_ty_expr(ty: &BamlType, generics: &[String]) -> String {
    match ty {
        BamlType::String => "baml_type::RealizedTy::string()".to_string(),
        BamlType::Int => "baml_type::RealizedTy::int()".to_string(),
        BamlType::Bigint => "baml_type::RealizedTy::Bigint".to_string(),
        BamlType::Float => "baml_type::RealizedTy::Float".to_string(),
        BamlType::Bool => "baml_type::RealizedTy::Bool".to_string(),
        BamlType::Null => "baml_type::RealizedTy::null()".to_string(),
        BamlType::Uint8Array => "baml_type::RealizedTy::Uint8Array".to_string(),
        BamlType::List(inner) => {
            format!(
                "baml_type::RealizedTy::list({})",
                runtime_ty_expr(inner, generics)
            )
        }
        BamlType::Map(key, value) => format!(
            "baml_type::RealizedTy::Map {{ key: Box::new({}), value: Box::new({}) }}",
            runtime_ty_expr(key, generics),
            runtime_ty_expr(value, generics)
        ),
        BamlType::Optional(inner) => {
            format!(
                "baml_type::RealizedTy::optional({})",
                runtime_ty_expr(inner, generics)
            )
        }
        BamlType::Generic(name) => match generics.iter().position(|g| g == name) {
            Some(idx) => format!(
                "vm.current_call_type_args().get({idx}).cloned()\
                    .unwrap_or_else(baml_type::RealizedTy::unknown)"
            ),
            None => format!("compile_error!(\"unknown type arg `{name}`\")"),
        },
        BamlType::Tuple(slots) => format!(
            "baml_type::RealizedTy::Tuple(vec![{}].into_boxed_slice())",
            slots
                .iter()
                .map(|ty| runtime_ty_expr(ty, generics))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        BamlType::Named(_)
        | BamlType::Enum(_)
        | BamlType::Union(_)
        | BamlType::StringLiteral(_) => "baml_type::RealizedTy::unknown()".to_string(),
    }
}

fn result_conversion_expr(name: &str, ty: &BamlType, generics: &[String]) -> String {
    match ty {
        BamlType::String => format!("Value::object(vm.alloc_string({name}))"),
        BamlType::Uint8Array => format!("Value::object(vm.alloc_uint8array({name}))"),
        BamlType::Int => format!("vm.int_value({name})"),
        BamlType::Bigint => format!("vm.try_alloc_bigint({name})?"),
        BamlType::Float => format!("vm.float_value({name})"),
        BamlType::Bool => format!("Value::bool({name})"),
        BamlType::Null => "Value::NULL".to_string(),
        BamlType::List(inner) => {
            let element_ty = runtime_ty_expr(inner, generics);
            format!("Value::object(vm.alloc_array({element_ty}, {name}))")
        }
        BamlType::Map(key, value) => {
            let key_ty = runtime_ty_expr(key, generics);
            let value_ty = runtime_ty_expr(value, generics);
            format!("Value::object(vm.alloc_map({key_ty}, {value_ty}, {name}))")
        }
        BamlType::Optional(inner) => {
            let inner_conversion = result_conversion_expr("v", inner, generics);
            format!("match {name} {{ Some(v) => {inner_conversion}, None => Value::NULL }}")
        }
        BamlType::Tuple(_) => format!("Value::object(vm.tlab.alloc_tuple({name}))"),
        BamlType::Generic(_)
        | BamlType::Named(_)
        | BamlType::Enum(_)
        | BamlType::Union(_)
        | BamlType::StringLiteral(_) => name.to_string(),
    }
}

fn baml_type_to_input(ty: &BamlType, is_mut: bool) -> String {
    match ty {
        BamlType::String => {
            if is_mut {
                "&mut bex_str::BexStr".to_string()
            } else {
                "&bex_str::BexStr".to_string()
            }
        }
        BamlType::Int => "i64".to_string(),
        BamlType::Bigint => "std::sync::Arc<num_bigint::BigInt>".to_string(),
        BamlType::Float => "f64".to_string(),
        BamlType::Bool => "bool".to_string(),
        BamlType::Null => "()".to_string(),
        BamlType::List(_) => {
            if is_mut {
                "&mut Vec<Value>".to_string()
            } else {
                "&[Value]".to_string()
            }
        }
        BamlType::Map(key, _) if matches!(&**key, BamlType::String) && !is_mut => {
            "&IndexMap<bex_str::BexStr, Value>".to_string()
        }
        BamlType::Map(_, _) => {
            if is_mut {
                "&mut bex_vm_types::MapData".to_string()
            } else {
                "&bex_vm_types::MapData".to_string()
            }
        }
        BamlType::Optional(inner) => {
            let inner_str = baml_type_to_input(inner, false);
            format!("Option<{inner_str}>")
        }
        BamlType::Uint8Array => "&[u8]".to_string(),
        BamlType::Tuple(_)
        | BamlType::Generic(_)
        | BamlType::Named(_)
        | BamlType::Enum(_)
        | BamlType::Union(_)
        | BamlType::StringLiteral(_) => "&Value".to_string(),
    }
}

fn baml_type_to_output(ty: &BamlType) -> String {
    match ty {
        BamlType::String => "bex_str::BexStr".to_string(),
        BamlType::Int => "i64".to_string(),
        BamlType::Bigint => "std::sync::Arc<num_bigint::BigInt>".to_string(),
        BamlType::Float => "f64".to_string(),
        BamlType::Bool => "bool".to_string(),
        BamlType::Null => "()".to_string(),
        BamlType::List(inner) => match inner.as_ref() {
            BamlType::String => "Vec<bex_str::BexStr>".to_string(),
            _ => "Vec<Value>".to_string(),
        },
        BamlType::Map(_, _) => "IndexMap<bex_str::BexStr, Value>".to_string(),
        BamlType::Optional(inner) => {
            let inner_str = baml_type_to_output(inner);
            format!("Option<{inner_str}>")
        }
        BamlType::Uint8Array => "Vec<u8>".to_string(),
        BamlType::Tuple(_) => "bex_vm_types::Tuple".to_string(),
        BamlType::Generic(_)
        | BamlType::Named(_)
        | BamlType::Enum(_)
        | BamlType::Union(_)
        | BamlType::StringLiteral(_) => "Value".to_string(),
    }
}

fn receiver_param_name(recv: &Receiver) -> String {
    rust_field_ident(&recv.class_name.to_lowercase()).to_string()
}

fn receiver_view_path(recv: &Receiver) -> String {
    if recv.namespace.is_empty() {
        format!("view::{}", recv.class_name)
    } else {
        let namespace = recv
            .namespace
            .split('.')
            .map(|segment| rust_field_ident(segment).to_string())
            .collect::<Vec<_>>()
            .join("::");
        format!("view::{}::{}", namespace, recv.class_name)
    }
}

fn receiver_input_type_with_vm_usage(recv: &Receiver, vm_usage: VmUsage) -> String {
    match recv.builtin_name() {
        "Array" => {
            if matches!(vm_usage, VmUsage::MutRef) {
                "&Value".to_string()
            } else {
                "ArrayView<'_>".to_string()
            }
        }
        "Map" => {
            if matches!(vm_usage, VmUsage::MutRef) {
                "&Value".to_string()
            } else {
                "MapView<'_>".to_string()
            }
        }
        "String" => {
            if matches!(vm_usage, VmUsage::MutRef) {
                "&Value".to_string()
            } else {
                "&bex_str::BexStr".to_string()
            }
        }
        "Uint8Array" => {
            if matches!(vm_usage, VmUsage::MutRef) {
                "&Value".to_string()
            } else {
                "&[u8]".to_string()
            }
        }
        "Int" => "i64".to_string(),
        "Float" => "f64".to_string(),
        "Bigint" => "std::sync::Arc<num_bigint::BigInt>".to_string(),
        _ if recv.instance_backed && !matches!(vm_usage, VmUsage::MutRef) => {
            format!("&{}<'_>", receiver_view_path(recv))
        }
        _ => "&Value".to_string(),
    }
}

fn receiver_baml_type(recv: &Receiver) -> BamlType {
    match recv.builtin_name() {
        "Array" => BamlType::List(Box::new(BamlType::Generic("T".to_string()))),
        "Map" => BamlType::Map(
            Box::new(BamlType::Generic("K".to_string())),
            Box::new(BamlType::Generic("V".to_string())),
        ),
        "String" => BamlType::String,
        "Uint8Array" => BamlType::Uint8Array,
        "Int" => BamlType::Int,
        "Bigint" => BamlType::Bigint,
        "Float" => BamlType::Float,
        _ => BamlType::Named(recv.class_name.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::{extract_native_builtins, extract_native_builtins_for};

    #[test]
    fn map_entry_at_keeps_generic_tuple_slots_in_native_return_metadata() {
        let (builtins, _, _) = extract_native_builtins().unwrap();
        let entries = builtins
            .iter()
            .find(|b| b.path == "baml.Map._entry_at")
            .unwrap();
        assert_eq!(
            entries.return_type,
            BamlType::Optional(Box::new(BamlType::Tuple(vec![
                BamlType::Generic("K".into()),
                BamlType::Generic("V".into()),
            ])))
        );
        let BamlType::Optional(element) = &entries.return_type else {
            unreachable!();
        };
        let metadata = runtime_ty_expr(element, &["K".into(), "V".into()]);
        assert!(metadata.starts_with("baml_type::RealizedTy::Tuple("));
        assert!(metadata.contains("current_call_type_args().get(0)"));
        assert!(metadata.contains("current_call_type_args().get(1)"));
    }

    #[test]
    fn trace_free_functions_and_class_methods_use_qualified_dispatch() {
        let (builtins, _, classes) = extract_native_builtins_for("trace").unwrap();
        let output = generate_native_trait_for("trace", &builtins, &classes);
        for owner in ["BamlPackageTrace", "BamlClassOptions"] {
            assert!(output.contains(&format!("<Self as {owner}>::_span(vm,")));
            assert!(output.contains(&format!("Some(<Self as {owner}>::__glue__span)")));
        }
        assert!(!output.contains("Self::_span("));
        assert!(!output.contains("Some(Self::__glue__span)"));
    }

    #[test]
    fn test_camel_to_snake() {
        assert_eq!(camel_to_snake("toLowerCase"), "to_lower_case");
        assert_eq!(camel_to_snake("toUpperCase"), "to_upper_case");
        assert_eq!(camel_to_snake("startsWith"), "starts_with");
        assert_eq!(camel_to_snake("endsWith"), "ends_with");
        assert_eq!(camel_to_snake("indexOf"), "index_of");
        assert_eq!(camel_to_snake("charAt"), "char_at");
        assert_eq!(camel_to_snake("replaceAll"), "replace_all");
        assert_eq!(camel_to_snake("length"), "length");
        assert_eq!(camel_to_snake("from_url"), "from_url");
        assert_eq!(camel_to_snake("mime_type"), "mime_type");
        assert_eq!(camel_to_snake("deep_copy"), "deep_copy");
    }

    #[test]
    fn test_generate_produces_class_traits() {
        let (builtins, _io_builtins, class_defs) = extract_native_builtins().unwrap();
        let output = generate_native_trait(&builtins, &class_defs);

        assert!(
            output.contains("pub trait BamlClassArray"),
            "missing BamlClassArray trait:\n{output}"
        );
        assert!(
            output.contains("pub trait BamlClassMap"),
            "missing BamlClassMap trait:\n{output}"
        );
        assert!(
            output.contains("pub trait BamlClassString"),
            "missing BamlClassString trait:\n{output}"
        );
    }

    #[test]
    fn test_generate_produces_root_trait() {
        let (builtins, _io_builtins, class_defs) = extract_native_builtins().unwrap();
        let output = generate_native_trait(&builtins, &class_defs);

        assert!(
            output.contains("pub trait BamlPackageBaml"),
            "missing BamlPackageBaml trait:\n{output}"
        );
        assert!(
            output.contains("fn get_native_fn(path: &str)"),
            "missing get_native_fn in output:\n{output}"
        );
    }

    #[test]
    fn test_bare_method_names_on_class_traits() {
        let (builtins, _io_builtins, class_defs) = extract_native_builtins().unwrap();
        let output = generate_native_trait(&builtins, &class_defs);
        let (reflect_builtins, _reflect_io_builtins, reflect_class_defs) =
            extract_native_builtins_for("reflect").unwrap();
        let reflect_output =
            generate_native_trait_for("reflect", &reflect_builtins, &reflect_class_defs);

        assert!(
            output.contains("fn reverse(array: ArrayView<'_>) -> Vec<Value>;"),
            "BamlClassArray should have bare `reverse` method:\n{output}"
        );
        assert!(
            output.contains("fn to_lower_case(string: &bex_str::BexStr) -> bex_str::BexStr;"),
            "BamlClassString should have bare `to_lower_case` method:\n{output}"
        );
        assert!(
            output.contains("fn round(float: f64) -> f64;"),
            "BamlClassFloat should have bare `round` method:\n{output}"
        );
        assert!(
            reflect_output.contains("fn type_(vm: &mut BexVm"),
            "Rust-keyword BAML methods should use a concatenation-safe identifier:\n{reflect_output}"
        );
        assert!(
            reflect_output.contains("fn __glue_type_(vm: &mut BexVm"),
            "keyword method glue should use the same escaped stem:\n{reflect_output}"
        );
    }

    #[test]
    fn test_glue_methods_present() {
        let (builtins, _io_builtins, class_defs) = extract_native_builtins().unwrap();
        let output = generate_native_trait(&builtins, &class_defs);

        assert!(
            output.contains("fn __glue_length(vm: &mut BexVm, args: &[Value])"),
            "missing __glue_length:\n{output}"
        );
        assert!(
            output.contains("fn __glue_to_lower_case(vm: &mut BexVm, args: &[Value])"),
            "missing __glue_to_lower_case:\n{output}"
        );
        assert!(
            output.contains("fn __glue_round(vm: &mut BexVm, args: &[Value])"),
            "missing __glue_round:\n{output}"
        );
    }

    #[test]
    fn test_dispatch_methods_present() {
        let (builtins, _io_builtins, class_defs) = extract_native_builtins().unwrap();
        let output = generate_native_trait(&builtins, &class_defs);

        assert!(
            output.contains("fn __dispatch_array(method: &str)"),
            "missing __dispatch_array:\n{output}"
        );
        assert!(
            output.contains("fn __dispatch_map(method: &str)"),
            "missing __dispatch_map:\n{output}"
        );
        assert!(
            output.contains("fn __dispatch_string(method: &str)"),
            "missing __dispatch_string:\n{output}"
        );
    }

    #[test]
    fn test_root_dispatches_to_children() {
        let (builtins, _io_builtins, class_defs) = extract_native_builtins().unwrap();
        let output = generate_native_trait(&builtins, &class_defs);

        assert!(
            output.contains("(\"Array\", method)) => Self::__dispatch_array(method)"),
            "get_native_fn should dispatch Array to __dispatch_array:\n{output}"
        );
    }

    #[test]
    fn test_root_free_fns_on_baml_package() {
        let (builtins, _io_builtins, class_defs) = extract_native_builtins().unwrap();
        let output = generate_native_trait(&builtins, &class_defs);

        assert!(
            output.contains(
                "fn deep_copy(vm: &mut BexVm, value: &Value) -> Result<Value, VmRustFnError>;"
            ),
            "BamlPackageBaml should have deep_copy:\n{output}"
        );
    }

    #[test]
    fn test_array_push_gc_handle_receiver() {
        let (builtins, _io_builtins, class_defs) = extract_native_builtins().unwrap();
        let output = generate_native_trait(&builtins, &class_defs);
        let (output, _) = output.split_once("pub mod builtins").unwrap();

        assert!(
            output.contains(
                "fn push(vm: &mut BexVm, array: &Value, item: &Value) -> Result<i64, VmRustFnError>;"
            ),
            "Array.push should take the VM and the array's handle:\n{output}"
        );
    }

    #[test]
    fn entry_points_live_at_their_baml_path() {
        let (builtins, _io_builtins, class_defs) = extract_native_builtins().unwrap();
        let output = generate_native_trait(&builtins, &class_defs);
        let (_, entries) = output.split_once("pub mod builtins").unwrap();
        assert!(
            entries.contains(
                "pub mod Array {\n        #[allow(unused_imports)]\n        use super::*;"
            )
        );
        assert!(entries.contains(
            "pub fn push(vm: &mut BexVm, array: Value, item: Value) -> NativeFunctionResult {\n            \
             <PackageBamlImpl as BamlClassArray>::__body_push(vm, [array, item])"
        ));
        let push = builtins
            .iter()
            .find(|b| b.path == "baml.Array.push")
            .unwrap();
        let entry = NativeEntry::of(push, "baml");
        assert_eq!(entry.path, "bex_vm::package_baml::builtins::Array::push");
        assert_eq!(entry.arity, 2);
        assert!(!entry.may_yield);
        assert!(
            entry.reads_type_args,
            "push's body takes the vm, through which it can read its call's type args"
        );
        let length = builtins
            .iter()
            .find(|b| b.path == "baml.String.length")
            .unwrap();
        assert!(
            !NativeEntry::of(length, "baml").reads_type_args,
            "length's body takes no vm and its glue reads no type args"
        );
    }

    #[test]
    fn test_vm_param_matches_vm_usage() {
        let (builtins, _io_builtins, class_defs) = extract_native_builtins().unwrap();
        let output = generate_native_trait(&builtins, &class_defs);

        for b in &builtins {
            let rest = b.path.strip_prefix("baml.").unwrap_or(&b.path);
            let segments: Vec<&str> = rest.split('.').collect();
            let baml_name = segments.last().unwrap();
            let name = rust_method_name(baml_name);
            let params = clean_param_list(b);
            let ret = if b.may_yield {
                "NativeCallResult".to_string()
            } else {
                clean_return_type(b)
            };
            let has_mut_vm =
                output.contains(&format!("fn {name}(vm: &mut BexVm, {params}) -> {ret};"));
            match b.vm_usage {
                VmUsage::MutRef => {
                    assert!(has_mut_vm, "method {name} should have vm: &mut BexVm");
                }
                VmUsage::None => assert!(!has_mut_vm, "method {name} should NOT have vm param"),
            }
        }
    }

    #[test]
    fn test_view_module_generated() {
        let (builtins, _io_builtins, class_defs) = extract_native_builtins().unwrap();
        let output = generate_native_trait(&builtins, &class_defs);

        assert!(output.contains("pub mod view"), "missing view module");
        assert!(output.contains("pub mod copy"), "missing copy module");
    }

    #[test]
    fn test_view_tagged_class_struct() {
        let (builtins, _io_builtins, class_defs) = extract_native_builtins().unwrap();
        let output = generate_native_trait(&builtins, &class_defs);

        assert!(
            output.contains("pub struct Regex<'a>"),
            "missing Regex view struct:\n{output}"
        );
        assert!(
            output.contains("pub instance: &'a bex_vm_types::RustInstance"),
            "Regex view should hold &RustInstance:\n{output}"
        );
        assert!(
            output.contains("pub fn payload(&self) -> &'a bex_vm_types::payload::Regex"),
            "Regex view should read its Regex payload:\n{output}"
        );
    }

    #[test]
    fn test_copy_tagged_class_struct() {
        let (builtins, _io_builtins, class_defs) = extract_native_builtins().unwrap();
        let output = generate_native_trait(&builtins, &class_defs);

        assert!(
            output.contains("pub payload: bex_vm_types::payload::Regex"),
            "copy struct should hold the Regex payload:\n{output}"
        );
        assert!(
            output.contains("fn to_value(self, vm: &mut BexVm) -> bex_vm_types::Value"),
            "copy struct should have to_value method:\n{output}"
        );
    }

    #[test]
    fn test_view_namespace_structure() {
        let (builtins, _io_builtins, class_defs) = extract_native_builtins().unwrap();
        let output = generate_native_trait(&builtins, &class_defs);

        assert!(
            output.contains("pub mod media"),
            "missing media namespace in view"
        );
        assert!(
            output.contains("pub mod errors")
                || !class_defs
                    .iter()
                    .any(|c| c.namespace_prefix == "baml.errors"),
            "missing errors namespace in view (if error classes exist)"
        );
    }
}
