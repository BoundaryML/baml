// Phase 2 of the runtime-type-reflection plan tightens `Ty::Type` so that
// a `type` value is only compatible with `type` itself. Previously,
// `Ty::Type` normalized to `StructuralTy::Unknown` and was bidirectionally
// compatible with every type, silently swallowing real errors.

// Negative case: assigning a `type` value to `int` must now diagnose.
function assign_type_to_int() -> int {
    let x: int = reflect.Type.of<string>();
    return x;
}

// Negative case: passing a `type` value where a string is expected must diagnose.
function pass_type_as_string() -> string {
    let t = reflect.Type.of<string>();
    return t;
}

// Positive case: `type`-to-`type` continues to type-check cleanly.
function type_to_type() -> reflect.Type {
    let t: reflect.Type = reflect.Type.of<string>();
    return t;
}
