//! The MIR text syntax: one printer for MIR dumps (`baml_compiler2_mir::pretty`,
//! names through Salsa) and `.bcu` module text ([`crate::module_text`], names
//! from the module's tables), and the mnemonic tables the MIR text parser
//! reads back.

use std::{
    borrow::Cow,
    fmt::{self, Write},
};

use baml_type::{BuiltinKind, CallLayout, typetag};

use super::{
    AggregateKind, BasicBlock, BinOp, BoundFrame, BuiltinTraceHook, Constant, InlineCallee,
    InlineScope, IntrinsicOp, Local, MirFunction, MirFunctionBody, MirFunctionKind, Operand,
    OperandKind, Place, RealizedTy, RuntimeTy, Rvalue, SiteToken, Statement, StatementKind,
    SwitchKey, SyntheticKind, Terminator, TyTemplate, TyTemplateInterface, UnaryOp,
};
use crate::ids::{FuncId, GlobalId, TypeDefId};

/// How a printer spells the ids and types a MIR body names.
pub trait MirNames {
    fn ty(&self, ty: &RuntimeTy) -> String;
    fn realized(&self, ty: &RealizedTy) -> String;
    fn template(&self, template: &TyTemplate) -> String;
    /// The type a `narrow_bind` tests.
    fn narrow_test(&self, template: &TyTemplate) -> String {
        self.template(template)
    }
    fn interface(&self, iface: &TyTemplateInterface) -> String;
    fn class(&self, class: TypeDefId) -> String;
    /// `Enum.variant`.
    fn enum_variant(&self, enum_ref: TypeDefId, index: u32) -> String;
    fn func(&self, func: FuncId) -> String;
    /// The global a `const init` initializes.
    fn global_init(&self, func: FuncId) -> String {
        self.func(func)
    }
    fn global(&self, global: GlobalId) -> String;
    fn callee(&self, callee: &InlineCallee) -> String;
    /// The parameter names a direct call to `func` labels its arguments with.
    fn call_layout(&self, func: FuncId) -> CallLayout;
    /// `from -> to` after an instruction that changes a value's type, if
    /// the dump shows it.
    fn type_change(
        &self,
        _body: &MirFunctionBody,
        _source: &Operand,
        _destination: &Place,
    ) -> Option<String> {
        None
    }
}

/// The two MIR text forms. Besides the names [`MirNames`] supplies, `Dump`
/// differs from `Module` in: a 4-space rather than 2-space indent step; a
/// `// Locals:` header and blank lines around the locals and between blocks;
/// lambdas printed after their parent behind `// lambda[i]` rather than nested
/// in it; `<missing>` rather than `missing` for a parameter slot past the
/// locals; no native key or Rust metadata after `builtin(kind)`;
/// `.field#index` rather than `.field[index]`; `Debug` spellings for a binary
/// operator with no typed instruction (`kind_Op`) and for a trace hook
/// (`Timing`); and `make_closure lambda[i]<N type_args>` rather than the
/// templates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MirTextStyle {
    /// `baml mir` and the MIR snapshots.
    Dump,
    /// `.bcu` module text.
    Module,
}

impl MirTextStyle {
    /// Spaces a body is indented past its function header, and a statement
    /// past its block header.
    pub const fn step(self) -> usize {
        match self {
            Self::Dump => 4,
            Self::Module => 2,
        }
    }
}

/// Prints MIR into `f` with `names` in `style`.
pub struct MirPrinter<'a, N: MirNames + ?Sized> {
    pub f: &'a mut dyn Write,
    pub names: &'a N,
    pub style: MirTextStyle,
}

