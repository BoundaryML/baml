//! `str` methods whose pattern tests a character, or lists some.

use std::path::is_separator;

fn is_vowel(c: char) -> bool {
    matches!(c, 'a' | 'e' | 'i' | 'o' | 'u')
}

fn slashed(s: &str) -> bool {
    s.contains(std::path::is_separator)
}

const QUOTES: [char; 2] = ['\'', '"'];

#[test]
fn separators() {
    assert!(slashed("a/b") && !slashed("a\\b") && !slashed(""));
    assert!(is_separator('/') && !is_separator('\\'));
    assert!("a/".ends_with(is_separator) && !"a/b".ends_with(is_separator));
    assert_eq!(
        "/a//b/".split(is_separator).collect::<Vec<_>>(),
        vec!["", "a", "", "b", ""]
    );
}

#[test]
fn tests_the_ends() {
    assert!("apple".starts_with(is_vowel) && !"pear".starts_with(is_vowel));
    assert!(!"".starts_with(is_vowel) && !"".ends_with(is_vowel));
    assert!("apple".ends_with(|c| c == 'e'));
    assert!("'x".starts_with(QUOTES) && "x\"".ends_with(&QUOTES));
    assert!("x\"".ends_with(&['"', ';'][..]) && !"x".ends_with(&QUOTES[1..]));
    assert!(" x".starts_with(char::is_whitespace));
    assert_eq!(
        "\u{e9}t\u{e9}".strip_prefix(char::is_alphabetic),
        Some("t\u{e9}")
    );
    assert_eq!(
        "\u{e9}t\u{e9}".strip_suffix(|c: char| !c.is_ascii()),
        Some("\u{e9}t")
    );
    assert_eq!("".strip_prefix(char::is_alphabetic), None);
    assert_eq!("9".strip_suffix(char::is_alphabetic), None);
    assert_eq!("(a".strip_prefix(['(', '[']), Some("a"));
    assert_eq!("a".strip_suffix(['(', 'a']), Some(""));
}

#[test]
fn finds() {
    assert_eq!("h\u{e9}llo1".find(|c: char| c.is_ascii_digit()), Some(6));
    assert_eq!("hello".find(is_vowel), Some(1));
    assert_eq!("hello".rfind(is_vowel), Some(4));
    assert_eq!("\u{e9}a\u{e9}b".rfind('b'), Some(5));
    assert_eq!("a\u{e9}a\u{e9}".rfind(['a', 'b']), Some(3));
    assert_eq!("rhythm".find(is_vowel), None);
    assert_eq!("rhythm".rfind(is_vowel), None);
    assert_eq!("".find(is_vowel), None);
    assert!("it's".contains(QUOTES) && !"its".contains(&QUOTES));
    assert!("a b".contains(char::is_whitespace) && !"".contains(char::is_whitespace));
}

#[test]
fn splits() {
    let parts = |s: &'static str| s.split([',', ';']).collect::<Vec<_>>();
    assert_eq!(parts("a,b;c"), vec!["a", "b", "c"]);
    assert_eq!(parts(",a;;"), vec!["", "a", "", ""]);
    assert_eq!(parts(""), vec![""]);
    assert_eq!(
        "x1yy22\u{e9}".split(char::is_numeric).collect::<Vec<_>>(),
        vec!["x", "yy", "", "\u{e9}"]
    );
    let mut n = 0;
    let every_other = |_: char| {
        n += 1;
        n % 2 == 0
    };
    assert_eq!(
        "abcdef".split(every_other).collect::<Vec<_>>(),
        vec!["a", "c", "e", ""]
    );
}

#[test]
fn trims() {
    assert_eq!("xxaxbxx".trim_matches('x'), "axb");
    assert_eq!("xxx".trim_matches('x'), "");
    assert_eq!("".trim_matches('x'), "");
    assert_eq!("123abc1".trim_matches(char::is_numeric), "abc");
    assert_eq!("'q\"".trim_matches(QUOTES), "q");
    assert_eq!("\u{e9}a\u{e9}".trim_matches(|c: char| !c.is_ascii()), "a");
    assert_eq!("aaab".trim_start_matches("aa"), "ab");
    assert_eq!("baaa".trim_end_matches("aa"), "ba");
    assert_eq!("abab".trim_start_matches("ab"), "");
    assert_eq!("ab".trim_start_matches(""), "ab");
    assert_eq!("ab".trim_end_matches(""), "ab");
    assert_eq!("//a/".trim_start_matches('/'), "a/");
    assert_eq!("//a//".trim_end_matches(is_separator), "//a");
    assert_eq!("  a ".trim_start_matches(char::is_whitespace), "a ");
    assert_eq!("12".trim_start_matches(char::is_numeric), "");
    assert_eq!("12".trim_end_matches(['1', '2']), "");
}

#[test]
fn calls_the_test_as_often_as_rust() {
    let mut seen = String::new();
    assert_eq!(
        "aba".trim_matches(|c| {
            seen.push(c);
            c == 'a'
        }),
        "b"
    );
    assert_eq!(seen, "aba");
    let mut seen = String::new();
    assert_eq!(
        "aa".trim_matches(|c| {
            seen.push(c);
            true
        }),
        ""
    );
    assert_eq!(seen, "aa");
    let mut seen = String::new();
    assert_eq!(
        "abcb".rfind(|c| {
            seen.push(c);
            c == 'c'
        }),
        Some(2)
    );
    assert_eq!(
        "abcb".find(|c| {
            seen.push(c);
            c == 'b'
        }),
        Some(1)
    );
    assert!(!"xy".starts_with(|c| {
        seen.push(c);
        c == 'y'
    }));
    assert!(!"xy".ends_with(|c| {
        seen.push(c);
        c == 'x'
    }));
    assert!("xyz".contains(|c| {
        seen.push(c);
        c == 'y'
    }));
    assert_eq!(
        "xyx".trim_end_matches(|c| {
            seen.push(c);
            c == 'x'
        }),
        "xy"
    );
    assert_eq!(seen, "bcabxyxyxy");
}
