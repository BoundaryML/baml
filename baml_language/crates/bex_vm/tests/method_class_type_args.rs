//! Unit tests for Phase 8: `Instance::class_type_args` and method-frame seeding.
//!
//! These tests exercise:
//! - an instance carrying its class type args (8.1)
//! - `AllocInstance { ntypeargs }` populating `class_type_args` from the stack (8.2)
//! - A method-like function body reading `TypeArgRef(0)` when the frame has
//!   been seeded with `[RuntimeTy::int()]` (simulating the 8.5 path) (8.5)
//!
//! The tests inject synthetic bytecode directly into a compiled `Program`
//! (produced by `compile_source`) so no compiler pipeline is required.

use std::sync::{Arc, atomic::AtomicBool};

use baml_test_support::compile_source;
use baml_type::{Name, RealizedTy, TyTemplate};
use bex_vm::{BexVm, VmExecState};
use bex_vm_types::{
    ConstValue, Instruction, Object, ObjectIndex, Value,
    bytecode::Bytecode,
    types::{Class, Function, FunctionKind, FunctionOrigin, Program},
};

/// Minimal valid BAML source — provides error/panic class objects.
const STUB_SOURCE: &str = r#"
function _stub() -> int { 42 }
"#;

/// The identity of an injected test function named `name`: a free function at
/// the root namespace (a pooled function's package is its owner, which these
/// tests never bind).
fn test_identity(name: &str) -> bex_vm_types::types::FunctionIdentity {
    bex_vm_types::types::FunctionIdentity::Declared(bex_vm_types::types::FnPath::Free(
        bex_vm_types::types::LocalName::new(Vec::new(), baml_type::Name::new(name)),
    ))
}

/// Add a synthetic bytecode function to an existing `Program`.
fn inject_function(
    program: &mut Program,
    fn_name: &str,
    arity: usize,
    instructions: Vec<Instruction>,
    constants: Vec<ConstValue>,
) -> usize {
    let bytecode = Bytecode {
        instructions,
        constants,
        ..Bytecode::default()
    };
    let func = Function {
        identity: test_identity(fn_name),
        source_file: String::new(),
        docstring: None,
        arity,
        real_local_count: 0,
        bytecode,
        kind: FunctionKind::Bytecode,
        telemetry_function_id: None,
        telemetry_registration: bex_vm_types::FunctionRegistration::default(),
        telemetry_policy_id: bex_vm_types::TelemetryPolicyId::none(),
        hotswap_redirect: bex_vm_types::types::HotswapRedirect::default(),
        local_names: vec![],
        debug_locals: vec![],
        span: baml_type::Span::fake(),
        return_type: baml_type::TyTemplate::Int,
        param_names: vec![],
        param_types: vec![],
        param_has_default: vec![false; arity],
        display_type_params: vec![],
        type_param_names: Vec::new(),
        generic_param_bounds: vec![],
        display_param_types: vec![],
        display_return_type: "int".to_string(),
        throws_type: baml_type::TyTemplate::Never,
        origin: FunctionOrigin::UserDefined,
        native_key: None,
        body_meta: None,
        trace_passthrough: false,
        owner: bex_vm_types::HeapPtr::null(),
    };
    let fn_obj_idx = program.add_object(Object::Function(Box::new(func)));
    program.add_global(ConstValue::Object(ObjectIndex::from_raw(fn_obj_idx)));
    fn_obj_idx
}

/// Run the function at `function_index` to completion and return the result + VM.
fn run_fn(program: Program, function_index: usize) -> (Value, BexVm) {
    let mut vm =
        BexVm::from_program(program, Arc::new(AtomicBool::new(false))).expect("from_program");
    let function_ptr = vm.heap.compile_time_ptr(function_index);
    vm.set_entry_point(function_ptr, &[]);
    loop {
        match vm.exec().expect("exec") {
            VmExecState::Complete(v) => return (v, vm),
            VmExecState::EarlyYield => continue,
            other => panic!("unexpected VM state: {other:?}"),
        }
    }
}

// ─── 8.1 + 8.2 ── AllocInstance with ntypeargs stores class_type_args ────────

