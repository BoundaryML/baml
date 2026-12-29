use baml_tests::{
    engine::{OptLevel, run_test},
    stdlib_prefix::compile_source_with_opt,
};
use bex_external_types::BexExternalValue;
use bex_vm_types::Object;
use indexmap::IndexMap;

const SOURCE: &str = include_str!("../baml_src/optimizer_stack/optimizer_stack.baml");

#[tokio::test]
async fn optimizer_preserves_behavior_at_each_level() {
    for opt in [OptLevel::Zero, OptLevel::One, OptLevel::Two] {
        let output = run_test(SOURCE, "verify_all", IndexMap::new(), opt).await;
        assert_eq!(output.result, Ok(BexExternalValue::Bool(true)), "{opt:?}");
    }
}

#[test]
fn optimized_instruction_and_local_counts() {
    let program = compile_source_with_opt(SOURCE, OptLevel::Two);
    for (name, instructions, locals) in [
        ("and_value", 10, 0),
        ("or_value", 10, 0),
        ("coalesce", 7, 0),
        // Its two calls are inlined, leaving three constants.
        ("array_mixed", 6, 0),
        // `virtual_result(mut source: Source)` unboxes and writes back its
        // `mut` parameter across normal and unwind paths around the virtual call.
        ("virtual_result", 14, 3),
        ("constants", 2, 0),
        ("overwritten", 6, 0),
    ] {
        let index = baml_tests::engine::function_index(&program, &format!("user.{name}")).unwrap();
        let Some(Object::Function(function)) = program.objects.get(index) else {
            panic!("expected function")
        };
        assert_eq!(
            function.bytecode.instructions.len(),
            instructions,
            "{name}: {:?}",
            function.bytecode.instructions
        );
        assert_eq!(function.real_local_count, locals, "{name}");
    }
}
