//! Human-readable MIR pretty printer.
//!
//! Outputs MIR in a format similar to Rust's MIR dumps:
//!
//! ```text
//! fn example(x: int) -> string {
//!     let _0: string;
//!     let _1: int;
//!
//!     bb0: {
//!         _2 = _1 > const 0;
//!         branch _2 -> bb1, bb2;
//!     }
//!
//!     bb1: {
//!         _0 = const "positive";
//!         goto -> bb3;
//!     }
//!     ...
//! }
//! ```

use std::fmt::{self, Write};

use baml_compiler2_hir_ty::render::Viewpoint;

use crate::{
    AggregateKind, BasicBlock, BcuLookup, BuiltinKind, Constant, DeclRuntimeTy, InlineCallee,
    InlineScope, IntrinsicOp, Local, LocalDecl, LogLevel, MirFunction, MirFunctionBody,
    MirFunctionKind, Operand, Place, ResolvedFunc, RuntimeTy, Rvalue, Statement, StatementKind,
    SwitchKey, SyntheticKind, Terminator, TyTemplate, TyTemplateInterface, TypeDefId,
};

/// MIR's heads are module-local [`TypeDefId`]s; a dump resolves them to
/// [`baml_type::DeclName`] via [`BcuLookup`] and names them canonically
/// ([`Viewpoint::wire_head`]). The one place a MIR type becomes text.
struct Names<'a, 'db, L: BcuLookup<'db> + ?Sized> {
    viewpoint: Viewpoint<'db>,
    lookup: &'a L,
}

impl<'a, 'db, L: BcuLookup<'db> + ?Sized> Names<'a, 'db, L> {
    fn of(lookup: &'a L) -> Self {
        Self {
            viewpoint: Viewpoint::canonical(lookup.db()),
            lookup,
        }
    }

    fn head(&self, id: TypeDefId) -> baml_type::TypeName {
        let decl = self
            .lookup
            .resolve_type_def(id)
            .unwrap_or_else(|| panic!("unresolved TypeDefId({})", id.raw()));
        self.viewpoint.wire_head(&decl)
    }

    fn ty(&self, ty: &RuntimeTy) -> baml_type::RuntimeTy {
        ty.map_heads(&mut |id| self.head(*id))
    }

    fn realized(&self, ty: &crate::RealizedTy) -> baml_type::RealizedTy {
        ty.map_heads(&mut |id| self.head(*id))
    }

    fn template(&self, template: &TyTemplate) -> baml_type::TyTemplate {
        template.map_heads(&mut |id| self.head(*id))
    }

    fn templates(&self, templates: &[TyTemplate]) -> String {
        templates
            .iter()
            .map(|template| self.template(template).to_string())
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn interface(&self, interface: &TyTemplateInterface) -> baml_type::TyTemplateInterface {
        baml_type::TyTemplateInterface {
            name: self.head(interface.name),
            generics: interface
                .generics
                .iter()
                .map(|generic| self.template(generic))
                .collect(),
            associated_types: interface
                .associated_types
                .iter()
                .map(|(name, binding)| (name.clone(), self.template(binding)))
                .collect(),
        }
    }
}

/// Pretty print a MIR function.
pub fn display_function<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    callee: &InlineCallee,
    func: &MirFunction,
) -> String {
    let mut output = String::new();
    let _ = write_function(&mut output, lookup, callee, func);
    output
}

/// Write a MIR function to a formatter.
pub fn write_function<'db>(
    f: &mut impl Write,
    lookup: &(impl BcuLookup<'db> + ?Sized),
    callee: &InlineCallee,
    func: &MirFunction,
) -> fmt::Result {
    match &func.kind {
        MirFunctionKind::Builtin { kind, .. } => {
            let kind_str = match kind {
                BuiltinKind::Io => "io",
                BuiltinKind::Vm => "vm",
                BuiltinKind::Intrinsic => "intrinsic",
                BuiltinKind::Spawn => "spawn",
            };
            writeln!(
                f,
                "fn {} = builtin({kind_str})",
                lookup.inline_callee_display_name(callee)
            )
        }
        MirFunctionKind::Bytecode(body) => write_bytecode_function(f, lookup, callee, func, body),
    }
}