/// `AllocInstance { class_obj, ntypeargs: 1 }` should pop the top `Object::Type`
/// and store it as the resulting instance's class type args.
#[test]
fn alloc_instance_ntypeargs_stores_class_type_args() {
    let mut program = compile_source(STUB_SOURCE);

    // Add a synthetic class to the object pool.
    let class_ptr_idx = program.add_object(Object::Class(Box::new(Class {
        is_panic: false,
        declared_crossing: baml_type::ClassCrossing::Fields,
        media: None,
        path: bex_vm_types::types::LocalName::new(Vec::new(), Name::new("TestBox")),
        body: bex_vm_types::ClassBody::Fields(vec![]),
        description: None,
        alias: None,
        docstring: None,
        other: indexmap::IndexMap::new(),
        stream_done: false,
        type_tag: baml_type::typetag::TypeTag::from_i64(100),
        cleanup: None,
        methods: indexmap::IndexMap::new(),
        generic_param_count: 1,
        owner: bex_vm_types::types::Owner::anonymous(),
        telemetry_definition: bex_vm_types::DefinitionCell::default(),
        tags: Vec::new(),
        redact: false,
    })));

    // Function: push RuntimeTy::int() as a type arg, then AllocInstance with ntypeargs=1.
    let fn_name = "user.test_alloc_typearg";
    let function_index = inject_function(
        &mut program,
        fn_name,
        0,
        vec![
            Instruction::LoadType(0),
            Instruction::AllocInstance {
                class_obj: ObjectIndex::from_raw(class_ptr_idx),
                ntypeargs: 1,
            },
            Instruction::Return,
        ],
        vec![ConstValue::Type(TyTemplate::from(
            baml_type::RealizedTy::int(),
        ))],
    );

    let (result, vm) = run_fn(program, function_index);

    let Some(inst_ptr) = result.as_object_ptr() else {
        panic!("expected Object, got {result:?}");
    };
    match vm.get_instance(inst_ptr) {
        Some(inst) => {
            assert_eq!(
                inst.type_args().to_vec(),
                vec![RealizedTy::int()],
                "the instance's class type args should equal [RealizedTy::int()]"
            );
        }
        None => panic!("expected an instance, got {:?}", vm.get_object(inst_ptr)),
    }
}

/// `AllocInstance { class_obj, ntypeargs: 0 }` should leave `class_type_args` empty.
#[test]
fn alloc_instance_ntypeargs_zero_gives_empty_class_type_args() {
    let mut program = compile_source(STUB_SOURCE);

    let class_ptr_idx = program.add_object(Object::Class(Box::new(Class {
        is_panic: false,
        declared_crossing: baml_type::ClassCrossing::Fields,
        media: None,
        path: bex_vm_types::types::LocalName::new(Vec::new(), Name::new("MonoClass")),
        body: bex_vm_types::ClassBody::Fields(vec![]),
        description: None,
        alias: None,
        docstring: None,
        other: indexmap::IndexMap::new(),
        stream_done: false,
        type_tag: baml_type::typetag::TypeTag::from_i64(101),
        cleanup: None,
        methods: indexmap::IndexMap::new(),
        generic_param_count: 0,
        owner: bex_vm_types::types::Owner::anonymous(),
        telemetry_definition: bex_vm_types::DefinitionCell::default(),
        tags: Vec::new(),
        redact: false,
    })));

    let fn_name = "user.test_mono_alloc";
    let function_index = inject_function(
        &mut program,
        fn_name,
        0,
        vec![
            Instruction::AllocInstance {
                class_obj: ObjectIndex::from_raw(class_ptr_idx),
                ntypeargs: 0,
            },
            Instruction::Return,
        ],
        vec![],
    );

    let (result, vm) = run_fn(program, function_index);
    let Some(inst_ptr) = result.as_object_ptr() else {
        panic!("expected Object, got {result:?}");
    };
    match vm.get_instance(inst_ptr) {
        Some(inst) => {
            assert!(
                inst.type_args().is_empty(),
                "a monomorphic instance's class type args should be empty"
            );
        }
        None => panic!("expected an instance, got {:?}", vm.get_object(inst_ptr)),
    }
}

// ─── 8.5 ── frame.type_args seeded from receiver class_type_args ─────────────

