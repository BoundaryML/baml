//! Sigil-free human-readable text printer for `.bcu` ([`BcuModule`]).
//!
//! Uses plain BAML module headers (`bcu 1`, `deps { ... }`, `files { ... }`,
//! `types { ... }`, `globals { ... }`, `implements ...`, `fn ...`) paired with
//! readable `pretty.rs`-style MIR bodies. Zero sigils (`@`, `::`, `#`) appear
//! in the generated syntax.

use std::{borrow::Cow, collections::HashMap, fmt};

use baml_base::Name;
use baml_type::{
    BuiltinKind, CallLayout, ClassCrossing, StructuralInterface, Ty, TyRenderStrategy, WireName,
    wire::{DepSlot, Locator},
};

use crate::{
    ids::{FuncId, GlobalId, TableEntry, TypeDefId},
    mir::{
        AggregateKind, BasicBlock, BoundFrame, BuiltinTraceHook, Constant, ImplKey, ImplRule,
        InlineCallee, IntrinsicOp, Local, LocalDecl, LogLevel, MirFunction, MirFunctionBody,
        MirFunctionKind, Operand, RealizedTy, RuntimeInterface, RuntimeInterfaceBound, RuntimeTy,
        Rvalue, Statement, StatementKind, SwitchKey, SyntheticKind, Terminator, TyTemplate,
        TyTemplateInterface,
    },
    module::{
        BcuModule, FuncKey, LocalClassDecl, LocalEnumDecl, LocalInterfaceDecl, LocalTypeDecl,
    },
    text::{hex_digest, slot_prefix},
};

/// Format a [`BcuModule`] into a deterministic, sigil-free, human-readable text string.
pub fn format_bcu_module(module: &BcuModule) -> String {
    let mut out = String::new();
    let _ = fmt_bcu_module(module, &mut out);
    out
}

/// Write a deterministic, sigil-free, human-readable text view of `module` into `f`.
pub fn fmt_bcu_module(module: &BcuModule, f: &mut impl fmt::Write) -> fmt::Result {
    let renderer = ModuleRenderer::new(module);

    writeln!(
        f,
        "bcu 1 (compiler {}, meta {}) {{",
        module.compiler_version,
        hex_digest(&module.meta_digest)
    )?;

    if !module.dependencies.is_empty() {
        writeln!(f, "  deps {{")?;
        for (index, locator) in module.dependencies.iter().enumerate() {
            let slot = DepSlot::of_dependency_index(index);
            let prefix = slot_prefix(&module.dependencies, slot);
            match locator {
                Locator::Direct { digest, .. } => {
                    writeln!(f, "    {prefix} = direct {}", hex_digest(digest))?;
                }
                Locator::Prelude(_) => {
                    writeln!(f, "    {prefix} = prelude")?;
                }
                Locator::Transitive { digest } => {
                    writeln!(f, "    {prefix} = transitive {}", hex_digest(digest))?;
                }
            }
        }
        writeln!(f, "  }}")?;
    }

    if !module.files.is_empty() {
        writeln!(f, "  files {{")?;
        for (idx, path) in module.files.iter().enumerate() {
            writeln!(f, "    f{idx} = {path:?}")?;
        }
        writeln!(f, "  }}")?;
    }

    if !module.type_defs.is_empty() {
        writeln!(f, "  types {{")?;
        for (id, local_ty) in module.type_defs.iter_locals() {
            let item_path = renderer.type_def_name(id);
            fmt_local_type_decl(&local_ty.decl, &item_path, &renderer, f)?;
        }
        for (_, import_ref) in module.type_defs.iter_imports() {
            writeln!(
                f,
                "    import type {}",
                renderer.wire_name(import_ref.wire_name())
            )?;
        }
        writeln!(f, "  }}")?;
    }

    if !module.globals.is_empty() {
        writeln!(f, "  globals {{")?;
        for (id, local_global) in module.globals.iter_locals() {
            writeln!(
                f,
                "    let {}: {}",
                renderer.global_name(id),
                renderer.render_runtime_ty(&local_global.ty)
            )?;
        }
        for (_, import_ref) in module.globals.iter_imports() {
            writeln!(
                f,
                "    import let {}",
                renderer.wire_name(import_ref.wire_name())
            )?;
        }
        writeln!(f, "  }}")?;
    }

    for rule in &module.impl_rules {
        fmt_impl_rule(rule, &renderer, f)?;
    }

    if !module.global_init_order.is_empty()
        || module.init_func.is_some()
        || module.test_init.is_some()
    {
        writeln!(f, "  init {{")?;
        for &(init_fn, target_global) in &module.global_init_order {
            writeln!(
                f,
                "    global {} = {}",
                renderer.global_name(target_global),
                renderer.func_name(init_fn)
            )?;
        }
        if let Some(init_fn) = module.init_func {
            writeln!(f, "    package = {}", renderer.func_name(init_fn))?;
        }
        if let Some(test_init) = module.test_init {
            writeln!(f, "    tests = {}", renderer.func_name(test_init))?;
        }
        writeln!(f, "  }}")?;
    }

    for (_, import_key) in module.funcs.iter_imports() {
        writeln!(f, "  import fn {}", renderer.func_key_name(import_key))?;
    }

    for (_, local_func) in module.funcs.iter_locals() {
        let name = renderer.func_key_name(&local_func.key);
        fmt_mir_function(f, &name, &local_func.body, &renderer, 2)?;
    }

    writeln!(f, "}}")
}

struct ModuleRenderer<'a> {
    module: &'a BcuModule,
}

impl<'a> ModuleRenderer<'a> {
    fn new(module: &'a BcuModule) -> Self {
        Self { module }
    }

    fn wire_name(&self, wn: &WireName) -> String {
        let mut out = slot_prefix(&self.module.dependencies, wn.slot());
        for segment in wn.namespace() {
            out.push('.');
            out.push_str(segment.as_str());
        }
        out.push('.');
        out.push_str(wn.name().as_str());
        out
    }

    fn root_item_path(namespace: &[Name], name: &Name) -> String {
        let mut out = String::from("root");
        for segment in namespace {
            out.push('.');
            out.push_str(segment.as_str());
        }
        out.push('.');
        out.push_str(name.as_str());
        out
    }

    fn type_def_name(&self, id: TypeDefId) -> String {
        match self.module.type_defs.get(id) {
            Some(TableEntry::Local(local)) => Self::root_item_path(&local.namespace, &local.name),
            Some(TableEntry::Import(import_ref)) => self.wire_name(import_ref.wire_name()),
            None => format!("type_def_{}", id.raw()),
        }
    }

    fn global_name(&self, id: GlobalId) -> String {
        match self.module.globals.get(id) {
            Some(TableEntry::Local(local)) => Self::root_item_path(&local.namespace, &local.name),
            Some(TableEntry::Import(import_ref)) => self.wire_name(import_ref.wire_name()),
            None => format!("global_{}", id.raw()),
        }
    }

    fn func_name(&self, id: FuncId) -> String {
        match self.module.funcs.get(id) {
            Some(TableEntry::Local(local)) => self.func_key_name(&local.key),
            Some(TableEntry::Import(key)) => self.func_key_name(key),
            None => format!("func_{}", id.raw()),
        }
    }

    fn func_key_name(&self, key: &FuncKey) -> String {
        match key {
            FuncKey::Free(wn) => self.wire_name(wn),
            FuncKey::Method { class, name } => {
                format!("{}.{}", self.type_def_name(*class), name.as_str())
            }
            FuncKey::InterfaceDefault { interface, name } => {
                format!(
                    "{}.default.{}",
                    self.type_def_name(*interface),
                    name.as_str()
                )
            }
            FuncKey::ImplMethod {
                slot,
                impl_key,
                name,
            } => {
                let pkg = slot_prefix(&self.module.dependencies, *slot);
                format!(
                    "impl({pkg}, {} as {}).{}",
                    self.render_template(&impl_key.for_ty_pattern),
                    self.render_impl_key_interface(impl_key),
                    name.as_str()
                )
            }
            FuncKey::GlobalInit(global_id) => {
                format!("init_global.{}", self.global_name(*global_id))
            }
            FuncKey::PackageInit => "root.init".to_owned(),
            FuncKey::TestInit => "root.test_init".to_owned(),
        }
    }

    fn inline_callee_name(&self, callee: &InlineCallee) -> String {
        match callee {
            InlineCallee::Func(func_id) => self.func_name(*func_id),
            InlineCallee::Synthetic {
                parent,
                kind,
                ordinal,
            } => {
                let kind_str = match kind {
                    SyntheticKind::Lambda => "lambda",
                    SyntheticKind::Tagged => "tagged",
                };
                format!("{kind_str}({}, {ordinal})", self.inline_callee_name(parent))
            }
        }
    }

    fn render_runtime_ty(&self, ty: &RuntimeTy) -> String {
        Ty::from(ty).render_with(self)
    }

    fn render_realized_ty(&self, ty: &RealizedTy) -> String {
        Ty::from(ty).render_with(self)
    }

    fn render_template(&self, template: &TyTemplate) -> String {
        template.to_display_ty().render_with(self)
    }

    fn render_templates(&self, templates: &[TyTemplate]) -> String {
        templates
            .iter()
            .map(|t| self.render_template(t))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn render_runtime_interface(&self, iface: &RuntimeInterface) -> String {
        Ty::Interface(
            iface.name,
            iface.generics.iter().map(Ty::from).collect(),
            iface
                .associated_types
                .iter()
                .map(|(n, t)| (n.clone(), Ty::from(t)))
                .collect(),
        )
        .render_with(self)
    }

    fn render_template_interface(&self, iface: &TyTemplateInterface) -> String {
        iface.to_template().to_display_ty().render_with(self)
    }

    fn render_bound(&self, bound: &RuntimeInterfaceBound) -> String {
        let iface = TyTemplateInterface {
            name: bound.interface,
            generics: bound.args.clone().into_boxed_slice(),
            associated_types: bound.assoc.clone().into_boxed_slice(),
        };
        self.render_template_interface(&iface)
    }

    fn render_impl_key_interface(&self, key: &ImplKey) -> String {
        let mut out = self.type_def_name(key.interface);
        if !key.interface_args.is_empty() {
            out.push('<');
            out.push_str(&self.render_templates(&key.interface_args));
            out.push('>');
        }
        out
    }

    fn enum_variant_name(&self, enum_ref: TypeDefId, index: u32) -> String {
        let enum_name = self.type_def_name(enum_ref);
        if let Some(local) = self.module.type_defs.get_local(enum_ref)
            && let LocalTypeDecl::Enum(enm) = &local.decl
            && let Some(variant) = enm.variants.get(index as usize)
        {
            return format!("{enum_name}.{}", variant.name.as_str());
        }
        format!("{enum_name}.variant({index})")
    }

    fn callee_layout(&self, callee: &Operand) -> Option<&CallLayout> {
        let func_id = match callee {
            Operand::Constant(
                Constant::Function(func_id) | Constant::GenericFunction { func: func_id, .. },
            ) => *func_id,
            _ => return None,
        };
        self.module
            .funcs
            .get_local(func_id)
            .map(|local| &local.body.layout)
    }
}

impl TyRenderStrategy<TypeDefId> for ModuleRenderer<'_> {
    fn qtn(&self, qtn: &TypeDefId) -> String {
        self.type_def_name(*qtn)
    }

    fn type_var(&self, name: &Name) -> String {
        // `TyTemplate::to_display_ty` encodes `TypeArgRef(n)` as `#n`.
        // Map it to sigil-free `T{n}` so `#` never appears in `.bcu` text.
        if let Some(digits) = name.as_str().strip_prefix('#') {
            format!("T{digits}")
        } else {
            name.as_str().to_owned()
        }
    }
}

