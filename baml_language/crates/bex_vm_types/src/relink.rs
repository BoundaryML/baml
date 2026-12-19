use crate::{
    GlobalIndex, ObjectIndex,
    bytecode::{ClassInitPlan, Instruction, SwitchDispatch, SwitchKey, SwitchTable},
    types::{ConstValue, Function},
};

pub enum IndexOperand<'a> {
    Global(&'a mut GlobalIndex),
    Object(&'a mut ObjectIndex),
}

pub enum IndexOperandRef<'a> {
    Global(&'a GlobalIndex),
    Object(&'a ObjectIndex),
}

macro_rules! visit_bytecode_index_operands {
    ($instructions:expr, $constants:expr, $plans:expr, $tables:expr, $visit:ident, $operand:ident) => {{
        use Instruction as I;
        let mut bakes_type_layout = false;
        for instruction in $instructions {
            match instruction {
            I::LoadGlobal(slot)
            | I::StoreGlobal(slot)
            | I::SysOp(slot)
            | I::MakeBoundMethod(slot)
            | I::CallHooked { callee: slot, .. }
            | I::Call { callee: slot, .. }
            | I::CallLocal { callee: slot, .. }
            | I::CallEquals(slot)
            | I::MakeGenericFunction { function: slot, .. }
            | I::MakeGenericBoundMethod { function: slot, .. } => {
                $visit($operand::Global(slot));
            }
            I::AllocInstance { class_obj: obj, .. }
            | I::AllocVariant(obj)
            | I::LoadVariant { enum_obj: obj, .. }
            | I::MakeClosure { obj_idx: obj, .. } => {
                $visit($operand::Object(obj));
            }
            I::LoadField(..)
            | I::StoreField(..)
            | I::LoadFieldLocal(..)
            | I::LoadVarField(..)
            | I::LoadVarFieldLocal(..)
            | I::StoreFieldLocal(..)
            | I::VirtualLoadField(..)
            | I::VirtualStoreField(..)
            | I::InitField(..)
            | I::InitSpread(..)
            | I::InitInstance(..)
            | I::VirtualCall { .. }
            | I::MakeVirtualBoundMethod { .. }
            | I::MakeVirtualFunction { .. }
            | I::JumpTable(..)
            | I::Discriminant
            | I::TypeTag
            | I::IsType(..)
            | I::NarrowBind { .. }
            | I::LoadType(..)
            | I::BindType(..)
            | I::DenseTag(..) => bakes_type_layout = true,
            I::LoadConst(..)
            | I::LoadCurrentPackage(..)
            | I::LoadVar(..)
            | I::StoreVar(..)
            | I::StoreVarLoadVar(..)
            | I::Pop(..)
            | I::Copy(..)
            | I::Jump(..)
            | I::PopJumpIfFalse(..)
            | I::JumpIfFalse(..)
            | I::PopJumpIfTrue(..)
            | I::BinOp(..)
            | I::CmpOp(..)
            | I::AddInt
            | I::SubInt
            | I::MulInt
            | I::DivInt
            | I::ModInt
            | I::AddFloat
            | I::SubFloat
            | I::MulFloat
            | I::DivFloat
            | I::AddBigint
            | I::SubBigint
            | I::MulBigint
            | I::DivBigint
            | I::ModBigint
            | I::BitAndBigint
            | I::BitOrBigint
            | I::BitXorBigint
            | I::ShlBigint
            | I::ShrBigint
            | I::CmpIntOp(..)
            | I::CmpFloatOp(..)
            | I::CmpBigintOp(..)
            | I::UnaryOp(..)
            | I::AllocArray(..)
            | I::ConcatStrings(..)
            | I::AllocTuple(..)
            | I::LoadTupleField(..)
            | I::AllocMap(..)
            | I::LoadArrayElement
            | I::ContainerLen
            | I::LoadMapElement
            | I::StoreArrayElement
            | I::LoadArrayElementLocal
            | I::StoreArrayElementLocal
            | I::ContainerLenLocal
            | I::IsNull
            | I::IntToFloat
            | I::StoreMapElement
            | I::Spawn
            | I::Await
            | I::CallIndirect
            | I::BeginTraceHook(_)
            | I::EndTraceHook
        | I::TraceHookHidden
        | I::TraceHookTiming
        | I::TraceHookSpan
        | I::TraceHookRich
        | I::TraceHookEmptySpan
        | I::SatisfiesBound
            | I::SetCallTrace
            | I::Throw
            | I::Rethrow
            | I::Return
            | I::Unreachable
            | I::MakeGenericFunctionFromValue { .. }
            | I::MakeCell
            | I::LoadDeref(..)
            | I::StoreDeref(..)
            | I::LoadCapture(..)
            | I::StoreCapture(..)
            | I::CaptureRef(..)
            | I::SendEvent
            | I::LoadVar2(..)
            | I::StoreVar2(..)
            | I::AddLocalSmall(..)
            | I::JumpIfLocalsCmp { .. }
            | I::JumpIfLocalConstCmp { .. } => {}
            }
        }
        for constant in $constants {
            match constant {
                ConstValue::Object(obj)
                | ConstValue::ClassWithTypeArgs { class_obj: obj, .. } => {
                    $visit($operand::Object(obj));
                }
                ConstValue::OmittedArg
                | ConstValue::Null
                | ConstValue::Int(_)
                | ConstValue::Float(_)
                | ConstValue::Bool(_)
                | ConstValue::Type(_)
                | ConstValue::Literal(_) => {}
            }
        }
        for plan in $plans {
            let ClassInitPlan { class_obj, .. } = plan;
            $visit($operand::Object(class_obj));
        }
        for table in $tables {
            let SwitchTable { dispatch, .. } = table;
            match dispatch {
                SwitchDispatch::Keys(keys) => {
                    for key in keys {
                        match key {
                            SwitchKey::Declaration(declaration) => {
                                $visit($operand::Object(declaration));
                            }
                            SwitchKey::Kind(_) => {}
                        }
                    }
                }
                SwitchDispatch::Hash { .. } | SwitchDispatch::Sorted(_) => {}
            }
        }
        bakes_type_layout
    }};
}

pub fn visit_index_operands(function: &mut Function, mut visit: impl FnMut(IndexOperand<'_>)) {
    let _ = visit_bytecode_index_operands!(
        &mut function.bytecode.instructions,
        &mut function.bytecode.constants,
        &mut function.bytecode.class_init_plans,
        &mut function.bytecode.switch_tables,
        visit,
        IndexOperand
    );
}

pub fn visit_index_operands_ref(
    function: &Function,
    mut visit: impl FnMut(IndexOperandRef<'_>),
) -> bool {
    visit_bytecode_index_operands!(
        &function.bytecode.instructions,
        &function.bytecode.constants,
        &function.bytecode.class_init_plans,
        &function.bytecode.switch_tables,
        visit,
        IndexOperandRef
    )
}

pub fn visit_object_operands(object: &mut crate::Object, visit: impl FnMut(IndexOperand<'_>)) {
    use crate::Object;
    match object {
        Object::Function(function) => visit_index_operands(function, visit),
        Object::GenericFunction(generic) => {
            let mut visit = visit;
            visit(IndexOperand::Global(&mut generic.function));
        }
        Object::Interface(interface) => {
            let mut visit = visit;
            if let Some(default) = &mut interface.structural_default {
                for (_, func) in &mut default.methods {
                    visit(IndexOperand::Object(func));
                }
            }
            for method in &mut interface.methods {
                if let Some(default) = &mut method.default {
                    visit(IndexOperand::Object(default));
                }
            }
        }
        Object::Class(class) => {
            let mut visit = visit;
            for method in class.methods.values_mut() {
                visit(IndexOperand::Object(&mut method.function));
            }
            if let Some(cleanup) = &mut class.cleanup {
                visit(IndexOperand::Object(&mut cleanup.function));
            }
        }
        Object::Enum(..)
        | Object::TypeAlias(..)
        | Object::Package(..)
        | Object::ImplRule(..)
        | Object::String(..)
        | Object::Bigint(..)
        | Object::Uint8Array(..)
        | Object::Type(..) => {}
        #[cfg(feature = "heap_debug")]
        Object::Sentinel(..) => {}
        Object::Instance
        | Object::Variant(..)
        | Object::Closure(..)
        | Object::BoundMethod(..)
        | Object::HostClosure(..)
        | Object::Cell(..)
        | Object::Array(..)
        | Object::Map(..)
        | Object::Tuple(..)
        | Object::Float(..)
        | Object::Int(..)
        | Object::Future(..)
        | Object::RustInstance(..)
        | Object::Tombstone => {}
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        HeapPtr, Object,
        bytecode::{Bytecode, ClassInitPlan},
        types::{FunctionKind, FunctionOrigin},
    };

    pub(crate) fn test_function() -> Function {
        use Instruction as I;
        let bytecode = Bytecode {
            instructions: vec![
                I::LoadGlobal(GlobalIndex::from_raw(3)),
                I::Call {
                    callee: GlobalIndex::from_raw(7),
                    ntypeargs: 0,
                },
                I::AllocInstance {
                    class_obj: ObjectIndex::from_raw(2),
                    ntypeargs: 0,
                },
                I::MakeClosure {
                    obj_idx: ObjectIndex::from_raw(9),
                    capture_count: 0,
                    ntypeargs: 0,
                },
                I::LoadConst(0),
                I::Pop(1),
                I::Return,
            ],
            constants: vec![
                ConstValue::Object(ObjectIndex::from_raw(4)),
                ConstValue::Int(5),
                ConstValue::ClassWithTypeArgs {
                    class_obj: ObjectIndex::from_raw(6),
                    type_args_templates: Vec::new(),
                },
            ],
            class_init_plans: vec![ClassInitPlan {
                class_obj: ObjectIndex::from_raw(8),
                ntypeargs: 0,
                fields: Vec::new(),
            }],
            switch_tables: vec![SwitchTable::of_keys(
                vec![
                    SwitchKey::Kind(0),
                    SwitchKey::Declaration(ObjectIndex::from_raw(11)),
                ],
                vec!["int".to_string(), "Widget".to_string()],
            )],
            ..Bytecode::default()
        };
        Function {
            identity: crate::types::FunctionIdentity::Declared(crate::types::FnPath::Free(
                crate::types::LocalName::new(Vec::new(), baml_base::Name::new("test")),
            )),
            source_file: String::new(),
            docstring: None,
            arity: 0,
            real_local_count: 0,
            bytecode,
            kind: FunctionKind::Bytecode,
            telemetry_function_id: None,
            telemetry_registration: crate::FunctionRegistration::default(),
            telemetry_policy_id: crate::TelemetryPolicyId::none(),
            hotswap_redirect: crate::types::HotswapRedirect::default(),
            local_names: Vec::new(),
            debug_locals: Vec::new(),
            span: baml_base::Span::fake(),
            return_type: crate::TyTemplate::Unknown,
            param_names: Vec::new(),
            param_types: Vec::new(),
            param_has_default: Vec::new(),
            display_type_params: Vec::new(),
            type_param_names: Vec::new(),
            generic_param_bounds: Vec::new(),
            display_param_types: Vec::new(),
            display_return_type: String::new(),
            throws_type: crate::TyTemplate::Never,
            origin: FunctionOrigin::Internal,
            native_key: None,
            body_meta: None,
            trace_passthrough: false,
            owner: HeapPtr::null(),
        }
    }

    #[test]
    fn function_artifacts_exclude_runtime_policy_and_load_with_none() {
        let object = Object::Function(Box::new(test_function()));
        let original_bytes = borsh::to_vec(&object).unwrap();
        let Object::Function(function) = &object else {
            unreachable!()
        };
        function.telemetry_policy_id.store(17);
        let bytes = borsh::to_vec(&object).unwrap();
        assert_eq!(bytes, original_bytes);

        let Object::Function(loaded) = borsh::from_slice::<Object>(&bytes).unwrap() else {
            unreachable!()
        };
        assert_eq!(
            loaded.telemetry_policy_id.load(),
            crate::TelemetryPolicyId::NONE
        );
    }

    #[test]
    fn visits_and_rewrites_every_index_operand() {
        let mut function = test_function();

        let mut globals = Vec::new();
        let mut objects = Vec::new();
        visit_index_operands(&mut function, |operand| match operand {
            IndexOperand::Global(slot) => globals.push(slot.raw()),
            IndexOperand::Object(obj) => objects.push(obj.raw()),
        });
        assert_eq!(globals, vec![3, 7], "global-slot operands");
        assert_eq!(objects, vec![2, 9, 4, 6, 8, 11], "object-pool operands");

        visit_index_operands(&mut function, |operand| match operand {
            IndexOperand::Global(slot) => *slot = GlobalIndex::from_raw(slot.raw() + 100),
            IndexOperand::Object(obj) => *obj = ObjectIndex::from_raw(obj.raw() + 100),
        });
        let mut rewritten = Vec::new();
        visit_index_operands(&mut function, |operand| match operand {
            IndexOperand::Global(slot) => rewritten.push(slot.raw()),
            IndexOperand::Object(obj) => rewritten.push(obj.raw()),
        });
        assert_eq!(rewritten, vec![103, 107, 102, 109, 104, 106, 108, 111]);
    }
}