/// Write the bytecode body of a MIR function.
fn write_bytecode_function<'db>(
    f: &mut impl Write,
    lookup: &(impl BcuLookup<'db> + ?Sized),
    callee: &InlineCallee,
    func: &MirFunction,
    body: &MirFunctionBody,
) -> fmt::Result {
    // Function header
    write!(f, "fn {}(", lookup.inline_callee_display_name(callee))?;

    // Parameters (_1 through _arity)
    for i in 1..=func.arity {
        if i > 1 {
            write!(f, ", ")?;
        }
        // Guard against missing locals in error recovery cases
        if i < body.locals.len() {
            let local = &body.locals[i];
            // A defaulted parameter's name is its slot's; the body reads it
            // from another local.
            match func.layout.0.get(i - 1) {
                Some(Some(name)) if local.name.is_none() => {
                    write!(f, "{name}: {}", Names::of(lookup).ty(&local.ty))?;
                }
                _ => write_local_decl_inline(f, lookup, Local(i), local)?,
            }
        } else {
            write!(f, "_{i}: <missing>")?;
        }
    }

    // Return type from _0
    write!(f, ")")?;
    if !body.locals.is_empty() {
        let ret = &body.locals[0];
        write!(f, " -> {}", Names::of(lookup).ty(&ret.ty))?;
    }
    writeln!(f, " {{")?;
    write_body(f, lookup, body, &func.inline_scopes, func.arity)?;
    writeln!(f, "}}")?;

    // Recursively display child lambda functions, labeled by index.
    for (idx, lambda) in func.lambdas.iter().enumerate() {
        writeln!(f)?;
        writeln!(f, "// lambda[{idx}]")?;
        let (kind, ordinal) = lambda
            .synthetic
            .unwrap_or((SyntheticKind::Lambda, u32::try_from(idx).unwrap_or(0)));
        let lambda_callee = InlineCallee::synthetic(callee.clone(), kind, ordinal);
        write_function(f, lookup, &lambda_callee, lambda)?;
    }

    Ok(())
}

/// Pretty print a function body on its own: its locals and blocks, without
/// the signature header.
pub fn display_body<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    body: &MirFunctionBody,
    inline_scopes: &[InlineScope],
    arity: usize,
) -> String {
    let mut output = String::new();
    let _ = write_body(&mut output, lookup, body, inline_scopes, arity);
    output
}