impl<N: MirNames + ?Sized> MirPrinter<'_, N> {
    fn dump(&self) -> bool {
        self.style == MirTextStyle::Dump
    }

    fn pad(&mut self, indent: usize) -> fmt::Result {
        write!(self.f, "{:indent$}", "")
    }

    /// A function header and body at `indent`, then its lambdas.
    pub fn function(
        &mut self,
        callee: &InlineCallee,
        func: &MirFunction,
        indent: usize,
    ) -> fmt::Result {
        let name = self.names.callee(callee);
        self.pad(indent)?;
        let body = match &func.kind {
            MirFunctionKind::Builtin {
                kind,
                native_key__vm_only: native_key,
                rust,
            } => {
                write!(self.f, "fn {name} = builtin({})", builtin_kind_name(*kind))?;
                if !self.dump() {
                    if let Some(key) = native_key {
                        write!(self.f, " native({key:?})")?;
                    }
                    if let Some(rust) = rust {
                        let mut parts: Vec<Cow<'static, str>> = Vec::new();
                        if let Some(crate_name) = &rust.crate_name {
                            parts.push(Cow::Owned(format!("crate={:?}", crate_name.as_str())));
                        }
                        if rust.directives.has(baml_base::RustDirective::Async) {
                            parts.push(Cow::Borrowed("async"));
                        }
                        if rust.directives.has(baml_base::RustDirective::ObjectWrites) {
                            parts.push(Cow::Borrowed("allow_object_writes"));
                        }
                        write!(self.f, " rust({})", parts.join(", "))?;
                    }
                }
                return writeln!(self.f);
            }
            MirFunctionKind::Bytecode(body) => body,
        };
        write!(self.f, "fn {name}(")?;
        for i in 1..=func.arity {
            if i > 1 {
                write!(self.f, ", ")?;
            }
            let Some(local) = body.locals.get(i) else {
                write!(
                    self.f,
                    "_{i}: {}",
                    if self.dump() { "<missing>" } else { "missing" }
                )?;
                continue;
            };
            // A defaulted parameter's name is its slot's; the body reads it
            // from another local.
            let ty = self.names.ty(&local.ty);
            match (&local.name, func.layout.0.get(i - 1)) {
                (Some(name), _) | (None, Some(Some(name))) => write!(self.f, "{name}: {ty}")?,
                (None, _) => write!(self.f, "{}: {ty}", Local(i))?,
            }
        }
        write!(self.f, ")")?;
        if let Some(ret) = body.locals.first() {
            write!(self.f, " -> {}", self.names.ty(&ret.ty))?;
        }
        writeln!(self.f, " {{")?;
        self.body(
            body,
            &func.inline_scopes,
            func.arity,
            indent + self.style.step(),
        )?;
        self.pad(indent)?;
        writeln!(self.f, "}}")?;

        for (idx, lambda) in func.lambdas.iter().enumerate() {
            let (kind, ordinal) = lambda
                .synthetic
                .unwrap_or((SyntheticKind::Lambda, u32::try_from(idx).unwrap_or(0)));
            let lambda_callee = InlineCallee::synthetic(callee.clone(), kind, ordinal);
            if !self.dump() {
                self.function(&lambda_callee, lambda, indent + self.style.step())?;
            } else {
                writeln!(self.f)?;
                self.pad(indent)?;
                writeln!(self.f, "// lambda[{idx}]")?;
                self.function(&lambda_callee, lambda, indent)?;
            }
        }
        Ok(())
    }

    /// A body's locals and blocks at `indent`.
    pub fn body(
        &mut self,
        body: &MirFunctionBody,
        inline_scopes: &[InlineScope],
        arity: usize,
        indent: usize,
    ) -> fmt::Result {
        if self.dump() {
            self.pad(indent)?;
            writeln!(self.f, "// Locals:")?;
        }
        for (i, local) in body.locals.iter().enumerate() {
            self.pad(indent)?;
            write!(self.f, "let _{i}: {}", self.names.ty(&local.ty))?;
            if local.maybe_omitted {
                write!(self.f, " [maybe omitted]")?;
            }
            if let Some(name) = &local.name {
                write!(self.f, " // {name}")?;
            }
            if i == 0 {
                write!(self.f, " // return")?;
            } else if i <= arity {
                write!(self.f, " // param")?;
            }
            if local.checked_unknown {
                write!(self.f, " // checked unknown")?;
            }
            if local.is_captured {
                write!(self.f, " [captured]")?;
            }
            writeln!(self.f)?;
        }
        if self.dump() {
            writeln!(self.f)?;
        }
        for (i, block) in body.blocks.iter().enumerate() {
            if self.dump() && i > 0 {
                writeln!(self.f)?;
            }
            self.block(body, inline_scopes, block, indent)?;
        }
        Ok(())
    }

    fn block(
        &mut self,
        body: &MirFunctionBody,
        inline_scopes: &[InlineScope],
        block: &BasicBlock,
        indent: usize,
    ) -> fmt::Result {
        self.pad(indent)?;
        write!(self.f, "{}", block.id)?;
        if let Some(landing) = block.landing {
            write!(
                self.f,
                " [landing {}, {}]",
                landing.error_local, landing.context_local
            )?;
        }
        if let Some(unwind) = block.unwind {
            write!(self.f, " [unwind {unwind}]")?;
        }
        if let Some(handling) = block.handling {
            write!(self.f, " [handling {handling}]")?;
        }
        if block.shielded {
            write!(self.f, " [shielded]")?;
        }
        if let Some(scope_id) = block.inline {
            // Outermost call first, as a stack trace reads.
            let mut chain: Vec<_> = super::inline_scope_chain(inline_scopes, scope_id).collect();
            chain.reverse();
            write!(self.f, " [inlined")?;
            for (depth, scope) in chain.into_iter().enumerate() {
                let name = self.names.callee(&scope.callee);
                write!(self.f, "{}{name}", if depth == 0 { " " } else { " > " })?;
            }
            write!(self.f, "]")?;
        }
        writeln!(self.f, ": {{")?;

        let inner = indent + self.style.step();
        for stmt in &block.statements {
            self.pad(inner)?;
            self.statement(stmt)?;
            if let StatementKind::Assign {
                destination,
                value: Rvalue::Narrow(source) | Rvalue::Widen(source),
            } = &stmt.kind
            {
                self.type_change(body, source, destination)?;
            }
            writeln!(self.f)?;
        }

        self.pad(inner)?;
        match &block.terminator {
            Some(term) => {
                self.terminator(term)?;
                if let Terminator::NarrowBind {
                    source,
                    destination,
                    ..
                } = term
                {
                    self.type_change(body, source, &Place::Local(*destination))?;
                }
                writeln!(self.f)?;
            }
            None => writeln!(self.f, "// unterminated")?,
        }

        self.pad(indent)?;
        writeln!(self.f, "}}")
    }

    fn type_change(
        &mut self,
        body: &MirFunctionBody,
        source: &Operand,
        destination: &Place,
    ) -> fmt::Result {
        match self.names.type_change(body, source, destination) {
            Some(change) => write!(self.f, " // {change}"),
            None => Ok(()),
        }
    }

    fn statement(&mut self, stmt: &Statement) -> fmt::Result {
        match &stmt.kind {
            StatementKind::Assign { destination, value } => {
                write!(self.f, "{destination} = ")?;
                self.rvalue(value)?;
            }
            StatementKind::VirtualFieldStore {
                iface,
                receiver,
                field_index,
                field,
                value,
            } => {
                self.operand(receiver)?;
                self.interface_field(field, *field_index, iface)?;
                write!(self.f, " = ")?;
                self.operand(value)?;
            }
            StatementKind::StoreGlobal { global, value } => {
                write!(self.f, "store_global {} = ", self.names.global(*global))?;
                self.operand(value)?;
            }
            StatementKind::Drop(place) => write!(self.f, "drop({place})")?,
            StatementKind::FreshCell {
                local,
                carry_value: false,
            } => write!(self.f, "fresh_cell({local})")?,
            StatementKind::FreshCell {
                local,
                carry_value: true,
            } => write!(self.f, "fresh_cell({local}, carry)")?,
            StatementKind::Intrinsic { op, args } => match op {
                IntrinsicOp::BuiltinTraceHook(mode) => {
                    if self.dump() {
                        write!(self.f, "builtin_trace_hook({mode:?})")?;
                    } else {
                        write!(self.f, "builtin_trace_hook({})", trace_hook_name(*mode))?;
                    }
                }
                IntrinsicOp::BindType { slot, param } => {
                    // The statement that binds it numbers a scoped parameter.
                    let param = param & !baml_type::SCOPED_PARAM_BIT;
                    write!(self.f, "bind_type({slot} as {param}")?;
                    for arg in args {
                        write!(self.f, ", ")?;
                        self.operand(arg)?;
                    }
                    write!(self.f, ")")?;
                }
                IntrinsicOp::ApplyTraceHook | IntrinsicOp::KeepAlive => {
                    let name = intrinsic_name(*op).expect("a named intrinsic");
                    write!(self.f, "intrinsic {name}(")?;
                    self.operands(args)?;
                    write!(self.f, ")")?;
                }
            },
            StatementKind::Nop => write!(self.f, "nop")?,
        }
        write!(self.f, ";")
    }

    fn interface_field(
        &mut self,
        field: &impl fmt::Display,
        index: impl fmt::Display,
        iface: &TyTemplateInterface,
    ) -> fmt::Result {
        let iface = self.names.interface(iface);
        if self.dump() {
            write!(self.f, ".{field}#{index} as {iface}")
        } else {
            write!(self.f, ".{field}[{index}] as {iface}")
        }
    }

    fn targets(
        &mut self,
        target: impl fmt::Display,
        unwind: Option<impl fmt::Display>,
    ) -> fmt::Result {
        write!(self.f, " -> [{target}")?;
        if let Some(u) = unwind {
            write!(self.f, ", unwind: {u}")?;
        }
        write!(self.f, "];")
    }

    /// `<a, b>` unless `args` is empty.
    fn type_args(&mut self, args: &[Operand]) -> fmt::Result {
        if args.is_empty() {
            return Ok(());
        }
        write!(self.f, "<")?;
        self.operands(args)?;
        write!(self.f, ">")
    }

    fn terminator(&mut self, term: &Terminator) -> fmt::Result {
        match term {
            Terminator::Goto { target } => write!(self.f, "goto -> {target};"),
            Terminator::Branch {
                condition,
                then_block,
                else_block,
            } => {
                write!(self.f, "branch ")?;
                self.operand(condition)?;
                write!(self.f, " -> [{then_block}, {else_block}];")
            }
            Terminator::NarrowBind {
                source,
                test,
                destination,
                then_block,
                else_block,
            } => {
                write!(self.f, "{destination} = narrow_bind ")?;
                self.operand(source)?;
                write!(
                    self.f,
                    " as {} -> [{then_block}, {else_block}];",
                    self.names.narrow_test(&test.template())
                )
            }
            Terminator::Switch {
                discriminant,
                arms,
                otherwise,
                exhaustive,
                arm_names,
            } => {
                write!(self.f, "switch ")?;
                self.operand(discriminant)?;
                write!(self.f, " [")?;
                for (i, (key, target)) in arms.iter().enumerate() {
                    if i > 0 {
                        write!(self.f, ", ")?;
                    }
                    match (arm_names.iter().rfind(|(k, _)| k == key), key) {
                        (Some((_, name)), _) => write!(self.f, "{name}: {target}")?,
                        (None, SwitchKey::Int(val)) => write!(self.f, "{val}: {target}")?,
                        (None, SwitchKey::Class(class)) => {
                            write!(self.f, "{}: {target}", self.names.class(*class))?;
                        }
                    }
                }
                write!(self.f, ", otherwise: {otherwise}]")?;
                if *exhaustive {
                    write!(self.f, " (exhaustive)")?;
                }
                write!(self.f, ";")
            }
            Terminator::Return => write!(self.f, "return;"),
            Terminator::Call {
                callee,
                args,
                ntypeargs,
                destination,
                target,
                unwind,
                ..
            } => {
                write!(self.f, "{destination} = call ")?;
                self.operand(callee)?;
                self.type_args(&args[..*ntypeargs])?;
                let layout = match callee {
                    Operand::Constant(
                        Constant::Function(func) | Constant::GenericFunction { func, .. },
                    ) => self.names.call_layout(*func),
                    _ => CallLayout::default(),
                };
                self.value_args(&args[*ntypeargs..], &layout)?;
                self.targets(target, *unwind)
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
                write!(self.f, "{destination} = call_value ")?;
                self.operand(callee)?;
                self.value_args(args, layout)?;
                self.targets(target, *unwind)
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
                    self.f,
                    "{destination} = virtual_call {method} as {}",
                    self.names.interface(iface)
                )?;
                self.type_args(&args[..*ntypeargs])?;
                self.value_args(&args[*ntypeargs..], layout)?;
                // The receiver position is the norm; only a dispatch elsewhere
                // is worth a word.
                if *self_arg != 0 {
                    write!(self.f, " self_arg={self_arg}")?;
                }
                self.targets(target, *unwind)
            }
            Terminator::Unreachable => write!(self.f, "unreachable;"),
            Terminator::Spawn {
                plan,
                future,
                resume,
            } => {
                write!(self.f, "{future} = spawn ")?;
                self.operand(plan)?;
                write!(self.f, " -> {resume};")
            }
            Terminator::Await {
                future,
                destination,
                target,
                unwind,
            } => {
                write!(self.f, "{destination} = await {future}")?;
                self.targets(target, *unwind)
            }
            Terminator::Throw { value } => {
                write!(self.f, "throw ")?;
                self.operand(value)?;
                write!(self.f, ";")
            }
            Terminator::Rethrow { value, context } => {
                write!(self.f, "rethrow ")?;
                self.operand(value)?;
                write!(self.f, " with ")?;
                self.operand(context)?;
                write!(self.f, ";")
            }
            Terminator::HeapCall {
                op,
                type_args,
                args,
                destination,
                target,
                unwind,
            } => {
                write!(self.f, "{destination} = do_not_use_heap_call {}", op.name())?;
                self.type_args(type_args)?;
                write!(self.f, "(")?;
                self.operands(args)?;
                write!(self.f, ")")?;
                self.targets(target, *unwind)
            }
        }
    }

    /// A call's value arguments in parentheses, each one in a named slot of
    /// `layout` written `name: value`. Operands past the layout (a trace
    /// attachment, an I/O function's trailing type arguments) are positional.
    fn value_args(&mut self, values: &[Operand], layout: &CallLayout) -> fmt::Result {
        write!(self.f, "(")?;
        for (index, value) in values.iter().enumerate() {
            if index > 0 {
                write!(self.f, ", ")?;
            }
            if let Some(Some(name)) = layout.0.get(index) {
                write!(self.f, "{name}: ")?;
            }
            self.operand(value)?;
        }
        write!(self.f, ")")
    }

    fn templates(&self, templates: &[TyTemplate]) -> String {
        templates
            .iter()
            .map(|t| self.names.template(t))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn rvalue(&mut self, rvalue: &Rvalue) -> fmt::Result {
        match rvalue {
            Rvalue::TraceHookSettings { with_settings } => {
                write!(self.f, "trace_hook_settings({with_settings})")
            }
            Rvalue::Use(operand) => self.operand(operand),
            Rvalue::Narrow(operand) => {
                write!(self.f, "narrow ")?;
                self.operand(operand)
            }
            Rvalue::Widen(operand) => {
                write!(self.f, "widen ")?;
                self.operand(operand)
            }
            Rvalue::IsOmitted(place) => write!(self.f, "is_omitted({place})"),
            Rvalue::Take(place) => write!(self.f, "take({place})"),
            Rvalue::VirtualFieldAccess {
                iface,
                receiver,
                field_index,
                field,
            } => {
                self.operand(receiver)?;
                self.interface_field(field, *field_index, iface)
            }
            Rvalue::BinaryOp {
                op,
                kind,
                left,
                right,
            } => {
                match op.typed_name(*kind) {
                    Some(name) => write!(self.f, "{name} ")?,
                    None if self.dump() => write!(self.f, "{kind}_{op:?} ")?,
                    None => write!(self.f, "{kind}_{} ", op.mnemonic())?,
                }
                self.operand(left)?;
                write!(self.f, ", ")?;
                self.operand(right)
            }
            Rvalue::UnaryOp { op, operand } => {
                write!(self.f, "{op} ")?;
                self.operand(operand)
            }
            Rvalue::Convert { from, to, operand } => {
                write!(self.f, "{from}_to_{to} ")?;
                self.operand(operand)
            }
            Rvalue::ConcatStrings(parts) => {
                write!(self.f, "concat(")?;
                self.operands(parts)?;
                write!(self.f, ")")
            }
            Rvalue::Array(element_template, elements) => {
                write!(self.f, "[")?;
                self.operands(elements)?;
                // Show the emitted element-type template so MIR snapshots can catch a
                // wrong array element type (not just the later bytecode `load_type`).
                write!(self.f, "]: {}[]", self.names.template(element_template))
            }
            Rvalue::Uint8Array(bytes) => write!(self.f, "b\"<{} bytes>\"", bytes.len()),
            Rvalue::Map(key_template, value_template, entries) => {
                write!(self.f, "{{ ")?;
                for (i, (key, value)) in entries.iter().enumerate() {
                    if i > 0 {
                        write!(self.f, ", ")?;
                    }
                    self.operand(key)?;
                    write!(self.f, ": ")?;
                    self.operand(value)?;
                }
                write!(
                    self.f,
                    " }}: map<{}, {}>",
                    self.names.template(key_template),
                    self.names.template(value_template)
                )
            }
            Rvalue::Aggregate { kind, fields } => {
                match kind {
                    AggregateKind::Array => write!(self.f, "array")?,
                    AggregateKind::Class {
                        class,
                        type_arg_templates,
                        ..
                    } => {
                        write!(self.f, "{}", self.names.class(*class))?;
                        if !type_arg_templates.is_empty() {
                            write!(self.f, "<{}>", self.templates(type_arg_templates))?;
                        }
                    }
                    AggregateKind::Tuple { element_templates } => {
                        write!(self.f, "tuple({})", self.templates(element_templates))?;
                    }
                }
                write!(self.f, " {{ ")?;
                self.operands(fields)?;
                write!(self.f, " }}")
            }
            Rvalue::Discriminant(place) => write!(self.f, "discriminant({place})"),
            Rvalue::TypeTag(place) => write!(self.f, "type_tag({place})"),
            Rvalue::Len(place) => write!(self.f, "len({place})"),
            Rvalue::IsType { operand, test } => {
                write!(self.f, "is_type(")?;
                self.operand(operand)?;
                write!(self.f, ", {})", self.names.template(&test.template()))
            }
            Rvalue::SatisfiesBound { ty, bound } => {
                write!(self.f, "satisfies_bound(")?;
                self.operand(ty)?;
                write!(self.f, ", {})", self.names.interface(bound))
            }
            Rvalue::IsTypeTag { operand, tag } => {
                write!(self.f, "is_type_tag(")?;
                self.operand(operand)?;
                write!(self.f, ", {})", type_tag_name(*tag))
            }
            Rvalue::MakeClosure {
                lambda_idx,
                captures,
                type_arg_templates,
            } => {
                write!(self.f, "make_closure lambda[{lambda_idx}]")?;
                if !type_arg_templates.is_empty() {
                    if self.dump() {
                        write!(self.f, "<{} type_args>", type_arg_templates.len())?;
                    } else {
                        write!(self.f, "<{}>", self.templates(type_arg_templates))?;
                    }
                }
                write!(self.f, "(")?;
                self.operands(captures)?;
                write!(self.f, ")")
            }
            Rvalue::MakeBoundMethod {
                func,
                receiver,
                frame,
            } => {
                write!(self.f, "make_bound_method {}", self.names.func(*func))?;
                if let BoundFrame::Explicit(templates) = frame {
                    write!(self.f, "<{}>", self.templates(templates))?;
                }
                write!(self.f, "(")?;
                self.operand(receiver)?;
                write!(self.f, ")")
            }
            Rvalue::MakeVirtualBoundMethod {
                iface,
                method,
                receiver,
                type_args,
            } => {
                write!(
                    self.f,
                    "make_virtual_bound_method {}.{method}",
                    self.names.interface(iface)
                )?;
                if !type_args.is_empty() {
                    write!(self.f, "<{}>", self.templates(type_args))?;
                }
                write!(self.f, "(")?;
                self.operand(receiver)?;
                write!(self.f, ")")
            }
            Rvalue::MakeVirtualFunction {
                self_ty,
                iface,
                method,
                type_args,
            } => {
                write!(
                    self.f,
                    "make_virtual_function ({} as {}).{method}",
                    self.names.template(self_ty),
                    self.names.interface(iface)
                )?;
                self.type_args(type_args)
            }
            Rvalue::LoadType { template, .. } => {
                write!(self.f, "load_type({})", self.names.template(template))
            }
            Rvalue::Site(token) => match token {
                SiteToken::File => self.f.write_str("site(__FILE__)"),
                SiteToken::Line => self.f.write_str("site(__LINE__)"),
                SiteToken::Column => self.f.write_str("site(__COLUMN__)"),
                SiteToken::Function => self.f.write_str("site(__FUNCTION__)"),
                SiteToken::PackageName => self.f.write_str("site(__PACKAGE_NAME__)"),
                SiteToken::Package => self.f.write_str("site_package()"),
            },
            Rvalue::PackageConst(slot) => write!(self.f, "package_const({})", slot.0),
            Rvalue::MakeGenericFunction {
                func,
                type_arg_templates,
            } => write!(
                self.f,
                "make_generic_function {}<{}>",
                self.names.func(*func),
                self.templates(type_arg_templates)
            ),
            Rvalue::MakeGenericFunctionFromValue {
                value,
                type_arg_templates,
            } => {
                write!(self.f, "make_generic_function_from_value(")?;
                self.operand(value)?;
                write!(self.f, ")<{}>", self.templates(type_arg_templates))
            }
            Rvalue::Heap { op, args } => {
                write!(self.f, "heap.{}(", op.name())?;
                self.operands(args)?;
                write!(self.f, ")")
            }
        }
    }

    fn operands(&mut self, operands: &[Operand]) -> fmt::Result {
        for (i, operand) in operands.iter().enumerate() {
            if i > 0 {
                write!(self.f, ", ")?;
            }
            self.operand(operand)?;
        }
        Ok(())
    }

    fn operand(&mut self, operand: &Operand) -> fmt::Result {
        let names = self.names;
        match operand {
            Operand::Copy(place) => write!(self.f, "copy {place}"),
            Operand::Move(place) => write!(self.f, "move {place}"),
            Operand::Constant(constant) => match constant {
                Constant::Int(n) => write!(self.f, "const {n}_i64"),
                Constant::Bigint(n) => write!(self.f, "const {n}n"),
                Constant::Float(n) => write!(self.f, "const {n}_f64"),
                Constant::String(s) => write!(self.f, "const {s:?}"),
                Constant::Bool(b) => write!(self.f, "const {b}"),
                Constant::Null => write!(self.f, "const null"),
                Constant::OmittedArg => write!(self.f, "<omitted>"),
                Constant::Function(func) => write!(self.f, "const fn {}", names.func(*func)),
                Constant::GlobalItem(global) => {
                    write!(self.f, "const item {}", names.global(*global))
                }
                Constant::GlobalInitializer(func) => {
                    write!(self.f, "const init {}", names.global_init(*func))
                }
                Constant::GenericFunction { func, type_args } => {
                    let args: Vec<String> = type_args.iter().map(|t| names.realized(t)).collect();
                    write!(
                        self.f,
                        "const fn {}<{}>",
                        names.func(*func),
                        args.join(", ")
                    )
                }
                Constant::EnumVariant { enum_ref, index } => {
                    write!(self.f, "const {}", names.enum_variant(*enum_ref, *index))
                }
            },
        }
    }
}

