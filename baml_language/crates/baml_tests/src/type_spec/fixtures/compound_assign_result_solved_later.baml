// What a compound assignment stores is checked again once it is known: here
// `delta` is a `float` only after the assignment was read.
function carsl_id<T>(x: T) -> T throws never { x }

function carsl_stored_later() -> void throws never {
    let n: int = 0;
    let delta = carsl_id(1.5);
    n += delta;
    //   ^^^^^ mismatch: expected int, got float
    let rounded = delta.round();
    let xs = [];
    for (let item in carsl_id(xs)) {}
    xs.push(1);
}
