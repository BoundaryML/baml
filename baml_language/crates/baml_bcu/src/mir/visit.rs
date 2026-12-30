//! The one exhaustive walk over MIR and the declarations that carry it.
//!
//! [`MirVisitor`] (shared, with early exit through [`ControlFlow`]) and
//! [`MirVisitorMut`] (in place) are generated from one macro body, so every
//! MIR enum is matched exhaustively exactly once here. A client overrides the
//! `visit_*` hooks it cares about and calls the matching `super_*` method to
//! keep descending; every `visit_*` hook defaults to its `super_*` walk, and
//! the leaf hooks (ids, locals, block references) default to doing nothing.
//!
//! # Walk order
//!
//! Children are visited in field-declaration order, with one exception:
//! a [`MirFunctionBody`] visits its locals, then its captures, then its
//! blocks. A place is visited from its outermost projection inward, so an
//! index local comes before the local the place is rooted in. Type heads are
//! visited in the order `visit_heads` reaches them. This is the order the
//! `.bcu` remapper interns ids in; clients whose output depends on visit order
//! may rely on it.

use std::{convert::Infallible, ops::ControlFlow};

use super::{
    AggregateKind, BasicBlock, BoundFrame, CellId, Constant, ImplKey, ImplRule, InlineCallee,
    InlineScope, InlineScopeId, Local, LocalDecl, MirFunction, MirFunctionBody, MirFunctionKind,
    Operand, Place, RealizedTy, RuntimeInterface, RuntimeInterfaceBound, RuntimeSignature,
    RuntimeTy, Rvalue, Statement, StatementKind, SwitchKey, Terminator, TyTemplate,
    TyTemplateInterface, TypeTest,
};
use crate::{
    ids::{BcuFileId, BcuSpan, FuncId, GlobalId, TypeDefId},
    mir::BlockId,
    module::{FuncKey, LocalFunc, LocalGlobal, LocalTypeDecl, LocalTypeDef},
};

/// How a whole [`Place`] is used where it appears.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlaceUse {
    /// Read by an [`Operand::Copy`].
    Copy,
    /// Read by an [`Operand::Move`].
    Move,
    /// Read in place: `IsOmitted`, `Take`, `Discriminant`, `TypeTag`, `Len`,
    /// or the future an `Await` waits on.
    Read,
    /// Written: an assignment or call destination, or a spawned future.
    Write,
    /// Dropped by [`StatementKind::Drop`].
    Drop,
}

/// Where a [`Local`] is mentioned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LocalUse {
    /// The whole place is this local, used as given.
    Whole(PlaceUse),
    /// The local a projected or dereferenced place is rooted in; the place is
    /// used as given.
    Base(PlaceUse),
    /// The index local of a [`Place::Index`].
    Index,
    /// The local [`StatementKind::FreshCell`] gives a new cell.
    FreshCell,
    /// The local [`Terminator::NarrowBind`] binds on success.
    Bind,
    /// A handler block's landing slot.
    Landing,
}

/// Where a [`FuncId`] is mentioned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FuncUse {
    /// [`Constant::Function`].
    Constant,
    /// [`Constant::GlobalInitializer`].
    GlobalInitializer,
    /// [`Constant::GenericFunction`].
    GenericConstant,
    /// [`Rvalue::MakeBoundMethod`].
    BoundMethod,
    /// [`Rvalue::MakeGenericFunction`].
    GenericFunction,
    /// [`InlineCallee::Func`].
    InlineCallee,
    /// A class's inherent method.
    ClassMethod,
    /// A class's `cleanup` finalizer.
    Cleanup,
    /// An interface method's default body.
    InterfaceDefault,
    /// Conditional tuple-`Compare` fallback helper.
    TupleCompareDefault,
    /// A method an `implements` block provides.
    ImplMethod,
    /// A typed tag's zero-arg pure builder thunk.
    TagThunk,
}

/// Where a [`GlobalId`] is mentioned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GlobalUse {
    /// [`Constant::GlobalItem`].
    Read,
    /// [`StatementKind::StoreGlobal`].
    Write,
    /// The global a [`FuncKey::GlobalInit`] initializes.
    Init,
}

/// Where a [`BlockId`] is mentioned.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlockUse {
    /// A terminator's normal successor.
    Successor,
    /// A handler a terminator or a block unwinds to.
    Unwind,
    /// The handler whose body a block is lexically part of.
    Handling,
}

/// Propagate a hook's result: `?` on the shared walk, a plain call on the
/// mutable one.
macro_rules! flow {
    (shared, $e:expr) => {
        $e?
    };
    (unique, $e:expr) => {
        $e
    };
}