fn builtin_kind_name(kind: BuiltinKind) -> &'static str {
    match kind {
        BuiltinKind::Io => "io",
        BuiltinKind::Vm => "vm",
        BuiltinKind::Intrinsic => "intrinsic",
        BuiltinKind::Spawn => "spawn",
    }
}

/// The names of the `baml_type::typetag` constants `is_type_tag` spells
/// symbolically; class tags (`CLASS_BASE + n`) print numerically.
const TYPE_TAGS: [(&str, i64); 15] = [
    ("INT", typetag::INT),
    ("STRING", typetag::STRING),
    ("BOOL", typetag::BOOL),
    ("NULL", typetag::NULL),
    ("FLOAT", typetag::FLOAT),
    ("ENUM", typetag::ENUM),
    ("LIST", typetag::LIST),
    ("MAP", typetag::MAP),
    ("FUNCTION", typetag::FUNCTION),
    ("FUTURE", typetag::FUTURE),
    ("TYPE", typetag::TYPE),
    ("UINT8ARRAY", typetag::UINT8ARRAY),
    ("BIGINT", typetag::BIGINT),
    ("PANIC", typetag::PANIC),
    ("TUPLE", typetag::TUPLE),
];

/// `is_type_tag`'s spelling of `tag`.
pub fn type_tag_name(tag: i64) -> Cow<'static, str> {
    TYPE_TAGS.iter().find(|&&(_, t)| t == tag).map_or_else(
        || Cow::Owned(tag.to_string()),
        |&(name, _)| Cow::Borrowed(name),
    )
}

