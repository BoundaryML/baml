use std::num::ParseIntError;

fn describe(result: Result<i64, ParseIntError>) -> i64 {
    match result {
        Ok(n) => n,
        Err(_) => -1,
    }
}

pub fn parse_u64(text: &str) -> i64 {
    match text.parse::<u64>() {
        Ok(n) => n as i64,
        Err(_) => -1,
    }
}

pub fn parse_i8(text: &str) -> i64 {
    describe(text.parse::<i8>().map(|n| n as i64))
}

pub fn parse_u8(text: &str) -> i64 {
    describe(text.parse::<u8>().map(|n| n as i64))
}

pub fn parse_i64(text: &str) -> i64 {
    describe(text.parse::<i64>())
}

pub fn mul_u64(a: u64, b: u64) -> Option<u64> {
    a.checked_mul(b)
}

pub fn mul_i32(a: i32, b: i32) -> Option<i32> {
    a.checked_mul(b)
}

pub fn mul_i64(a: i64, b: i64) -> Option<i64> {
    a.checked_mul(b)
}

pub fn mul_u16(a: u16, b: u16) -> Option<u16> {
    a.checked_mul(b)
}

pub fn add_u64(a: u64, b: u64) -> Option<u64> {
    a.checked_add(b)
}

pub fn sub_u64(a: u64, b: u64) -> Option<u64> {
    a.checked_sub(b)
}

pub fn add_i64(a: i64, b: i64) -> Option<i64> {
    a.checked_add(b)
}

pub fn sub_i64(a: i64, b: i64) -> Option<i64> {
    a.checked_sub(b)
}

pub fn sub_u8(a: u8, b: u8) -> Option<u8> {
    a.checked_sub(b)
}

pub fn ok_len(text: &str) -> usize {
    text.parse::<u32>().ok().map_or(0, |n| n as usize)
}

#[test]
fn parses_integers() {
    assert_eq!(parse_u64("123"), 123);
    assert_eq!(parse_u64("+7"), 7);
    assert_eq!(parse_u64(""), -1);
    assert_eq!(parse_u64("+"), -1);
    assert_eq!(parse_u64("-1"), -1);
    assert_eq!(parse_u64(" 1"), -1);
    assert_eq!(parse_u64("18446744073709551615"), -1i64);
    assert_eq!(parse_u64("18446744073709551616"), -1);
    assert_eq!(parse_u64("9223372036854775808"), i64::MIN);
    assert_eq!(parse_i8("-128"), -128);
    assert_eq!(parse_i8("127"), 127);
    assert_eq!(parse_i8("128"), -1);
    assert_eq!(parse_i8("-129"), -1);
    assert_eq!(parse_i8("-"), -1);
    assert_eq!(parse_u8("255"), 255);
    assert_eq!(parse_u8("256"), -1);
    assert_eq!(parse_i64("-9223372036854775808"), i64::MIN);
    assert_eq!(parse_i64("9223372036854775807"), i64::MAX);
    assert_eq!(parse_i64("9223372036854775808"), -1);
    assert_eq!(ok_len("42"), 42);
    assert_eq!(ok_len("x"), 0);
}

#[test]
fn multiplies_with_overflow_checks() {
    assert_eq!(mul_u64(1 << 32, 1 << 31), Some(1 << 63));
    assert_eq!(mul_u64(1 << 32, 1 << 32), None);
    assert_eq!(mul_u64(u64::MAX, 1), Some(u64::MAX));
    assert_eq!(mul_u64(u64::MAX, 2), None);
    assert_eq!(mul_u64(0, u64::MAX), Some(0));
    assert_eq!(mul_u64(3, 6148914691236517205), Some(u64::MAX));
    assert_eq!(mul_u64(3, 6148914691236517206), None);
    assert_eq!(mul_u64(9999999999999999, 1 << 30), None);
    assert_eq!(mul_i32(65536, 32768), None);
    assert_eq!(mul_i32(-65536, 32768), Some(i32::MIN));
    assert_eq!(mul_i64(-1, i64::MIN), None);
    assert_eq!(mul_i64(i64::MIN, -1), None);
    assert_eq!(mul_i64(-3, 5), Some(-15));
    assert_eq!(mul_u16(256, 255), Some(65280));
    assert_eq!(mul_u16(256, 256), None);
}

#[test]
fn adds_and_subtracts_with_overflow_checks() {
    assert_eq!(add_u64(u64::MAX - 1, 1), Some(u64::MAX));
    assert_eq!(add_u64(u64::MAX, 1), None);
    assert_eq!(add_u64(1 << 63, 1 << 62), Some(13835058055282163712));
    assert_eq!(sub_u64(1 << 63, 1), Some(9223372036854775807));
    assert_eq!(sub_u64(1, 2), None);
    assert_eq!(add_i64(i64::MAX, 1), None);
    assert_eq!(add_i64(i64::MIN, -1), None);
    assert_eq!(add_i64(-5, 3), Some(-2));
    assert_eq!(sub_i64(i64::MIN, 1), None);
    assert_eq!(sub_i64(-1, i64::MIN), Some(i64::MAX));
    assert_eq!(sub_u8(3, 4), None);
    assert_eq!(sub_u8(4, 3), Some(1));
}