fn fmt_local_type_decl(
    decl: &LocalTypeDecl,
    item_path: &str,
    renderer: &ModuleRenderer<'_>,
    f: &mut impl fmt::Write,
) -> fmt::Result {
    match decl {
        LocalTypeDecl::Class(class) => fmt_local_class(class, item_path, renderer, f),
        LocalTypeDecl::Enum(enm) => fmt_local_enum(enm, item_path, f),
        LocalTypeDecl::Interface(iface) => fmt_local_interface(iface, item_path, renderer, f),
        LocalTypeDecl::RecursiveTypeAlias { definition } => {
            writeln!(
                f,
                "    type {item_path} = {}",
                renderer.render_realized_ty(definition)
            )
        }
    }
}

fn fmt_local_class(
    class: &LocalClassDecl,
    item_path: &str,
    renderer: &ModuleRenderer<'_>,
    f: &mut impl fmt::Write,
) -> fmt::Result {
    write!(f, "    class {item_path}")?;
    if class.generic_param_count > 0 {
        write!(f, "<")?;
        for idx in 0..class.generic_param_count {
            if idx > 0 {
                write!(f, ", ")?;
            }
            write!(f, "T{idx}")?;
        }
        write!(f, ">")?;
    }
    let mut flags: Vec<Cow<'static, str>> = Vec::new();
    if class.stream_done {
        flags.push(Cow::Borrowed("stream_done"));
    }
    if class.redact {
        flags.push(Cow::Borrowed("redact"));
    }
    if class.is_panic {
        flags.push(Cow::Borrowed("panic"));
    }
    if let Some(media_kind) = class.media {
        flags.push(Cow::Borrowed(match media_kind {
            baml_type::MediaKind::Image => "media(image)",
            baml_type::MediaKind::Audio => "media(audio)",
            baml_type::MediaKind::Video => "media(video)",
            baml_type::MediaKind::Pdf => "media(pdf)",
            baml_type::MediaKind::Generic => "media(generic)",
        }));
    }
    match class.declared_crossing {
        ClassCrossing::Fields => {}
        ClassCrossing::Opaque => flags.push(Cow::Borrowed("crossing(opaque)")),
        ClassCrossing::Stream => flags.push(Cow::Borrowed("crossing(stream)")),
        ClassCrossing::FunctionSpec => flags.push(Cow::Borrowed("crossing(function_spec)")),
        ClassCrossing::Media(_) => flags.push(Cow::Borrowed("crossing(media)")),
        ClassCrossing::Prompt => flags.push(Cow::Borrowed("crossing(prompt)")),
        ClassCrossing::HostValue => flags.push(Cow::Borrowed("crossing(host_value)")),
    }
    if let Some(kind) = class.rust_type__vm_only {
        flags.push(Cow::Borrowed(kind.spelling().unwrap_or("rust_type")));
    }
    if let Some(rust_meta) = &class.rust {
        match &rust_meta.crate_name {
            Some(crate_name) => flags.push(Cow::Owned(format!("rust({:?})", crate_name.as_str()))),
            None => flags.push(Cow::Borrowed("rust")),
        }
    }
    if !flags.is_empty() {
        write!(f, " [{}]", flags.join(", "))?;
    }
    if class.fields.is_empty() && class.methods.is_empty() && class.cleanup.is_none() {
        return writeln!(f, " {{}}");
    }
    writeln!(f, " {{")?;
    for field in &class.fields {
        write!(
            f,
            "      {}: {}",
            field.name.as_str(),
            renderer.render_template(&field.template)
        )?;
        let mut field_flags = Vec::new();
        if field.skip {
            field_flags.push("skip");
        }
        if field.stream_done {
            field_flags.push("stream_done");
        }
        if field.must_exist {
            field_flags.push("must_exist");
        }
        if field.json_flatten {
            field_flags.push("json_flatten");
        }
        if field.json_fallback {
            field_flags.push("json_fallback");
        }
        if field.json_omit_null {
            field_flags.push("json_omit_null");
        }
        if field.redact {
            field_flags.push("redact");
        }
        if !field_flags.is_empty() {
            write!(f, " [{}]", field_flags.join(", "))?;
        }
        writeln!(f)?;
    }
    for &(ref name, func_id) in &class.methods {
        writeln!(
            f,
            "      method {} = {}",
            name.as_str(),
            renderer.func_name(func_id)
        )?;
    }
    if let Some(cleanup_id) = class.cleanup {
        writeln!(f, "      cleanup = {}", renderer.func_name(cleanup_id))?;
    }
    writeln!(f, "    }}")
}

fn fmt_local_enum(enm: &LocalEnumDecl, item_path: &str, f: &mut impl fmt::Write) -> fmt::Result {
    if enm.variants.is_empty() {
        return writeln!(f, "    enum {item_path} {{}}");
    }
    writeln!(f, "    enum {item_path} {{")?;
    for variant in &enm.variants {
        write!(f, "      {}", variant.name.as_str())?;
        if variant.skip {
            write!(f, " [skip]")?;
        }
        writeln!(f)?;
    }
    writeln!(f, "    }}")
}

fn fmt_local_interface(
    iface: &LocalInterfaceDecl,
    item_path: &str,
    renderer: &ModuleRenderer<'_>,
    f: &mut impl fmt::Write,
) -> fmt::Result {
    if iface.in_class_only {
        writeln!(f, "    //baml:in_class_only")?;
    }
    write!(f, "    interface {item_path}")?;
    if !iface.args.is_empty() {
        write!(f, "<")?;
        for (idx, (param, bounds)) in iface.args.iter().enumerate() {
            if idx > 0 {
                write!(f, ", ")?;
            }
            write!(f, "{}", param.as_str())?;
            if !bounds.is_empty() {
                write!(f, " extends ")?;
                for (b_idx, bound) in bounds.iter().enumerate() {
                    if b_idx > 0 {
                        write!(f, " & ")?;
                    }
                    write!(f, "{}", renderer.render_runtime_interface(bound))?;
                }
            }
        }
        write!(f, ">")?;
    }
    if !iface.requires.is_empty() {
        write!(f, " requires ")?;
        for (idx, req) in iface.requires.iter().enumerate() {
            if idx > 0 {
                write!(f, ", ")?;
            }
            write!(f, "{}", renderer.render_runtime_interface(req))?;
        }
    }
    let empty = iface.assoc.is_empty()
        && iface.fields.is_empty()
        && iface.methods.is_empty()
        && iface.structural_default.is_none();
    if empty {
        return writeln!(f, " {{}}");
    }
    writeln!(f, " {{")?;
    for (name, bound) in &iface.assoc {
        if let Some(bound) = bound {
            writeln!(
                f,
                "      type {} extends {}",
                name.as_str(),
                renderer.render_runtime_interface(bound)
            )?;
        } else {
            writeln!(f, "      type {}", name.as_str())?;
        }
    }
    for field in &iface.fields {
        writeln!(
            f,
            "      {}: {}",
            field.name.as_str(),
            renderer.render_runtime_ty(&field.ty)
        )?;
    }
    for method in &iface.methods {
        write!(f, "      fn {}(", method.name.as_str())?;
        let mut first = true;
        for arg in &method.args {
            if !first {
                write!(f, ", ")?;
            }
            first = false;
            write!(f, "{}", renderer.render_runtime_ty(arg))?;
        }
        for (name, kwarg) in &method.kwargs {
            if !first {
                write!(f, ", ")?;
            }
            first = false;
            write!(
                f,
                "{}?: {}",
                name.as_str(),
                renderer.render_runtime_ty(kwarg)
            )?;
        }
        write!(f, ") -> {}", renderer.render_runtime_ty(&method.returns))?;
        if !matches!(method.errors, RuntimeTy::Never) {
            write!(f, " throws {}", renderer.render_runtime_ty(&method.errors))?;
        }
        if let Some(default_id) = method.default {
            write!(f, " = {}", renderer.func_name(default_id))?;
        }
        writeln!(f)?;
    }
    if let Some((kind, methods)) = &iface.structural_default {
        for (method_name, func_id) in methods {
            writeln!(
                f,
                "      structural_default {}.{} = {}",
                structural_interface_label(*kind),
                method_name,
                renderer.func_name(*func_id)
            )?;
        }
    }
    writeln!(f, "    }}")
}

fn structural_interface_label(kind: StructuralInterface) -> &'static str {
    match kind {
        StructuralInterface::ToString => "to_string",
        StructuralInterface::ToJson => "to_json",
        StructuralInterface::FromJson => "from_json",
        StructuralInterface::Equals => "equals",
        StructuralInterface::Compare => "compare",
    }
}

fn fmt_impl_rule(
    rule: &ImplRule,
    renderer: &ModuleRenderer<'_>,
    f: &mut impl fmt::Write,
) -> fmt::Result {
    write!(f, "  implements")?;
    if rule.generic_arity > 0 {
        write!(f, "<")?;
        for idx in 0..rule.generic_arity {
            if idx > 0 {
                write!(f, ", ")?;
            }
            write!(f, "T{idx}")?;
            if let Some(bounds) = rule.generic_param_bounds.get(idx)
                && !bounds.is_empty()
            {
                write!(f, " extends ")?;
                for (b_idx, bound) in bounds.iter().enumerate() {
                    if b_idx > 0 {
                        write!(f, " & ")?;
                    }
                    write!(f, "{}", renderer.render_bound(bound))?;
                }
            }
        }
        write!(f, ">")?;
    }
    write!(f, " {}", renderer.type_def_name(rule.interface))?;
    if !rule.interface_args.is_empty() {
        write!(f, "<{}>", renderer.render_templates(&rule.interface_args))?;
    }
    write!(f, " for {}", renderer.render_template(&rule.for_ty_pattern))?;
    if rule.interface_assoc.is_empty() && rule.methods.is_empty() && rule.field_links.is_empty() {
        return writeln!(f, " {{}}");
    }
    writeln!(f, " {{")?;
    for (name, ty) in &rule.interface_assoc {
        writeln!(
            f,
            "    type {} = {}",
            name.as_str(),
            renderer.render_template(ty)
        )?;
    }
    if !rule.field_links.is_empty() {
        let links: Vec<String> = rule.field_links.iter().map(u32::to_string).collect();
        writeln!(f, "    field_links [{}]", links.join(", "))?;
    }
    for &(ref name, func_id) in &rule.methods {
        writeln!(
            f,
            "    method {} = {}",
            name.as_str(),
            renderer.func_name(func_id)
        )?;
    }
    writeln!(f, "  }}")
}

fn write_indent(f: &mut impl fmt::Write, spaces: usize) -> fmt::Result {
    for _ in 0..spaces {
        f.write_char(' ')?;
    }
    Ok(())
}

fn fmt_mir_function(
    f: &mut impl fmt::Write,
    display_name: &str,
    func: &MirFunction,
    renderer: &ModuleRenderer<'_>,
    indent: usize,
) -> fmt::Result {
    match &func.kind {
        MirFunctionKind::Builtin {
            kind,
            native_key__vm_only: native_key,
            rust,
        } => {
            let kind_str = match kind {
                BuiltinKind::Io => "io",
                BuiltinKind::Vm => "vm",
                BuiltinKind::Intrinsic => "intrinsic",
                BuiltinKind::Spawn => "spawn",
            };
            write_indent(f, indent)?;
            write!(f, "fn {display_name} = builtin({kind_str})")?;
            if let Some(key) = native_key {
                write!(f, " native({key:?})")?;
            }
            if let Some(rust_meta) = rust {
                let mut parts: Vec<Cow<'static, str>> = Vec::new();
                if let Some(crate_name) = &rust_meta.crate_name {
                    parts.push(Cow::Owned(format!("crate={:?}", crate_name.as_str())));
                }
                if rust_meta.directives.has(baml_base::RustDirective::Async) {
                    parts.push(Cow::Borrowed("async"));
                }
                if rust_meta.directives.has(baml_base::RustDirective::Gc) {
                    parts.push(Cow::Borrowed("gc"));
                }
                write!(f, " rust({})", parts.join(", "))?;
            }
            writeln!(f)
        }
        MirFunctionKind::Bytecode(body) => {
            fmt_bytecode_function(f, display_name, func, body, renderer, indent)
        }
    }
}

