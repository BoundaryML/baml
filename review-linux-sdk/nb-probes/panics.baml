function oob() -> int {
    let xs = [1, 2];
    xs[5]
}

function missing() -> int {
    let m = {"a": 1};
    m["zz"]
}

function divide(a: int, b: int) -> int {
    a / b
}

function main_test() -> string throws never {
    let a = oob() catch (e) { _ => -1 };
    let r1 = "";
    let r2 = "";
    let r3 = "";
    let x = oob() catch (e) {
        baml.panics.IndexOutOfBounds => { r1 = "typed IndexOutOfBounds"; 0 }
        _ => { r1 = "other: " + reflect.Type.of_value(e).to_string(); 0 }
    };
    let y = missing() catch (e) {
        baml.panics.MapKeyNotFound => { r2 = "typed MapKeyNotFound"; 0 }
        _ => { r2 = "other: " + reflect.Type.of_value(e).to_string(); 0 }
    };
    let z = divide(1, 0) catch (e) {
        baml.panics.DivisionByZero => { r3 = "typed DivisionByZero"; 0 }
        _ => { r3 = "other: " + reflect.Type.of_value(e).to_string(); 0 }
    };
    "catch-all " + a.to_string() + " | " + r1 + " | " + r2 + " | " + r3
}
