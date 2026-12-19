use std::sync::Arc;

use baml_tests::{
    baml_test,
    engine::{OptLevel, compile_source_with_opt},
};
use bex_engine::{BexEngine, BexExternalValue, FunctionCallContextBuilder};
use bex_vm_types::{Instruction, Object, ObjectIndex};
use sys_native::SysOpsExt;

#[tokio::test]
async fn catch_stale_field_slot_invalid_field_access() {
    let mut program = compile_source_with_opt(
        r#"
        class Short {
            x int
        }

        function oob() -> int {
            let keep = Short { x: 0 };
            keep.x;
            0
        }

        function main() -> int {
            oob() catch (e) {
                let err: baml.panics.InvalidFieldAccess => err.field_index
            }
        }
        "#,
        OptLevel::One,
    );

    let class_idx = program
        .objects
        .iter()
        .position(|object| {
            matches!(
                object,
                Object::Class(class) if class.path.name.as_str() == "Short"
            )
        })
        .expect("Short class should exist");

    let oob_idx =
        baml_tests::engine::function_index(&program, "user.oob").expect("user.oob should exist");
    let Object::Function(func) = program
        .objects
        .get_mut(oob_idx)
        .expect("user.oob object should exist")
    else {
        panic!("user.oob should be a function");
    };

    func.bytecode = bex_vm_types::Bytecode {
        instructions: vec![
            Instruction::AllocInstance {
                class_obj: ObjectIndex::from_raw(class_idx),
                ntypeargs: 0,
            },
            Instruction::LoadField(1),
            Instruction::Return,
        ],
        ..Default::default()
    };

    let engine = Arc::new(
        BexEngine::new(program, Arc::new(sys_ops::SysOps::native()), Vec::new()).expect("engine"),
    );

    let result = engine
        .call_function_bound_args(
            "user.main",
            Vec::new(),
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;

    assert_eq!(result, Ok(BexExternalValue::Int(1)));
}

#[tokio::test]
async fn exception_stack_trace_through_closures() {
    let output = baml_test!(
        r#"
function inner() -> int {
  throw "from_closure"
}

function outer() -> int {
  let f = inner
  f()
}

function main() -> int {
  outer()
}
"#
    );

    let err = output.result.unwrap_err();
    insta::assert_snapshot!(err, @r#"
    Traceback (most recent call last):
      File "test.baml", line 12, in user.main
      File "test.baml", line 8, in user.outer
      File "test.baml", line 3, in user.inner
    uncaught throw: "from_closure"
    "#);
}

#[tokio::test]
async fn exception_stack_trace_on_panic() {
    let output = baml_test!(
        r#"
function divider(x: int) -> int {
  x / 0
}

function caller() -> int {
  divider(42)
}

function main() -> int {
  caller()
}
"#
    );

    let err = output.result.unwrap_err();
    insta::assert_snapshot!(err, @r#"
    Traceback (most recent call last):
      File "test.baml", line 11, in user.main
      File "test.baml", line 7, in user.caller
      File "test.baml", line 3, in user.divider
    uncaught throw: baml.panics.DivisionByZero {dividend: 42}
    "#);
}

#[tokio::test]
async fn uncaught_throw_renders_readable_error_not_debug() {
    let output = baml_test!(
        r#"
function main() -> void {
  throw baml.errors.Io { message: "boom" }
}
"#
    );

    let err = output.result.unwrap_err();
    let rendered = err.to_string();
    assert!(
        rendered.contains(r#"uncaught throw: baml.errors.Io {message: "boom"}"#),
        "expected readable render, got: {rendered}"
    );
    for leak in ["Instance {", "QualifiedTypeName", "String(\"boom\")"] {
        assert!(!rendered.contains(leak), "leaked `{leak}` in: {rendered}");
    }
}

fn assert_clean_panic(output: &baml_tests::engine::TestOutput, expected_class: &str) {
    let Err(bex_engine::EngineError::UnhandledThrow { value, .. }) = &output.result else {
        panic!("expected UnhandledThrow, got: {:?}", output.result);
    };
    let BexExternalValue::Instance { class_name, .. } = value.as_ref() else {
        panic!("expected panic Instance, got: {value:?}");
    };
    assert_eq!(class_name, expected_class);
}

#[tokio::test]
async fn union_throws_panic_escapes_as_clean_panic() {
    let output = baml_test!(
        r#"
function boom(n: int) -> int throws baml.errors.ParseError | baml.errors.InvalidArgument {
  boom(n + 1)
}

function main() -> int {
  boom(0)
}
"#
    );
    assert_clean_panic(&output, "baml.panics.StackOverflow");
}

#[tokio::test]
async fn panic_escapes_all_throws_shapes_identically() {
    const NO_THROWS: &str = r#"
function boom() -> int {
  1 / 0
}
function main() -> int { boom() }
"#;
    const SINGLE: &str = r#"
function boom() -> int throws baml.errors.ParseError {
  1 / 0
}
function main() -> int { boom() }
"#;
    const UNION2: &str = r#"
function boom() -> int throws baml.errors.ParseError | baml.errors.InvalidArgument {
  1 / 0
}
function main() -> int { boom() }
"#;
    const UNION3: &str = r#"
function boom() -> int throws baml.errors.ParseError | baml.errors.InvalidArgument | baml.errors.Io {
  1 / 0
}
function main() -> int { boom() }
"#;

    for source in [NO_THROWS, SINGLE, UNION2, UNION3] {
        let output = baml_test!(source);
        assert_clean_panic(&output, "baml.panics.DivisionByZero");
    }
}

#[tokio::test]
async fn exit_panic_escapes_union_throws_as_clean_exit() {
    let output = baml_test!(
        r#"
function boom() -> int throws baml.errors.ParseError | baml.errors.InvalidArgument {
  baml.sys.exit(3)
}

function main() -> int {
  boom()
}
"#
    );
    let Err(bex_engine::EngineError::Exit { code }) = output.result else {
        panic!("expected Exit, got: {:?}", output.result);
    };
    assert_eq!(code, 3);
}

#[tokio::test]
async fn genuine_in_contract_throw_still_wrapped_through_union() {
    let output = baml_test!(
        r#"
function boom() -> int throws baml.errors.ParseError | baml.errors.InvalidArgument {
  throw baml.errors.ParseError { message: "bad json" }
}

function main() -> int {
  boom()
}
"#
    );
    let Err(bex_engine::EngineError::UnhandledThrow { value, .. }) = &output.result else {
        panic!("expected UnhandledThrow, got: {:?}", output.result);
    };
    let BexExternalValue::Union { value: inner, .. } = value.as_ref() else {
        panic!("expected union-wrapped in-contract throw, got: {value:?}");
    };
    let BexExternalValue::Instance { class_name, .. } = inner.as_ref() else {
        panic!("expected Instance inside union, got: {inner:?}");
    };
    assert_eq!(class_name, "baml.errors.ParseError");
}