fn fmt_bytecode_function(
    f: &mut impl fmt::Write,
    display_name: &str,
    func: &MirFunction,
    body: &MirFunctionBody,
    renderer: &ModuleRenderer<'_>,
    indent: usize,
) -> fmt::Result {
    write_indent(f, indent)?;
    write!(f, "fn {display_name}(")?;
    for i in 1..=func.arity {
        if i > 1 {
            write!(f, ", ")?;
        }
        if i < body.locals.len() {
            let local = &body.locals[i];
            match func.layout.0.get(i - 1) {
                Some(Some(name)) if local.name.is_none() => {
                    write!(f, "{name}: {}", renderer.render_runtime_ty(&local.ty))?;
                }
                _ => write_local_decl_inline(f, Local(i), local, renderer)?,
            }
        } else {
            write!(f, "_{i}: missing")?;
        }
    }
    write!(f, ")")?;
    if !body.locals.is_empty() {
        write!(f, " -> {}", renderer.render_runtime_ty(&body.locals[0].ty))?;
    }
    writeln!(f, " {{")?;

    fmt_body(f, func, body, renderer, indent + 2)?;

    write_indent(f, indent)?;
    writeln!(f, "}}")?;

    for (idx, lambda) in func.lambdas.iter().enumerate() {
        let lambda_name = match lambda.synthetic {
            Some((SyntheticKind::Lambda, ord)) => format!("lambda({display_name}, {ord})"),
            Some((SyntheticKind::Tagged, ord)) => format!("tagged({display_name}, {ord})"),
            None => format!("lambda({display_name}, {idx})"),
        };
        fmt_mir_function(f, &lambda_name, lambda, renderer, indent + 2)?;
    }

    Ok(())
}

fn fmt_body(
    f: &mut impl fmt::Write,
    func: &MirFunction,
    body: &MirFunctionBody,
    renderer: &ModuleRenderer<'_>,
    indent: usize,
) -> fmt::Result {
    for (i, local) in body.locals.iter().enumerate() {
        write_indent(f, indent)?;
        write!(f, "let _{i}: {}", renderer.render_runtime_ty(&local.ty))?;
        if local.maybe_omitted {
            write!(f, " [maybe omitted]")?;
        }
        if let Some(name) = &local.name {
            write!(f, " // {name}")?;
        }
        if i == 0 {
            write!(f, " // return")?;
        } else if i <= func.arity {
            write!(f, " // param")?;
        }
        if local.checked_unknown {
            write!(f, " // checked unknown")?;
        }
        if local.is_captured {
            write!(f, " [captured]")?;
        }
        writeln!(f)?;
    }

    for block in &body.blocks {
        fmt_block(f, func, block, renderer, indent)?;
    }
    Ok(())
}

fn write_local_decl_inline(
    f: &mut impl fmt::Write,
    id: Local,
    decl: &LocalDecl,
    renderer: &ModuleRenderer<'_>,
) -> fmt::Result {
    let ty = renderer.render_runtime_ty(&decl.ty);
    if let Some(name) = &decl.name {
        write!(f, "{name}: {ty}")
    } else {
        write!(f, "{id}: {ty}")
    }
}

fn fmt_block(
    f: &mut impl fmt::Write,
    func: &MirFunction,
    block: &BasicBlock,
    renderer: &ModuleRenderer<'_>,
    indent: usize,
) -> fmt::Result {
    write_indent(f, indent)?;
    write!(f, "{}", block.id)?;
    if let Some(landing) = block.landing {
        write!(
            f,
            " [landing {}, {}]",
            landing.error_local, landing.context_local
        )?;
    }
    if let Some(unwind) = block.unwind {
        write!(f, " [unwind {unwind}]")?;
    }
    if let Some(handling) = block.handling {
        write!(f, " [handling {handling}]")?;
    }
    if block.shielded {
        write!(f, " [shielded]")?;
    }
    if let Some(scope_id) = block.inline {
        let mut chain: Vec<_> = func.inline_scope_chain(scope_id).collect();
        chain.reverse();
        write!(f, " [inlined")?;
        for (depth, scope) in chain.into_iter().enumerate() {
            let name = renderer.inline_callee_name(&scope.callee);
            write!(f, "{}{name}", if depth == 0 { " " } else { " > " })?;
        }
        write!(f, "]")?;
    }
    writeln!(f, ": {{")?;

    for stmt in &block.statements {
        write_indent(f, indent + 2)?;
        fmt_statement(f, stmt, renderer)?;
        writeln!(f)?;
    }

    write_indent(f, indent + 2)?;
    if let Some(term) = &block.terminator {
        fmt_terminator(f, term, renderer)?;
        writeln!(f)?;
    } else {
        writeln!(f, "// unterminated")?;
    }

    write_indent(f, indent)?;
    writeln!(f, "}}")
}

fn fmt_statement(
    f: &mut impl fmt::Write,
    stmt: &Statement,
    renderer: &ModuleRenderer<'_>,
) -> fmt::Result {
    match &stmt.kind {
        StatementKind::Assign { destination, value } => {
            write!(f, "{destination} = ")?;
            fmt_rvalue(f, value, renderer)?;
            write!(f, ";")
        }
        StatementKind::VirtualFieldStore {
            iface,
            receiver,
            field_index,
            field,
            value,
        } => {
            fmt_operand(f, receiver, renderer)?;
            write!(
                f,
                ".{field}[{field_index}] as {} = ",
                renderer.render_template_interface(iface)
            )?;
            fmt_operand(f, value, renderer)?;
            write!(f, ";")
        }
        StatementKind::StoreGlobal { global, value } => {
            write!(f, "store_global {} = ", renderer.global_name(*global))?;
            fmt_operand(f, value, renderer)?;
            write!(f, ";")
        }
        StatementKind::Drop(place) => write!(f, "drop({place});"),
        StatementKind::FreshCell {
            local,
            carry_value: false,
        } => write!(f, "fresh_cell({local});"),
        StatementKind::FreshCell {
            local,
            carry_value: true,
        } => write!(f, "fresh_cell({local}, carry);"),
        StatementKind::Intrinsic { op, args } => {
            let op_str = match op {
                IntrinsicOp::ApplyTraceHook => "apply_trace_hook",
                IntrinsicOp::BuiltinTraceHook(mode) => {
                    let mode_str = match mode {
                        BuiltinTraceHook::Hidden => "hidden",
                        BuiltinTraceHook::Timing => "timing",
                        BuiltinTraceHook::Span => "span",
                        BuiltinTraceHook::Rich => "rich",
                        BuiltinTraceHook::EmptySpan => "empty_span",
                    };
                    return write!(f, "builtin_trace_hook({mode_str});");
                }
                IntrinsicOp::Log(LogLevel::Info) => "log_info",
                IntrinsicOp::Log(LogLevel::Debug) => "log_debug",
                IntrinsicOp::Log(LogLevel::Warn) => "log_warn",
                IntrinsicOp::Log(LogLevel::Error) => "log_error",
                IntrinsicOp::BindType { slot, param } => {
                    // The statement that binds it numbers a scoped parameter.
                    let param = param & !baml_type::SCOPED_PARAM_BIT;
                    write!(f, "bind_type({slot} as {param}")?;
                    for arg in args {
                        write!(f, ", ")?;
                        fmt_operand(f, arg, renderer)?;
                    }
                    return write!(f, ");");
                }
            };
            write!(f, "intrinsic {op_str}(")?;
            for (i, arg) in args.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                fmt_operand(f, arg, renderer)?;
            }
            write!(f, ");")
        }
        StatementKind::Nop => write!(f, "nop;"),
    }
}

fn fmt_terminator(
    f: &mut impl fmt::Write,
    term: &Terminator,
    renderer: &ModuleRenderer<'_>,
) -> fmt::Result {
    match term {
        Terminator::Goto { target } => write!(f, "goto -> {target};"),
        Terminator::Branch {
            condition,
            then_block,
            else_block,
        } => {
            write!(f, "branch ")?;
            fmt_operand(f, condition, renderer)?;
            write!(f, " -> [{then_block}, {else_block}];")
        }
        Terminator::NarrowBind {
            source,
            test,
            destination,
            then_block,
            else_block,
        } => {
            write!(f, "{destination} = narrow_bind ")?;
            fmt_operand(f, source, renderer)?;
            write!(
                f,
                " as {} -> [{then_block}, {else_block}];",
                renderer.render_template(&test.template())
            )
        }
        Terminator::Switch {
            discriminant,
            arms,
            otherwise,
            exhaustive,
            arm_names,
        } => {
            let name_map: HashMap<SwitchKey, &str> =
                arm_names.iter().map(|(k, n)| (*k, n.as_str())).collect();

            write!(f, "switch ")?;
            fmt_operand(f, discriminant, renderer)?;
            write!(f, " [")?;
            for (i, (key, target)) in arms.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                match (name_map.get(key), key) {
                    (Some(name), _) => write!(f, "{name}: {target}")?,
                    (None, SwitchKey::Int(val)) => write!(f, "{val}: {target}")?,
                    (None, SwitchKey::Class(class)) => {
                        write!(f, "{}: {target}", renderer.type_def_name(*class))?;
                    }
                }
            }
            if *exhaustive {
                write!(f, ", otherwise: {otherwise}] (exhaustive);")
            } else {
                write!(f, ", otherwise: {otherwise}];")
            }
        }
        Terminator::Return => write!(f, "return;"),
        Terminator::Call {
            callee,
            args,
            ntypeargs,
            destination,
            target,
            unwind,
            ..
        } => {
            write!(f, "{destination} = call ")?;
            fmt_operand(f, callee, renderer)?;
            if *ntypeargs > 0 {
                write!(f, "<")?;
                for (i, arg) in args.iter().take(*ntypeargs).enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    fmt_operand(f, arg, renderer)?;
                }
                write!(f, ">")?;
            }
            let empty_layout = CallLayout::default();
            let layout = renderer.callee_layout(callee).unwrap_or(&empty_layout);
            write_value_args(f, &args[*ntypeargs..], layout, renderer)?;
            write!(f, " -> [{target}")?;
            if let Some(u) = unwind {
                write!(f, ", unwind: {u}")?;
            }
            write!(f, "];")
        }
        Terminator::CallValue {
            layout,
            callee,
            args,
            destination,
            target,
            unwind,
            ..
        } => {
            write!(f, "{destination} = call_value ")?;
            fmt_operand(f, callee, renderer)?;
            write_value_args(f, args, layout, renderer)?;
            write!(f, " -> [{target}")?;
            if let Some(u) = unwind {
                write!(f, ", unwind: {u}")?;
            }
            write!(f, "];")
        }
        Terminator::VirtualCall {
            iface,
            method,
            args,
            ntypeargs,
            self_arg,
            destination,
            target,
            unwind,
            layout,
            ..
        } => {
            write!(
                f,
                "{destination} = virtual_call {method} as {}",
                renderer.render_template_interface(iface)
            )?;
            if *ntypeargs > 0 {
                write!(f, "<")?;
                for (i, arg) in args.iter().take(*ntypeargs).enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    fmt_operand(f, arg, renderer)?;
                }
                write!(f, ">")?;
            }
            write_value_args(f, &args[*ntypeargs..], layout, renderer)?;
            if *self_arg != 0 {
                write!(f, " self_arg={self_arg}")?;
            }
            write!(f, " -> [{target}")?;
            if let Some(u) = unwind {
                write!(f, ", unwind: {u}")?;
            }
            write!(f, "];")
        }
        Terminator::Unreachable => write!(f, "unreachable;"),
        Terminator::Spawn {
            plan,
            future,
            resume,
        } => {
            write!(f, "{future} = spawn ")?;
            fmt_operand(f, plan, renderer)?;
            write!(f, " -> {resume};")
        }
        Terminator::Await {
            future,
            destination,
            target,
            unwind,
        } => {
            write!(f, "{destination} = await {future} -> [{target}")?;
            if let Some(u) = unwind {
                write!(f, ", unwind: {u}")?;
            }
            write!(f, "];")
        }
        Terminator::Throw { value } => {
            write!(f, "throw ")?;
            fmt_operand(f, value, renderer)?;
            write!(f, ";")
        }
        Terminator::Rethrow { value, context } => {
            write!(f, "rethrow ")?;
            fmt_operand(f, value, renderer)?;
            write!(f, " with ")?;
            fmt_operand(f, context, renderer)?;
            write!(f, ";")
        }
        Terminator::HeapCall {
            op,
            type_args,
            args,
            destination,
            target,
            unwind,
        } => {
            write!(f, "{destination} = do_not_use_heap_call {}", op.name())?;
            if !type_args.is_empty() {
                write!(f, "<")?;
                for (i, ta) in type_args.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    fmt_operand(f, ta, renderer)?;
                }
                write!(f, ">")?;
            }
            write!(f, "(")?;
            for (i, arg) in args.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                fmt_operand(f, arg, renderer)?;
            }
            write!(f, ") -> [{target}")?;
            if let Some(u) = unwind {
                write!(f, ", unwind: {u}")?;
            }
            write!(f, "];")
        }
    }
}

