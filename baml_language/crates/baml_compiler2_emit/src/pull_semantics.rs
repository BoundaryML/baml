use baml_compiler2_mir::{
    AggregateKind, BinOp, CellId, Constant, FuncId, IndexKind, Local, Operand, OperandKind, Place,
    Rvalue, TyTemplate, TypeDefId, TypeTest, UnaryOp,
};

use crate::analysis::LocalClassification;

pub(crate) enum LocalPullAction {
    Done,
    Inline(Box<Rvalue>),
}

pub(crate) trait PullSink {
    fn trace_hook_settings(&mut self, with_settings: bool) -> Result<(), Self::Error>;
    type Error;

    fn pull_constant(&mut self, constant: &Constant) -> Result<(), Self::Error>;
    fn pull_local(&mut self, local: Local) -> Result<LocalPullAction, Self::Error>;

    fn load_field(&mut self, field: usize, name: &str, base: &Place) -> Result<(), Self::Error>;
    fn load_index(&mut self, kind: IndexKind, base: &Place) -> Result<(), Self::Error>;

    fn binary_op(
        &mut self,
        op: BinOp,
        kind: OperandKind,
        left: &Operand,
        right: &Operand,
    ) -> Result<(), Self::Error>;
    fn unary_op(&mut self, op: UnaryOp) -> Result<(), Self::Error>;
    fn convert(&mut self, from: OperandKind, to: OperandKind) -> Result<(), Self::Error>;
    fn omitted_test(&mut self) -> Result<(), Self::Error>;
    fn null_test(&mut self) -> Result<(), Self::Error>;
    fn concat_strings(&mut self, len: usize) -> Result<(), Self::Error>;

    fn alloc_array(&mut self, element_ty: &TyTemplate, len: usize) -> Result<(), Self::Error>;
    fn alloc_tuple(&mut self, tuple_ty: &TyTemplate, len: usize) -> Result<(), Self::Error>;
    fn alloc_uint8array(&mut self, bytes: &[u8]) -> Result<(), Self::Error>;
    fn alloc_map(
        &mut self,
        key_ty: &TyTemplate,
        value_ty: &TyTemplate,
        len: usize,
    ) -> Result<(), Self::Error>;

    fn alloc_class_instance(&mut self, class: TypeDefId, ntypeargs: u16)
    -> Result<(), Self::Error>;
    fn init_class_instance(
        &mut self,
        class: TypeDefId,
        ntypeargs: u16,
        field_count: usize,
    ) -> Result<(), Self::Error>;
    fn init_field(&mut self, field_idx: usize, name: &str) -> Result<(), Self::Error>;

    fn discriminant(&mut self) -> Result<(), Self::Error>;
    fn type_tag(&mut self) -> Result<(), Self::Error>;

    fn len_of_place(&mut self, place: &Place) -> Result<(), Self::Error>;
    fn is_type(&mut self, test: &TypeTest) -> Result<(), Self::Error>;
    fn is_type_tag(&mut self, tag: i64) -> Result<(), Self::Error>;
    fn load_type(&mut self, template: &TyTemplate) -> Result<(), Self::Error>;
    fn load_current_package(&mut self) -> Result<(), Self::Error>;
    fn satisfies_bound(&mut self) -> Result<(), Self::Error>;
    fn make_closure(&mut self, lambda_idx: usize, capture_count: usize) -> Result<(), Self::Error>;

    fn make_closure_with_type_args(
        &mut self,
        lambda_idx: usize,
        capture_count: usize,
        ntypeargs: usize,
    ) -> Result<(), Self::Error> {
        debug_assert_eq!(
            ntypeargs, 0,
            "PullSink::make_closure_with_type_args must be overridden for typed closures"
        );
        self.make_closure(lambda_idx, capture_count)
    }

    fn make_generic_function(&mut self, func: FuncId, ntypeargs: usize) -> Result<(), Self::Error>;

    fn make_generic_function_from_value(&mut self, ntypeargs: usize) -> Result<(), Self::Error>;