/// The tag a symbolic `is_type_tag` name spells.
pub fn type_tag_from_name(name: &str) -> Option<i64> {
    TYPE_TAGS
        .iter()
        .find(|&&(n, _)| n == name)
        .map(|&(_, tag)| tag)
}

const TRACE_HOOKS: [(BuiltinTraceHook, &str); 5] = [
    (BuiltinTraceHook::Hidden, "hidden"),
    (BuiltinTraceHook::Timing, "timing"),
    (BuiltinTraceHook::Span, "span"),
    (BuiltinTraceHook::Rich, "rich"),
    (BuiltinTraceHook::EmptySpan, "empty_span"),
];

fn trace_hook_name(mode: BuiltinTraceHook) -> &'static str {
    TRACE_HOOKS
        .iter()
        .find(|&&(m, _)| m == mode)
        .map(|&(_, name)| name)
        .expect("every trace hook is named")
}

/// The trace hook `name` spells, in either its `Debug` or snake-case form.
pub fn trace_hook_from_name(name: &str) -> Option<BuiltinTraceHook> {
    TRACE_HOOKS
        .iter()
        .find(|&&(mode, snake)| snake == name || format!("{mode:?}") == name)
        .map(|&(mode, _)| mode)
}

const INTRINSICS: [(IntrinsicOp, &str); 2] = [
    (IntrinsicOp::ApplyTraceHook, "apply_trace_hook"),
    (IntrinsicOp::KeepAlive, "keep_alive"),
];

