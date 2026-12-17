use baml_library::{
    Array, BamlBytes, BamlStr, BigInt, Ref, Str, impls,
    root::values::{Color, DescribeValue, Level, ParseReturn},
};

use crate::Package;

impl impls::root::values::Namespace for Package {
    fn add(a: i64, b: i64) -> i64 {
        a + b
    }

    fn half(x: f64) -> f64 {
        x / 2.0
    }

    fn not(x: bool) -> bool {
        !x
    }

    fn nothing() {}

    fn shout(text: BamlStr) -> BamlStr {
        text.to_uppercase().into()
    }

    fn same_text(text: BamlStr) -> BamlStr {
        text
    }

    fn reversed(data: BamlBytes) -> BamlBytes {
        let bytes: Vec<u8> = data.iter().rev().copied().collect();
        bytes.into()
    }

    fn square(big: BigInt) -> BigInt {
        let number = big.to_i128().expect("the tests use smaller numbers");
        number.pow(2).into()
    }

    fn other(color: Color) -> Color {
        match color {
            Color::Red => Color::Green,
            Color::Green => Color::Red,
        }
    }

    fn higher(level: Level) -> Option<Level> {
        match level {
            Level::Low => Some(Level::High),
            Level::High => Some(Level::N3),
            Level::N3 => Some(Level::True),
            Level::True => None,
        }
    }

    fn swap((number, text): (i64, BamlStr)) -> (BamlStr, i64) {
        (text, number)
    }

    fn double_all(numbers: Ref<'_, Array<i64>>) -> Vec<i64> {
        numbers.iter().map(|number| number * 2).collect()
    }

    fn count_words(words: Ref<'_, Array<Str>>) -> Vec<(BamlStr, i64)> {
        let mut counts: Vec<(BamlStr, i64)> = Vec::new();
        for word in words {
            match counts.iter_mut().find(|(known, _)| word == *known) {
                Some((_, count)) => *count += 1,
                None => counts.push((word.keep(), 1)),
            }
        }
        counts
    }

    fn words(text: BamlStr) -> Vec<BamlStr> {
        text.split(' ').map(BamlStr::from).collect()
    }

    fn split_bytes(data: BamlBytes) -> Vec<BamlBytes> {
        data.iter().map(|byte| vec![*byte].into()).collect()
    }

    fn describe(value: Option<DescribeValue>) -> BamlStr {
        match value {
            Some(DescribeValue::Int(number)) => format!("int {number}").into(),
            Some(DescribeValue::String(text)) => format!("string {text}").into(),
            None => "null".into(),
        }
    }

    fn parse(text: BamlStr) -> Option<ParseReturn> {
        if text.is_empty() {
            None
        } else if let Ok(number) = text.parse() {
            Some(ParseReturn::Int(number))
        } else if let Ok(number) = text.parse() {
            Some(ParseReturn::Float(number))
        } else {
            Some(ParseReturn::String(text))
        }
    }

    fn or_zero(value: Option<i64>) -> i64 {
        value.unwrap_or(0)
    }

    fn keywords(r#type: i64, baml: i64, self_: i64, r#fn: i64) -> i64 {
        r#type + baml + self_ + r#fn
    }
}