/// Write a body's locals and blocks.
fn write_body<'db>(
    f: &mut impl Write,
    lookup: &(impl BcuLookup<'db> + ?Sized),
    body: &MirFunctionBody,
    inline_scopes: &[InlineScope],
    arity: usize,
) -> fmt::Result {
    writeln!(f, "    // Locals:")?;
    for (i, local) in body.locals.iter().enumerate() {
        write!(f, "    let _{i}: {}", Names::of(lookup).ty(&local.ty))?;
        if local.maybe_omitted {
            write!(f, " [maybe omitted]")?;
        }
        if let Some(name) = &local.name {
            write!(f, " // {name}")?;
        }
        if i == 0 {
            write!(f, " // return")?;
        } else if i <= arity {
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
    writeln!(f)?;

    for (i, block) in body.blocks.iter().enumerate() {
        write_block(f, lookup, body, inline_scopes, block)?;
        if i + 1 < body.blocks.len() {
            writeln!(f)?;
        }
    }
    Ok(())
}

fn write_local_decl_inline<'db>(
    f: &mut impl Write,
    lookup: &(impl BcuLookup<'db> + ?Sized),
    id: Local,
    decl: &LocalDecl,
) -> fmt::Result {
    let ty = Names::of(lookup).ty(&decl.ty);
    if let Some(name) = &decl.name {
        write!(f, "{name}: {ty}")
    } else {
        write!(f, "{id}: {ty}")
    }
}

/// The types a value changes between, after the instruction that changes it:
/// `// unknown -> int`. A side no declaration types is `?`.
fn write_type_change<'db>(
    f: &mut impl Write,
    lookup: &(impl BcuLookup<'db> + ?Sized),
    body: &MirFunctionBody,
    source: &Operand,
    destination: &Place,
) -> fmt::Result {
    let declared = body.declared();
    let viewpoint = Viewpoint::canonical(lookup.db());
    let name = |ty: Option<DeclRuntimeTy>| {
        ty.map_or_else(
            || "?".to_string(),
            |ty| {
                ty.map_heads(&mut |decl| viewpoint.wire_head(decl))
                    .to_string()
            },
        )
    };
    write!(
        f,
        " // {} -> {}",
        name(crate::dispatch::operand_ty(lookup, declared, source)),
        name(crate::dispatch::place_ty(lookup, declared, destination)),
    )
}

fn write_block<'db>(
    f: &mut impl Write,
    lookup: &(impl BcuLookup<'db> + ?Sized),
    body: &MirFunctionBody,
    inline_scopes: &[InlineScope],
    block: &BasicBlock,
) -> fmt::Result {
    write!(f, "    {}", block.id)?;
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
        // Outermost call first, as a stack trace reads.
        let mut chain: Vec<_> = crate::inline_scope_chain(inline_scopes, scope_id).collect();
        chain.reverse();
        write!(f, " [inlined")?;
        for (depth, scope) in chain.into_iter().enumerate() {
            let name = lookup.inline_callee_display_name(&scope.callee);
            write!(f, "{}{name}", if depth == 0 { " " } else { " > " })?;
        }
        write!(f, "]")?;
    }
    writeln!(f, ": {{")?;

    for stmt in &block.statements {
        write!(f, "        ")?;
        write_statement(f, lookup, stmt)?;
        if let StatementKind::Assign {
            destination,
            value: Rvalue::Narrow(source) | Rvalue::Widen(source),
        } = &stmt.kind
        {
            write_type_change(f, lookup, body, source, destination)?;
        }
        writeln!(f)?;
    }

    if let Some(term) = &block.terminator {
        write!(f, "        ")?;
        write_terminator(f, lookup, term)?;
        if let Terminator::NarrowBind {
            source,
            destination,
            ..
        } = term
        {
            write_type_change(f, lookup, body, source, &Place::Local(*destination))?;
        }
        writeln!(f)?;
    } else {
        writeln!(f, "        // unterminated")?;
    }

    writeln!(f, "    }}")?;
    Ok(())
}

fn write_statement<'db>(
    f: &mut impl Write,
    lookup: &(impl BcuLookup<'db> + ?Sized),
    stmt: &Statement,
) -> fmt::Result {
    match &stmt.kind {
        StatementKind::Assign { destination, value } => {
            write!(f, "{destination} = ")?;
            write_rvalue(f, lookup, value)?;
            write!(f, ";")
        }
        StatementKind::VirtualFieldStore {
            iface,
            receiver,
            field_index,
            field,
            value,
        } => {
            write_operand(f, lookup, receiver)?;
            write!(
                f,
                ".{field}#{field_index} as {} = ",
                Names::of(lookup).interface(iface)
            )?;
            write_operand(f, lookup, value)?;
            write!(f, ";")
        }
        StatementKind::StoreGlobal { global, value } => {
            let name = lookup
                .resolve_global(*global)
                .map(|g| crate::lower::global_display_name(lookup.db(), g))
                .unwrap_or_else(|| format!("<unresolved_global_{}>", global.raw()));
            write!(f, "store_global {name} = ")?;
            write_operand(f, lookup, value)?;
            write!(f, ";")
        }
        StatementKind::Drop(place) => {
            write!(f, "drop({place});")
        }
        StatementKind::FreshCell {
            local,
            carry_value: false,
        } => {
            write!(f, "fresh_cell({local});")
        }
        StatementKind::FreshCell {
            local,
            carry_value: true,
        } => {
            write!(f, "fresh_cell({local}, carry);")
        }
        StatementKind::Intrinsic { op, args } => {
            let op_str = match op {
                IntrinsicOp::ApplyTraceHook => "apply_trace_hook",
                IntrinsicOp::BuiltinTraceHook(mode) => {
                    return write!(f, "builtin_trace_hook({mode:?});");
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
                        write_operand(f, lookup, arg)?;
                    }
                    return write!(f, ");");
                }
            };
            write!(f, "intrinsic {op_str}(")?;
            for (i, arg) in args.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                write_operand(f, lookup, arg)?;
            }
            write!(f, ");")
        }
        StatementKind::Nop => {
            write!(f, "nop;")
        }
    }
}