fn write_value_args(
    f: &mut impl fmt::Write,
    values: &[Operand],
    layout: &CallLayout,
    renderer: &ModuleRenderer<'_>,
) -> fmt::Result {
    write!(f, "(")?;
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            write!(f, ", ")?;
        }
        if let Some(Some(name)) = layout.0.get(index) {
            write!(f, "{name}: ")?;
        }
        fmt_operand(f, value, renderer)?;
    }
    write!(f, ")")
}

fn fmt_rvalue(
    f: &mut impl fmt::Write,
    rvalue: &Rvalue,
    renderer: &ModuleRenderer<'_>,
) -> fmt::Result {
    match rvalue {
        Rvalue::TraceHookSettings { with_settings } => {
            write!(f, "trace_hook_settings({with_settings})")
        }
        Rvalue::Use(operand) => fmt_operand(f, operand, renderer),
        Rvalue::Narrow(operand) => {
            write!(f, "narrow ")?;
            fmt_operand(f, operand, renderer)
        }
        Rvalue::Widen(operand) => {
            write!(f, "widen ")?;
            fmt_operand(f, operand, renderer)
        }
        Rvalue::IsOmitted(place) => write!(f, "is_omitted({place})"),
        Rvalue::Take(place) => write!(f, "take({place})"),
        Rvalue::VirtualFieldAccess {
            iface,
            receiver,
            field_index,
            field,
        } => {
            fmt_operand(f, receiver, renderer)?;
            write!(
                f,
                ".{field}[{field_index}] as {}",
                renderer.render_template_interface(iface)
            )
        }
        Rvalue::BinaryOp {
            op,
            kind,
            left,
            right,
        } => {
            match op.typed_name(*kind) {
                Some(name) => write!(f, "{name} ")?,
                None => write!(f, "{kind}_{} ", op.mnemonic())?,
            }
            fmt_operand(f, left, renderer)?;
            write!(f, ", ")?;
            fmt_operand(f, right, renderer)
        }
        Rvalue::UnaryOp { op, operand } => {
            write!(f, "{op} ")?;
            fmt_operand(f, operand, renderer)
        }
        Rvalue::Convert { from, to, operand } => {
            write!(f, "{from}_to_{to} ")?;
            fmt_operand(f, operand, renderer)
        }
        Rvalue::ConcatStrings(parts) => {
            write!(f, "concat(")?;
            for (i, part) in parts.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                fmt_operand(f, part, renderer)?;
            }
            write!(f, ")")
        }
        Rvalue::Array(element_template, elements) => {
            write!(f, "[")?;
            for (i, elem) in elements.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                fmt_operand(f, elem, renderer)?;
            }
            write!(f, "]: {}[]", renderer.render_template(element_template))
        }
        Rvalue::Uint8Array(bytes) => write!(f, "b\"<{} bytes>\"", bytes.len()),
        Rvalue::Map(key_template, value_template, entries) => {
            write!(f, "{{ ")?;
            for (i, (key, value)) in entries.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                fmt_operand(f, key, renderer)?;
                write!(f, ": ")?;
                fmt_operand(f, value, renderer)?;
            }
            write!(
                f,
                " }}: map<{}, {}>",
                renderer.render_template(key_template),
                renderer.render_template(value_template)
            )
        }
        Rvalue::Aggregate { kind, fields } => {
            match kind {
                AggregateKind::Array => write!(f, "array")?,
                AggregateKind::Class {
                    class,
                    type_arg_templates,
                    ..
                } => {
                    write!(f, "{}", renderer.type_def_name(*class))?;
                    if !type_arg_templates.is_empty() {
                        write!(f, "<{}>", renderer.render_templates(type_arg_templates))?;
                    }
                }
                AggregateKind::Tuple { element_templates } => {
                    write!(f, "tuple({})", renderer.render_templates(element_templates))?;
                }
            }
            write!(f, " {{ ")?;
            for (i, field) in fields.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                fmt_operand(f, field, renderer)?;
            }
            write!(f, " }}")
        }
        Rvalue::Discriminant(place) => write!(f, "discriminant({place})"),
        Rvalue::TypeTag(place) => write!(f, "type_tag({place})"),
        Rvalue::Len(place) => write!(f, "len({place})"),
        Rvalue::IsType { operand, test } => {
            write!(f, "is_type(")?;
            fmt_operand(f, operand, renderer)?;
            write!(f, ", {})", renderer.render_template(&test.template()))
        }
        Rvalue::SatisfiesBound { ty, bound } => {
            write!(f, "satisfies_bound(")?;
            fmt_operand(f, ty, renderer)?;
            write!(f, ", {})", renderer.render_template_interface(bound))
        }
        Rvalue::IsTypeTag { operand, tag } => {
            write!(f, "is_type_tag(")?;
            fmt_operand(f, operand, renderer)?;
            write!(f, ", {})", type_tag_name(*tag))
        }
        Rvalue::MakeClosure {
            lambda_idx,
            captures,
            type_arg_templates,
        } => {
            write!(f, "make_closure lambda[{lambda_idx}]")?;
            if !type_arg_templates.is_empty() {
                write!(f, "<{}>", renderer.render_templates(type_arg_templates))?;
            }
            write!(f, "(")?;
            for (i, cap) in captures.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                fmt_operand(f, cap, renderer)?;
            }
            write!(f, ")")
        }
        Rvalue::MakeBoundMethod {
            func,
            receiver,
            frame,
        } => {
            write!(f, "make_bound_method {}", renderer.func_name(*func))?;
            if let BoundFrame::Explicit(templates) = frame {
                write!(f, "<{}>", renderer.render_templates(templates))?;
            }
            write!(f, "(")?;
            fmt_operand(f, receiver, renderer)?;
            write!(f, ")")
        }
        Rvalue::MakeVirtualBoundMethod {
            iface,
            method,
            receiver,
            type_args,
        } => {
            write!(
                f,
                "make_virtual_bound_method {}.{method}",
                renderer.render_template_interface(iface)
            )?;
            if !type_args.is_empty() {
                write!(f, "<{}>", renderer.render_templates(type_args))?;
            }
            write!(f, "(")?;
            fmt_operand(f, receiver, renderer)?;
            write!(f, ")")
        }
        Rvalue::MakeVirtualFunction {
            self_ty,
            iface,
            method,
            type_args,
        } => {
            write!(
                f,
                "make_virtual_function ({} as {}).{method}",
                renderer.render_template(self_ty),
                renderer.render_template_interface(iface)
            )?;
            if !type_args.is_empty() {
                write!(f, "<")?;
                for (index, arg) in type_args.iter().enumerate() {
                    if index > 0 {
                        write!(f, ", ")?;
                    }
                    fmt_operand(f, arg, renderer)?;
                }
                write!(f, ">")?;
            }
            Ok(())
        }
        Rvalue::LoadType { template, .. } => {
            write!(f, "load_type({})", renderer.render_template(template))
        }
        Rvalue::CurrentPackage => f.write_str("current_package"),
        Rvalue::MakeGenericFunction {
            func,
            type_arg_templates,
        } => {
            write!(
                f,
                "make_generic_function {}<{}>",
                renderer.func_name(*func),
                renderer.render_templates(type_arg_templates)
            )
        }
        Rvalue::MakeGenericFunctionFromValue {
            value,
            type_arg_templates,
        } => {
            write!(f, "make_generic_function_from_value(")?;
            fmt_operand(f, value, renderer)?;
            write!(f, ")<{}>", renderer.render_templates(type_arg_templates))
        }
        Rvalue::Heap { op, args } => {
            write!(f, "heap.{}(", op.name())?;
            for (i, arg) in args.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                fmt_operand(f, arg, renderer)?;
            }
            write!(f, ")")
        }
    }
}

fn type_tag_name(tag: i64) -> Cow<'static, str> {
    use baml_type::typetag as t;
    Cow::Borrowed(match tag {
        t::INT => "INT",
        t::STRING => "STRING",
        t::BOOL => "BOOL",
        t::NULL => "NULL",
        t::FLOAT => "FLOAT",
        t::ENUM => "ENUM",
        t::LIST => "LIST",
        t::MAP => "MAP",
        t::FUNCTION => "FUNCTION",
        t::FUTURE => "FUTURE",
        t::TYPE => "TYPE",
        t::UINT8ARRAY => "UINT8ARRAY",
        t::BIGINT => "BIGINT",
        t::PANIC => "PANIC",
        t::TUPLE => "TUPLE",
        other => return Cow::Owned(other.to_string()),
    })
}

fn fmt_operand(
    f: &mut impl fmt::Write,
    operand: &Operand,
    renderer: &ModuleRenderer<'_>,
) -> fmt::Result {
    match operand {
        Operand::Copy(place) => write!(f, "copy {place}"),
        Operand::Move(place) => write!(f, "move {place}"),
        Operand::Constant(c) => fmt_constant(f, c, renderer),
    }
}

fn fmt_constant(
    f: &mut impl fmt::Write,
    constant: &Constant,
    renderer: &ModuleRenderer<'_>,
) -> fmt::Result {
    match constant {
        Constant::Int(n) => write!(f, "const {n}_i64"),
        Constant::Bigint(n) => write!(f, "const {n}n"),
        Constant::Float(n) => write!(f, "const {n}_f64"),
        Constant::String(s) => write!(f, "const {s:?}"),
        Constant::Bool(b) => write!(f, "const {b}"),
        Constant::Null => write!(f, "const null"),
        Constant::OmittedArg => write!(f, "<omitted>"),
        Constant::Function(func) => write!(f, "const fn {}", renderer.func_name(*func)),
        Constant::GlobalItem(global) => write!(f, "const item {}", renderer.global_name(*global)),
        Constant::GlobalInitializer(init_fn) => {
            write!(f, "const init {}", renderer.func_name(*init_fn))
        }
        Constant::GenericFunction { func, type_args } => {
            let args: Vec<String> = type_args
                .iter()
                .map(|ty| renderer.render_realized_ty(ty))
                .collect();
            write!(
                f,
                "const fn {}<{}>",
                renderer.func_name(*func),
                args.join(", ")
            )
        }
        Constant::EnumVariant { enum_ref, index } => {
            write!(f, "const {}", renderer.enum_variant_name(*enum_ref, *index))
        }
    }
}

#[cfg(test)]
mod tests {
    use baml_base::{LangPackage, Name};
    use baml_type::{
        BuiltinKind, CallLayout, ClassCrossing, StructuralInterface, WireName,
        wire::{DepSlot, Locator},
    };
    use num_bigint::BigInt;

    use crate::{
        BcuFileId, BcuModule, BcuSpan, BcuValidationError, COMPILER_VERSION, FuncId, FuncKey,
        GlobalId, GlobalRef, LocalClassDecl, LocalClassField, LocalEnumDecl, LocalEnumVariant,
        LocalFunc, LocalGlobal, LocalInterfaceDecl, LocalInterfaceField, LocalInterfaceMethod,
        LocalTypeDecl, LocalTypeDef, SymbolTable, TypeDefId, TypeDefRef,
        mir::{
            AggregateKind, AllocHeapOp, BasicBlock, BinOp, BlockId, BuiltinTraceHook, CallHeapOp,
            CellId, Constant, FunctionMeta, FunctionOrigin, ImplKey, ImplRule, InlineCallee,
            InlineHeapOp, InlineScope, InlineScopeId, IntrinsicOp, Landing, Local, LocalDecl,
            LogLevel, MirFunction, MirFunctionBody, MirFunctionKind, Operand, OperandKind, Place,
            RealizedTy, RuntimeInterface, RuntimeInterfaceBound, RuntimeSignature, RuntimeTy,
            Rvalue, Statement, StatementKind, SwitchKey, SyntheticKind, Terminator, TyTemplate,
            TyTemplateInterface, TypeTest, UnaryOp,
        },
    };