/// Visit every type head of `$ty` with `visit_type_def`.
macro_rules! heads {
    (shared, $this:ident, $ty:expr) => {{
        let mut flow = ControlFlow::Continue(());
        $ty.visit_heads(&mut |head| {
            if flow.is_continue() {
                flow = $this.visit_type_def(head);
            }
        });
        flow
    }};
    (unique, $this:ident, $ty:expr) => {
        $ty.visit_heads_mut(&mut |head| $this.visit_type_def(head))
    };
}

macro_rules! make_mir_visitor {
    (
        $(#[$doc:meta])*
        $Visitor:ident [$($generics:tt)*],
        $mode:ident,
        $Out:ty,
        $done:expr,
        [$($lt:lifetime)?],
        [$($mut:tt)?]
    ) => {
        $(#[$doc])*
        pub trait $Visitor<$($generics)*> {
            // ---- Leaves -------------------------------------------------

            fn visit_type_def(&mut self, _id: &$($mut)? TypeDefId) -> $Out {
                $done
            }

            fn visit_func(&mut self, _id: &$($mut)? FuncId, _use: FuncUse) -> $Out {
                $done
            }

            fn visit_global(&mut self, _id: &$($mut)? GlobalId, _use: GlobalUse) -> $Out {
                $done
            }

            fn visit_file(&mut self, _id: &$($mut)? BcuFileId) -> $Out {
                $done
            }

            fn visit_local(&mut self, _local: &$($mut)? Local, _use: LocalUse) -> $Out {
                $done
            }

            /// A capture slot index, from [`Place::Capture`] or [`CellId::Capture`].
            fn visit_capture(&mut self, _index: &$($mut)? usize) -> $Out {
                $done
            }

            fn visit_block_ref(&mut self, _block: &$($mut)? BlockId, _use: BlockUse) -> $Out {
                $done
            }

            /// An index into the enclosing function's `lambdas`.
            fn visit_lambda_ref(&mut self, _index: &$($mut)? usize) -> $Out {
                $done
            }

            fn visit_inline_scope_ref(&mut self, _scope: &$($mut)? InlineScopeId) -> $Out {
                $done
            }

            fn visit_span(&mut self, span: &$($lt)? $($mut)? Option<BcuSpan>) -> $Out {
                self.super_span(span)
            }

            fn super_span(&mut self, span: &$($lt)? $($mut)? Option<BcuSpan>) -> $Out {
                if let Some(span) = span {
                    flow!($mode, self.visit_file(&$($mut)? span.file));
                }
                $done
            }

            // ---- Types --------------------------------------------------

            fn visit_runtime_ty(&mut self, ty: &$($lt)? $($mut)? RuntimeTy) -> $Out {
                heads!($mode, self, ty)
            }

            fn visit_realized_ty(&mut self, ty: &$($lt)? $($mut)? RealizedTy) -> $Out {
                heads!($mode, self, ty)
            }

            fn visit_template(&mut self, ty: &$($lt)? $($mut)? TyTemplate) -> $Out {
                heads!($mode, self, ty)
            }

            fn visit_template_interface(
                &mut self,
                iface: &$($lt)? $($mut)? TyTemplateInterface,
            ) -> $Out {
                self.super_template_interface(iface)
            }

            fn super_template_interface(
                &mut self,
                iface: &$($lt)? $($mut)? TyTemplateInterface,
            ) -> $Out {
                flow!($mode, self.visit_type_def(&$($mut)? iface.name));
                for arg in &$($mut)? *iface.generics {
                    flow!($mode, self.visit_template(arg));
                }
                for (_, ty) in &$($mut)? *iface.associated_types {
                    flow!($mode, self.visit_template(ty));
                }
                $done
            }

            fn visit_runtime_interface(
                &mut self,
                iface: &$($lt)? $($mut)? RuntimeInterface,
            ) -> $Out {
                self.super_runtime_interface(iface)
            }

            fn super_runtime_interface(
                &mut self,
                iface: &$($lt)? $($mut)? RuntimeInterface,
            ) -> $Out {
                flow!($mode, self.visit_type_def(&$($mut)? iface.name));
                for arg in &$($mut)? *iface.generics {
                    flow!($mode, self.visit_runtime_ty(arg));
                }
                for (_, ty) in &$($mut)? *iface.associated_types {
                    flow!($mode, self.visit_runtime_ty(ty));
                }
                $done
            }

            fn visit_bound(&mut self, bound: &$($lt)? $($mut)? RuntimeInterfaceBound) -> $Out {
                self.super_bound(bound)
            }

            fn super_bound(&mut self, bound: &$($lt)? $($mut)? RuntimeInterfaceBound) -> $Out {
                flow!($mode, self.visit_type_def(&$($mut)? bound.interface));
                for arg in &$($mut)? bound.args {
                    flow!($mode, self.visit_template(arg));
                }
                for (_, ty) in &$($mut)? bound.assoc {
                    flow!($mode, self.visit_template(ty));
                }
                $done
            }

            fn visit_type_test(&mut self, test: &$($lt)? $($mut)? TypeTest) -> $Out {
                self.super_type_test(test)
            }

            fn super_type_test(&mut self, test: &$($lt)? $($mut)? TypeTest) -> $Out {
                match test {
                    TypeTest::Class { class, args } => {
                        flow!($mode, self.visit_type_def(class));
                        for arg in args {
                            flow!($mode, self.visit_template(arg));
                        }
                    }
                    TypeTest::Enum(id) => flow!($mode, self.visit_type_def(id)),
                    TypeTest::Template(ty) => flow!($mode, self.visit_template(ty)),
                }
                $done
            }

            // ---- Places, operands, rvalues --------------------------------

            fn visit_place(&mut self, place: &$($lt)? $($mut)? Place, use_: PlaceUse) -> $Out {
                self.super_place(place, use_)
            }

            fn super_place(&mut self, place: &$($lt)? $($mut)? Place, use_: PlaceUse) -> $Out {
                let mut role = LocalUse::Whole(use_);
                let mut current = place;
                loop {
                    match current {
                        Place::Local(local) => {
                            flow!($mode, self.visit_local(local, role));
                            break;
                        }
                        Place::Deref(CellId::Local(local)) => {
                            flow!($mode, self.visit_local(local, LocalUse::Base(use_)));
                            break;
                        }
                        Place::Capture(index) | Place::Deref(CellId::Capture(index)) => {
                            flow!($mode, self.visit_capture(index));
                            break;
                        }
                        Place::Field { base, .. } => current = &$($mut)? **base,
                        Place::Index { base, index, .. } => {
                            flow!($mode, self.visit_local(index, LocalUse::Index));
                            current = &$($mut)? **base;
                        }
                    }
                    role = LocalUse::Base(use_);
                }
                $done
            }

            fn visit_operand(&mut self, operand: &$($lt)? $($mut)? Operand) -> $Out {
                self.super_operand(operand)
            }

            fn super_operand(&mut self, operand: &$($lt)? $($mut)? Operand) -> $Out {
                match operand {
                    Operand::Copy(place) => flow!($mode, self.visit_place(place, PlaceUse::Copy)),
                    Operand::Move(place) => flow!($mode, self.visit_place(place, PlaceUse::Move)),
                    Operand::Constant(constant) => flow!($mode, self.visit_constant(constant)),
                }
                $done
            }

            fn visit_constant(&mut self, constant: &$($lt)? $($mut)? Constant) -> $Out {
                self.super_constant(constant)
            }

            fn super_constant(&mut self, constant: &$($lt)? $($mut)? Constant) -> $Out {
                match constant {
                    Constant::Int(_)
                    | Constant::Bigint(_)
                    | Constant::Float(_)
                    | Constant::String(_)
                    | Constant::Bool(_)
                    | Constant::Null
                    | Constant::OmittedArg => {}
                    Constant::Function(func) => {
                        flow!($mode, self.visit_func(func, FuncUse::Constant));
                    }
                    Constant::GlobalItem(global) => {
                        flow!($mode, self.visit_global(global, GlobalUse::Read));
                    }
                    Constant::GlobalInitializer(func) => {
                        flow!($mode, self.visit_func(func, FuncUse::GlobalInitializer));
                    }
                    Constant::GenericFunction { func, type_args } => {
                        flow!($mode, self.visit_func(func, FuncUse::GenericConstant));
                        for arg in type_args {
                            flow!($mode, self.visit_realized_ty(arg));
                        }
                    }
                    Constant::EnumVariant { enum_ref, .. } => {
                        flow!($mode, self.visit_type_def(enum_ref));
                    }
                }
                $done
            }

            fn visit_rvalue(&mut self, rvalue: &$($lt)? $($mut)? Rvalue) -> $Out {
                self.super_rvalue(rvalue)
            }

            fn super_rvalue(&mut self, rvalue: &$($lt)? $($mut)? Rvalue) -> $Out {
                match rvalue {
                    Rvalue::TraceHookSettings { .. }
                    | Rvalue::Uint8Array(_)
                    | Rvalue::Site(_)
                    | Rvalue::PackageConst(_) => {}
                    Rvalue::Use(operand)
                    | Rvalue::Narrow(operand)
                    | Rvalue::Widen(operand)
                    | Rvalue::UnaryOp { operand, .. }
                    | Rvalue::Convert { operand, .. }
                    | Rvalue::IsTypeTag { operand, .. } => {
                        flow!($mode, self.visit_operand(operand));
                    }
                    Rvalue::IsOmitted(place)
                    | Rvalue::Take(place)
                    | Rvalue::Discriminant(place)
                    | Rvalue::TypeTag(place)
                    | Rvalue::Len(place) => flow!($mode, self.visit_place(place, PlaceUse::Read)),
                    Rvalue::BinaryOp { left, right, .. } => {
                        flow!($mode, self.visit_operand(left));
                        flow!($mode, self.visit_operand(right));
                    }
                    Rvalue::ConcatStrings(operands) | Rvalue::Heap { args: operands, .. } => {
                        for operand in operands {
                            flow!($mode, self.visit_operand(operand));
                        }
                    }
                    Rvalue::Array(element, operands) => {
                        flow!($mode, self.visit_template(element));
                        for operand in operands {
                            flow!($mode, self.visit_operand(operand));
                        }
                    }
                    Rvalue::Map(key, value, entries) => {
                        flow!($mode, self.visit_template(key));
                        flow!($mode, self.visit_template(value));
                        for (key, value) in entries {
                            flow!($mode, self.visit_operand(key));
                            flow!($mode, self.visit_operand(value));
                        }
                    }
                    Rvalue::Aggregate { kind, fields } => {
                        match kind {
                            AggregateKind::Array => {}
                            AggregateKind::Class { class, type_arg_templates, .. } => {
                                flow!($mode, self.visit_type_def(class));
                                for arg in type_arg_templates {
                                    flow!($mode, self.visit_template(arg));
                                }
                            }
                            AggregateKind::Tuple { element_templates } => {
                                for element in element_templates {
                                    flow!($mode, self.visit_template(element));
                                }
                            }
                        }
                        for field in fields {
                            flow!($mode, self.visit_operand(field));
                        }
                    }
                    Rvalue::IsType { operand, test } => {
                        flow!($mode, self.visit_operand(operand));
                        flow!($mode, self.visit_type_test(test));
                    }
                    Rvalue::SatisfiesBound { ty, bound } => {
                        flow!($mode, self.visit_operand(ty));
                        flow!($mode, self.visit_template_interface(bound));
                    }
                    Rvalue::MakeClosure { lambda_idx, captures, type_arg_templates } => {
                        flow!($mode, self.visit_lambda_ref(lambda_idx));
                        for capture in captures {
                            flow!($mode, self.visit_operand(capture));
                        }
                        for arg in type_arg_templates {
                            flow!($mode, self.visit_template(arg));
                        }
                    }
                    Rvalue::MakeBoundMethod { func, receiver, frame } => {
                        flow!($mode, self.visit_func(func, FuncUse::BoundMethod));
                        flow!($mode, self.visit_operand(receiver));
                        match frame {
                            BoundFrame::Receiver => {}
                            BoundFrame::Explicit(args) => {
                                for arg in args {
                                    flow!($mode, self.visit_template(arg));
                                }
                            }
                        }
                    }
                    Rvalue::MakeVirtualBoundMethod { iface, receiver, type_args, .. } => {
                        flow!($mode, self.visit_template_interface(iface));
                        flow!($mode, self.visit_operand(receiver));
                        for arg in type_args {
                            flow!($mode, self.visit_template(arg));
                        }
                    }
                    Rvalue::MakeVirtualFunction { self_ty, iface, type_args, .. } => {
                        flow!($mode, self.visit_template(self_ty));
                        flow!($mode, self.visit_template_interface(iface));
                        for arg in type_args {
                            flow!($mode, self.visit_operand(arg));
                        }
                    }
                    Rvalue::VirtualFieldAccess { iface, receiver, .. } => {
                        flow!($mode, self.visit_template_interface(iface));
                        flow!($mode, self.visit_operand(receiver));
                    }
                    Rvalue::MakeGenericFunction { func, type_arg_templates } => {
                        flow!($mode, self.visit_func(func, FuncUse::GenericFunction));
                        for arg in type_arg_templates {
                            flow!($mode, self.visit_template(arg));
                        }
                    }
                    Rvalue::MakeGenericFunctionFromValue { value, type_arg_templates } => {
                        flow!($mode, self.visit_operand(value));
                        for arg in type_arg_templates {
                            flow!($mode, self.visit_template(arg));
                        }
                    }
                    Rvalue::LoadType { template, scoped_ty } => {
                        flow!($mode, self.visit_template(template));
                        if let Some(ty) = scoped_ty {
                            flow!($mode, self.visit_runtime_ty(ty));
                        }
                    }
                }
                $done
            }

            // ---- Statements, terminators, blocks --------------------------

            fn visit_statement(&mut self, statement: &$($lt)? $($mut)? Statement) -> $Out {
                self.super_statement(statement)
            }

            fn super_statement(&mut self, statement: &$($lt)? $($mut)? Statement) -> $Out {
                flow!($mode, self.visit_statement_kind(&$($mut)? statement.kind));
                self.visit_span(&$($mut)? statement.span)
            }

            fn visit_statement_kind(&mut self, kind: &$($lt)? $($mut)? StatementKind) -> $Out {
                self.super_statement_kind(kind)
            }

            fn super_statement_kind(&mut self, kind: &$($lt)? $($mut)? StatementKind) -> $Out {
                match kind {
                    StatementKind::Assign { destination, value } => {
                        flow!($mode, self.visit_place(destination, PlaceUse::Write));
                        flow!($mode, self.visit_rvalue(value));
                    }
                    StatementKind::Drop(place) => flow!($mode, self.visit_place(place, PlaceUse::Drop)),
                    StatementKind::FreshCell { local, .. } => {
                        flow!($mode, self.visit_local(local, LocalUse::FreshCell));
                    }
                    StatementKind::Intrinsic { args, .. } => {
                        for arg in args {
                            flow!($mode, self.visit_operand(arg));
                        }
                    }
                    StatementKind::VirtualFieldStore { iface, receiver, value, .. } => {
                        flow!($mode, self.visit_template_interface(iface));
                        flow!($mode, self.visit_operand(receiver));
                        flow!($mode, self.visit_operand(value));
                    }
                    StatementKind::StoreGlobal { global, value } => {
                        flow!($mode, self.visit_global(global, GlobalUse::Write));
                        flow!($mode, self.visit_operand(value));
                    }
                    StatementKind::Nop => {}
                }
                $done
            }

            fn visit_terminator(&mut self, terminator: &$($lt)? $($mut)? Terminator) -> $Out {
                self.super_terminator(terminator)
            }


            fn super_terminator(&mut self, terminator: &$($lt)? $($mut)? Terminator) -> $Out {
                match terminator {
                    Terminator::Goto { target } => {
                        flow!($mode, self.visit_block_ref(target, BlockUse::Successor));
                    }
                    Terminator::Branch { condition, then_block, else_block } => {
                        flow!($mode, self.visit_operand(condition));
                        flow!($mode, self.visit_block_ref(then_block, BlockUse::Successor));
                        flow!($mode, self.visit_block_ref(else_block, BlockUse::Successor));
                    }
                    Terminator::NarrowBind { source, test, destination, then_block, else_block } => {
                        flow!($mode, self.visit_operand(source));
                        flow!($mode, self.visit_type_test(test));
                        flow!($mode, self.visit_local(destination, LocalUse::Bind));
                        flow!($mode, self.visit_block_ref(then_block, BlockUse::Successor));
                        flow!($mode, self.visit_block_ref(else_block, BlockUse::Successor));
                    }
                    Terminator::Switch { discriminant, arms, otherwise, arm_names, .. } => {
                        flow!($mode, self.visit_operand(discriminant));
                        for (key, target) in arms {
                            if let SwitchKey::Class(class) = key {
                                flow!($mode, self.visit_type_def(class));
                            }
                            flow!($mode, self.visit_block_ref(target, BlockUse::Successor));
                        }
                        flow!($mode, self.visit_block_ref(otherwise, BlockUse::Successor));
                        for (key, _) in arm_names {
                            if let SwitchKey::Class(class) = key {
                                flow!($mode, self.visit_type_def(class));
                            }
                        }
                    }
                    Terminator::Return | Terminator::Unreachable => {}
                    Terminator::Call { callee, args, destination, target, unwind, .. }
                    | Terminator::CallValue { callee, args, destination, target, unwind, .. } => {
                        flow!($mode, self.visit_operand(callee));
                        for arg in args {
                            flow!($mode, self.visit_operand(arg));
                        }
                        flow!($mode, self.visit_place(destination, PlaceUse::Write));
                        flow!($mode, self.super_call_edges(target, unwind));
                    }
                    Terminator::VirtualCall { iface, args, destination, target, unwind, .. } => {
                        flow!($mode, self.visit_template_interface(iface));
                        for arg in args {
                            flow!($mode, self.visit_operand(arg));
                        }
                        flow!($mode, self.visit_place(destination, PlaceUse::Write));
                        flow!($mode, self.super_call_edges(target, unwind));
                    }
                    Terminator::Spawn { plan, future, resume } => {
                        flow!($mode, self.visit_operand(plan));
                        flow!($mode, self.visit_place(future, PlaceUse::Write));
                        flow!($mode, self.visit_block_ref(resume, BlockUse::Successor));
                    }
                    Terminator::Await { future, destination, target, unwind } => {
                        flow!($mode, self.visit_place(future, PlaceUse::Read));
                        flow!($mode, self.visit_place(destination, PlaceUse::Write));
                        flow!($mode, self.super_call_edges(target, unwind));
                    }
                    Terminator::Throw { value } => flow!($mode, self.visit_operand(value)),
                    Terminator::Rethrow { value, context } => {
                        flow!($mode, self.visit_operand(value));
                        flow!($mode, self.visit_operand(context));
                    }
                    Terminator::HeapCall { type_args, args, destination, target, unwind, .. } => {
                        for arg in type_args {
                            flow!($mode, self.visit_operand(arg));
                        }
                        for arg in args {
                            flow!($mode, self.visit_operand(arg));
                        }
                        flow!($mode, self.visit_place(destination, PlaceUse::Write));
                        flow!($mode, self.super_call_edges(target, unwind));
                    }
                }
                $done
            }

            /// The normal and the unwind edge of a call-like terminator.
            fn super_call_edges(
                &mut self,
                target: &$($mut)? BlockId,
                unwind: &$($mut)? Option<BlockId>,
            ) -> $Out {
                flow!($mode, self.visit_block_ref(target, BlockUse::Successor));
                if let Some(unwind) = unwind {
                    flow!($mode, self.visit_block_ref(unwind, BlockUse::Unwind));
                }
                $done
            }

            fn visit_block(&mut self, block: &$($lt)? $($mut)? BasicBlock) -> $Out {
                self.super_block(block)
            }

            fn super_block(&mut self, block: &$($lt)? $($mut)? BasicBlock) -> $Out {
                for statement in &$($mut)? block.statements {
                    flow!($mode, self.visit_statement(statement));
                }
                if let Some(terminator) = &$($mut)? block.terminator {
                    flow!($mode, self.visit_terminator(terminator));
                }
                flow!($mode, self.visit_span(&$($mut)? block.span));
                flow!($mode, self.visit_span(&$($mut)? block.terminator_span));
                if let Some(unwind) = &$($mut)? block.unwind {
                    flow!($mode, self.visit_block_ref(unwind, BlockUse::Unwind));
                }
                if let Some(handling) = &$($mut)? block.handling {
                    flow!($mode, self.visit_block_ref(handling, BlockUse::Handling));
                }
                if let Some(landing) = &$($mut)? block.landing {
                    flow!($mode, self.visit_local(&$($mut)? landing.error_local, LocalUse::Landing));
                    flow!($mode, self.visit_local(&$($mut)? landing.context_local, LocalUse::Landing));
                }
                if let Some(scope) = &$($mut)? block.inline {
                    flow!($mode, self.visit_inline_scope_ref(scope));
                }
                $done
            }

            // ---- Functions --------------------------------------------------

            fn visit_local_decl(&mut self, decl: &$($lt)? $($mut)? LocalDecl) -> $Out {
                self.super_local_decl(decl)
            }

            fn super_local_decl(&mut self, decl: &$($lt)? $($mut)? LocalDecl) -> $Out {
                flow!($mode, self.visit_runtime_ty(&$($mut)? decl.ty));
                flow!($mode, self.visit_span(&$($mut)? decl.span));
                self.visit_span(&$($mut)? decl.scope_span)
            }

            fn visit_body(&mut self, body: &$($lt)? $($mut)? MirFunctionBody) -> $Out {
                self.super_body(body)
            }

            fn super_body(&mut self, body: &$($lt)? $($mut)? MirFunctionBody) -> $Out {
                for decl in &$($mut)? body.locals {
                    flow!($mode, self.visit_local_decl(decl));
                }
                for ty in (&$($mut)? body.captures).into_iter().flatten() {
                    flow!($mode, self.visit_runtime_ty(ty));
                }
                for block in &$($mut)? body.blocks {
                    flow!($mode, self.visit_block(block));
                }
                $done
            }

            fn visit_function(&mut self, func: &$($lt)? $($mut)? MirFunction) -> $Out {
                self.super_function(func)
            }

            fn super_function(&mut self, func: &$($lt)? $($mut)? MirFunction) -> $Out {
                flow!($mode, self.visit_span(&$($mut)? func.span));
                match &$($mut)? func.kind {
                    MirFunctionKind::Bytecode(body) => flow!($mode, self.visit_body(body)),
                    MirFunctionKind::Builtin { .. } => {}
                }
                for lambda in &$($mut)? func.lambdas {
                    flow!($mode, self.visit_function(lambda));
                }
                if let Some(signature) = &$($mut)? func.signature {
                    flow!($mode, self.visit_signature(signature));
                }
                for scope in &$($mut)? func.inline_scopes {
                    flow!($mode, self.visit_inline_scope(scope));
                }
                $done
            }

            fn visit_signature(&mut self, signature: &$($lt)? $($mut)? RuntimeSignature) -> $Out {
                self.super_signature(signature)
            }

            fn super_signature(&mut self, signature: &$($lt)? $($mut)? RuntimeSignature) -> $Out {
                for ty in &$($mut)? signature.param_types {
                    flow!($mode, self.visit_template(ty));
                }
                flow!($mode, self.visit_template(&$($mut)? signature.return_type));
                flow!($mode, self.visit_template(&$($mut)? signature.throws_type));
                for bounds in &$($mut)? signature.generic_param_bounds {
                    for bound in bounds {
                        flow!($mode, self.visit_bound(bound));
                    }
                }
                $done
            }

            fn visit_inline_scope(&mut self, scope: &$($lt)? $($mut)? InlineScope) -> $Out {
                self.super_inline_scope(scope)
            }

            fn super_inline_scope(&mut self, scope: &$($lt)? $($mut)? InlineScope) -> $Out {
                flow!($mode, self.visit_inline_callee(&$($mut)? scope.callee));
                flow!($mode, self.visit_span(&$($mut)? scope.call_span));
                if let Some(parent) = &$($mut)? scope.parent {
                    flow!($mode, self.visit_inline_scope_ref(parent));
                }
                $done
            }

            fn visit_inline_callee(&mut self, callee: &$($lt)? $($mut)? InlineCallee) -> $Out {
                self.super_inline_callee(callee)
            }

            fn super_inline_callee(&mut self, callee: &$($lt)? $($mut)? InlineCallee) -> $Out {
                match callee {
                    InlineCallee::Func(func) => self.visit_func(func, FuncUse::InlineCallee),
                    InlineCallee::Inline { file, .. } => {
                        if let Some(file) = file {
                            flow!($mode, self.visit_file(file));
                        }
                        $done
                    }
                    InlineCallee::Synthetic { parent, .. } => self.visit_inline_callee(parent),
                }
            }

            // ---- Declarations -------------------------------------------------

            fn visit_local_func(&mut self, func: &$($lt)? $($mut)? LocalFunc) -> $Out {
                self.super_local_func(func)
            }

            fn super_local_func(&mut self, func: &$($lt)? $($mut)? LocalFunc) -> $Out {
                flow!($mode, self.visit_func_key(&$($mut)? func.key));
                if let Some(file) = &$($mut)? func.file {
                    flow!($mode, self.visit_file(file));
                }
                for tag in &$($mut)? func.tags {
                    flow!($mode, self.visit_type_def(&$($mut)? tag.tag_class));
                    flow!($mode, self.visit_func(&$($mut)? tag.thunk, FuncUse::TagThunk));
                }
                self.visit_function(&$($mut)? func.body)
            }

            fn visit_func_key(&mut self, key: &$($lt)? $($mut)? FuncKey) -> $Out {
                self.super_func_key(key)
            }

            fn super_func_key(&mut self, key: &$($lt)? $($mut)? FuncKey) -> $Out {
                match key {
                    FuncKey::Free(_) | FuncKey::PackageInit | FuncKey::TestInit => $done,
                    FuncKey::Method { class: id, .. }
                    | FuncKey::InterfaceDefault { interface: id, .. }
                    | FuncKey::DefaultImplMethod { interface: id, .. }
                    | FuncKey::TagThunk { owner: id, .. } => self.visit_type_def(id),
                    FuncKey::ImplMethod { impl_key, .. } => self.visit_impl_key(impl_key),
                    FuncKey::GlobalInit(global) => self.visit_global(global, GlobalUse::Init),
                    FuncKey::FunctionTagThunk { function, .. } => self.visit_func_key(function),
                }
            }

            fn visit_impl_key(&mut self, key: &$($lt)? $($mut)? ImplKey) -> $Out {
                self.super_impl_key(key)
            }

            fn super_impl_key(&mut self, key: &$($lt)? $($mut)? ImplKey) -> $Out {
                flow!($mode, self.visit_type_def(&$($mut)? key.interface));
                flow!($mode, self.visit_template(&$($mut)? key.for_ty_pattern));
                for arg in &$($mut)? key.interface_args {
                    flow!($mode, self.visit_template(arg));
                }
                for bounds in &$($mut)? key.generic_param_bounds {
                    for bound in bounds {
                        flow!($mode, self.visit_bound(bound));
                    }
                }
                $done
            }

            fn visit_impl_rule(&mut self, rule: &$($lt)? $($mut)? ImplRule) -> $Out {
                self.super_impl_rule(rule)
            }

            fn super_impl_rule(&mut self, rule: &$($lt)? $($mut)? ImplRule) -> $Out {
                flow!($mode, self.visit_type_def(&$($mut)? rule.interface));
                flow!($mode, self.visit_template(&$($mut)? rule.for_ty_pattern));
                for bounds in &$($mut)? rule.generic_param_bounds {
                    for bound in bounds {
                        flow!($mode, self.visit_bound(bound));
                    }
                }
                for arg in &$($mut)? rule.interface_args {
                    flow!($mode, self.visit_template(arg));
                }
                for (_, ty) in &$($mut)? rule.interface_assoc {
                    flow!($mode, self.visit_template(ty));
                }
                for (_, func) in &$($mut)? rule.methods {
                    flow!($mode, self.visit_func(func, FuncUse::ImplMethod));
                }
                $done
            }

            fn visit_local_type_def(&mut self, def: &$($lt)? $($mut)? LocalTypeDef) -> $Out {
                self.visit_type_decl(&$($mut)? def.decl)
            }

            fn visit_type_decl(&mut self, decl: &$($lt)? $($mut)? LocalTypeDecl) -> $Out {
                self.super_type_decl(decl)
            }

            fn super_type_decl(&mut self, decl: &$($lt)? $($mut)? LocalTypeDecl) -> $Out {
                match decl {
                    LocalTypeDecl::Class(class) => {
                        for field in &$($mut)? class.fields {
                            flow!($mode, self.visit_runtime_ty(&$($mut)? field.ty));
                            flow!($mode, self.visit_template(&$($mut)? field.template));
                            for tag in &$($mut)? field.tags {
                                flow!($mode, self.visit_type_def(&$($mut)? tag.tag_class));
                                flow!($mode, self.visit_func(&$($mut)? tag.thunk, FuncUse::TagThunk));
                            }
                        }
                        for (_, func) in &$($mut)? class.methods {
                            flow!($mode, self.visit_func(func, FuncUse::ClassMethod));
                        }
                        if let Some(func) = &$($mut)? class.cleanup {
                            flow!($mode, self.visit_func(func, FuncUse::Cleanup));
                        }
                        for tag in &$($mut)? class.tags {
                            flow!($mode, self.visit_type_def(&$($mut)? tag.tag_class));
                            flow!($mode, self.visit_func(&$($mut)? tag.thunk, FuncUse::TagThunk));
                        }
                    }
                    LocalTypeDecl::Enum(enm) => {
                        for variant in &$($mut)? enm.variants {
                            for tag in &$($mut)? variant.tags {
                                flow!($mode, self.visit_type_def(&$($mut)? tag.tag_class));
                                flow!($mode, self.visit_func(&$($mut)? tag.thunk, FuncUse::TagThunk));
                            }
                        }
                        for tag in &$($mut)? enm.tags {
                            flow!($mode, self.visit_type_def(&$($mut)? tag.tag_class));
                            flow!($mode, self.visit_func(&$($mut)? tag.thunk, FuncUse::TagThunk));
                        }
                    }
                    LocalTypeDecl::Interface(iface) => {
                        for (_, bounds) in &$($mut)? iface.args {
                            for bound in bounds {
                                flow!($mode, self.visit_runtime_interface(bound));
                            }
                        }
                        for required in &$($mut)? iface.requires {
                            flow!($mode, self.visit_runtime_interface(required));
                        }
                        for (_, bound) in &$($mut)? iface.assoc {
                            if let Some(bound) = bound {
                                flow!($mode, self.visit_runtime_interface(bound));
                            }
                        }
                        for field in &$($mut)? iface.fields {
                            flow!($mode, self.visit_runtime_ty(&$($mut)? field.ty));
                        }
                        for method in &$($mut)? iface.methods {
                            for arg in &$($mut)? method.args {
                                flow!($mode, self.visit_runtime_ty(arg));
                            }
                            for (_, arg) in &$($mut)? method.kwargs {
                                flow!($mode, self.visit_runtime_ty(arg));
                            }
                            flow!($mode, self.visit_runtime_ty(&$($mut)? method.returns));
                            flow!($mode, self.visit_runtime_ty(&$($mut)? method.errors));
                            if let Some(func) = &$($mut)? method.default {
                                flow!($mode, self.visit_func(func, FuncUse::InterfaceDefault));
                            }
                        }
                        if let Some(func) = &$($mut)? iface.tuple_compare_default {
                            flow!($mode, self.visit_func(func, FuncUse::TupleCompareDefault));
                        }
                        if let Some(methods) = &$($mut)? iface.default_impl {
                            for (_, func) in methods {
                                flow!($mode, self.visit_func(func, FuncUse::InterfaceDefault));
                            }
                        }
                    }
                    LocalTypeDecl::RecursiveTypeAlias { definition } => {
                        flow!($mode, self.visit_realized_ty(definition));
                    }
                }
                $done
            }

            fn visit_local_global(&mut self, global: &$($lt)? $($mut)? LocalGlobal) -> $Out {
                flow!($mode, self.visit_runtime_ty(&$($mut)? global.ty));
                self.visit_span(&$($mut)? global.span)
            }
        }
    };
}

make_mir_visitor!(
    /// Shared walk over MIR and its declarations. A hook returns
    /// [`ControlFlow::Break`] to stop the walk; `B` is what it stops with.
    MirVisitor['m, B = Infallible],
    shared,
    ControlFlow<B>,
    ControlFlow::Continue(()),
    ['m],
    []
);

make_mir_visitor!(
    /// In-place walk over MIR and its declarations.
    MirVisitorMut[],
    unique,
    (),
    (),
    [],
    [mut]
);