fn write_terminator<'db>(
    f: &mut impl Write,
    lookup: &(impl BcuLookup<'db> + ?Sized),
    term: &Terminator,
) -> fmt::Result {
    let db = lookup.db();
    match term {
        Terminator::Goto { target } => {
            write!(f, "goto -> {target};")
        }
        Terminator::Branch {
            condition,
            then_block,
            else_block,
        } => {
            write!(f, "branch ")?;
            write_operand(f, lookup, condition)?;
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
            write_operand(f, lookup, source)?;
            write!(
                f,
                " as {:?} -> [{then_block}, {else_block}];",
                Names::of(lookup).template(&test.template())
            )
        }
        Terminator::Switch {
            discriminant,
            arms,
            otherwise,
            exhaustive,
            arm_names,
        } => {
            // Build name lookup for symbolic display
            let name_map: std::collections::HashMap<SwitchKey, &str> =
                arm_names.iter().map(|(k, n)| (*k, n.as_str())).collect();

            write!(f, "switch ")?;
            write_operand(f, lookup, discriminant)?;
            write!(f, " [")?;
            for (i, (key, target)) in arms.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                match (name_map.get(key), key) {
                    (Some(name), _) => write!(f, "{name}: {target}")?,
                    (None, SwitchKey::Int(val)) => write!(f, "{val}: {target}")?,
                    (None, SwitchKey::Class(class)) => {
                        let name = lookup
                            .resolve_class(*class)
                            .map(|c| crate::class_display_name(db, c))
                            .unwrap_or_else(|| format!("<unresolved_class_{}>", class.raw()));
                        write!(f, "{name}: {target}")?;
                    }
                }
            }
            if *exhaustive {
                write!(f, ", otherwise: {otherwise}] (exhaustive);")
            } else {
                write!(f, ", otherwise: {otherwise}];")
            }
        }
        Terminator::Return => {
            write!(f, "return;")
        }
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
            write_operand(f, lookup, callee)?;
            if *ntypeargs > 0 {
                write!(f, "<")?;
                for (i, arg) in args.iter().take(*ntypeargs).enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write_operand(f, lookup, arg)?;
                }
                write!(f, ">")?;
            }
            let layout = match callee {
                Operand::Constant(
                    Constant::Function(func) | Constant::GenericFunction { func, .. },
                ) => lookup
                    .resolve_function_ref(*func)
                    .map(|f| crate::function_layout(db, f))
                    .unwrap_or_default(),
                _ => baml_type::CallLayout::default(),
            };
            write_value_args(f, lookup, &args[*ntypeargs..], &layout)?;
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
            write_operand(f, lookup, callee)?;
            write_value_args(f, lookup, args, layout)?;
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
                Names::of(lookup).interface(iface)
            )?;
            if *ntypeargs > 0 {
                write!(f, "<")?;
                for (i, arg) in args.iter().take(*ntypeargs).enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write_operand(f, lookup, arg)?;
                }
                write!(f, ">")?;
            }
            write_value_args(f, lookup, &args[*ntypeargs..], layout)?;
            // The receiver position is the norm; only a dispatch elsewhere
            // is worth a word.
            if *self_arg != 0 {
                write!(f, " self_arg={self_arg}")?;
            }
            write!(f, " -> [{target}")?;
            if let Some(u) = unwind {
                write!(f, ", unwind: {u}")?;
            }
            write!(f, "];")
        }
        Terminator::Unreachable => {
            write!(f, "unreachable;")
        }
        Terminator::Spawn {
            plan,
            future,
            resume,
        } => {
            write!(f, "{future} = spawn ")?;
            write_operand(f, lookup, plan)?;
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
            write_operand(f, lookup, value)?;
            write!(f, ";")
        }
        Terminator::Rethrow { value, context } => {
            write!(f, "rethrow ")?;
            write_operand(f, lookup, value)?;
            write!(f, " with ")?;
            write_operand(f, lookup, context)?;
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
                    write_operand(f, lookup, ta)?;
                }
                write!(f, ">")?;
            }
            write!(f, "(")?;
            for (i, arg) in args.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                write_operand(f, lookup, arg)?;
            }
            write!(f, ") -> [{target}")?;
            if let Some(u) = unwind {
                write!(f, ", unwind: {u}")?;
            }
            write!(f, "];")
        }
    }
}