    fn empty_local(name: Option<&str>, ty: RuntimeTy) -> LocalDecl {
        LocalDecl {
            name: name.map(Name::new),
            ty,
            span: Some(BcuSpan::new(BcuFileId::new(0), 0, 10)),
            scope_span: Some(BcuSpan::new(BcuFileId::new(0), 0, 40)),
            is_captured: false,
            maybe_omitted: false,
            checked_unknown: false,
        }
    }

    fn sample_module() -> BcuModule {
        let mut type_defs = SymbolTable::new();
        let mut globals = SymbolTable::new();
        let mut funcs = SymbolTable::new();

        // Pre-allocate known IDs by pushing locals first, then imports.
        // TypeDefs:
        //   0: local class root.User (with method func 1, cleanup func 2)
        //   1: local enum root.ui.Color
        //   2: local interface root.Show (default func 3, structural_default func 4)
        //   3: local recursive type alias root.Json
        //   4: imported type http.Client (DepSlot(1))
        let user_id = TypeDefId::new(0);
        let color_id = TypeDefId::new(1);
        let show_id = TypeDefId::new(2);
        let json_id = TypeDefId::new(3);
        let http_client_id = TypeDefId::new(4);

        // Funcs:
        //   0: root.main (local bytecode with lambda, CFG, inline scope, constants)
        //   1: root.User.greet (local method)
        //   2: root.User.cleanup (local finalizer)
        //   3: root.Show.default.describe (local interface default)
        //   4: root._equals_default (local builtin with native_key)
        //   5: impl(root, int as root.Show).show (local impl method)
        //   6: init_global.root.ANSWER (local global initializer)
        //   7: root.init (local PackageInit)
        //   8: root.test_init (local TestInit)
        //   9: imported free function http.fetch (DepSlot(1))
        let main_fn = FuncId::new(0);
        let user_greet_fn = FuncId::new(1);
        let user_cleanup_fn = FuncId::new(2);
        let show_default_fn = FuncId::new(3);
        let builtin_eq_fn = FuncId::new(4);
        let impl_show_fn = FuncId::new(5);
        let global_init_fn = FuncId::new(6);
        let pkg_init_fn = FuncId::new(7);
        let test_init_fn = FuncId::new(8);
        let http_fetch_fn = FuncId::new(9);

        // Globals:
        //   0: local global root.ANSWER
        //   1: imported global http.TIMEOUT (DepSlot(1))
        let answer_global = GlobalId::new(0);
        let http_timeout_global = GlobalId::new(1);

        assert_eq!(
            type_defs.push_local(LocalTypeDef {
                namespace: Vec::new(),
                name: Name::new("User"),
                decl: LocalTypeDecl::Class(LocalClassDecl {
                    fields: vec![
                        LocalClassField {
                            name: Name::new("name"),
                            ty: RuntimeTy::String,
                            template: TyTemplate::String,
                            description: Some("Display name".to_owned()),
                            alias: Some("user_name".to_owned()),
                            docstring: Some("User name field".to_owned()),
                            skip: false,
                            stream_done: true,
                            must_exist: true,
                            json_rename: Some("displayName".to_owned()),
                            json_flatten: false,
                            json_fallback: false,
                            json_omit_null: false,
                            redact: true,
                        },
                        LocalClassField {
                            name: Name::new("item"),
                            ty: RuntimeTy::TypeVar(baml_type::ParamTy::new(0, Name::new("T"))),
                            template: TyTemplate::TypeArgRef(0),
                            description: None,
                            alias: None,
                            docstring: None,
                            skip: false,
                            stream_done: false,
                            must_exist: false,
                            json_rename: None,
                            json_flatten: false,
                            json_fallback: false,
                            json_omit_null: true,
                            redact: false,
                        },
                    ],
                    description: Some("A user".to_owned()),
                    alias: None,
                    docstring: Some("User docstring".to_owned()),
                    stream_done: false,
                    redact: false,
                    is_panic: false,
                    declared_crossing: ClassCrossing::Fields,
                    media: None,
                    rust_type__vm_only: None,
                    rust: None,
                    generic_param_count: 1,
                    methods: vec![
                        (Name::new("greet"), user_greet_fn),
                        (Name::new("cleanup"), user_cleanup_fn),
                    ],
                    cleanup: Some(user_cleanup_fn),
                }),
            }),
            user_id
        );

        assert_eq!(
            type_defs.push_local(LocalTypeDef {
                namespace: vec![Name::new("ui")],
                name: Name::new("Color"),
                decl: LocalTypeDecl::Enum(LocalEnumDecl {
                    variants: vec![
                        LocalEnumVariant {
                            name: Name::new("Red"),
                            description: Some("Warm".to_owned()),
                            alias: Some("RED".to_owned()),
                            docstring: None,
                            skip: false,
                            json_rename: Some("red".to_owned()),
                        },
                        LocalEnumVariant {
                            name: Name::new("Blue"),
                            description: None,
                            alias: None,
                            docstring: None,
                            skip: true,
                            json_rename: None,
                        },
                    ],
                    description: Some("Palette".to_owned()),
                    alias: None,
                    docstring: None,
                }),
            }),
            color_id
        );

        assert_eq!(
            type_defs.push_local(LocalTypeDef {
                namespace: Vec::new(),
                name: Name::new("Show"),
                decl: LocalTypeDecl::Interface(LocalInterfaceDecl {
                    args: Vec::new(),
                    requires: Vec::new(),
                    assoc: Vec::new(),
                    in_class_only: false,
                    fields: vec![LocalInterfaceField {
                        name: Name::new("label"),
                        ty: RuntimeTy::String,
                        docstring: Some("Label field".to_owned()),
                    }],
                    methods: vec![
                        LocalInterfaceMethod {
                            name: Name::new("show"),
                            args: Vec::new(),
                            kwargs: Vec::new(),
                            returns: RuntimeTy::String,
                            errors: RuntimeTy::Never,
                            default: None,
                        },
                        LocalInterfaceMethod {
                            name: Name::new("describe"),
                            args: Vec::new(),
                            kwargs: vec![(Name::new("verbose"), RuntimeTy::Bool)],
                            returns: RuntimeTy::String,
                            errors: RuntimeTy::String,
                            default: Some(show_default_fn),
                        },
                    ],
                    structural_default: Some((
                        StructuralInterface::Equals,
                        vec![(Name::new("eq"), builtin_eq_fn)],
                    )),
                }),
            }),
            show_id
        );

        assert_eq!(
            type_defs.push_local(LocalTypeDef {
                namespace: Vec::new(),
                name: Name::new("Json"),
                decl: LocalTypeDecl::RecursiveTypeAlias {
                    definition: RealizedTy::Union(Box::new([
                        RealizedTy::Int,
                        RealizedTy::List(Box::new(RealizedTy::TypeAlias(json_id))),
                    ])),
                },
            }),
            json_id
        );

        assert_eq!(
            type_defs.push_import(TypeDefRef::new(WireName::qualified(
                DepSlot::of_dependency_index(0),
                Vec::new(),
                Name::new("Client"),
            ))),
            http_client_id
        );

        assert_eq!(
            globals.push_local(LocalGlobal {
                namespace: Vec::new(),
                name: Name::new("ANSWER"),
                ty: RuntimeTy::Int,
                span: Some(BcuSpan::new(BcuFileId::new(0), 0, 16)),
            }),
            answer_global
        );
        assert_eq!(
            globals.push_import(GlobalRef::new(WireName::qualified(
                DepSlot::of_dependency_index(0),
                Vec::new(),
                Name::new("TIMEOUT"),
            ))),
            http_timeout_global
        );

        let show_iface_template = TyTemplateInterface {
            name: show_id,
            generics: Box::new([]),
            associated_types: Box::new([]),
        };

        // Child lambda inside `main`.
        let lambda_fn = MirFunction {
            arity: 1,
            span: Some(BcuSpan::new(BcuFileId::new(0), 12, 24)),
            kind: MirFunctionKind::Bytecode(MirFunctionBody {
                blocks: vec![BasicBlock {
                    id: BlockId(0),
                    statements: vec![Statement {
                        kind: StatementKind::Assign {
                            destination: Place::Local(Local(0)),
                            value: Rvalue::BinaryOp {
                                op: BinOp::Add,
                                kind: OperandKind::Int,
                                left: Operand::Copy(Place::Deref(CellId::Capture(0))),
                                right: Operand::Copy(Place::Local(Local(1))),
                            },
                        },
                        span: Some(BcuSpan::new(BcuFileId::new(0), 15, 22)),
                    }],
                    terminator: Some(Terminator::Return),
                    span: None,
                    terminator_span: None,
                    unwind: None,
                    handling: None,
                    landing: None,
                    shielded: false,
                    inline: None,
                }],
                entry: BlockId(0),
                locals: vec![
                    empty_local(None, RuntimeTy::Int),
                    empty_local(Some("delta"), RuntimeTy::Int),
                ],
                captures: vec![Some(RuntimeTy::Int)],
            }),
            lambdas: Vec::new(),
            synthetic: Some((SyntheticKind::Lambda, 0)),
            scoped_type_params: Vec::new(),
            layout: CallLayout::positional(1),
            signature: Some(RuntimeSignature {
                param_names: vec!["delta".to_owned()],
                param_types: vec![TyTemplate::Int],
                param_has_default: vec![false],
                return_type: TyTemplate::Int,
                throws_type: TyTemplate::Never,
                docstring: None,
                display_type_params: Vec::new(),
                type_param_names: Vec::new(),
                generic_param_bounds: Vec::new(),
                display_param_types: vec!["int".to_owned()],
                display_return_type: "int".to_owned(),
            }),
            origin: FunctionOrigin::UserDefined,
            body_meta: None,
            trace_passthrough: false,
            has_trace_hook: false,
            inline_scopes: Vec::new(),
        };

        // Func 0: root.main
        let mut captured_x = empty_local(Some("x"), RuntimeTy::Int);
        captured_x.is_captured = true;
        let main_mir = MirFunction {
            arity: 1,
            span: Some(BcuSpan::new(BcuFileId::new(0), 0, 80)),
            kind: MirFunctionKind::Bytecode(MirFunctionBody {
                blocks: vec![
                    BasicBlock {
                        id: BlockId(0),
                        statements: vec![
                            Statement {
                                kind: StatementKind::FreshCell {
                                    local: Local(1),
                                    carry_value: false,
                                },
                                span: None,
                            },
                            Statement {
                                kind: StatementKind::Assign {
                                    destination: Place::Local(Local(2)),
                                    value: Rvalue::MakeClosure {
                                        lambda_idx: 0,
                                        captures: vec![Operand::Copy(Place::Local(Local(1)))],
                                        type_arg_templates: vec![TyTemplate::TypeArgRef(0)],
                                    },
                                },
                                span: None,
                            },
                            Statement {
                                kind: StatementKind::Assign {
                                    destination: Place::Local(Local(3)),
                                    value: Rvalue::Use(Operand::Constant(Constant::Bigint(
                                        BigInt::from(123_456_789_012_345_i64),
                                    ))),
                                },
                                span: None,
                            },
                            Statement {
                                kind: StatementKind::Assign {
                                    destination: Place::Local(Local(4)),
                                    value: Rvalue::Use(Operand::Constant(Constant::Float(3.5))),
                                },
                                span: None,
                            },
                            Statement {
                                kind: StatementKind::Assign {
                                    destination: Place::Local(Local(5)),
                                    value: Rvalue::Use(Operand::Constant(Constant::EnumVariant {
                                        enum_ref: color_id,
                                        index: 0,
                                    })),
                                },
                                span: None,
                            },
                            Statement {
                                kind: StatementKind::Assign {
                                    destination: Place::Local(Local(6)),
                                    value: Rvalue::VirtualFieldAccess {
                                        iface: show_iface_template,
                                        receiver: Operand::Copy(Place::Local(Local(1))),
                                        field_index: 0,
                                        field: Name::new("label"),
                                    },
                                },
                                span: None,
                            },
                            Statement {
                                kind: StatementKind::Intrinsic {
                                    op: IntrinsicOp::BuiltinTraceHook(BuiltinTraceHook::Span),
                                    args: Vec::new(),
                                },
                                span: None,
                            },
                            Statement {
                                kind: StatementKind::Intrinsic {
                                    op: IntrinsicOp::Log(LogLevel::Info),
                                    args: vec![
                                        Operand::Copy(Place::Local(Local(6))),
                                        Operand::Constant(Constant::Null),
                                    ],
                                },
                                span: None,
                            },
                            Statement {
                                kind: StatementKind::Assign {
                                    destination: Place::Local(Local(7)),
                                    value: Rvalue::UnaryOp {
                                        op: UnaryOp::Neg(OperandKind::Int),
                                        operand: Operand::Constant(Constant::GlobalItem(
                                            answer_global,
                                        )),
                                    },
                                },
                                span: None,
                            },
                            Statement {
                                kind: StatementKind::Assign {
                                    destination: Place::Local(Local(8)),
                                    value: Rvalue::Aggregate {
                                        kind: AggregateKind::Class {
                                            class: user_id,
                                            type_arg_templates: vec![TyTemplate::Int],
                                            finalizable: true,
                                        },
                                        fields: vec![
                                            Operand::Constant(Constant::String("alice".to_owned())),
                                            Operand::Copy(Place::Local(Local(7))),
                                        ],
                                    },
                                },
                                span: None,
                            },
                        ],
                        terminator: Some(Terminator::Call {
                            has_trace: false,
                            callee: Operand::Constant(Constant::GenericFunction {
                                func: http_fetch_fn,
                                type_args: vec![RealizedTy::Class(http_client_id, Box::new([]))],
                            }),
                            args: vec![
                                Operand::Constant(Constant::GlobalItem(http_timeout_global)),
                                Operand::Constant(Constant::OmittedArg),
                            ],
                            ntypeargs: 0,
                            destination: Place::Local(Local(0)),
                            target: BlockId(1),
                            unwind: Some(BlockId(2)),
                        }),
                        span: None,
                        terminator_span: None,
                        unwind: Some(BlockId(2)),
                        handling: None,
                        landing: None,
                        shielded: false,
                        inline: Some(InlineScopeId::new(0)),
                    },
                    BasicBlock {
                        id: BlockId(1),
                        statements: Vec::new(),
                        terminator: Some(Terminator::NarrowBind {
                            source: Operand::Copy(Place::Local(Local(0))),
                            test: TypeTest::Class {
                                class: user_id,
                                args: vec![TyTemplate::TypeArgRef(0)],
                            },
                            destination: Local(8),
                            then_block: BlockId(3),
                            else_block: BlockId(3),
                        }),
                        span: None,
                        terminator_span: None,
                        unwind: None,
                        handling: None,
                        landing: None,
                        shielded: false,
                        inline: None,
                    },
                    BasicBlock {
                        id: BlockId(2),
                        statements: Vec::new(),
                        terminator: Some(Terminator::Rethrow {
                            value: Operand::Copy(Place::Local(Local(9))),
                            context: Operand::Copy(Place::Local(Local(10))),
                        }),
                        span: None,
                        terminator_span: None,
                        unwind: None,
                        handling: Some(BlockId(2)),
                        landing: Some(Landing {
                            error_local: Local(9),
                            context_local: Local(10),
                        }),
                        shielded: true,
                        inline: None,
                    },
                    BasicBlock {
                        id: BlockId(3),
                        statements: Vec::new(),
                        terminator: Some(Terminator::Return),
                        span: None,
                        terminator_span: None,
                        unwind: None,
                        handling: None,
                        landing: None,
                        shielded: false,
                        inline: None,
                    },
                ],
                entry: BlockId(0),
                locals: vec![
                    empty_local(None, RuntimeTy::Int),
                    captured_x,
                    empty_local(Some("closure"), RuntimeTy::Unknown),
                    empty_local(Some("big"), RuntimeTy::Bigint),
                    empty_local(Some("ratio"), RuntimeTy::Float),
                    empty_local(Some("color"), RuntimeTy::Enum(color_id)),
                    empty_local(Some("lbl"), RuntimeTy::String),
                    empty_local(Some("neg"), RuntimeTy::Int),
                    empty_local(
                        Some("user"),
                        RuntimeTy::Class(user_id, Box::new([RuntimeTy::Int])),
                    ),
                    empty_local(Some("err"), RuntimeTy::Unknown),
                    empty_local(Some("ctx"), RuntimeTy::Unknown),
                ],
                captures: Vec::new(),
            }),
            lambdas: vec![lambda_fn],
            synthetic: None,
            scoped_type_params: Vec::new(),
            layout: CallLayout::positional(1),
            signature: Some(RuntimeSignature {
                param_names: vec!["x".to_owned()],
                param_types: vec![TyTemplate::Int],
                param_has_default: vec![false],
                return_type: TyTemplate::Int,
                throws_type: TyTemplate::Never,
                docstring: Some("Entrypoint".to_owned()),
                display_type_params: Vec::new(),
                type_param_names: Vec::new(),
                generic_param_bounds: Vec::new(),
                display_param_types: vec!["int".to_owned()],
                display_return_type: "int".to_owned(),
            }),
            origin: FunctionOrigin::UserDefined,
            body_meta: Some(FunctionMeta::Llm),
            trace_passthrough: false,
            has_trace_hook: false,
            inline_scopes: vec![InlineScope {
                callee: InlineCallee::Func(user_greet_fn),
                call_span: Some(BcuSpan::new(BcuFileId::new(0), 2, 10)),
                parent: None,
            }],
        };

        let trivial_return = |ret_ty: RuntimeTy| MirFunction {
            arity: 0,
            span: Some(BcuSpan::new(BcuFileId::new(0), 0, 5)),
            kind: MirFunctionKind::Bytecode(MirFunctionBody {
                blocks: vec![BasicBlock {
                    id: BlockId(0),
                    statements: Vec::new(),
                    terminator: Some(Terminator::Return),
                    span: None,
                    terminator_span: None,
                    unwind: None,
                    handling: None,
                    landing: None,
                    shielded: false,
                    inline: None,
                }],
                entry: BlockId(0),
                locals: vec![empty_local(None, ret_ty)],
                captures: Vec::new(),
            }),
            lambdas: Vec::new(),
            synthetic: None,
            scoped_type_params: Vec::new(),
            layout: CallLayout::default(),
            signature: None,
            origin: FunctionOrigin::UserDefined,
            body_meta: None,
            trace_passthrough: false,
            has_trace_hook: false,
            inline_scopes: Vec::new(),
        };

        let impl_key = ImplKey {
            interface: show_id,
            for_ty_pattern: TyTemplate::Int,
            interface_args: Vec::new(),
            generic_param_bounds: Vec::new(),
        };

        // Push local functions 0..=8.
        assert_eq!(
            funcs.push_local(LocalFunc {
                key: FuncKey::Free(WireName::own(Vec::new(), Name::new("main"))),
                file: Some(BcuFileId::new(0)),
                body: main_mir,
            }),
            main_fn
        );
        assert_eq!(
            funcs.push_local(LocalFunc {
                key: FuncKey::Method {
                    class: user_id,
                    name: Name::new("greet"),
                },
                file: Some(BcuFileId::new(0)),
                body: trivial_return(RuntimeTy::String),
            }),
            user_greet_fn
        );
        assert_eq!(
            funcs.push_local(LocalFunc {
                key: FuncKey::Method {
                    class: user_id,
                    name: Name::new("cleanup"),
                },
                file: Some(BcuFileId::new(0)),
                body: trivial_return(RuntimeTy::Null),
            }),
            user_cleanup_fn
        );
        assert_eq!(
            funcs.push_local(LocalFunc {
                key: FuncKey::InterfaceDefault {
                    interface: show_id,
                    name: Name::new("describe"),
                },
                file: Some(BcuFileId::new(0)),
                body: trivial_return(RuntimeTy::String),
            }),
            show_default_fn
        );
        assert_eq!(
            funcs.push_local(LocalFunc {
                key: FuncKey::Free(WireName::own(Vec::new(), Name::new("_equals_default"))),
                file: None,
                body: MirFunction {
                    arity: 2,
                    span: None,
                    kind: MirFunctionKind::Builtin {
                        kind: BuiltinKind::Vm,
                        native_key__vm_only: Some("baml._equals_structural_default".to_owned()),
                        rust: None,
                    },
                    lambdas: Vec::new(),
                    synthetic: None,
                    scoped_type_params: Vec::new(),
                    layout: CallLayout::positional(2),
                    signature: None,
                    origin: FunctionOrigin::Builtin,
                    body_meta: None,
                    trace_passthrough: true,
                    has_trace_hook: false,
                    inline_scopes: Vec::new(),
                },
            }),
            builtin_eq_fn
        );
        assert_eq!(
            funcs.push_local(LocalFunc {
                key: FuncKey::ImplMethod {
                    slot: DepSlot::SELF,
                    impl_key: Box::new(impl_key),
                    name: Name::new("show"),
                },
                file: Some(BcuFileId::new(0)),
                body: trivial_return(RuntimeTy::String),
            }),
            impl_show_fn
        );
        assert_eq!(
            funcs.push_local(LocalFunc {
                key: FuncKey::GlobalInit(answer_global),
                file: Some(BcuFileId::new(0)),
                body: MirFunction {
                    arity: 0,
                    span: Some(BcuSpan::new(BcuFileId::new(0), 0, 16)),
                    kind: MirFunctionKind::Bytecode(MirFunctionBody {
                        blocks: vec![BasicBlock {
                            id: BlockId(0),
                            statements: vec![Statement {
                                kind: StatementKind::Assign {
                                    destination: Place::Local(Local(0)),
                                    value: Rvalue::Use(Operand::Constant(Constant::Int(42))),
                                },
                                span: None,
                            }],
                            terminator: Some(Terminator::Return),
                            span: None,
                            terminator_span: None,
                            unwind: None,
                            handling: None,
                            landing: None,
                            shielded: false,
                            inline: None,
                        }],
                        entry: BlockId(0),
                        locals: vec![empty_local(None, RuntimeTy::Int)],
                        captures: Vec::new(),
                    }),
                    lambdas: Vec::new(),
                    synthetic: None,
                    scoped_type_params: Vec::new(),
                    layout: CallLayout::default(),
                    signature: None,
                    origin: FunctionOrigin::Internal,
                    body_meta: None,
                    trace_passthrough: false,
                    has_trace_hook: false,
                    inline_scopes: Vec::new(),
                },
            }),
            global_init_fn
        );
        assert_eq!(
            funcs.push_local(LocalFunc {
                key: FuncKey::PackageInit,
                file: None,
                body: MirFunction {
                    arity: 0,
                    span: None,
                    kind: MirFunctionKind::Bytecode(MirFunctionBody {
                        blocks: vec![
                            BasicBlock {
                                id: BlockId(0),
                                statements: Vec::new(),
                                terminator: Some(Terminator::Call {
                                    has_trace: false,
                                    callee: Operand::Constant(Constant::GlobalInitializer(
                                        global_init_fn,
                                    )),
                                    args: Vec::new(),
                                    ntypeargs: 0,
                                    destination: Place::Local(Local(1)),
                                    target: BlockId(1),
                                    unwind: None,
                                }),
                                span: None,
                                terminator_span: None,
                                unwind: None,
                                handling: None,
                                landing: None,
                                shielded: false,
                                inline: None,
                            },
                            BasicBlock {
                                id: BlockId(1),
                                statements: vec![Statement {
                                    kind: StatementKind::StoreGlobal {
                                        global: answer_global,
                                        value: Operand::Move(Place::Local(Local(1))),
                                    },
                                    span: None,
                                }],
                                terminator: Some(Terminator::Return),
                                span: None,
                                terminator_span: None,
                                unwind: None,
                                handling: None,
                                landing: None,
                                shielded: false,
                                inline: None,
                            },
                        ],
                        entry: BlockId(0),
                        locals: vec![
                            empty_local(None, RuntimeTy::Null),
                            empty_local(None, RuntimeTy::Int),
                        ],
                        captures: Vec::new(),
                    }),
                    lambdas: Vec::new(),
                    synthetic: None,
                    scoped_type_params: Vec::new(),
                    layout: CallLayout::default(),
                    signature: None,
                    origin: FunctionOrigin::Internal,
                    body_meta: None,
                    trace_passthrough: false,
                    has_trace_hook: false,
                    inline_scopes: Vec::new(),
                },
            }),
            pkg_init_fn
        );
        assert_eq!(
            funcs.push_local(LocalFunc {
                key: FuncKey::TestInit,
                file: None,
                body: trivial_return(RuntimeTy::Null),
            }),
            test_init_fn
        );

        // Push imported function 9.
        assert_eq!(
            funcs.push_import(FuncKey::Free(WireName::qualified(
                DepSlot::of_dependency_index(0),
                Vec::new(),
                Name::new("fetch"),
            ))),
            http_fetch_fn
        );

        let impl_rules = vec![ImplRule {
            interface: show_id,
            for_ty_pattern: TyTemplate::Int,
            generic_param_bounds: Vec::new(),
            interface_args: Vec::new(),
            interface_assoc: Vec::new(),
            generic_arity: 0,
            methods: vec![(Name::new("show"), impl_show_fn)],
            field_links: Box::new([]),
        }];

        BcuModule {
            meta_digest: [0xcd; 32],
            compiler_version: COMPILER_VERSION.to_owned(),
            dependencies: vec![
                Locator::Direct {
                    edge: Name::new("http"),
                    digest: [0xab; 32],
                },
                Locator::Prelude(LangPackage::Baml),
                Locator::Transitive { digest: [0xef; 32] },
            ],
            files: vec!["src/main.baml".to_owned()],
            file_line_starts: vec![vec![0]],
            foreign_file_owners: Vec::new(),
            type_defs,
            globals,
            funcs,
            impl_rules,
            global_init_order: vec![(global_init_fn, answer_global)],
            init_func: Some(pkg_init_fn),
            test_init: Some(test_init_fn),
            well_known_types: Vec::new(),
        }
    }

