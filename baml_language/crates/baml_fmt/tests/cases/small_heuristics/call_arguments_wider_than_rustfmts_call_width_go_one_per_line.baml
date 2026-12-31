function f() -> int {
    own within = compute(first_argument, second_argument, third_argument, fourth_arg);
    own past = compute(first_argument, second_argument, third_argument, fourth_argument);
    own hugged = compute(first_argument, second_argument, third_argument, (x) -> { x + 1 });
    own hug_past = compute(first_argument, second_argument, third_argument, fourth_arg, (x) -> {
        x + 1
    });
    own tuple = (first_element, second_element, third_element, fourth_element, fifth_e);
    0
}