/// A call's value arguments in parentheses, each one in a named slot of
/// `layout` written `name: value`. Operands past the layout (a trace
/// attachment, an I/O function's trailing type arguments) are positional.
fn write_value_args<'db>(
    f: &mut impl Write,
    lookup: &(impl BcuLookup<'db> + ?Sized),
    values: &[Operand],
    layout: &baml_type::CallLayout,
) -> fmt::Result {
    write!(f, "(")?;
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            write!(f, ", ")?;
        }
        if let Some(Some(name)) = layout.0.get(index) {
            write!(f, "{name}: ")?;
        }
        write_operand(f, lookup, value)?;
    }
    write!(f, ")")
}

fn write_rvalue<'db>(
    f: &mut impl Write,
    lookup: &(impl BcuLookup<'db> + ?Sized),
    rvalue: &Rvalue,
) -> fmt::Result {
    let db = lookup.db();
    match rvalue {
        Rvalue::TraceHookSettings { with_settings } => {
            write!(f, "trace_hook_settings({with_settings})")
        }
        Rvalue::Use(operand) => write_operand(f, lookup, operand),
        Rvalue::Narrow(operand) => {
            write!(f, "narrow ")?;
            write_operand(f, lookup, operand)
        }
        Rvalue::Widen(operand) => {
            write!(f, "widen ")?;
            write_operand(f, lookup, operand)
        }
        Rvalue::IsOmitted(place) => write!(f, "is_omitted({place})"),
        Rvalue::Take(place) => write!(f, "take({place})"),
        Rvalue::VirtualFieldAccess {
            iface,
            receiver,
            field_index,
            field,
        } => {
            write_operand(f, lookup, receiver)?;
            write!(
                f,
                ".{field}#{field_index} as {}",
                Names::of(lookup).interface(iface)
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
                None => write!(f, "{kind}_{op:?} ")?,
            }
            write_operand(f, lookup, left)?;
            write!(f, ", ")?;
            write_operand(f, lookup, right)
        }
        Rvalue::UnaryOp { op, operand } => {
            write!(f, "{op} ")?;
            write_operand(f, lookup, operand)
        }
        Rvalue::Convert { from, to, operand } => {
            write!(f, "{from}_to_{to} ")?;
            write_operand(f, lookup, operand)
        }
        Rvalue::ConcatStrings(parts) => {
            write!(f, "concat(")?;
            for (i, part) in parts.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                write_operand(f, lookup, part)?;
            }
            write!(f, ")")
        }
        Rvalue::Array(element_template, elements) => {
            write!(f, "[")?;
            for (i, elem) in elements.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                write_operand(f, lookup, elem)?;
            }
            // Show the emitted element-type template so MIR snapshots can catch a
            // wrong array element type (not just the later bytecode `load_type`).
            write!(f, "]: {}[]", Names::of(lookup).template(element_template))
        }
        Rvalue::Uint8Array(bytes) => write!(f, "b\"<{} bytes>\"", bytes.len()),
        Rvalue::Map(key_template, value_template, entries) => {
            write!(f, "{{ ")?;
            for (i, (key, value)) in entries.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                write_operand(f, lookup, key)?;
                write!(f, ": ")?;
                write_operand(f, lookup, value)?;
            }
            write!(
                f,
                " }}: map<{}, {}>",
                Names::of(lookup).template(key_template),
                Names::of(lookup).template(value_template)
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
                    let name = lookup
                        .resolve_class(*class)
                        .map(|c| crate::lower::class_display_name(db, c))
                        .unwrap_or_else(|| format!("<unresolved_class_{}>", class.raw()));
                    write!(f, "{name}")?;
                    if !type_arg_templates.is_empty() {
                        write!(f, "<{}>", Names::of(lookup).templates(type_arg_templates))?;
                    }
                }
                AggregateKind::Tuple { element_templates } => {
                    write!(
                        f,
                        "tuple({})",
                        Names::of(lookup).templates(element_templates)
                    )?;
                }
            }
            write!(f, " {{ ")?;
            for (i, field) in fields.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                write_operand(f, lookup, field)?;
            }
            write!(f, " }}")
        }
        Rvalue::Discriminant(place) => {
            write!(f, "discriminant({place})")
        }
        Rvalue::TypeTag(place) => {
            write!(f, "type_tag({place})")
        }
        Rvalue::Len(place) => {
            write!(f, "len({place})")
        }
        Rvalue::IsType { operand, test } => {
            write!(f, "is_type(")?;
            write_operand(f, lookup, operand)?;
            write!(f, ", {})", Names::of(lookup).template(&test.template()))
        }
        Rvalue::SatisfiesBound { ty, bound } => {
            write!(f, "satisfies_bound(")?;
            write_operand(f, lookup, ty)?;
            write!(f, ", {})", Names::of(lookup).interface(bound))
        }
        Rvalue::IsTypeTag { operand, tag } => {
            write!(f, "is_type_tag(")?;
            write_operand(f, lookup, operand)?;
            write!(f, ", {})", type_tag_name(*tag))
        }
        Rvalue::MakeClosure {
            lambda_idx,
            captures,
            type_arg_templates,
        } => {
            write!(f, "make_closure lambda[{lambda_idx}]")?;
            if !type_arg_templates.is_empty() {
                write!(f, "<{} type_args>", type_arg_templates.len())?;
            }
            write!(f, "(")?;
            for (i, cap) in captures.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                write_operand(f, lookup, cap)?;
            }
            write!(f, ")")
        }
        Rvalue::MakeBoundMethod {
            func,
            receiver,
            frame,
        } => {
            write!(f, "make_bound_method {}", lookup.func_display_name(*func))?;
            if let crate::BoundFrame::Explicit(type_arg_templates) = frame {
                write!(f, "<{}>", Names::of(lookup).templates(type_arg_templates))?;
            }
            write!(f, "(")?;
            write_operand(f, lookup, receiver)?;
            write!(f, ")")
        }
        Rvalue::MakeVirtualBoundMethod {
            iface,
            method,
            receiver,
            type_args,
        } => {
            let names = Names::of(lookup);
            write!(
                f,
                "make_virtual_bound_method {}.{method}",
                names.interface(iface)
            )?;
            if !type_args.is_empty() {
                write!(f, "<{}>", names.templates(type_args))?;
            }
            write!(f, "(")?;
            write_operand(f, lookup, receiver)?;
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
                Names::of(lookup).template(self_ty),
                Names::of(lookup).interface(iface)
            )?;
            if !type_args.is_empty() {
                write!(f, "<")?;
                for (index, arg) in type_args.iter().enumerate() {
                    if index > 0 {
                        write!(f, ", ")?;
                    }
                    write_operand(f, lookup, arg)?;
                }
                write!(f, ">")?;
            }
            Ok(())
        }
        Rvalue::LoadType { template, .. } => {
            write!(f, "load_type({})", Names::of(lookup).template(template))
        }
        Rvalue::CurrentPackage => f.write_str("current_package"),
        Rvalue::MakeGenericFunction {
            func,
            type_arg_templates,
        } => {
            write!(
                f,
                "make_generic_function {}<{}>",
                lookup.func_display_name(*func),
                Names::of(lookup).templates(type_arg_templates)
            )
        }
        Rvalue::MakeGenericFunctionFromValue {
            value,
            type_arg_templates,
        } => {
            write!(f, "make_generic_function_from_value(")?;
            write_operand(f, lookup, value)?;
            write!(f, ")<{}>", Names::of(lookup).templates(type_arg_templates))
        }
        Rvalue::Heap { op, args } => {
            write!(f, "heap.{}(", op.name())?;
            for (i, arg) in args.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                write_operand(f, lookup, arg)?;
            }
            write!(f, ")")
        }
    }
}

