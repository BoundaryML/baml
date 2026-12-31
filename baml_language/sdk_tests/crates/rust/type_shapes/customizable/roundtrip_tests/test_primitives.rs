//! Roundtrip coverage for `baml_sdk::primitives`.
//!
//! Calls each emitted BAML function for the primitive Ty variants from
//! Rust and asserts the value survives the encode → FFI → decode round
//! trip. `return_*` functions exercise decode-only; `round_trip_*` exercise
//! the full encode/decode pair.

use baml_sdk::primitives::{
    Primitives, return_bool, return_float, return_int, return_null, return_string, round_trip_bool,
    round_trip_float, round_trip_int, round_trip_null, round_trip_primitives, round_trip_string,
    round_trip_uint8_array,
};

#[tokio::test]
async fn test_primitives_return_int() {
    assert_eq!(return_int().await.unwrap(), 42);
}

#[tokio::test]
#[expect(
    clippy::approx_constant,
    reason = "3.14 is the fixture's literal, not a stand-in for PI"
)]
async fn test_primitives_return_float() {
    assert_eq!(return_float().await.unwrap(), 3.14);
}

#[tokio::test]
async fn test_primitives_return_string() {
    assert_eq!(return_string().await.unwrap(), "hello");
}

#[tokio::test]
async fn test_primitives_return_bool() {
    assert!(return_bool().await.unwrap());
}

#[tokio::test]
async fn test_primitives_return_null() {
    // `-> null` lowers to `()`; the successful unwrap is the `is None`
    // assertion.
    return_null().await.unwrap();
}

#[tokio::test]
async fn test_primitives_round_trip_int() {
    assert_eq!(round_trip_int(7).await.unwrap(), 7);
}

#[tokio::test]
async fn test_primitives_round_trip_float() {
    assert_eq!(round_trip_float(2.5).await.unwrap(), 2.5);
}

#[tokio::test]
async fn test_primitives_round_trip_float_accepts_int() {
    // An integral input to a `-> float` function comes back as a genuine
    // float. Rust widens at the call site (`f64::from`), so the wire already
    // carries `7.0`, as Java's and C++'s call sites do.
    let result = round_trip_float(f64::from(7_i32)).await.unwrap();
    assert_eq!(result.to_bits(), 7.0_f64.to_bits());
}

#[tokio::test]
async fn test_primitives_round_trip_string() {
    assert_eq!(round_trip_string("hi".to_string()).await.unwrap(), "hi");
}

#[tokio::test]
async fn test_primitives_round_trip_bool() {
    assert!(!round_trip_bool(false).await.unwrap());
}

#[tokio::test]
async fn test_primitives_round_trip_null() {
    // Explicit `None` for the `null`-typed param is `()`; the successful
    // unwrap is the `is None` assertion.
    round_trip_null(()).await.unwrap();
}

#[tokio::test]
async fn test_primitives_round_trip_uint8_array() {
    assert_eq!(
        round_trip_uint8_array(b"\x00\x01\x02".to_vec())
            .await
            .unwrap(),
        b"\x00\x01\x02".to_vec()
    );
}

#[tokio::test]
async fn test_primitives_round_trip_primitives() {
    let p = Primitives {
        int_field: 1,
        float_field: 1.5,
        string_field: "s".to_string(),
        bool_field: true,
        null_field: (),
        uint8array_field: b"ab".to_vec(),
    };
    assert_eq!(round_trip_primitives(p.clone()).await.unwrap(), p);
}

#[tokio::test]
async fn test_primitives_round_trip_primitives_float_field_accepts_int() {
    // An int into a float *field* is coerced by pydantic at construction, so
    // it reaches the wire as a float already — pin that contract alongside
    // the param-level widening above.
    //
    // DIVERGENCE(rust): construction-time coercion is meaningless here — the
    // struct field is statically `f64` and an integer literal would not
    // compile. Pin only what is expressible: constructing the struct with a
    // whole-valued `f64` field and round-tripping it.
    let p = Primitives {
        int_field: 1,
        float_field: 2.0,
        string_field: "s".to_string(),
        bool_field: true,
        null_field: (),
        uint8array_field: b"ab".to_vec(),
    };
    let result = round_trip_primitives(p).await.unwrap();
    assert_eq!(result.float_field, 2.0);
}
