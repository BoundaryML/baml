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
    AggregateKind, BasicBlock, BuiltinKind, Constant, IntrinsicOp, Local, LocalDecl, LogLevel,
    MirFunction, MirFunctionBody, MirFunctionKind, Operand, RuntimeTy, Rvalue, Statement,
    StatementKind, SwitchKey, Terminator, TyTemplate, TyTemplateInterface,
};

/// MIR's heads are identities; a dump names them canonically
/// ([`Viewpoint::wire_head`]). The one place a MIR type becomes text.
struct Names<'a>(Viewpoint<'a>);

impl<'a> Names<'a> {
    fn of(db: &'a dyn crate::Db) -> Self {
        Self(Viewpoint::canonical(db))
    }

    fn ty(&self, ty: &RuntimeTy) -> baml_type::RuntimeTy {
        ty.map_heads(&mut |decl| self.0.wire_head(decl))
    }

    fn template(&self, template: &TyTemplate) -> baml_type::TyTemplate {
        template.map_heads(&mut |decl| self.0.wire_head(decl))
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
            name: self.0.wire_head(&interface.name),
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
pub fn display_function(db: &dyn crate::Db, func: &MirFunction<'_>) -> String {
    let mut output = String::new();
    let _ = write_function(&mut output, db, func);
    output
}

/// Write a MIR function to a formatter.
pub fn write_function(
    f: &mut impl Write,
    db: &dyn crate::Db,
    func: &MirFunction<'_>,
) -> fmt::Result {
    match &func.kind {
        MirFunctionKind::Builtin(kind) => {
            let kind_str = match kind {
                BuiltinKind::Io => "io",
                BuiltinKind::Vm => "vm",
                BuiltinKind::Intrinsic => "intrinsic",
                BuiltinKind::AwaitAny => "await_any",
                BuiltinKind::Spawn => "spawn",
            };
            writeln!(
                f,
                "fn {} = builtin({kind_str})",
                func.identity.display_name(db)
            )
        }
        MirFunctionKind::Bytecode(body) => write_bytecode_function(f, db, func, body),
    }
}

/// Write the bytecode body of a MIR function.
fn write_bytecode_function(
    f: &mut impl Write,
    db: &dyn crate::Db,
    func: &MirFunction<'_>,
    body: &MirFunctionBody<'_>,
) -> fmt::Result {
    // Function header
    write!(f, "fn {}(", func.identity.display_name(db))?;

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
                    write!(f, "{name}: {}", Names::of(db).ty(&local.ty))?;
                }
                _ => write_local_decl_inline(f, db, Local(i), local)?,
            }
        } else {
            write!(f, "_{i}: <missing>")?;
        }
    }

    // Return type from _0
    write!(f, ")")?;
    if !body.locals.is_empty() {
        let ret = &body.locals[0];
        write!(f, " -> {}", Names::of(db).ty(&ret.ty))?;
    }
    writeln!(f, " {{")?;
    write_body(f, db, body, func.arity)?;
    writeln!(f, "}}")?;

    // Recursively display child lambda functions, labeled by index.
    for (idx, lambda) in func.lambdas.iter().enumerate() {
        writeln!(f)?;
        writeln!(f, "// lambda[{idx}]")?;
        write_function(f, db, lambda)?;
    }

    Ok(())
}

/// Pretty print a function body on its own: its locals and blocks, without
/// the signature header.
pub fn display_body(db: &dyn crate::Db, body: &MirFunctionBody<'_>, arity: usize) -> String {
    let mut output = String::new();
    let _ = write_body(&mut output, db, body, arity);
    output
}

/// Write a body's locals and blocks.
fn write_body(
    f: &mut impl Write,
    db: &dyn crate::Db,
    body: &MirFunctionBody<'_>,
    arity: usize,
) -> fmt::Result {
    writeln!(f, "    // Locals:")?;
    for (i, local) in body.locals.iter().enumerate() {
        write!(f, "    let _{i}: {}", Names::of(db).ty(&local.ty))?;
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
        write_block(f, db, block)?;
        if i + 1 < body.blocks.len() {
            writeln!(f)?;
        }
    }
    Ok(())
}

fn write_local_decl_inline(
    f: &mut impl Write,
    db: &dyn crate::Db,
    id: Local,
    decl: &LocalDecl,
) -> fmt::Result {
    let ty = Names::of(db).ty(&decl.ty);
    if let Some(name) = &decl.name {
        write!(f, "{name}: {ty}")
    } else {
        write!(f, "{id}: {ty}")
    }
}

