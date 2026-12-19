use baml_tests::engine::{OptLevel, compile_source_with_opt, display_user_functions_bound};

fn unoptimized(source: &str) -> String {
    let program = compile_source_with_opt(source, OptLevel::One);
    display_user_functions_bound(&program)
}

fn optimized(source: &str) -> String {
    let program = compile_source_with_opt(source, OptLevel::Two);
    display_user_functions_bound(&program)
}

#[test]
fn constant_fold_int_addition() {
    let source = r#"
        function main() -> int {
            2 + 3
        }
    "#;
    insta::assert_snapshot!(unoptimized(source), @"
    function main() -> int {
        load_const 5
        return
    }
    ");
    insta::assert_snapshot!(optimized(source), @r"
    function main() -> int {
        load_const 5
        return
    }
    ");
}

#[test]
fn constant_fold_int_arithmetic_chain() {
    let source = r#"
        function main() -> int {
            (10 * 3) + (100 - 50) - 1
        }
    "#;
    insta::assert_snapshot!(unoptimized(source), @"
    function main() -> int {
        load_const 79
        return
    }
    ");
    insta::assert_snapshot!(optimized(source), @r"
    function main() -> int {
        load_const 79
        return
    }
    ");
}

#[test]
fn constant_fold_float_arithmetic() {
    let source = r#"
        function main() -> float {
            1.5 + 2.5
        }
    "#;
    insta::assert_snapshot!(unoptimized(source), @"
    function main() -> float {
        load_const 1.5
        load_const 2.5
        add_float
        pop 1
        load_const 4.0
        return
    }
    ");
    insta::assert_snapshot!(optimized(source), @r"
    function main() -> float {
        load_const 4.0
        return
    }
    ");
}

#[test]
fn constant_fold_string_concat() {
    let source = r#"
        function main() -> string {
            "hello" + " " + "world"
        }
    "#;
    insta::assert_snapshot!(unoptimized(source), @r#"
    function main() -> string {
        load_const "hello"
        load_const " "
        bin_op +
        pop 1
        load_const "hello "
        load_const "world"
        bin_op +
        pop 1
        load_const "hello world"
        return
    }
    "#);
    insta::assert_snapshot!(optimized(source), @r#"
    function main() -> string {
        load_const "hello world"
        return
    }
    "#);
}

#[test]
fn constant_fold_int_comparison() {
    let source = r#"
        function main() -> bool {
            10 > 5
        }
    "#;
    insta::assert_snapshot!(unoptimized(source), @"
    function main() -> bool {
        load_const true
        return
    }
    ");
    insta::assert_snapshot!(optimized(source), @r"
    function main() -> bool {
        load_const true
        return
    }
    ");
}

#[test]
fn constant_fold_mixed_not_foldable() {
    let source = r#"
        function main(x: int) -> int {
            x + 1
        }
    "#;
    insta::assert_snapshot!(unoptimized(source), @"
    function main(x: int) -> int {
        load_var x
        load_const 1
        add_int
        return
    }
    ");
    insta::assert_snapshot!(optimized(source), @"
    function main(x: int) -> int {
        load_var x
        load_const 1
        add_int
        return
    }
    ");
}

#[test]
fn constant_fold_unary_negation() {
    let source = r#"
        function main() -> int {
            -42
        }
    "#;
    insta::assert_snapshot!(unoptimized(source), @"
    function main() -> int {
        load_const -42
        return
    }
    ");
    insta::assert_snapshot!(optimized(source), @r"
    function main() -> int {
        load_const -42
        return
    }
    ");
}

#[test]
fn constant_fold_unary_not() {
    let source = r#"
        function main() -> bool {
            !true
        }
    "#;
    insta::assert_snapshot!(unoptimized(source), @"
    function main() -> bool {
        load_const false
        return
    }
    ");
    insta::assert_snapshot!(optimized(source), @r"
    function main() -> bool {
        load_const false
        return
    }
    ");
}

#[test]
fn combined_constant_fold_and_struct() {
    let source = r#"
        class Result {
            value: int
            label: string
        }

        function main() -> Result {
            Result { value: 2 + 3, label: "sum" }
        }
    "#;
    insta::assert_snapshot!(unoptimized(source), @r#"
    function main() -> Result {
        load_const 5
        load_const "sum"
        init_instance user.Result .value, .label
        return
    }
    "#);
    insta::assert_snapshot!(optimized(source), @r#"
    function main() -> Result {
        load_const 5
        load_const "sum"
        init_instance user.Result .value, .label
        return
    }
    "#);
}
