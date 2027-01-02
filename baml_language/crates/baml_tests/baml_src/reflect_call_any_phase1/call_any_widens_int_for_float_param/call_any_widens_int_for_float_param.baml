function scale(budget: float, factor: float? = null) -> float throws never {
    own f = 1.0;
    if (factor != null) {
        f = factor
    }
    return budget * f;
}

function takes_int(n: int) -> int throws never {
    return n;
}

function main() -> int throws never {
    own g: reflect.SharedFunction<Returns = float, Throws = never> = scale;
    // The one boundary conversion: an integral value widens for a
    // `float` parameter (JSON Schema's `number` admits integers)...
    own widened = g.call_dynamic({ "budget": 150 }, allow_coercion = true) catch (e) {
        reflect.InvalidArgumentError => -1.0,
        reflect.errors.CompilationError => -100.0,
    };
    // ...and for a `float?` parameter.
    own opt = g.call_dynamic({ "budget": 2, "factor": 3 }, allow_coercion = true) catch (e) {
        reflect.InvalidArgumentError => -1.0,
        reflect.errors.CompilationError => -100.0,
    };
    // Nothing else converts: a float does not narrow to `int`, and a
    // numeric string does not parse to `float`.
    own h: reflect.SharedFunction<Returns = int, Throws = never> = takes_int;
    own narrowed = h.call_dynamic({ "n": 1.5 }, allow_coercion = true) catch (e) {
        reflect.InvalidArgumentError => -1,
        reflect.errors.CompilationError => -100,
    };
    own stringy = g.call_dynamic({ "budget": "150" }, allow_coercion = true) catch (e) {
        reflect.InvalidArgumentError => -2.0,
        reflect.errors.CompilationError => -100.0,
    };
    // Widening is lossless-only: 2^53 is the last exactly
    // representable integer and widens; 2^53 + 1 would silently
    // round, so it stays an InvalidArgumentError.
    own exact = g.call_dynamic({ "budget": 9007199254740992 }, allow_coercion = true) catch (e) {
        reflect.InvalidArgumentError => -1.0,
        reflect.errors.CompilationError => -100.0,
    };
    own lossy = g.call_dynamic({ "budget": 9007199254740993 }, allow_coercion = true) catch (e) {
        reflect.InvalidArgumentError => -3.0,
        reflect.errors.CompilationError => -100.0,
    };
    // The largest int rounds up to 2^63, which is not an int at all, and
    // the smallest is -2^63 exactly.
    own largest = g.call_dynamic({ "budget": baml.Int.max_value() }, allow_coercion = true) catch (e) {
        reflect.InvalidArgumentError => -3.0,
        reflect.errors.CompilationError => -100.0,
    };
    own smallest = g.call_dynamic({ "budget": baml.Int.min_value() }, allow_coercion = true) catch (e) {
        reflect.InvalidArgumentError => -3.0,
        reflect.errors.CompilationError => -100.0,
    };
    own ok = 0;
    if (largest == -3.0) {
        ok = ok + 1
    }
    if (smallest == -9223372036854775808.0) {
        ok = ok + 1
    }
    if (widened == 150.0) {
        ok = ok + 1
    }
    if (opt == 6.0) {
        ok = ok + 1
    }
    if (narrowed == -1) {
        ok = ok + 1
    }
    if (stringy == -2.0) {
        ok = ok + 1
    }
    if (exact == 9007199254740992.0) {
        ok = ok + 1
    }
    if (lossy == -3.0) {
        ok = ok + 1
    }
    return ok;
}

test "call_any_widens_int_for_float_param" {
    assert.equal(main(), 8)
}