fn write_block(f: &mut impl Write, db: &dyn crate::Db, block: &BasicBlock<'_>) -> fmt::Result {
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
    if let Some(scope) = &block.inline {
        // Outermost call first, as a stack trace reads.
        let mut chain: Vec<_> = scope.chain().collect();
        chain.reverse();
        write!(f, " [inlined")?;
        for (depth, scope) in chain.into_iter().enumerate() {
            let name = scope.callee.display_name(db);
            write!(f, "{}{name}", if depth == 0 { " " } else { " > " })?;
        }
        write!(f, "]")?;
    }
    writeln!(f, ": {{")?;

    for stmt in &block.statements {
        write!(f, "        ")?;
        write_statement(f, db, stmt)?;
        writeln!(f)?;
    }

    if let Some(term) = &block.terminator {
        write!(f, "        ")?;
        write_terminator(f, db, term)?;
        writeln!(f)?;
    } else {
        writeln!(f, "        // unterminated")?;
    }

    writeln!(f, "    }}")?;
    Ok(())
}

fn write_statement(f: &mut impl Write, db: &dyn crate::Db, stmt: &Statement<'_>) -> fmt::Result {
    match &stmt.kind {
        StatementKind::Assign { destination, value } => {
            write!(f, "{destination} = ")?;
            write_rvalue(f, db, value)?;
            write!(f, ";")
        }
        StatementKind::VirtualFieldStore {
            iface,
            receiver,
            field_index,
            field,
            value,
        } => {
            write_operand(f, db, receiver)?;
            write!(
                f,
                ".{field}#{field_index} as {} = ",
                Names::of(db).interface(iface)
            )?;
            write_operand(f, db, value)?;
            write!(f, ";")
        }
        StatementKind::StoreGlobal { global, value } => {
            write!(
                f,
                "store_global {} = ",
                crate::lower::global_display_name(db, *global)
            )?;
            write_operand(f, db, value)?;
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
                IntrinsicOp::BindType(slot) => {
                    write!(f, "bind_type({slot}")?;
                    for arg in args {
                        write!(f, ", ")?;
                        write_operand(f, db, arg)?;
                    }
                    return write!(f, ");");
                }
            };
            write!(f, "intrinsic {op_str}(")?;
            for (i, arg) in args.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                write_operand(f, db, arg)?;
            }
            write!(f, ");")
        }
        StatementKind::Nop => {
            write!(f, "nop;")
        }
    }
}

fn write_terminator(f: &mut impl Write, db: &dyn crate::Db, term: &Terminator<'_>) -> fmt::Result {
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
            write_operand(f, db, condition)?;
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
            write_operand(f, db, source)?;
            write!(
                f,
                " as {:?} -> [{then_block}, {else_block}];",
                Names::of(db).template(&test.template(db))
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
            let name_map: std::collections::HashMap<SwitchKey<'_>, &str> =
                arm_names.iter().map(|(k, n)| (*k, n.as_str())).collect();

            write!(f, "switch ")?;
            write_operand(f, db, discriminant)?;
            write!(f, " [")?;
            for (i, (key, target)) in arms.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                match (name_map.get(key), key) {
                    (Some(name), _) => write!(f, "{name}: {target}")?,
                    (None, SwitchKey::Int(val)) => write!(f, "{val}: {target}")?,
                    (None, SwitchKey::Class(class)) => {
                        write!(f, "{}: {target}", crate::class_display_name(db, *class))?;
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
            write_operand(f, db, callee)?;
            if *ntypeargs > 0 {
                write!(f, "<")?;
                for (i, arg) in args.iter().take(*ntypeargs).enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write_operand(f, db, arg)?;
                }
                write!(f, ">")?;
            }
            let layout = match callee {
                Operand::Constant(
                    Constant::Function(func) | Constant::GenericFunction { func, .. },
                ) => crate::function_layout(db, *func),
                _ => baml_type::CallLayout::default(),
            };
            write_value_args(f, db, &args[*ntypeargs..], &layout)?;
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
            write_operand(f, db, callee)?;
            write_value_args(f, db, args, layout)?;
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
                Names::of(db).interface(iface)
            )?;
            if *ntypeargs > 0 {
                write!(f, "<")?;
                for (i, arg) in args.iter().take(*ntypeargs).enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write_operand(f, db, arg)?;
                }
                write!(f, ">")?;
            }
            write_value_args(f, db, &args[*ntypeargs..], layout)?;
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
            write_operand(f, db, plan)?;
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
        Terminator::AwaitAny {
            futures,
            destination,
            target,
            unwind,
        } => {
            write!(f, "{destination} = await_any ")?;
            write_operand(f, db, futures)?;
            write!(f, " -> [{target}")?;
            if let Some(u) = unwind {
                write!(f, ", unwind: {u}")?;
            }
            write!(f, "];")
        }
        Terminator::Throw { value } => {
            write!(f, "throw ")?;
            write_operand(f, db, value)?;
            write!(f, ";")
        }
        Terminator::Rethrow { value, context } => {
            write!(f, "rethrow ")?;
            write_operand(f, db, value)?;
            write!(f, " with ")?;
            write_operand(f, db, context)?;
            write!(f, ";")
        }
    }
}

