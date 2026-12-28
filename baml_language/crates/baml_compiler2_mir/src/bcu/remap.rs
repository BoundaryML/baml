//! Cross-package `MirFunctionBody` ID remapping for O2 inlining, plus
//! in-place worker-delta ID remapping for parallel lowering & inlining.

use baml_bcu::{BcuSpan, FuncId, FuncKey, GlobalId, LocalFunc, TypeDefId, mir as bcu_mir};
use baml_type::WireName;

use super::{BcuResolver, ModuleInterner, intern::DeltaRemap};

/// Remap every module-local ID (`TypeDefId`, `GlobalId`, `FuncId`, `BcuFileId`,
/// `BcuSpan`) in `body` from `src` into `dst`, re-canonicalizing union ordering
/// in local/capture types for `dst`'s `TypeDefId` order.
///
/// Only touches the executable `MirFunctionBody` — skips `signature`,
/// `span`, and `lambdas` so unused foreign imports are never
/// pulled into `dst`.
pub(crate) fn remap_mir_body<'db>(
    body: &bcu_mir::MirFunctionBody,
    src: &BcuResolver<'_, 'db>,
    dst: &mut ModuleInterner<'db>,
) -> bcu_mir::MirFunctionBody {
    let mut r = Remapper { src, dst };
    r.remap_body(body)
}

/// Remap a foreign function's `inline_scopes` (e.g. from Step-1 mandatory
/// `inline` expansion) from `src` into `dst`.
pub(crate) fn remap_inline_scopes<'db>(
    scopes: &[bcu_mir::InlineScope],
    src: &BcuResolver<'_, 'db>,
    dst: &mut ModuleInterner<'db>,
) -> Vec<bcu_mir::InlineScope> {
    let mut r = Remapper { src, dst };
    scopes
        .iter()
        .map(|scope| bcu_mir::InlineScope {
            callee: r.remap_inline_callee(&scope.callee),
            call_span: r.remap_span(scope.call_span),
            parent: scope.parent,
        })
        .collect()
}

struct Remapper<'a, 'b, 'db> {
    src: &'a BcuResolver<'b, 'db>,
    dst: &'a mut ModuleInterner<'db>,
}

