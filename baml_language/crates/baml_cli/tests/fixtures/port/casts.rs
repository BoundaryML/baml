fn mix(n: usize) -> i64 {
    let low = (n * 300) as u8;
    let unsigned = (n as i64 - 3) as u16;
    let signed = 200u8 as i8;
    let narrow = (n as u32 * 20000) as i16;
    let widened = signed as i64 + low as i64;
    let width: u16 = 65535;
    let sum = unsigned as i64 + narrow as i64 + widened + width as i64;
    sum + (-1i32) as u32 as i64
}

#[test]
fn wraps_narrowing_integer_casts() {
    assert_eq!(mix(4), 1 + 14464 + (-56 + 176) + 65535 + 4294967295);
    assert_eq!(mix(1), 65534 + 20000 + (-56 + 44) + 65535 + 4294967295);
}