    #[test]
    fn borsh_and_artifact_round_trip() {
        let module = sample_module();
        module.validate(false).expect("sample module is valid");

        let raw = borsh::to_vec(&module).expect("BcuModule serializes with borsh");
        let from_raw =
            borsh::from_slice::<BcuModule>(&raw).expect("BcuModule deserializes from borsh");
        assert_eq!(module, from_raw);

        let artifact = module
            .encode_artifact()
            .expect("BcuModule encodes into artifact");
        let from_artifact =
            BcuModule::decode_artifact(&artifact).expect("BcuModule decodes from artifact");
        assert_eq!(module, from_artifact);

        let artifact_digest =
            baml_artifact::payload_digest(baml_artifact::ArtifactKind::BcuModule, &artifact)
                .expect("artifact payload digest computes");
        assert_eq!(module.payload_digest(), artifact_digest);
    }

    #[test]
    fn payload_digest_is_deterministic_sensitive_and_canonicalizes_nan() {
        let module = sample_module();
        let digest_a = module.payload_digest();
        let digest_b = module.payload_digest();
        assert_eq!(digest_a, digest_b);

        let mut modified = module.clone();
        modified.meta_digest = [0xef; 32];
        assert_ne!(digest_a, modified.payload_digest());

        // Changing a transitive dependency's digest must change both payload and semantic digests.
        let mut modified_transitive = module.clone();
        if let Locator::Transitive { digest, .. } = &mut modified_transitive.dependencies[2] {
            *digest = [0x42; 32];
        } else {
            panic!("expected transitive locator at index 2");
        }
        assert_ne!(digest_a, modified_transitive.payload_digest());
        assert_ne!(
            module.semantic_digest(),
            modified_transitive.semantic_digest()
        );

        // Different NaN bit patterns must serialize and digest identically.
        let mut nan_a = module.clone();
        let mut nan_b = module;
        let set_float = |m: &mut BcuModule, val: f64| {
            let MirFunctionKind::Bytecode(body) = &mut m.funcs.locals_mut()[0].body.kind else {
                panic!("expected bytecode");
            };
            body.blocks[0].statements[3].kind = StatementKind::Assign {
                destination: Place::Local(Local(4)),
                value: Rvalue::Use(Operand::Constant(Constant::Float(val))),
            };
        };
        set_float(&mut nan_a, f64::from_bits(0x7FF8_0000_0000_0001));
        set_float(&mut nan_b, f64::from_bits(0xFFF8_DEAD_BEEF_0002));
        assert_eq!(nan_a.payload_digest(), nan_b.payload_digest());

        let encoded = nan_a.encode_artifact().expect("NaN encodes cleanly");
        let decoded = BcuModule::decode_artifact(&encoded).expect("NaN decodes cleanly");
        let MirFunctionKind::Bytecode(body) = &decoded.funcs.locals()[0].body.kind else {
            panic!("expected bytecode");
        };
        let StatementKind::Assign {
            value: Rvalue::Use(Operand::Constant(Constant::Float(v))),
            ..
        } = &body.blocks[0].statements[3].kind
        else {
            panic!("expected float constant");
        };
        assert!(v.is_nan());
    }

