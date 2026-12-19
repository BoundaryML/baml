#[test]
fn promptfiddle_demo_compiles() {
    let source =
        include_str!("../../../../typescript2/app-promptfiddle/src/playground/default.baml");
    baml_tests::stdlib_prefix::compile_multi_file(&[("baml_src/main.baml", source)]);
}
