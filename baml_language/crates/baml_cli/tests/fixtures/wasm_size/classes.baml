// The program of `e2e_classes_arrays_maps_tuples_enums` in
// crates/baml_tests/tests/cranelift_e2e.rs (entry point `main_test`).
enum Color {
    Red
    Green
    Blue
}

class Counter {
    value: int,
}

class Holder {
    label: string,
    counter: Counter,
}

function color_code(c: Color) -> int throws never {
    match (c) {
        Color.Red => 10,
        Color.Green => 20,
        Color.Blue => 30,
    }
}

function main_test() -> string throws never {
    let h = Holder { label: "box", counter: Counter { value: 5 } };
    h.counter.value = h.counter.value + 7;

    let arr: int[] = [1, 2, 3];
    arr.push(4);
    arr.push(5);
    arr[0] = 10;
    let arr_sum = 0;
    for (let v in arr) {
        arr_sum += v;
    }

    let m: map<string, int> = { "a": 100 };
    m.set("b", 200);
    let has_a = m.has("a");
    let got_b = m.get("b") ?? -1;
    let m_len = m.length();

    let pair = (h.label, h.counter.value);
    let enum_sum = color_code(Color.Red) + color_code(Color.Blue);

    `${pair.0}:${pair.1}|${arr.length()}:${arr_sum}|${has_a}:${got_b}:${m_len}|${enum_sum}`
}