impl Remapper<'_, '_, '_> {
    fn remap_file(&mut self, file: baml_bcu::BcuFileId) -> Option<baml_bcu::BcuFileId> {
        if let Some(sf) = self.src.resolve_file(file) {
            return Some(self.dst.intern_file(sf));
        }
        let (owner, path, line_starts) = self.src.file_meta(file)?;
        Some(
            self.dst
                .intern_foreign_file_entry(owner, path.to_owned(), line_starts.to_vec()),
        )
    }

    fn remap_span(&mut self, span: Option<BcuSpan>) -> Option<BcuSpan> {
        let span = span?;
        let file = self.remap_file(span.file)?;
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

    fn remap_inline_callee(&mut self, callee: &bcu_mir::InlineCallee) -> bcu_mir::InlineCallee {
        match callee {
            bcu_mir::InlineCallee::Func(id) => bcu_mir::InlineCallee::Func(self.remap_func(*id)),
            bcu_mir::InlineCallee::Inline { name, file } => bcu_mir::InlineCallee::Inline {
                name: name.clone(),
                file: file.and_then(|f| self.remap_file(f)),
            },
            bcu_mir::InlineCallee::Synthetic {
                parent,
                kind,
                ordinal,
            } => bcu_mir::InlineCallee::Synthetic {
                parent: Box::new(self.remap_inline_callee(parent)),
                kind: *kind,
                ordinal: *ordinal,
            },
        }
    }

    fn remap_runtime_ty(&mut self, ty: &bcu_mir::RuntimeTy) -> bcu_mir::RuntimeTy {
        ty.map_heads(&mut |id: &TypeDefId| self.remap_type_def(*id))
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
            bcu_mir::Terminator::Throw { value } => bcu_mir::Terminator::Throw {
                value: self.remap_operand(value),
            },
            bcu_mir::Terminator::Rethrow { value, context } => bcu_mir::Terminator::Rethrow {
                value: self.remap_operand(value),
                context: self.remap_operand(context),
            },
            bcu_mir::Terminator::HeapCall {
                op,
                type_args,
                args,
                destination,
                target,
                unwind,
            } => bcu_mir::Terminator::HeapCall {
                op: *op,
                type_args: type_args.iter().map(|a| self.remap_operand(a)).collect(),
                args: args.iter().map(|a| self.remap_operand(a)).collect(),
                destination: destination.clone(),
                target: *target,
                unwind: *unwind,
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
            bcu_mir::Rvalue::Site(token) => bcu_mir::Rvalue::Site(*token),
            bcu_mir::Rvalue::PackageConst(slot) => {
                let target_root = self.src.resolve_dep_slot(*slot);
                let dst_slot = self.dst.intern_dep_slot(target_root);
                bcu_mir::Rvalue::PackageConst(dst_slot)
            }
            bcu_mir::Rvalue::Heap { op, args } => bcu_mir::Rvalue::Heap {
                op: *op,
                args: args.iter().map(|a| self.remap_operand(a)).collect(),
            },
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

// ============================================================================
// In-place worker-delta remapping for parallel lowering & O2 inlining
// ============================================================================

/// Remap a worker-local [`FuncKey`] into the main interner's ID space using a
/// [`DeltaRemap`] whose `deps`, `types`, and `globals` tables are populated.
pub(super) fn remap_func_key_with_delta(key: &FuncKey, remap: &DeltaRemap) -> FuncKey {
    let mut out = key.clone();
    remap_func_key_in_place(&mut out, remap);
    out
}

/// Remap every worker-local import ID (`>= base.*`) inside a lowered
/// [`LocalFunc`] into the main interner's ID space in place.
pub(super) fn remap_local_func_in_place(local_func: &mut LocalFunc, remap: &DeltaRemap) {
    if remap.is_identity() {
        return;
    }
    remap_func_key_in_place(&mut local_func.key, remap);
    if let Some(file) = &mut local_func.file {
        *file = remap.file(*file);
    }
    remap_mir_function_in_place(&mut local_func.body, remap);
}

/// Remap every worker-local import ID (`>= base.*`) inside a [`MirFunction`]
/// (including nested `lambdas`, `signature`, and `inline_scopes`)
/// into the main interner's ID space in place.
pub(super) fn remap_mir_function_in_place(func: &mut bcu_mir::MirFunction, remap: &DeltaRemap) {
    if remap.is_identity() {
        return;
    }
    let mut r = DeltaInPlaceRemapper { remap };
    r.remap_mir_function(func);
}

fn remap_func_key_in_place(key: &mut FuncKey, remap: &DeltaRemap) {
    match key {
        FuncKey::Free(wn) => {
            let new_slot = remap.dep_slot(wn.slot());
            if new_slot != wn.slot() {
                *wn = WireName::qualified(new_slot, wn.namespace().clone(), wn.name().clone());
            }
        }
        FuncKey::Method { class, .. } => {
            *class = remap.type_def(*class);
        }
        FuncKey::InterfaceDefault { interface, .. }
        | FuncKey::DefaultImplMethod { interface, .. } => {
            *interface = remap.type_def(*interface);
        }
        FuncKey::ImplMethod { slot, impl_key, .. } => {
            *slot = remap.dep_slot(*slot);
            remap_impl_key_in_place(impl_key, remap);
        }
        FuncKey::GlobalInit(global) => {
            *global = remap.global(*global);
        }
        FuncKey::TagThunk { owner, .. } => {
            *owner = remap.type_def(*owner);
        }
        FuncKey::PackageInit | FuncKey::TestInit => {}
    }
}

fn remap_impl_key_in_place(key: &mut bcu_mir::ImplKey, remap: &DeltaRemap) {
    if remap.types_are_identity() {
        return;
    }
    key.interface = remap.type_def(key.interface);
    remap_template_in_place(&mut key.for_ty_pattern, remap);
    for arg in &mut key.interface_args {
        remap_template_in_place(arg, remap);
    }
    for bounds in &mut key.generic_param_bounds {
        for bound in bounds {
            remap_bound_in_place(bound, remap);
        }
    }
}

fn remap_bound_in_place(bound: &mut bcu_mir::RuntimeInterfaceBound, remap: &DeltaRemap) {
    bound.interface = remap.type_def(bound.interface);
    for arg in &mut bound.args {
        remap_template_in_place(arg, remap);
    }
    for (_, ty) in &mut bound.assoc {
        remap_template_in_place(ty, remap);
    }
}

fn remap_template_in_place(ty: &mut bcu_mir::TyTemplate, remap: &DeltaRemap) {
    if remap.types_are_identity() {
        return;
    }
    let mut changed = false;
    let mapped = ty.map_heads(&mut |id: &TypeDefId| {
        let new_id = remap.type_def(*id);
        if new_id != *id {
            changed = true;
        }
        new_id
    });
    if changed {
        *ty = mapped;
    }
}

fn remap_template_interface_in_place(iface: &mut bcu_mir::TyTemplateInterface, remap: &DeltaRemap) {
    if remap.types_are_identity() {
        return;
    }
    let mut changed = false;
    let mapped = iface.map_heads(&mut |id: &TypeDefId| {
        let new_id = remap.type_def(*id);
        if new_id != *id {
            changed = true;
        }
        new_id
    });
    if changed {
        *iface = mapped;
    }
}

fn remap_realized_ty_in_place(ty: &mut bcu_mir::RealizedTy, remap: &DeltaRemap) {
    if remap.types_are_identity() {
        return;
    }
    let mut changed = false;
    let mapped = ty.map_heads(&mut |id: &TypeDefId| {
        let new_id = remap.type_def(*id);
        if new_id != *id {
            changed = true;
        }
        new_id
    });
    if changed {
        *ty = mapped;
    }
}

fn remap_runtime_ty_in_place(ty: &mut bcu_mir::RuntimeTy, remap: &DeltaRemap) {
    if remap.types_are_identity() {
        return;
    }
    let mut changed = false;
    let mapped = ty.map_heads(&mut |id: &TypeDefId| {
        let new_id = remap.type_def(*id);
        if new_id != *id {
            changed = true;
        }
        new_id
    });
    if changed {
        *ty = mapped;
    }
}

struct DeltaInPlaceRemapper<'a> {
    remap: &'a DeltaRemap,
}

impl DeltaInPlaceRemapper<'_> {
    fn remap_span(&self, span: &mut Option<BcuSpan>) {
        if let Some(s) = span {
            s.file = self.remap.file(s.file);
        }
    }

    fn remap_runtime_ty(&self, ty: &mut bcu_mir::RuntimeTy) {
        if self.remap.types_are_identity() {
            return;
        }
        let mut changed = false;
        let mapped = ty.map_heads(&mut |id: &TypeDefId| {
            let new_id = self.remap.type_def(*id);
            if new_id != *id {
                changed = true;
            }
            new_id
        });
        if changed {
            *ty = mapped;
        }
    }

    fn remap_inline_callee(&self, callee: &mut bcu_mir::InlineCallee) {
        match callee {
            bcu_mir::InlineCallee::Func(id) => {
                *id = self.remap.func(*id);
            }
            bcu_mir::InlineCallee::Inline { file, .. } => {
                if let Some(f) = file {
                    *f = self.remap.file(*f);
                }
            }
            bcu_mir::InlineCallee::Synthetic { parent, .. } => {
                self.remap_inline_callee(parent);
            }
        }
    }

    fn remap_signature(&self, sig: &mut bcu_mir::RuntimeSignature) {
        if self.remap.types_are_identity() {
            return;
        }
        for ty in &mut sig.param_types {
            remap_template_in_place(ty, self.remap);
        }
        remap_template_in_place(&mut sig.return_type, self.remap);
        remap_template_in_place(&mut sig.throws_type, self.remap);
        for bounds in &mut sig.generic_param_bounds {
            for bound in bounds {
                remap_bound_in_place(bound, self.remap);
            }
        }
    }

    fn remap_mir_function(&mut self, func: &mut bcu_mir::MirFunction) {
        self.remap_span(&mut func.span);
        match &mut func.kind {
            bcu_mir::MirFunctionKind::Bytecode(body) => self.remap_body(body),
            bcu_mir::MirFunctionKind::Builtin { .. } => {}
        }
        for lambda in &mut func.lambdas {
            self.remap_mir_function(lambda);
        }
        if let Some(sig) = &mut func.signature {
            self.remap_signature(sig);
        }
        for scope in &mut func.inline_scopes {
            self.remap_inline_callee(&mut scope.callee);
            self.remap_span(&mut scope.call_span);
        }
    }

    fn remap_body(&mut self, body: &mut bcu_mir::MirFunctionBody) {
        for local in &mut body.locals {
            self.remap_runtime_ty(&mut local.ty);
            self.remap_span(&mut local.span);
            self.remap_span(&mut local.scope_span);
        }
        for ty in body.captures.iter_mut().flatten() {
            self.remap_runtime_ty(ty);
        }
        for block in &mut body.blocks {
            self.remap_block(block);
        }
    }

    fn remap_block(&mut self, block: &mut bcu_mir::BasicBlock) {
        for stmt in &mut block.statements {
            self.remap_statement_kind(&mut stmt.kind);
            self.remap_span(&mut stmt.span);
        }
        if let Some(term) = &mut block.terminator {
            self.remap_terminator(term);
        }
        self.remap_span(&mut block.span);
        self.remap_span(&mut block.terminator_span);
    }

    fn remap_statement_kind(&mut self, kind: &mut bcu_mir::StatementKind) {
        match kind {
            bcu_mir::StatementKind::Assign { value, .. } => self.remap_rvalue(value),
            bcu_mir::StatementKind::Drop(_)
            | bcu_mir::StatementKind::FreshCell { .. }
            | bcu_mir::StatementKind::Nop => {}
            bcu_mir::StatementKind::Intrinsic { args, .. } => {
                for arg in args {
                    self.remap_operand(arg);
                }
            }
            bcu_mir::StatementKind::VirtualFieldStore {
                iface,
                receiver,
                value,
                ..
            } => {
                remap_template_interface_in_place(iface, self.remap);
                self.remap_operand(receiver);
                self.remap_operand(value);
            }
            bcu_mir::StatementKind::StoreGlobal { global, value } => {
                *global = self.remap.global(*global);
                self.remap_operand(value);
            }
        }
    }

    fn remap_terminator(&mut self, term: &mut bcu_mir::Terminator) {
        match term {
            bcu_mir::Terminator::Goto { .. }
            | bcu_mir::Terminator::Return
            | bcu_mir::Terminator::Unreachable
            | bcu_mir::Terminator::Await { .. } => {}
            bcu_mir::Terminator::Branch { condition, .. } => self.remap_operand(condition),
            bcu_mir::Terminator::NarrowBind { source, test, .. } => {
                self.remap_operand(source);
                self.remap_type_test(test);
            }
            bcu_mir::Terminator::Switch {
                discriminant,
                arms,
                arm_names,
                ..
            } => {
                self.remap_operand(discriminant);
                for (key, _) in arms {
                    self.remap_switch_key(key);
                }
                for (key, _) in arm_names {
                    self.remap_switch_key(key);
                }
            }
            bcu_mir::Terminator::Call { callee, args, .. }
            | bcu_mir::Terminator::CallValue { callee, args, .. } => {
                self.remap_operand(callee);
                for arg in args {
                    self.remap_operand(arg);
                }
            }
            bcu_mir::Terminator::VirtualCall { iface, args, .. } => {
                remap_template_interface_in_place(iface, self.remap);
                for arg in args {
                    self.remap_operand(arg);
                }
            }
            bcu_mir::Terminator::Spawn { plan, .. } => self.remap_operand(plan),
            bcu_mir::Terminator::Throw { value } => self.remap_operand(value),
            bcu_mir::Terminator::Rethrow { value, context } => {
                self.remap_operand(value);
                self.remap_operand(context);
            }
            bcu_mir::Terminator::HeapCall {
                type_args, args, ..
            } => {
                for ta in type_args {
                    self.remap_operand(ta);
                }
                for arg in args {
                    self.remap_operand(arg);
                }
            }
        }
    }

    fn remap_rvalue(&mut self, rvalue: &mut bcu_mir::Rvalue) {
        match rvalue {
            bcu_mir::Rvalue::TraceHookSettings { .. }
            | bcu_mir::Rvalue::IsOmitted(_)
            | bcu_mir::Rvalue::Take(_)
            | bcu_mir::Rvalue::Uint8Array(_)
            | bcu_mir::Rvalue::Discriminant(_)
            | bcu_mir::Rvalue::TypeTag(_)
            | bcu_mir::Rvalue::Len(_)
            | bcu_mir::Rvalue::Site(_) => {}
            bcu_mir::Rvalue::PackageConst(slot) => {
                *slot = self.remap.dep_slot(*slot);
            }
            bcu_mir::Rvalue::Use(op)
            | bcu_mir::Rvalue::Narrow(op)
            | bcu_mir::Rvalue::Widen(op)
            | bcu_mir::Rvalue::UnaryOp { operand: op, .. }
            | bcu_mir::Rvalue::Convert { operand: op, .. }
            | bcu_mir::Rvalue::IsTypeTag { operand: op, .. } => self.remap_operand(op),
            bcu_mir::Rvalue::BinaryOp { left, right, .. } => {
                self.remap_operand(left);
                self.remap_operand(right);
            }
            bcu_mir::Rvalue::ConcatStrings(parts) => {
                for p in parts {
                    self.remap_operand(p);
                }
            }
            bcu_mir::Rvalue::Heap { args, .. } => {
                for arg in args {
                    self.remap_operand(arg);
                }
            }
            bcu_mir::Rvalue::Array(elem_ty, elems) => {
                remap_template_in_place(elem_ty, self.remap);
                for e in elems {
                    self.remap_operand(e);
                }
            }
            bcu_mir::Rvalue::Map(key_ty, val_ty, entries) => {
                remap_template_in_place(key_ty, self.remap);
                remap_template_in_place(val_ty, self.remap);
                for (k, v) in entries {
                    self.remap_operand(k);
                    self.remap_operand(v);
                }
            }
            bcu_mir::Rvalue::Aggregate { kind, fields } => {
                self.remap_aggregate_kind(kind);
                for f in fields {
                    self.remap_operand(f);
                }
            }
            bcu_mir::Rvalue::IsType { operand, test } => {
                self.remap_operand(operand);
                self.remap_type_test(test);
            }
            bcu_mir::Rvalue::SatisfiesBound { ty, bound } => {
                self.remap_operand(ty);
                remap_template_interface_in_place(bound, self.remap);
            }
            bcu_mir::Rvalue::MakeClosure {
                captures,
                type_arg_templates,
                ..
            } => {
                for c in captures {
                    self.remap_operand(c);
                }
                for t in type_arg_templates {
                    remap_template_in_place(t, self.remap);
                }
            }
            bcu_mir::Rvalue::MakeBoundMethod {
                func,
                receiver,
                frame,
            } => {
                *func = self.remap.func(*func);
                self.remap_operand(receiver);
                match frame {
                    bcu_mir::BoundFrame::Receiver => {}
                    bcu_mir::BoundFrame::Explicit(ts) => {
                        for t in ts {
                            remap_template_in_place(t, self.remap);
                        }
                    }
                }
            }
            bcu_mir::Rvalue::MakeVirtualBoundMethod {
                iface,
                receiver,
                type_args,
                ..
            } => {
                remap_template_interface_in_place(iface, self.remap);
                self.remap_operand(receiver);
                for t in type_args {
                    remap_template_in_place(t, self.remap);
                }
            }
            bcu_mir::Rvalue::MakeVirtualFunction {
                self_ty,
                iface,
                type_args,
                ..
            } => {
                remap_template_in_place(self_ty, self.remap);
                remap_template_interface_in_place(iface, self.remap);
                for a in type_args {
                    self.remap_operand(a);
                }
            }
            bcu_mir::Rvalue::VirtualFieldAccess {
                iface, receiver, ..
            } => {
                remap_template_interface_in_place(iface, self.remap);
                self.remap_operand(receiver);
            }
            bcu_mir::Rvalue::MakeGenericFunction {
                func,
                type_arg_templates,
            } => {
                *func = self.remap.func(*func);
                for t in type_arg_templates {
                    remap_template_in_place(t, self.remap);
                }
            }
            bcu_mir::Rvalue::MakeGenericFunctionFromValue {
                value,
                type_arg_templates,
            } => {
                self.remap_operand(value);
                for t in type_arg_templates {
                    remap_template_in_place(t, self.remap);
                }
            }
            bcu_mir::Rvalue::LoadType {
                template,
                scoped_ty,
            } => {
                remap_template_in_place(template, self.remap);
                if let Some(ty) = scoped_ty {
                    remap_runtime_ty_in_place(ty, self.remap);
                }
            }
        }
    }

    fn remap_aggregate_kind(&self, kind: &mut bcu_mir::AggregateKind) {
        match kind {
            bcu_mir::AggregateKind::Array => {}
            bcu_mir::AggregateKind::Class {
                class,
                type_arg_templates,
                ..
            } => {
                *class = self.remap.type_def(*class);
                for t in type_arg_templates {
                    remap_template_in_place(t, self.remap);
                }
            }
            bcu_mir::AggregateKind::Tuple { element_templates } => {
                for t in element_templates {
                    remap_template_in_place(t, self.remap);
                }
            }
        }
    }

    fn remap_operand(&self, operand: &mut bcu_mir::Operand) {
        match operand {
            bcu_mir::Operand::Copy(_) | bcu_mir::Operand::Move(_) => {}
            bcu_mir::Operand::Constant(c) => self.remap_constant(c),
        }
    }

    fn remap_constant(&self, constant: &mut bcu_mir::Constant) {
        match constant {
            bcu_mir::Constant::Int(_)
            | bcu_mir::Constant::Bigint(_)
            | bcu_mir::Constant::Float(_)
            | bcu_mir::Constant::String(_)
            | bcu_mir::Constant::Bool(_)
            | bcu_mir::Constant::Null
            | bcu_mir::Constant::OmittedArg => {}
            bcu_mir::Constant::Function(id) | bcu_mir::Constant::GlobalInitializer(id) => {
                *id = self.remap.func(*id);
            }
            bcu_mir::Constant::GlobalItem(id) => {
                *id = self.remap.global(*id);
            }
            bcu_mir::Constant::GenericFunction { func, type_args } => {
                *func = self.remap.func(*func);
                for t in type_args {
                    remap_realized_ty_in_place(t, self.remap);
                }
            }
            bcu_mir::Constant::EnumVariant { enum_ref, .. } => {
                *enum_ref = self.remap.type_def(*enum_ref);
            }
        }
    }

    fn remap_switch_key(&self, key: &mut bcu_mir::SwitchKey) {
        match key {
            bcu_mir::SwitchKey::Int(_) => {}
            bcu_mir::SwitchKey::Class(id) => {
                *id = self.remap.type_def(*id);
            }
        }
    }

    fn remap_type_test(&self, test: &mut bcu_mir::TypeTest) {
        match test {
            bcu_mir::TypeTest::Class { class, args } => {
                *class = self.remap.type_def(*class);
                for t in args {
                    remap_template_in_place(t, self.remap);
                }
            }
            bcu_mir::TypeTest::Enum(id) => {
                *id = self.remap.type_def(*id);
            }
            bcu_mir::TypeTest::Template(t) => {
                remap_template_in_place(t, self.remap);
            }
        }
    }
}
