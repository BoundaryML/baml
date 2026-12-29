use baml_tests::{
    engine::{OptLevel, run_test},
    stdlib_prefix::compile_source_with_opt,
};
use bex_external_types::BexExternalValue;
use bex_vm_types::Object;
use indexmap::IndexMap;

const BACKTICKS: &str = include_str!("../baml_src/backtick_strings/backtick_strings.baml");
const SOURCE: &str = r#"
class PrefixCounter { value: int }
// Each calls itself on a path never taken, which keeps its calls from being
// inlined: a call's result in an operand prefix is the subject here.
function prefix_number(value: int) -> int {
    if (value < 0) { return prefix_number(0 - value) }
    value
}
function prefix_identity(value: int) -> int {
    if (value < 0) { return prefix_identity(0 - value) }
    value
}
function prefix_tick(mut counter: PrefixCounter) -> int {
    counter.value = counter.value + 1
    counter.value
}
function prefix_template(counter: PrefixCounter) -> string { `n=${counter}!` }
function prefix_subtract() -> int { 20 - prefix_number(3) }
function prefix_divide() -> int { 20 / prefix_number(4) }
function prefix_nested() -> int { (20 - prefix_number(3)) * 2 }
function prefix_call_arg() -> int { prefix_identity(20 - prefix_number(3)) }
function prefix_order() -> int {
    let counter = PrefixCounter { value: 0 }
    prefix_tick(mut counter) - prefix_tick(mut counter)
}
function prefix_fail(mut counter: PrefixCounter, divisor: int) -> int {
    prefix_tick(mut counter)
    1 / divisor
}
function binary_prefix_unwind(divisor: int) -> int {
    let counter = PrefixCounter { value: 0 }
    { 20 - prefix_fail(mut counter, divisor) }
        catch (e) { baml.panics.DivisionByZero => counter.value + 40 }
}
function binary_prefix_overflow() -> int {
    { 9223372036854775807 / prefix_number(0) }
        catch (e) { baml.panics.DivisionByZero => 7 }
}
function verify_prefixes() -> string {
    if (bt_case_h() != "!hi") { return "interpolation at end" }
    if (bt_case_i() != "X Y Z") { return "nested concatenation" }
    if (bt_case_n() != "Hello Ada!") { return "interpolation as call argument" }
    if (prefix_template(PrefixCounter { value: 3 }) != "n=PrefixCounter { value: 3 }!") { return "rendered hole" }
    if (prefix_subtract() != 17) { return "subtraction order" }
    if (prefix_divide() != 5) { return "division order" }
    if (prefix_nested() != 34) { return "nested arithmetic" }
    if (prefix_call_arg() != 17) { return "arithmetic as call argument" }
    if (prefix_order() != -1) { return "call evaluation order" }
    if (binary_prefix_unwind(0) != 41) { return "call unwinding" }
    if (binary_prefix_unwind(1) != 19) { return "non-failing call" }
    if (binary_prefix_overflow() != 7) { return "operator unwinding" }
    "ok"
}
"#;

#[test]
fn inlined_binary_prefixes_do_not_spill_call_results() {
    let program = compile_source_with_opt(&format!("{BACKTICKS}\n{SOURCE}"), OptLevel::Two);
    // A string hole needs no call, so the backtick cases fold to constants;
    // `prefix_template`'s class hole keeps a call result in the prefix of the
    // one `ConcatStrings` its template joins with.
    for (name, count) in [
        ("bt_case_h", 2),
        ("bt_case_i", 2),
        ("bt_case_n", 2),
        // The hole's `to_string` helper is inlined: its virtual call sits
        // in the prefix in place of the call to the helper.
        ("prefix_template", 7),
        ("prefix_subtract", 5),
        ("prefix_divide", 5),
        ("prefix_nested", 7),
        ("prefix_call_arg", 6),
    ] {
        let index = baml_tests::engine::function_index(&program, &format!("user.{name}")).unwrap();
        let Some(Object::Function(function)) = program.objects.get(index) else {
            panic!("expected function {name}");
        };
        assert_eq!(
            function.bytecode.instructions.len(),
            count,
            "{name}: {:?}",
            function.bytecode.instructions
        );
        assert_eq!(function.real_local_count, 0, "{name}");
    }
}

#[tokio::test]
async fn inlined_binary_prefixes_preserve_order_and_unwinding() {
    let source = format!("{BACKTICKS}\n{SOURCE}");
    for opt in [OptLevel::Zero, OptLevel::One, OptLevel::Two] {
        let output = run_test(&source, "verify_prefixes", IndexMap::new(), opt).await;
        assert_eq!(
            output.result,
            Ok(BexExternalValue::String("ok".into())),
            "{opt:?}"
        );
    }
}
