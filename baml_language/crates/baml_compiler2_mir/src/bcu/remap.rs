//! Cross-package `MirFunctionBody` ID remapping for O2 inlining.

use baml_bcu::{BcuSpan, FuncId, GlobalId, TypeDefId, mir as bcu_mir};

use super::{BcuResolver, ModuleInterner};

/// Remap every module-local ID (`TypeDefId`, `GlobalId`, `FuncId`, `BcuFileId`,
/// `BcuSpan`) in `body` from `src` into `dst`, re-canonicalizing union ordering
/// in local/capture types for `dst`'s `TypeDefId` order.
///
/// Only touches the executable `MirFunctionBody` — skips `signature`,
/// `loop_form`, `span`, and `lambdas` so unused foreign imports are never
/// pulled into `dst`.
pub(crate) fn remap_mir_body<'db>(
    body: &bcu_mir::MirFunctionBody,
    src: &BcuResolver<'_, 'db>,
    dst: &mut ModuleInterner<'db>,
) -> bcu_mir::MirFunctionBody {
    let mut r = Remapper { src, dst };
    r.remap_body(body)
}

struct Remapper<'a, 'b, 'db> {
    src: &'a BcuResolver<'b, 'db>,
    dst: &'a mut ModuleInterner<'db>,
}

impl Remapper<'_, '_, '_> {
    fn remap_span(&mut self, span: Option<BcuSpan>) -> Option<BcuSpan> {
        let span = span?;
        let sf = self.src.resolve_file(span.file)?;
        let file = self.dst.intern_file(sf);
        Some(BcuSpan::new(file, span.start, span.end))
    }

    fn remap_type_def(&mut self, id: TypeDefId) -> TypeDefId {
        let decl = self
            .src
            .resolve_type_def(id)
            .unwrap_or_else(|| panic!("remap: unresolved TypeDefId({})", id.raw()));
        self.dst.intern_type_def(&decl)
    }

    fn remap_global(&mut self, id: GlobalId) -> GlobalId {
        let global = self
            .src
            .resolve_global(id)
            .unwrap_or_else(|| panic!("remap: unresolved GlobalId({})", id.raw()));
        self.dst.intern_global(global)
    }

    fn remap_func(&mut self, id: FuncId) -> FuncId {
        let target = self
            .src
            .resolve_func(id)
            .unwrap_or_else(|| panic!("remap: unresolved FuncId({})", id.raw()));
        self.dst.intern_resolved_func(target)
    }

    fn remap_runtime_ty(&mut self, ty: &bcu_mir::RuntimeTy) -> bcu_mir::RuntimeTy {
        let mapped = ty.map_heads(&mut |id: &TypeDefId| self.remap_type_def(*id));
        crate::canonical_ty(self.dst, mapped)
    }

    fn remap_realized_ty(&mut self, ty: &bcu_mir::RealizedTy) -> bcu_mir::RealizedTy {
        ty.map_heads(&mut |id: &TypeDefId| self.remap_type_def(*id))
    }

    fn remap_template(&mut self, ty: &bcu_mir::TyTemplate) -> bcu_mir::TyTemplate {
        ty.map_heads(&mut |id: &TypeDefId| self.remap_type_def(*id))
    }

    fn remap_template_interface(
        &mut self,
        iface: &bcu_mir::TyTemplateInterface,
    ) -> bcu_mir::TyTemplateInterface {
        iface.map_heads(&mut |id: &TypeDefId| self.remap_type_def(*id))
    }

    fn remap_body(&mut self, body: &bcu_mir::MirFunctionBody) -> bcu_mir::MirFunctionBody {
        let locals = body
            .locals
            .iter()
            .map(|local| bcu_mir::LocalDecl {
                name: local.name.clone(),
                ty: self.remap_runtime_ty(&local.ty),
                span: self.remap_span(local.span),
                scope_span: self.remap_span(local.scope_span),
                is_captured: local.is_captured,
                maybe_omitted: local.maybe_omitted,
                checked_unknown: local.checked_unknown,
            })
            .collect();
        let captures = body
            .captures
            .iter()
            .map(|opt| opt.as_ref().map(|ty| self.remap_runtime_ty(ty)))
            .collect();
        let blocks = body.blocks.iter().map(|b| self.remap_block(b)).collect();
        bcu_mir::MirFunctionBody {
            blocks,
            entry: body.entry,
            locals,
            captures,
        }
    }

    fn remap_block(&mut self, block: &bcu_mir::BasicBlock) -> bcu_mir::BasicBlock {
        let statements = block
            .statements
            .iter()
            .map(|stmt| bcu_mir::Statement {
                kind: self.remap_statement_kind(&stmt.kind),
                span: self.remap_span(stmt.span),
            })
            .collect();
        let terminator = block.terminator.as_ref().map(|t| self.remap_terminator(t));
        bcu_mir::BasicBlock {
            id: block.id,
            statements,
            terminator,
            span: self.remap_span(block.span),
            terminator_span: self.remap_span(block.terminator_span),
            unwind: block.unwind,
            handling: block.handling,
            landing: block.landing,
            shielded: block.shielded,
            inline: block.inline,
        }
    }

    fn remap_statement_kind(&mut self, kind: &bcu_mir::StatementKind) -> bcu_mir::StatementKind {
        match kind {
            bcu_mir::StatementKind::Assign { destination, value } => {
                bcu_mir::StatementKind::Assign {
                    destination: destination.clone(),
                    value: self.remap_rvalue(value),
                }
            }
            bcu_mir::StatementKind::Drop(place) => bcu_mir::StatementKind::Drop(place.clone()),
            bcu_mir::StatementKind::FreshCell { local, carry_value } => {
                bcu_mir::StatementKind::FreshCell {
                    local: *local,
                    carry_value: *carry_value,
                }
            }
            bcu_mir::StatementKind::Intrinsic { op, args } => bcu_mir::StatementKind::Intrinsic {
                op: *op,
                args: args.iter().map(|a| self.remap_operand(a)).collect(),
            },
            bcu_mir::StatementKind::VirtualFieldStore {
                iface,
                receiver,
                field_index,
                field,
                value,
            } => bcu_mir::StatementKind::VirtualFieldStore {
                iface: self.remap_template_interface(iface),
                receiver: self.remap_operand(receiver),
                field_index: *field_index,
                field: field.clone(),
                value: self.remap_operand(value),
            },
            bcu_mir::StatementKind::StoreGlobal { global, value } => {
                bcu_mir::StatementKind::StoreGlobal {
                    global: self.remap_global(*global),
                    value: self.remap_operand(value),
                }
            }
            bcu_mir::StatementKind::Nop => bcu_mir::StatementKind::Nop,
        }
    }

    fn remap_terminator(&mut self, term: &bcu_mir::Terminator) -> bcu_mir::Terminator {
        match term {
            bcu_mir::Terminator::Goto { target } => bcu_mir::Terminator::Goto { target: *target },
            bcu_mir::Terminator::Branch {
                condition,
                then_block,
                else_block,
            } => bcu_mir::Terminator::Branch {
                condition: self.remap_operand(condition),
                then_block: *then_block,
                else_block: *else_block,
            },
            bcu_mir::Terminator::NarrowBind {
                source,
                test,
                destination,
                then_block,
                else_block,
            } => bcu_mir::Terminator::NarrowBind {
                source: self.remap_operand(source),
                test: self.remap_type_test(test),
                destination: *destination,
                then_block: *then_block,
                else_block: *else_block,
            },
            bcu_mir::Terminator::Switch {
                discriminant,
                arms,
                otherwise,
                exhaustive,
                arm_names,
            } => bcu_mir::Terminator::Switch {
                discriminant: self.remap_operand(discriminant),
                arms: arms
                    .iter()
                    .map(|&(k, target)| (self.remap_switch_key(k), target))
                    .collect(),
                otherwise: *otherwise,
                exhaustive: *exhaustive,
                arm_names: arm_names
                    .iter()
                    .map(|(k, name)| (self.remap_switch_key(*k), name.clone()))
                    .collect(),
            },
            bcu_mir::Terminator::Return => bcu_mir::Terminator::Return,
            bcu_mir::Terminator::Call {
                has_trace,
                callee,
                args,
                ntypeargs,
                destination,
                target,
                unwind,
            } => bcu_mir::Terminator::Call {
                has_trace: *has_trace,
                callee: self.remap_operand(callee),
                args: args.iter().map(|a| self.remap_operand(a)).collect(),
                ntypeargs: *ntypeargs,
                destination: destination.clone(),
                target: *target,
                unwind: *unwind,
            },
            bcu_mir::Terminator::CallValue {
                has_trace,
                layout,
                callee,
                args,
                destination,
                target,
                unwind,
            } => bcu_mir::Terminator::CallValue {
                has_trace: *has_trace,
                layout: layout.clone(),
                callee: self.remap_operand(callee),
                args: args.iter().map(|a| self.remap_operand(a)).collect(),
                destination: destination.clone(),
                target: *target,
                unwind: *unwind,
            },
            bcu_mir::Terminator::VirtualCall {
                has_trace,
                layout,
                iface,
                method,
                args,
                ntypeargs,
                self_arg,
                destination,
                target,
                unwind,
            } => bcu_mir::Terminator::VirtualCall {
                has_trace: *has_trace,
                layout: layout.clone(),
                iface: self.remap_template_interface(iface),
                method: method.clone(),
                args: args.iter().map(|a| self.remap_operand(a)).collect(),
                ntypeargs: *ntypeargs,
                self_arg: *self_arg,
                destination: destination.clone(),
                target: *target,
                unwind: *unwind,
            },
            bcu_mir::Terminator::Unreachable => bcu_mir::Terminator::Unreachable,
            bcu_mir::Terminator::Spawn {
                plan,
                future,
                resume,
            } => bcu_mir::Terminator::Spawn {
                plan: self.remap_operand(plan),
                future: future.clone(),
                resume: *resume,
            },
            bcu_mir::Terminator::Await {
                future,
                destination,
                target,
                unwind,
            } => bcu_mir::Terminator::Await {
                future: future.clone(),
                destination: destination.clone(),
                target: *target,
                unwind: *unwind,
            },
            bcu_mir::Terminator::AwaitAny {
                futures,
                destination,
                target,
                unwind,
            } => bcu_mir::Terminator::AwaitAny {
                futures: self.remap_operand(futures),
                destination: destination.clone(),
                target: *target,
                unwind: *unwind,
            },
            bcu_mir::Terminator::Throw { value } => bcu_mir::Terminator::Throw {
                value: self.remap_operand(value),
            },
            bcu_mir::Terminator::Rethrow { value, context } => bcu_mir::Terminator::Rethrow {
                value: self.remap_operand(value),
                context: self.remap_operand(context),
            },
        }
    }

    fn remap_rvalue(&mut self, rvalue: &bcu_mir::Rvalue) -> bcu_mir::Rvalue {
        match rvalue {
            bcu_mir::Rvalue::TraceHookSettings { with_settings } => {
                bcu_mir::Rvalue::TraceHookSettings {
                    with_settings: *with_settings,
                }
            }
            bcu_mir::Rvalue::Use(op) => bcu_mir::Rvalue::Use(self.remap_operand(op)),
            bcu_mir::Rvalue::Narrow(op) => bcu_mir::Rvalue::Narrow(self.remap_operand(op)),
            bcu_mir::Rvalue::Widen(op) => bcu_mir::Rvalue::Widen(self.remap_operand(op)),
            bcu_mir::Rvalue::IsOmitted(p) => bcu_mir::Rvalue::IsOmitted(p.clone()),
            bcu_mir::Rvalue::Take(p) => bcu_mir::Rvalue::Take(p.clone()),
            bcu_mir::Rvalue::BinaryOp {
                op,
                kind,
                left,
                right,
            } => bcu_mir::Rvalue::BinaryOp {
                op: *op,
                kind: *kind,
                left: self.remap_operand(left),
                right: self.remap_operand(right),
            },
            bcu_mir::Rvalue::UnaryOp { op, operand } => bcu_mir::Rvalue::UnaryOp {
                op: *op,
                operand: self.remap_operand(operand),
            },
            bcu_mir::Rvalue::Convert { from, to, operand } => bcu_mir::Rvalue::Convert {
                from: *from,
                to: *to,
                operand: self.remap_operand(operand),
            },
            bcu_mir::Rvalue::ConcatStrings(parts) => bcu_mir::Rvalue::ConcatStrings(
                parts.iter().map(|p| self.remap_operand(p)).collect(),
            ),
            bcu_mir::Rvalue::Array(elem_ty, elems) => bcu_mir::Rvalue::Array(
                self.remap_template(elem_ty),
                elems.iter().map(|e| self.remap_operand(e)).collect(),
            ),
            bcu_mir::Rvalue::Uint8Array(bytes) => bcu_mir::Rvalue::Uint8Array(bytes.clone()),
            bcu_mir::Rvalue::Map(key_ty, val_ty, entries) => bcu_mir::Rvalue::Map(
                self.remap_template(key_ty),
                self.remap_template(val_ty),
                entries
                    .iter()
                    .map(|(k, v)| (self.remap_operand(k), self.remap_operand(v)))
                    .collect(),
            ),
            bcu_mir::Rvalue::Aggregate { kind, fields } => bcu_mir::Rvalue::Aggregate {
                kind: self.remap_aggregate_kind(kind),
                fields: fields.iter().map(|f| self.remap_operand(f)).collect(),
            },
            bcu_mir::Rvalue::Discriminant(p) => bcu_mir::Rvalue::Discriminant(p.clone()),
            bcu_mir::Rvalue::TypeTag(p) => bcu_mir::Rvalue::TypeTag(p.clone()),
            bcu_mir::Rvalue::Len(p) => bcu_mir::Rvalue::Len(p.clone()),
            bcu_mir::Rvalue::IsType { operand, test } => bcu_mir::Rvalue::IsType {
                operand: self.remap_operand(operand),
                test: self.remap_type_test(test),
            },
            bcu_mir::Rvalue::IsTypeTag { operand, tag } => bcu_mir::Rvalue::IsTypeTag {
                operand: self.remap_operand(operand),
                tag: *tag,
            },
            bcu_mir::Rvalue::SatisfiesBound { ty, bound } => bcu_mir::Rvalue::SatisfiesBound {
                ty: self.remap_operand(ty),
                bound: self.remap_template_interface(bound),
            },
            bcu_mir::Rvalue::MakeClosure {
                lambda_idx,
                captures,
                type_arg_templates,
            } => bcu_mir::Rvalue::MakeClosure {
                lambda_idx: *lambda_idx,
                captures: captures.iter().map(|c| self.remap_operand(c)).collect(),
                type_arg_templates: type_arg_templates
                    .iter()
                    .map(|t| self.remap_template(t))
                    .collect(),
            },
            bcu_mir::Rvalue::MakeBoundMethod {
                func,
                receiver,
                frame,
            } => bcu_mir::Rvalue::MakeBoundMethod {
                func: self.remap_func(*func),
                receiver: self.remap_operand(receiver),
                frame: match frame {
                    bcu_mir::BoundFrame::Receiver => bcu_mir::BoundFrame::Receiver,
                    bcu_mir::BoundFrame::Explicit(ts) => bcu_mir::BoundFrame::Explicit(
                        ts.iter().map(|t| self.remap_template(t)).collect(),
                    ),
                },
            },
            bcu_mir::Rvalue::MakeVirtualBoundMethod {
                iface,
                method,
                receiver,
                type_args,
            } => bcu_mir::Rvalue::MakeVirtualBoundMethod {
                iface: self.remap_template_interface(iface),
                method: method.clone(),
                receiver: self.remap_operand(receiver),
                type_args: type_args.iter().map(|t| self.remap_template(t)).collect(),
            },
            bcu_mir::Rvalue::MakeVirtualFunction {
                self_ty,
                iface,
                method,
                type_args,
            } => bcu_mir::Rvalue::MakeVirtualFunction {
                self_ty: self.remap_template(self_ty),
                iface: self.remap_template_interface(iface),
                method: method.clone(),
                type_args: type_args.iter().map(|a| self.remap_operand(a)).collect(),
            },
            bcu_mir::Rvalue::VirtualFieldAccess {
                iface,
                receiver,
                field_index,
                field,
            } => bcu_mir::Rvalue::VirtualFieldAccess {
                iface: self.remap_template_interface(iface),
                receiver: self.remap_operand(receiver),
                field_index: *field_index,
                field: field.clone(),
            },
            bcu_mir::Rvalue::MakeGenericFunction {
                func,
                type_arg_templates,
            } => bcu_mir::Rvalue::MakeGenericFunction {
                func: self.remap_func(*func),
                type_arg_templates: type_arg_templates
                    .iter()
                    .map(|t| self.remap_template(t))
                    .collect(),
            },
            bcu_mir::Rvalue::MakeGenericFunctionFromValue {
                value,
                type_arg_templates,
            } => bcu_mir::Rvalue::MakeGenericFunctionFromValue {
                value: self.remap_operand(value),
                type_arg_templates: type_arg_templates
                    .iter()
                    .map(|t| self.remap_template(t))
                    .collect(),
            },
            bcu_mir::Rvalue::LoadType {
                template,
                scoped_ty,
            } => bcu_mir::Rvalue::LoadType {
                template: self.remap_template(template),
                scoped_ty: scoped_ty
                    .as_deref()
                    .map(|ty| Box::new(self.remap_runtime_ty(ty))),
            },
            bcu_mir::Rvalue::CurrentPackage => bcu_mir::Rvalue::CurrentPackage,
        }
    }

    fn remap_aggregate_kind(&mut self, kind: &bcu_mir::AggregateKind) -> bcu_mir::AggregateKind {
        match kind {
            bcu_mir::AggregateKind::Array => bcu_mir::AggregateKind::Array,
            bcu_mir::AggregateKind::Class {
                class,
                type_arg_templates,
                finalizable,
            } => bcu_mir::AggregateKind::Class {
                class: self.remap_type_def(*class),
                type_arg_templates: type_arg_templates
                    .iter()
                    .map(|t| self.remap_template(t))
                    .collect(),
                finalizable: *finalizable,
            },
            bcu_mir::AggregateKind::Tuple { element_templates } => bcu_mir::AggregateKind::Tuple {
                element_templates: element_templates
                    .iter()
                    .map(|t| self.remap_template(t))
                    .collect(),
            },
        }
    }

    fn remap_operand(&mut self, operand: &bcu_mir::Operand) -> bcu_mir::Operand {
        match operand {
            bcu_mir::Operand::Copy(p) => bcu_mir::Operand::Copy(p.clone()),
            bcu_mir::Operand::Move(p) => bcu_mir::Operand::Move(p.clone()),
            bcu_mir::Operand::Constant(c) => bcu_mir::Operand::Constant(self.remap_constant(c)),
        }
    }

    fn remap_constant(&mut self, constant: &bcu_mir::Constant) -> bcu_mir::Constant {
        match constant {
            bcu_mir::Constant::Int(v) => bcu_mir::Constant::Int(*v),
            bcu_mir::Constant::Bigint(v) => bcu_mir::Constant::Bigint(v.clone()),
            bcu_mir::Constant::Float(v) => bcu_mir::Constant::Float(*v),
            bcu_mir::Constant::String(v) => bcu_mir::Constant::String(v.clone()),
            bcu_mir::Constant::Bool(v) => bcu_mir::Constant::Bool(*v),
            bcu_mir::Constant::Null => bcu_mir::Constant::Null,
            bcu_mir::Constant::OmittedArg => bcu_mir::Constant::OmittedArg,
            bcu_mir::Constant::Function(id) => bcu_mir::Constant::Function(self.remap_func(*id)),
            bcu_mir::Constant::GlobalItem(id) => {
                bcu_mir::Constant::GlobalItem(self.remap_global(*id))
            }
            bcu_mir::Constant::GlobalInitializer(id) => {
                bcu_mir::Constant::GlobalInitializer(self.remap_func(*id))
            }
            bcu_mir::Constant::GenericFunction { func, type_args } => {
                bcu_mir::Constant::GenericFunction {
                    func: self.remap_func(*func),
                    type_args: type_args
                        .iter()
                        .map(|t| self.remap_realized_ty(t))
                        .collect(),
                }
            }
            bcu_mir::Constant::EnumVariant { enum_ref, index } => bcu_mir::Constant::EnumVariant {
                enum_ref: self.remap_type_def(*enum_ref),
                index: *index,
            },
        }
    }

    fn remap_switch_key(&mut self, key: bcu_mir::SwitchKey) -> bcu_mir::SwitchKey {
        match key {
            bcu_mir::SwitchKey::Int(v) => bcu_mir::SwitchKey::Int(v),
            bcu_mir::SwitchKey::Class(id) => bcu_mir::SwitchKey::Class(self.remap_type_def(id)),
        }
    }

    fn remap_type_test(&mut self, test: &bcu_mir::TypeTest) -> bcu_mir::TypeTest {
        match test {
            bcu_mir::TypeTest::Class { class, args } => bcu_mir::TypeTest::Class {
                class: self.remap_type_def(*class),
                args: args.iter().map(|t| self.remap_template(t)).collect(),
            },
            bcu_mir::TypeTest::Enum(id) => bcu_mir::TypeTest::Enum(self.remap_type_def(*id)),
            bcu_mir::TypeTest::Template(t) => bcu_mir::TypeTest::Template(self.remap_template(t)),
        }
    }
}