/// Symbolic name for a `baml_type::typetag` constant in `is_type_tag` renders.
/// Class tags (`CLASS_BASE + n`) and anything unrecognized print numerically.
/// The full tag set is named for robustness, though the only MIR producer
/// today (`emit_is_type_tag_branch`) emits `LIST`/`MAP`.
fn type_tag_name(tag: i64) -> std::borrow::Cow<'static, str> {
    use baml_type::typetag as t;
    std::borrow::Cow::Borrowed(match tag {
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
        other => return std::borrow::Cow::Owned(other.to_string()),
    })
}

fn write_operand<'db>(
    f: &mut impl Write,
    lookup: &(impl BcuLookup<'db> + ?Sized),
    operand: &Operand,
) -> fmt::Result {
    match operand {
        Operand::Copy(place) => write!(f, "copy {place}"),
        Operand::Move(place) => write!(f, "move {place}"),
        Operand::Constant(c) => write_constant(f, lookup, c),
    }
}

fn write_constant<'db>(
    f: &mut impl Write,
    lookup: &(impl BcuLookup<'db> + ?Sized),
    constant: &Constant,
) -> fmt::Result {
    let db = lookup.db();
    match constant {
        Constant::Int(n) => write!(f, "const {n}_i64"),
        Constant::Bigint(n) => write!(f, "const {n}n"),
        Constant::Float(n) => write!(f, "const {n}_f64"),
        Constant::String(s) => write!(f, "const {s:?}"),
        Constant::Bool(b) => write!(f, "const {b}"),
        Constant::Null => write!(f, "const null"),
        Constant::OmittedArg => write!(f, "<omitted>"),
        Constant::Function(func) => {
            write!(f, "const fn {}", lookup.func_display_name(*func))
        }
        Constant::GlobalItem(binding) => {
            let name = lookup
                .resolve_global(*binding)
                .map(|g| crate::lower::global_display_name(db, g))
                .unwrap_or_else(|| format!("<unresolved_global_{}>", binding.raw()));
            write!(f, "const item {name}")
        }
        Constant::GlobalInitializer(func_id) => {
            let name = match lookup.resolve_func(*func_id) {
                Some(ResolvedFunc::GlobalInit(g)) => crate::lower::global_display_name(db, g),
                _ => lookup.func_display_name(*func_id),
            };
            write!(f, "const init {name}")
        }
        Constant::GenericFunction { func, type_args } => {
            let spelling = Names::of(lookup);
            let args: Vec<String> = type_args
                .iter()
                .map(|ty| spelling.realized(ty).to_string())
                .collect();
            write!(
                f,
                "const fn {}<{}>",
                lookup.func_display_name(*func),
                args.join(", ")
            )
        }
        Constant::EnumVariant { enum_ref, index } => {
            if let Some(resolved_enum) = lookup.resolve_enum(*enum_ref) {
                let variants = baml_compiler2_hir_ty::layout::enum_variants(db, resolved_enum);
                let variant = variants
                    .get(usize::try_from(*index).expect("u32 fits usize"))
                    .map_or_else(|| format!("#{index}"), ToString::to_string);
                write!(
                    f,
                    "const {}.{variant}",
                    crate::lower::enum_display_name(db, resolved_enum)
                )
            } else {
                write!(f, "const <unresolved_enum_{}>.#{index}", enum_ref.raw())
            }
        }
    }
}