    fn load_deref_local(&mut self, local: Local) -> Result<(), Self::Error>;

    fn load_capture_value(&mut self, idx: usize) -> Result<(), Self::Error>;

    fn load_capture_ref(&mut self, idx: usize) -> Result<(), Self::Error>;

    fn resolve_field_name(&self, base: &Place, field_idx: usize) -> String;

    fn class_field_name(&self, class: TypeDefId, field_idx: usize) -> String;
}

pub(crate) trait StackEffectSink: PullSink {
    fn store_field_value(
        &mut self,
        field: usize,
        name: &str,
        base: &Place,
    ) -> Result<(), Self::Error>;
    fn store_index_value(&mut self, kind: IndexKind, base: &Place) -> Result<(), Self::Error>;
    fn pop_values(&mut self, n: usize) -> Result<(), Self::Error>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LocalAssignBehavior {
    Skip,
    EvalNoStore,
    EvalAndStore,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LocalStoreBehavior {
    StoreSlot,
    KeepOnStack,
    PopValue,
}

pub(crate) fn local_assign_behavior(class: LocalClassification) -> LocalAssignBehavior {
    match class {
        LocalClassification::Virtual | LocalClassification::CopyOf | LocalClassification::Dead => {
            LocalAssignBehavior::Skip
        }
        LocalClassification::PhiLike | LocalClassification::ReturnPhi => {
            LocalAssignBehavior::EvalNoStore
        }
        LocalClassification::Parameter
        | LocalClassification::Real
        | LocalClassification::CallResultImmediate
        | LocalClassification::AggregateOperand => LocalAssignBehavior::EvalAndStore,
    }
}

pub(crate) fn local_store_behavior(class: LocalClassification) -> LocalStoreBehavior {
    match class {
        LocalClassification::Parameter | LocalClassification::Real => LocalStoreBehavior::StoreSlot,
        LocalClassification::PhiLike
        | LocalClassification::ReturnPhi
        | LocalClassification::CallResultImmediate
        | LocalClassification::AggregateOperand => LocalStoreBehavior::KeepOnStack,
        LocalClassification::Virtual | LocalClassification::CopyOf | LocalClassification::Dead => {
            LocalStoreBehavior::PopValue
        }
    }
}

pub(crate) fn walk_projection_store<S: StackEffectSink>(
    sink: &mut S,
    destination: &Place,
    value: &Rvalue,
    mut pull_rvalue: impl FnMut(&mut S, &Rvalue) -> Result<(), S::Error>,
) -> Result<bool, S::Error> {
    match destination {
        Place::Field { base, field } => {
            let name = sink.resolve_field_name(base, *field);
            walk_place_pull(sink, base)?;
            pull_rvalue(sink, value)?;
            sink.store_field_value(*field, &name, base)?;
            Ok(true)
        }
        Place::Index { base, index, kind } => {
            walk_place_pull(sink, base)?;
            walk_place_pull(sink, &Place::Local(*index))?;
            pull_rvalue(sink, value)?;
            sink.store_index_value(*kind, base)?;
            Ok(true)
        }
        Place::Local(_) | Place::Deref(_) => Ok(false),
        Place::Capture(_) => unreachable!("a bare capture is a pointer nothing stores to"),
    }
}

pub(crate) fn walk_drop_statement<S: StackEffectSink>(
    sink: &mut S,
    place: &Place,
) -> Result<(), S::Error> {
    walk_place_pull(sink, place)?;
    sink.pop_values(1)
}

pub(crate) fn walk_call_direct_args<S: PullSink>(
    sink: &mut S,
    args: &[Operand],
) -> Result<(), S::Error> {
    for arg in args {
        walk_operand_pull(sink, arg)?;
    }
    Ok(())
}

pub(crate) fn walk_call_indirect_operands<S: PullSink>(
    sink: &mut S,
    callee: &Operand,
    args: &[Operand],
    has_trace: bool,
) -> Result<(), S::Error> {
    let value_count = args.len() - usize::from(has_trace);
    walk_call_direct_args(sink, &args[..value_count])?;
    walk_operand_pull(sink, callee)?;
    walk_call_direct_args(sink, &args[value_count..])
}

pub(crate) fn walk_return_value<S: PullSink>(sink: &mut S) -> Result<(), S::Error> {
    walk_place_pull(sink, &Place::Local(Local(0)))
}

pub(crate) fn walk_await_future<S: PullSink>(sink: &mut S, future: &Place) -> Result<(), S::Error> {
    walk_place_pull(sink, future)
}

pub(crate) fn walk_operand_pull<S: PullSink>(
    sink: &mut S,
    operand: &Operand,
) -> Result<(), S::Error> {
    match operand {
        Operand::Copy(place) | Operand::Move(place) => walk_place_pull(sink, place),
        Operand::Constant(constant) => sink.pull_constant(constant),
    }
}

pub(crate) fn walk_place_pull<S: PullSink>(sink: &mut S, place: &Place) -> Result<(), S::Error> {
    match place {
        Place::Local(local) => match sink.pull_local(*local)? {
            LocalPullAction::Done => Ok(()),
            LocalPullAction::Inline(rvalue) => walk_rvalue_pull(sink, &rvalue),
        },
        Place::Capture(idx) => sink.load_capture_ref(*idx),
        Place::Deref(CellId::Local(local)) => sink.load_deref_local(*local),
        Place::Deref(CellId::Capture(idx)) => sink.load_capture_value(*idx),
        Place::Field { base, field } => {
            let name = sink.resolve_field_name(base, *field);
            walk_place_pull(sink, base)?;
            sink.load_field(*field, &name, base)
        }
        Place::Index { base, index, kind } => {
            walk_place_pull(sink, base)?;
            walk_place_pull(sink, &Place::Local(*index))?;
            sink.load_index(*kind, base)
        }
    }
}

pub(crate) fn walk_rvalue_pull<S: PullSink>(sink: &mut S, rvalue: &Rvalue) -> Result<(), S::Error> {
    match rvalue {
        Rvalue::TraceHookSettings { with_settings } => sink.trace_hook_settings(*with_settings),
        Rvalue::Use(operand) | Rvalue::Narrow(operand) | Rvalue::Widen(operand) => {
            walk_operand_pull(sink, operand)
        }
        Rvalue::IsOmitted(place) => {
            let tested = Operand::Copy(place.clone());
            let omitted = Operand::Constant(Constant::OmittedArg);
            walk_operand_pull(sink, &tested)?;
            walk_operand_pull(sink, &omitted)?;
            sink.omitted_test()
        }
        Rvalue::Take(place) => walk_operand_pull(sink, &Operand::Copy(place.clone())),
        Rvalue::BinaryOp {
            op,
            kind,
            left,
            right,
        } => {
            walk_operand_pull(sink, left)?;
            walk_operand_pull(sink, right)?;
            sink.binary_op(*op, *kind, left, right)
        }
        Rvalue::UnaryOp { op, operand } => {
            walk_operand_pull(sink, operand)?;
            sink.unary_op(*op)
        }
        Rvalue::Convert { from, to, operand } => {
            walk_operand_pull(sink, operand)?;
            sink.convert(*from, *to)
        }
        Rvalue::ConcatStrings(parts) => {
            for part in parts {
                walk_operand_pull(sink, part)?;
            }
            sink.concat_strings(parts.len())
        }
        Rvalue::Array(element_ty, elements) => {
            for element in elements {
                walk_operand_pull(sink, element)?;
            }
            sink.alloc_array(element_ty, elements.len())
        }
        Rvalue::Uint8Array(bytes) => sink.alloc_uint8array(bytes),
        Rvalue::Map(key_ty, value_ty, entries) => {
            for (_key, value) in entries {
                walk_operand_pull(sink, value)?;
            }
            for (key, _value) in entries {
                walk_operand_pull(sink, key)?;
            }
            sink.alloc_map(key_ty, value_ty, entries.len())
        }
        Rvalue::Aggregate { kind, fields } => match kind {
            AggregateKind::Array => {
                for field in fields {
                    walk_operand_pull(sink, field)?;
                }
                sink.alloc_array(
                    &TyTemplate::from(baml_compiler2_mir::RealizedTy::unknown()),
                    fields.len(),
                )
            }
            AggregateKind::Class {
                class,
                type_arg_templates,
                ..
            } => {
                let ntypeargs = u16::try_from(type_arg_templates.len())
                    .expect("type_arg_templates count fits in u16");

                if fields.is_empty() {
                    for template in type_arg_templates {
                        sink.load_type(template)?;
                    }
                    return sink.alloc_class_instance(*class, ntypeargs);
                }

                for field_operand in fields {
                    walk_operand_pull(sink, field_operand)?;
                }
                for template in type_arg_templates {
                    sink.load_type(template)?;
                }
                sink.init_class_instance(*class, ntypeargs, fields.len())
            }
            AggregateKind::Tuple { element_templates } => {
                for field in fields {
                    walk_operand_pull(sink, field)?;
                }
                sink.alloc_tuple(
                    &TyTemplate::Tuple(element_templates.clone().into()),
                    fields.len(),
                )
            }
        },
        Rvalue::Discriminant(place) => {
            walk_place_pull(sink, place)?;
            sink.discriminant()
        }
        Rvalue::TypeTag(place) => {
            walk_place_pull(sink, place)?;
            sink.type_tag()
        }
        Rvalue::Len(place) => sink.len_of_place(place),
        Rvalue::IsType { operand, test } => {
            walk_operand_pull(sink, operand)?;
            if rvalue.null_test().is_some() {
                return sink.null_test();
            }
            sink.is_type(test)
        }
        Rvalue::IsTypeTag { operand, tag } => {
            walk_operand_pull(sink, operand)?;
            sink.is_type_tag(*tag)
        }
        Rvalue::SatisfiesBound { ty, bound } => {
            walk_operand_pull(sink, ty)?;
            sink.load_type(&bound.to_template())?;
            sink.satisfies_bound()
        }
        Rvalue::MakeClosure {
            lambda_idx,
            captures,
            type_arg_templates,
        } => {
            for template in type_arg_templates {
                sink.load_type(template)?;
            }
            for capture in captures {
                walk_operand_pull(sink, capture)?;
            }
            sink.make_closure_with_type_args(*lambda_idx, captures.len(), type_arg_templates.len())
        }
        Rvalue::MakeBoundMethod { .. } => {
            unreachable!("MakeBoundMethod must be handled in emit_rvalue_pull")
        }
        Rvalue::MakeVirtualBoundMethod { .. } => {
            unreachable!("MakeVirtualBoundMethod must be handled in emit_rvalue_pull")
        }
        Rvalue::MakeVirtualFunction { .. } => {
            unreachable!("MakeVirtualFunction must be handled in emit_rvalue_pull")
        }
        Rvalue::VirtualFieldAccess { .. } => {
            unreachable!("VirtualFieldAccess must be handled in emit_rvalue_pull")
        }
        Rvalue::Heap { .. } => {
            unreachable!("Heap must be handled in emit_rvalue_pull")
        }
        Rvalue::MakeGenericFunction {
            func,
            type_arg_templates,
        } => {
            for template in type_arg_templates {
                sink.load_type(template)?;
            }
            sink.make_generic_function(*func, type_arg_templates.len())
        }
        Rvalue::MakeGenericFunctionFromValue {
            value,
            type_arg_templates,
        } => {
            for template in type_arg_templates {
                sink.load_type(template)?;
            }
            walk_operand_pull(sink, value)?;
            sink.make_generic_function_from_value(type_arg_templates.len())
        }
        Rvalue::LoadType { template, .. } => sink.load_type(template),
        Rvalue::CurrentPackage => sink.load_current_package(),
    }
}
