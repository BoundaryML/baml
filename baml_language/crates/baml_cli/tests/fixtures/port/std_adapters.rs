pub fn leading_digits(text: &str) -> usize {
    text.as_bytes().iter().take_while(|&b| b.is_ascii_digit()).count()
}

pub fn split(text: &str, at: usize) -> String {
    let (head, tail) = text.split_at(at);
    format!("{}|{}", head, tail)
}

pub fn classes(b: u8) -> String {
    let mut out = String::new();
    if b.is_ascii() {
        out.push('a');
    }
    if b.is_ascii_alphabetic() {
        out.push('l');
    }
    if b.is_ascii_hexdigit() {
        out.push('x');
    }
    if b.is_ascii_whitespace() {
        out.push('w');
    }
    out
}

pub fn required(value: Option<i64>) -> Result<i64, String> {
    value.ok_or_else(|| "missing".to_string())
}

pub fn required_eager(value: Option<i64>) -> Result<i64, String> {
    value.ok_or("absent".to_string())
}

fn length(text: impl AsRef<str>) -> usize {
    text.as_ref().len()
}

pub fn lengths(text: &str) -> usize {
    length(text) + length(text.to_string())
}

pub fn positive(value: i64) -> Option<i64> {
    let checked: Result<i64, String> = if value > 0 {
        Ok(value)
    } else {
        Err("negative".to_string())
    };
    checked.ok()
}

pub fn clamp_into(out: &mut Vec<i64>, value: i64) {
    if value < 0 {
        return;
    }
    out.push(value);
}

pub fn kept(values: &[i64]) -> usize {
    let mut out = Vec::new();
    for v in values {
        clamp_into(&mut out, *v);
    }
    out.len()
}

#[test]
fn adapts_std_values() {
    assert_eq!(leading_digits("123K"), 3);
    assert_eq!(leading_digits("K1"), 0);
    assert_eq!(split("héllo", 3), "hé|llo");
    assert_eq!(split("ab", 0), "|ab");
    assert_eq!(classes(b'F'), "alx");
    assert_eq!(classes(b' '), "aw");
    assert_eq!(classes(0x0b), "a");
    assert_eq!(classes(200), "");
    assert_eq!(required(Some(4)), Ok(4));
    assert_eq!(required(None), Err("missing".to_string()));
    assert_eq!(required_eager(None), Err("absent".to_string()));
    assert_eq!(lengths("abc"), 6);
    assert_eq!(kept(&[1, -2, 3]), 2);
    assert_eq!(positive(5), Some(5));
    assert_eq!(positive(-5), None);
}