/// The name `intrinsic <name>(..)` spells `op` with, for the intrinsics that
/// statement form prints.
pub fn intrinsic_name(op: IntrinsicOp) -> Option<&'static str> {
    INTRINSICS
        .iter()
        .find(|&&(o, _)| o == op)
        .map(|&(_, name)| name)
}

/// The intrinsic `intrinsic <name>(..)` names.
pub fn intrinsic_from_name(name: &str) -> Option<IntrinsicOp> {
    INTRINSICS
        .iter()
        .find(|&&(_, n)| n == name)
        .map(|&(op, _)| op)
}

const OPERAND_KINDS: [OperandKind; 5] = [
    OperandKind::Int,
    OperandKind::Bigint,
    OperandKind::Float,
    OperandKind::String,
    OperandKind::Bool,
];

const BIN_OPS: [BinOp; 16] = [
    BinOp::Add,
    BinOp::Sub,
    BinOp::Mul,
    BinOp::Div,
    BinOp::Mod,
    BinOp::Eq,
    BinOp::Ne,
    BinOp::Lt,
    BinOp::Le,
    BinOp::Gt,
    BinOp::Ge,
    BinOp::BitAnd,
    BinOp::BitOr,
    BinOp::BitXor,
    BinOp::Shl,
    BinOp::Shr,
];