    #[test]
    fn validate_enforces_bounds_and_self_import_policy() {
        // 1. Out-of-bounds TypeDefId in an impl rule.
        let mut bad_ty = sample_module();
        bad_ty.impl_rules[0].interface = TypeDefId::new(999);
        assert!(matches!(
            bad_ty.validate(false),
            Err(BcuValidationError::TypeDefOutOfBounds { id: 999, .. })
        ));

        // 2. Out-of-bounds GlobalId in global_init_order.
        let mut bad_global = sample_module();
        bad_global.global_init_order[0].1 = GlobalId::new(77);
        assert!(matches!(
            bad_global.validate(false),
            Err(BcuValidationError::GlobalOutOfBounds { id: 77, .. })
        ));

        // 3. Out-of-bounds FuncId in init_func.
        let mut bad_func = sample_module();
        bad_func.init_func = Some(FuncId::new(88));
        assert!(matches!(
            bad_func.validate(false),
            Err(BcuValidationError::FuncOutOfBounds { id: 88, .. })
        ));

        // 3b. Invalid file_line_starts (empty, non-zero first, non-ascending).
        let mut bad_starts = sample_module();
        bad_starts.file_line_starts[0] = vec![];
        assert!(matches!(
            bad_starts.validate(false),
            Err(BcuValidationError::InvalidFileLineStarts { file_idx: 0 })
        ));
        bad_starts.file_line_starts[0] = vec![1, 5];
        assert!(matches!(
            bad_starts.validate(false),
            Err(BcuValidationError::InvalidFileLineStarts { file_idx: 0 })
        ));
        bad_starts.file_line_starts[0] = vec![0, 5, 5];
        assert!(matches!(
            bad_starts.validate(false),
            Err(BcuValidationError::InvalidFileLineStarts { file_idx: 0 })
        ));

        // 4. Non-local FuncId in init_func (index 9 is an import).
        let mut imported_init = sample_module();
        imported_init.init_func = Some(FuncId::new(9));
        assert!(matches!(
            imported_init.validate(false),
            Err(BcuValidationError::FuncNotLocal { id: 9, .. })
        ));

        // 5. Invalid span (start > end).
        let mut bad_span = sample_module();
        bad_span.globals.locals_mut()[0].span = Some(BcuSpan::new(BcuFileId::new(0), 20, 10));
        assert!(matches!(
            bad_span.validate(false),
            Err(BcuValidationError::InvalidSpanRange {
                start: 20,
                end: 10,
                ..
            })
        ));

        // 6. Cyclic inline_scopes.
        let mut cyclic = sample_module();
        cyclic.funcs.locals_mut()[0]
            .body
            .inline_scopes
            .push(InlineScope {
                callee: InlineCallee::Func(FuncId::new(1)),
                call_span: None,
                parent: Some(InlineScopeId::new(0)),
            });
        cyclic.funcs.locals_mut()[0].body.inline_scopes[0].parent = Some(InlineScopeId::new(1));
        assert!(matches!(
            cyclic.validate(false),
            Err(BcuValidationError::InlineScopeCycle { .. })
        ));

        // 7. Imported DepSlot::SELF rejected for packages (false), accepted for Session (true).
        let mut session_mod = sample_module();
        session_mod
            .type_defs
            .push_import(TypeDefRef::new(WireName::own(
                Vec::new(),
                Name::new("PrevSessionClass"),
            )));
        session_mod
            .globals
            .push_import(GlobalRef::new(WireName::own(
                Vec::new(),
                Name::new("PREV_SESSION_VAL"),
            )));
        session_mod.funcs.push_import(FuncKey::Free(WireName::own(
            Vec::new(),
            Name::new("prev_session_fn"),
        )));
        session_mod.init_func = None;

        assert!(matches!(
            session_mod.validate(false),
            Err(BcuValidationError::SelfImportNotAllowed { .. })
        ));
        session_mod
            .validate(true)
            .expect("Session submission may import DepSlot::SELF");

        // 8. PackageInit / TestInit cannot appear in imports even for sessions.
        let mut bad_import_key = session_mod;
        bad_import_key.funcs.push_import(FuncKey::PackageInit);
        assert!(matches!(
            bad_import_key.validate(true),
            Err(BcuValidationError::InvalidImportedFuncKey {
                kind: "PackageInit",
                ..
            })
        ));

        // 9. Constant::Function rejects GlobalInit keys; Constant::GlobalInitializer requires GlobalInit.
        let mut bad_fn_const = sample_module();
        let init_fn_id = bad_fn_const.global_init_order[0].0;
        let pkg_init_id = bad_fn_const.init_func.expect("sample has init_func");
        if let MirFunctionKind::Bytecode(body) = &mut bad_fn_const.funcs.locals_mut()
            [pkg_init_id.as_usize()]
        .body
        .kind
            && let Some(Terminator::Call { callee, .. }) = &mut body.blocks[0].terminator
        {
            *callee = Operand::Constant(Constant::Function(init_fn_id));
        }
        assert!(matches!(
            bad_fn_const.validate(false),
            Err(BcuValidationError::InvalidConstantFuncKind { .. })
        ));

        let mut bad_init_const = sample_module();
        let pkg_init_id = bad_init_const.init_func.expect("sample has init_func");
        if let MirFunctionKind::Bytecode(body) = &mut bad_init_const.funcs.locals_mut()
            [pkg_init_id.as_usize()]
        .body
        .kind
            && let Some(Terminator::Call { callee, .. }) = &mut body.blocks[0].terminator
        {
            *callee = Operand::Constant(Constant::GlobalInitializer(FuncId::new(0)));
        }
        assert!(matches!(
            bad_init_const.validate(false),
            Err(BcuValidationError::InvalidConstantFuncKind { .. })
        ));
    }

