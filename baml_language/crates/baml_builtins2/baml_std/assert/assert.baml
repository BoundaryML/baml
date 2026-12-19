function is_true(condition: bool) -> void throws never {
    if (!condition) {
        throw baml.panics.AssertionFailed {
            message: "assertion failed: expected true",
        };
    }
}

function not_null(value: unknown?) -> void throws never {
    if (value == null) {
        throw baml.panics.AssertionFailed {
            message: "assertion failed: expected non-null value",
        };
    }
}

function equal(actual: unknown, expected: unknown) -> void throws never {
    if (actual != expected) {
        let actual_str = match (actual) {
            string => `"${actual}"`,
            _ => string.from(actual),
        };
        let expected_str = match (expected) {
            string => `"${expected}"`,
            _ => string.from(expected),
        };

        throw baml.panics.AssertionFailed {
            message: `assertion failed: left = ${actual_str}, right = ${expected_str}`,
        };
    }
}

function approx_equal(actual: float, expected: float, eps: float) -> void throws never {
    if (eps < 0.0 || eps.is_nan()) {
        throw baml.panics.AssertionFailed {
            message: "assertion failed: epsilon must be a non-negative number",
        };
    }
    let delta = (actual - expected).abs();
    if (delta.is_nan() || delta > eps) {
        throw baml.panics.AssertionFailed {
            message: `assertion failed: |left - right| = "${delta}", eps = "${eps}", left = "${actual}", right = "${expected}"`,
        };
    }
}

function contains(haystack: string, needle: string) -> void throws never {
    if (!haystack.includes(needle)) {
        throw baml.panics.AssertionFailed {
            message: "assertion failed: string does not contain expected substring",
        };
    }
}

function is_type<T>(actual: unknown) -> T throws never {
    match (actual) {
        T => actual,
        _ => {
            let t: reflect.Type = reflect.Type.of<T>();
            throw baml.panics.AssertionFailed {
                message: `assertion failed: expected type "${t}", got "${actual}"`,
            };
        },
    }
}