/// The typed binary instruction [`BinOp::typed_name`] spells `name`.
pub fn binop_from_typed_name(name: &str) -> Option<(OperandKind, BinOp)> {
    OPERAND_KINDS.iter().find_map(|&kind| {
        BIN_OPS
            .iter()
            .find(|op| op.typed_name(kind) == Some(name))
            .map(|&op| (kind, op))
    })
}

/// The unary operators MIR text spells, by their `Display` names.
const UNARY_OPS: [UnaryOp; 14] = [
    UnaryOp::Not,
    UnaryOp::Neg(OperandKind::Int),
    UnaryOp::Neg(OperandKind::Float),
    UnaryOp::Neg(OperandKind::Bigint),
    UnaryOp::Truthy,
    UnaryOp::FloatAbs,
    UnaryOp::FloatSqrt,
    UnaryOp::FloatFloor,
    UnaryOp::FloatCeil,
    UnaryOp::FloatTrunc,
    UnaryOp::FloatTruncToInt,
    UnaryOp::IntClz,
    UnaryOp::IntCtz,
    UnaryOp::IntPopcnt,
];

/// The unary operator whose `Display` is `name`.
pub fn unary_op_from_name(name: &str) -> Option<UnaryOp> {
    UNARY_OPS.iter().find(|op| op.to_string() == name).copied()
}

/// The conversion `{from}_to_{to}` spells.
pub fn convert_from_name(name: &str) -> Option<(OperandKind, OperandKind)> {
    OPERAND_KINDS.iter().find_map(|&from| {
        OPERAND_KINDS
            .iter()
            .find(|&&to| from.converts_to(to) && format!("{from}_to_{to}") == name)
            .map(|&to| (from, to))
    })
}
