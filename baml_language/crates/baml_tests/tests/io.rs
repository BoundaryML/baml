use baml_tests::engine::{OptLevel, compile_source_with_opt, display_user_functions};

fn bytecode_of(source: &str) -> String {
    let program = compile_source_with_opt(source, OptLevel::One);
    display_user_functions(&program)
}

#[test]
fn io_input_with_prompt_bytecode() {
    let bytecode = bytecode_of(
        r#"
            function main() -> string {
                baml.io.input("Enter your name: ")
            }
        "#,
    );

    insta::assert_snapshot!(bytecode, @r#"
    function main() -> string {
        load_const "Enter your name: "
        sys_op baml.io.input
        return
    }
    "#);
}

#[test]
fn io_input_no_prompt_bytecode() {
    let bytecode = bytecode_of(
        r#"
            function main() -> string {
                baml.io.input(null)
            }
        "#,
    );

    insta::assert_snapshot!(bytecode, @"
    function main() -> string {
        load_const null
        sys_op baml.io.input
        return
    }
    ");
}