/// A call's value arguments in parentheses, each one in a named slot of
/// `layout` written `name: value`. Operands past the layout (a trace
/// attachment, an I/O function's trailing type arguments) are positional.
fn write_value_args(
    f: &mut impl Write,
    db: &dyn crate::Db,
    values: &[Operand<'_>],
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
        write_operand(f, db, value)?;
    }
    write!(f, ")")
}

fn write_rvalue(f: &mut impl Write, db: &dyn crate::Db, rvalue: &Rvalue<'_>) -> fmt::Result {
    match rvalue {
        Rvalue::TraceHookSettings { with_settings } => {
            write!(f, "trace_hook_settings({with_settings})")
        }
        Rvalue::Use(operand) => write_operand(f, db, operand),
        Rvalue::Narrow(operand) => {
            write!(f, "narrow ")?;
            write_operand(f, db, operand)
        }
        Rvalue::Widen(operand) => {
            write!(f, "widen ")?;
            write_operand(f, db, operand)
        }
        Rvalue::IsOmitted(place) => write!(f, "is_omitted({place})"),
        Rvalue::Take(place) => write!(f, "take({place})"),
        Rvalue::VirtualFieldAccess {
            iface,
            receiver,
            field_index,
            field,
        } => {
            write_operand(f, db, receiver)?;
            write!(
                f,
                ".{field}#{field_index} as {}",
                Names::of(db).interface(iface)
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
            write_operand(f, db, left)?;
            write!(f, ", ")?;
            write_operand(f, db, right)
        }
        Rvalue::UnaryOp { op, operand } => {
            write!(f, "{op} ")?;
            write_operand(f, db, operand)
        }
        Rvalue::Convert { from, to, operand } => {
            write!(f, "{from}_to_{to} ")?;
            write_operand(f, db, operand)
        }
        Rvalue::ConcatStrings(parts) => {
            write!(f, "concat(")?;
            for (i, part) in parts.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                write_operand(f, db, part)?;
            }
            write!(f, ")")
        }
        Rvalue::Array(element_template, elements) => {
            write!(f, "[")?;
            for (i, elem) in elements.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                write_operand(f, db, elem)?;
            }
            // Show the emitted element-type template so MIR snapshots can catch a
            // wrong array element type (not just the later bytecode `load_type`).
            write!(f, "]: {}[]", Names::of(db).template(element_template))
        }
        Rvalue::Uint8Array(bytes) => write!(f, "b\"<{} bytes>\"", bytes.len()),
        Rvalue::Map(key_template, value_template, entries) => {
            write!(f, "{{ ")?;
            for (i, (key, value)) in entries.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                write_operand(f, db, key)?;
                write!(f, ": ")?;
                write_operand(f, db, value)?;
            }
            write!(
                f,
                " }}: map<{}, {}>",
                Names::of(db).template(key_template),
                Names::of(db).template(value_template)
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
                    write!(f, "{}", crate::lower::class_display_name(db, *class))?;
                    if !type_arg_templates.is_empty() {
                        write!(f, "<{}>", Names::of(db).templates(type_arg_templates))?;
                    }
                }
                AggregateKind::Tuple { element_templates } => {
                    write!(f, "tuple({})", Names::of(db).templates(element_templates))?;
                }
            }
            write!(f, " {{ ")?;
            for (i, field) in fields.iter().enumerate() {
                if i > 0 {
                    write!(f, ", ")?;
                }
                write_operand(f, db, field)?;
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
            write_operand(f, db, operand)?;
            write!(f, ", {})", Names::of(db).template(&test.template(db)))
        }
        Rvalue::SatisfiesBound { ty, bound } => {
            write!(f, "satisfies_bound(")?;
            write_operand(f, db, ty)?;
            write!(f, ", {})", Names::of(db).interface(bound))
        }
        Rvalue::IsTypeTag { operand, tag } => {
            write!(f, "is_type_tag(")?;
            write_operand(f, db, operand)?;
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
                write_operand(f, db, cap)?;
            }
            write!(f, ")")
        }
        Rvalue::MakeBoundMethod {
            func,
            receiver,
            frame,
        } => {
            write!(
                f,
                "make_bound_method {}",
                crate::lower::function_display_name(db, *func)
            )?;
            if let crate::BoundFrame::Explicit(type_arg_templates) = frame {
                write!(f, "<{}>", Names::of(db).templates(type_arg_templates))?;
            }
            write!(f, "(")?;
            write_operand(f, db, receiver)?;
            write!(f, ")")
        }
        Rvalue::MakeVirtualBoundMethod {
            iface,
            method,
            receiver,
            type_args,
        } => {
            let names = Names::of(db);
            write!(
                f,
                "make_virtual_bound_method {}.{method}",
                names.interface(iface)
            )?;
            if !type_args.is_empty() {
                write!(f, "<{}>", names.templates(type_args))?;
            }
            write!(f, "(")?;
            write_operand(f, db, receiver)?;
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
                Names::of(db).template(self_ty),
                Names::of(db).interface(iface)
            )?;
            if !type_args.is_empty() {
                write!(f, "<")?;
                for (index, arg) in type_args.iter().enumerate() {
                    if index > 0 {
                        write!(f, ", ")?;
                    }
                    write_operand(f, db, arg)?;
                }
                write!(f, ">")?;
            }
            Ok(())
        }
        Rvalue::LoadType { template, .. } => {
            write!(f, "load_type({})", Names::of(db).template(template))
        }
        Rvalue::CurrentPackage => f.write_str("current_package"),
        Rvalue::MakeGenericFunction {
            func,
            type_arg_templates,
        } => {
            write!(
                f,
                "make_generic_function {}<{}>",
                crate::lower::function_display_name(db, *func),
                Names::of(db).templates(type_arg_templates)
            )
        }
        Rvalue::MakeGenericFunctionFromValue {
            value,
            type_arg_templates,
        } => {
            write!(f, "make_generic_function_from_value(")?;
            write_operand(f, db, value)?;
            write!(f, ")<{}>", Names::of(db).templates(type_arg_templates))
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

fn write_operand(f: &mut impl Write, db: &dyn crate::Db, operand: &Operand<'_>) -> fmt::Result {
    match operand {
        Operand::Copy(place) => write!(f, "copy {place}"),
        Operand::Move(place) => write!(f, "move {place}"),
        Operand::Constant(c) => write_constant(f, db, c),
    }
}

fn write_constant(f: &mut impl Write, db: &dyn crate::Db, constant: &Constant<'_>) -> fmt::Result {
    match constant {
        Constant::Int(n) => write!(f, "const {n}_i64"),
        Constant::Bigint(n) => write!(f, "const {n}n"),
        Constant::Float(n) => write!(f, "const {n}_f64"),
        Constant::String(s) => write!(f, "const {s:?}"),
        Constant::Bool(b) => write!(f, "const {b}"),
        Constant::Null => write!(f, "const null"),
        Constant::OmittedArg => write!(f, "<omitted>"),
        Constant::Function(func) => {
            write!(
                f,
                "const fn {}",
                crate::lower::function_display_name(db, *func)
            )
        }
        Constant::GlobalItem(binding) => {
            write!(
                f,
                "const item {}",
                crate::lower::global_display_name(db, *binding)
            )
        }
        Constant::GlobalInitializer(binding) => write!(
            f,
            "const init {}",
            crate::lower::definition_display_name(
                db,
                baml_compiler2_hir::contributions::Definition::Let(*binding),
            )
        ),
        Constant::GenericFunction { func, type_args } => {
            let spelling = Names::of(db);
            let args: Vec<String> = type_args
                .iter()
                .map(|ty| {
                    ty.map_heads(&mut |decl| spelling.0.wire_head(decl))
                        .to_string()
                })
                .collect();
            write!(
                f,
                "const fn {}<{}>",
                crate::lower::function_display_name(db, *func),
                args.join(", ")
            )
        }
        Constant::EnumVariant { enum_ref, index } => {
            let variants = baml_compiler2_hir_ty::layout::enum_variants(db, *enum_ref);
            let variant = variants
                .get(usize::try_from(*index).expect("u32 fits usize"))
                .map_or_else(|| format!("#{index}"), ToString::to_string);
            write!(
                f,
                "const {}.{variant}",
                crate::lower::enum_display_name(db, *enum_ref)
            )
        }
    }
}