    /// Heap-op arity is a linked-program check: a module with a wrong-arity
    /// heap op validates, and the same body fails `validate_local_tables`.
    #[test]
    fn heap_arity_is_checked_for_linked_programs_only() {
        let wrong_rvalue: fn(&mut MirFunctionBody) = |body| {
            let op = InlineHeapOp::Alloc(AllocHeapOp::ArrayFilled);
            body.blocks[0].statements[3].kind = StatementKind::Assign {
                destination: Place::Local(Local(4)),
                value: Rvalue::Heap {
                    op,
                    args: vec![Operand::Constant(Constant::Null); op.value_arity() + 1],
                },
            };
        };
        let wrong_call: fn(&mut MirFunctionBody) = |body| {
            let op = CallHeapOp::all().next().expect("a call heap op exists");
            body.blocks[0].terminator = Some(Terminator::HeapCall {
                op,
                type_args: vec![Operand::Constant(Constant::Null); op.type_arity() + 1],
                args: vec![Operand::Constant(Constant::Null); op.value_arity()],
                destination: Place::Local(Local(4)),
                target: BlockId(0),
                unwind: None,
            });
        };
        for (name, corrupt) in [
            ("Rvalue::Heap", wrong_rvalue),
            ("Terminator::HeapCall", wrong_call),
        ] {
            let mut module = sample_module();
            let MirFunctionKind::Bytecode(body) = &mut module.funcs.locals_mut()[0].body.kind
            else {
                panic!("expected bytecode");
            };
            corrupt(body);
            module
                .validate(false)
                .unwrap_or_else(|err| panic!("{name}: module validation checks no arity: {err}"));
            let linked =
                crate::validate_local_tables(&module, [], [], [&module.funcs.locals()[0]], []);
            assert!(
                matches!(linked, Err(BcuValidationError::HeapArity { .. })),
                "{name}: {linked:?}"
            );
        }
    }

    #[test]
    fn text_formatter_is_sigil_free_and_deterministic() {
        let module = sample_module();
        let rendered = module.format_text();
        assert_eq!(rendered, module.to_string());

        // Enforce the strict zero-sigil contract across the entire rendered `.bcu`.
        assert!(
            !rendered.contains('@'),
            "unexpected '@' sigil in .bcu text:\n{rendered}"
        );
        assert!(
            !rendered.contains("::"),
            "unexpected '::' sigil in .bcu text:\n{rendered}"
        );
        assert!(
            !rendered.contains('#'),
            "unexpected '#' sigil in .bcu text:\n{rendered}"
        );

        // Verify key headers, sections, and MIR constructs appear cleanly.
        assert!(rendered.starts_with(&format!(
            "bcu 1 (compiler {COMPILER_VERSION}, meta {}) {{\n",
            "cd".repeat(32)
        )));
        assert!(rendered.contains("  deps {\n"));
        assert!(rendered.contains("    http = direct "));
        assert!(rendered.contains("    baml = prelude\n"));
        assert!(rendered.contains(&format!("    dep_3 = transitive {}\n", "ef".repeat(32))));
        assert!(rendered.contains("  files {\n    f0 = \"src/main.baml\"\n  }\n"));
        assert!(rendered.contains("    class root.User<T0> {\n"));
        assert!(rendered.contains("      cleanup = root.User.cleanup\n"));
        assert!(rendered.contains("    enum root.ui.Color {\n"));
        assert!(rendered.contains("    interface root.Show {\n"));
        assert!(rendered.contains("      structural_default equals.eq = root._equals_default\n"));
        assert!(rendered.contains("    type root.Json = int | root.Json[]\n"));
        assert!(rendered.contains("    import type http.Client\n"));
        assert!(
            rendered.contains(
                "  globals {\n    let root.ANSWER: int\n    import let http.TIMEOUT\n  }\n"
            )
        );
        assert!(rendered.contains("  implements root.Show for int {\n"));
        assert!(rendered.contains("  init {\n    global root.ANSWER = init_global.root.ANSWER\n    package = root.init\n    tests = root.test_init\n  }\n"));
        assert!(rendered.contains("  import fn http.fetch\n"));
        assert!(rendered.contains("  fn root.main(x: int) -> int {\n"));
        assert!(rendered.contains("make_closure lambda[0]<T0>(copy _1)"));
        assert!(rendered.contains("const 123456789012345n"));
        assert!(rendered.contains("const 3.5_f64"));
        assert!(rendered.contains("const root.ui.Color.Red"));
        assert!(rendered.contains("copy _1.label[0] as root.Show"));
        assert!(rendered.contains("builtin_trace_hook(span);"));
        assert!(rendered.contains("narrow_bind copy _0 as root.User<T0> -> [bb3, bb3];"));
        assert!(rendered.contains(
            "fn root._equals_default = builtin(vm) native(\"baml._equals_structural_default\")"
        ));
        assert!(rendered.contains("fn lambda(root.main, 0)(delta: int) -> int {\n"));
        assert!(rendered.contains("store_global root.ANSWER = move _1;"));
    }

    #[test]
    fn symbol_table_partition_and_helpers_work() {
        let mut table: SymbolTable<crate::TypeDef, &str, &str> = SymbolTable::new();
        let l0 = table.push_local("LocalA");
        let l1 = table.push_local("LocalB");
        let i0 = table.push_import("ImportX");

        assert_eq!(table.local_len(), 2);
        assert_eq!(table.import_len(), 1);
        assert_eq!(table.len(), 3);
        assert!(table.is_local(l0));
        assert!(table.is_local(l1));
        assert!(!table.is_local(i0));
        assert!(table.is_import(i0));
        assert_eq!(table.get_local(l1), Some(&"LocalB"));
        assert_eq!(table.get_local(i0), None);
        assert_eq!(table.get_import(i0), Some(&"ImportX"));
        assert_eq!(table.get_import(l0), None);

        // Verify TypeDefId is zero-cost 4-byte Borsh.
        let encoded = borsh::to_vec(&i0).expect("Id serializes");
        assert_eq!(encoded, 2u32.to_le_bytes());
        assert_eq!(borsh::from_slice::<TypeDefId>(&encoded).unwrap(), i0);
        assert_eq!(size_of::<TypeDefId>(), size_of::<u32>());
    }

    #[test]
    fn impl_rule_key_matches_fields() {
        let bound = RuntimeInterfaceBound {
            interface: TypeDefId::new(2),
            args: vec![TyTemplate::TypeArgRef(0)],
            assoc: vec![(Name::new("Item"), TyTemplate::Int)],
        };
        let rule = ImplRule {
            interface: TypeDefId::new(2),
            for_ty_pattern: TyTemplate::List(Box::new(TyTemplate::TypeArgRef(0))),
            generic_param_bounds: vec![vec![bound.clone()]],
            interface_args: vec![TyTemplate::String],
            interface_assoc: vec![(Name::new("Item"), TyTemplate::Int)],
            generic_arity: 1,
            methods: vec![(Name::new("show"), FuncId::new(0))],
            field_links: Box::new([0, 1]),
        };
        assert_eq!(
            rule.key(),
            ImplKey {
                interface: TypeDefId::new(2),
                for_ty_pattern: TyTemplate::List(Box::new(TyTemplate::TypeArgRef(0))),
                interface_args: vec![TyTemplate::String],
                generic_param_bounds: vec![vec![bound]],
            }
        );
        // RuntimeInterface sanity check with TypeDefId head.
        let _ri = RuntimeInterface::new(TypeDefId::new(2), Box::new([]), Box::new([]));
        let _sw = SwitchKey::Class(TypeDefId::new(0));
    }

    #[test]
    fn rust_native_metadata_borsh_and_text_roundtrip() {
        use baml_base::{RustDirective, RustDirectives};

        use crate::{COMPILER_VERSION, RustClassMeta, RustFnMeta};

        let mut module = BcuModule {
            meta_digest: [0xAB; 32],
            compiler_version: COMPILER_VERSION.to_owned(),
            dependencies: Vec::new(),
            files: Vec::new(),
            file_line_starts: Vec::new(),
            foreign_file_owners: Vec::new(),
            type_defs: SymbolTable::new(),
            globals: SymbolTable::new(),
            funcs: SymbolTable::new(),
            impl_rules: Vec::new(),
            global_init_order: Vec::new(),
            init_func: None,
            test_init: None,
            well_known_types: Vec::new(),
        };

        module.type_defs.push_local(LocalTypeDef {
            namespace: Vec::new(),
            name: Name::new("HttpResponse"),
            decl: LocalTypeDecl::Class(LocalClassDecl {
                fields: Vec::new(),
                description: None,
                alias: None,
                docstring: None,
                stream_done: false,
                redact: false,
                is_panic: false,
                declared_crossing: ClassCrossing::Opaque,
                media: None,
                rust_type__vm_only: Some(baml_base::RustPayloadKind::Foreign),
                rust: Some(RustClassMeta {
                    crate_name: Some(Name::new("http")),
                }),
                generic_param_count: 0,
                methods: Vec::new(),
                cleanup: None,
            }),
        });
        module.type_defs.push_local(LocalTypeDef {
            namespace: Vec::new(),
            name: Name::new("BareRustClass"),
            decl: LocalTypeDecl::Class(LocalClassDecl {
                fields: Vec::new(),
                description: None,
                alias: None,
                docstring: None,
                stream_done: false,
                redact: false,
                is_panic: false,
                declared_crossing: ClassCrossing::Opaque,
                media: None,
                rust_type__vm_only: Some(baml_base::RustPayloadKind::Foreign),
                rust: Some(RustClassMeta { crate_name: None }),
                generic_param_count: 0,
                methods: Vec::new(),
                cleanup: None,
            }),
        });

        let make_builtin = |name: &str,
                            kind: BuiltinKind,
                            native_key: Option<&str>,
                            rust: Option<RustFnMeta>| LocalFunc {
            key: FuncKey::Free(WireName::own(Vec::new(), Name::new(name))),
            file: None,
            body: MirFunction {
                arity: 0,
                span: None,
                kind: MirFunctionKind::Builtin {
                    kind,
                    native_key__vm_only: native_key.map(str::to_owned),
                    rust,
                },
                lambdas: Vec::new(),
                synthetic: None,
                scoped_type_params: Vec::new(),
                layout: CallLayout::positional(0),
                signature: None,
                origin: FunctionOrigin::Builtin,
                body_meta: None,
                trace_passthrough: false,
                has_trace_hook: false,
                inline_scopes: Vec::new(),
            },
        };

        module.funcs.push_local(make_builtin(
            "http_get",
            BuiltinKind::Io,
            Some("root.http_get"),
            Some(RustFnMeta {
                crate_name: Some(Name::new("http")),
                directives: RustDirectives::NONE.with(RustDirective::Async),
            }),
        ));
        module.funcs.push_local(make_builtin(
            "gc_async_fn",
            BuiltinKind::Vm,
            Some("root.gc_async_fn"),
            Some(RustFnMeta {
                crate_name: None,
                directives: RustDirectives::NONE
                    .with(RustDirective::Async)
                    .with(RustDirective::Gc),
            }),
        ));
        module.funcs.push_local(make_builtin(
            "bare_rust_fn",
            BuiltinKind::Vm,
            Some("root.bare_rust_fn"),
            Some(RustFnMeta {
                crate_name: None,
                directives: RustDirectives::NONE,
            }),
        ));
        module
            .funcs
            .push_local(make_builtin("type_of", BuiltinKind::Intrinsic, None, None));

        let bytes = module.encode_artifact().expect("encode BcuModule");
        let decoded = BcuModule::decode_artifact(&bytes).expect("decode BcuModule");
        assert_eq!(module, decoded);

        let rendered = decoded.format_text();
        assert!(
            rendered
                .contains("class root.HttpResponse [crossing(opaque), rust_type, rust(\"http\")]"),
            "missing HttpResponse rust metadata:\n{rendered}"
        );
        assert!(
            rendered.contains("class root.BareRustClass [crossing(opaque), rust_type, rust]"),
            "missing BareRustClass rust metadata:\n{rendered}"
        );
        assert!(
            rendered.contains(
                "fn root.http_get = builtin(io) native(\"root.http_get\") rust(crate=\"http\", async)"
            ),
            "missing http_get rust metadata:\n{rendered}"
        );
        assert!(
            rendered.contains(
                "fn root.gc_async_fn = builtin(vm) native(\"root.gc_async_fn\") rust(async, gc)"
            ),
            "missing gc_async_fn rust metadata:\n{rendered}"
        );
        assert!(
            rendered.contains(
                "fn root.bare_rust_fn = builtin(vm) native(\"root.bare_rust_fn\") rust()"
            ),
            "missing bare_rust_fn rust metadata:\n{rendered}"
        );
        assert!(
            rendered.contains("fn root.type_of = builtin(intrinsic)\n"),
            "intrinsic should not print rust(...) metadata:\n{rendered}"
        );
    }
}
