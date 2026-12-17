use std::convert::TryFrom;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::str::FromStr;

struct Pair {
    left: i64,
    right: i64,
}

impl FromStr for Pair {
    type Err = String;

    fn from_str(s: &str) -> Result<Pair, String> {
        let first = match s.as_bytes().first() {
            Some(&b) => b,
            None => {
                return Err(format!("empty pair {s}"))
            }
        };
        let width = match s.len() {
            1 => {
                let message = format!("short pair {s}");
                return Err(message)
            }
            n => n as i64,
        };
        Ok(Pair {
            left: width,
            right: if first == b'a' { 1 } else { 2 },
        })
    }
}

fn flag(ok: bool) -> &'static str {
    if ok {
        "y"
    } else {
        "n"
    }
}

pub fn convert(byte: u8, c: char, n: i64, pair: &str) -> String {
    let index = usize::from(byte);
    let shown = char::from(byte);
    let ratio = f64::from(index as u32) / 2.0;
    let narrow = u8::try_from(c);
    let small = i8::try_from(n);
    let unsigned = u16::try_from(n);
    let parsed = match pair.parse::<Pair>() {
        Ok(p) => p.left * 10 + p.right,
        Err(e) => e.len() as i64,
    };
    let text = OsString::from_vec(vec![byte]).into_string();
    let lossy = OsString::from_vec(vec![b'a', byte]).to_string_lossy().into_owned();
    format!(
        "{} {} {} {} {} {} {} {} {} {}",
        index,
        shown,
        flag(byte.is_ascii_alphanumeric()),
        flag(ratio * 2.0 == index as f64),
        flag(narrow.is_ok()),
        flag(small.is_ok()),
        flag(unsigned.is_ok()),
        parsed,
        flag(text.is_ok()),
        lossy
    )
}

#[test]
fn converts_with_std_impls() {
    assert_eq!(convert(b'A', 'z', 100, "ab,c"), "65 A y y y y y 41 y aA".to_string());
    assert_eq!(convert(b'-', '\u{e9}', -1, "ab"), "45 - n y y y n 21 y a-".to_string());
    assert_eq!(convert(0xFF, '\u{3b1}', 70000, ""), "255 \u{ff} n y n n n 11 n a\u{fffd}".to_string());
}