/// Manually seed `frame.type_args = [RuntimeTy::int()]` on a method frame and verify
/// that `LoadType(TypeArgRef(0))` returns `Object::Type(int)`.
///
/// This simulates what `execute_call_from_locals_offset` does in Phase 8.5
/// when a `BoundMethod` callee has a receiver with `class_type_args = [RuntimeTy::int()]`.
#[test]
fn method_frame_type_args_seeded_with_class_type_args() {
    let mut program = compile_source(STUB_SOURCE);

    // Method body: LoadType(TypeArgRef(0)) + Return.
    let fn_name = "user.method_body";
    let function_index = inject_function(
        &mut program,
        fn_name,
        0,
        vec![Instruction::LoadType(0), Instruction::Return],
        vec![ConstValue::Type(TyTemplate::TypeArgRef(0))],
    );

    let mut vm =
        BexVm::from_program(program, Arc::new(AtomicBool::new(false))).expect("from_program");
    let function_ptr = vm.heap.compile_time_ptr(function_index);
    vm.set_entry_point(function_ptr, &[]);

    // Simulate 8.5: seed frame.type_args with the receiver's class_type_args.
    {
        use bex_vm::Frame;
        let frame = vm.frames.last_mut().expect("entry frame");
        if let Frame::Bytecode(bf) = frame {
            bf.type_args = vec![RealizedTy::int()].into(); // receiver.class_type_args = [int]
        } else {
            panic!("entry frame should be Bytecode");
        }
    }

    let result = loop {
        match vm.exec().expect("exec") {
            VmExecState::Complete(v) => break v,
            VmExecState::EarlyYield => continue,
            other => panic!("unexpected: {other:?}"),
        }
    };

    let Some(ptr) = result.as_object_ptr() else {
        panic!("expected Object, got {result:?}");
    };
    match vm.get_object(ptr) {
        Object::Type(type_value) => {
            assert_eq!(
                type_value.ty,
                RealizedTy::int(),
                "TypeArgRef(0) with class_type_args=[int] should yield int"
            );
        }
        other => panic!("expected Object::Type, got {other:?}"),
    }
}

/// Seed `frame.type_args = [RuntimeTy::string()]` and confirm `TypeArgRef(0)` yields string.
#[test]
fn method_frame_type_args_seeded_string() {
    let mut program = compile_source(STUB_SOURCE);
    let fn_name = "user.method_body_str";
    let function_index = inject_function(
        &mut program,
        fn_name,
        0,
        vec![Instruction::LoadType(0), Instruction::Return],
        vec![ConstValue::Type(TyTemplate::TypeArgRef(0))],
    );

    let mut vm =
        BexVm::from_program(program, Arc::new(AtomicBool::new(false))).expect("from_program");
    let function_ptr = vm.heap.compile_time_ptr(function_index);
    vm.set_entry_point(function_ptr, &[]);

    {
        use bex_vm::Frame;
        let frame = vm.frames.last_mut().expect("entry frame");
        if let Frame::Bytecode(bf) = frame {
            bf.type_args = vec![RealizedTy::string()].into();
        }
    }

    let result = loop {
        match vm.exec().expect("exec") {
            VmExecState::Complete(v) => break v,
            VmExecState::EarlyYield => continue,
            other => panic!("unexpected: {other:?}"),
        }
    };

    let Some(ptr) = result.as_object_ptr() else {
        panic!("expected Object")
    };
    match vm.get_object(ptr) {
        Object::Type(type_value) => {
            assert_eq!(
                type_value.ty,
                RealizedTy::string(),
                "TypeArgRef(0) with class_type_args=[string] should yield string"
            );
        }
        other => panic!("expected Object::Type, got {other:?}"),
    }
}

// ─── Regression ── `map`/`flat_map` tag the result with `U`, not the receiver `T`

/// `[int].map(x -> string)` must stamp the result array's runtime `element_ty`
/// with the closure return type `U` (= `string`), NOT the receiver element type
/// `T` (= `int`). MIR prepends the receiver's class type args ahead of the
/// method's own `<U, E>`, so the frame's type args are `[T, U, E]`; the result
/// element type is the second-to-last (`U`), not `.first()` (`T`).
#[test]
fn map_result_element_ty_is_closure_return_not_receiver() {
    let program = compile_source(
        r#"
function f() -> string[] {
    [1, 2].map((x: int) -> string { "s" })
}

"#,
    );
    let f = program.rendered_callables()["user.f"].object.raw();
    let (result, vm) = run_fn(program, f);
    let ptr = result
        .as_object_ptr()
        .expect("map result should be an array object");
    match vm.get_object(ptr) {
        Object::Array(arr) => assert!(
            matches!(&*arr.element_ty, RealizedTy::String),
            "map result element_ty should be `string` (closure return `U`), not `{:?}` \
             (the receiver `T`)",
            arr.element_ty
        ),
        other => panic!("expected Object::Array result, got {other:?}"),
    }
}

#[test]
fn explicit_bound_method_specialization_preserves_receiver_and_aliases() {
    let program = compile_source(
        r#"
class Holder<T> {
    item: T,
    function check<U>(self, value: U) -> bool {
        reflect.Type.of<T>() == reflect.Type.of_value(self.item)
            && reflect.Type.of<U>() == reflect.Type.of_value(value)
    }
}
function f() -> bool {
    let holder = Holder<int> { item: 3 };
    let text = holder.check<string>;
    let alias = text;
    let number = holder.check<int>;
    text("value") && number(5) && alias("again")
}
"#,
    );
    let f = program.rendered_callables()["user.f"].object.raw();
    let (result, _) = run_fn(program, f);
    assert_eq!(result.as_bool(), Some(true));
}
