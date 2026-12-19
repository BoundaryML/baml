use bex_str::BexStr;
use divan::{Bencher, black_box};

mod common;
use common::{baml, s};

fn main() {
    if cfg!(debug_assertions) {
        eprintln!("Skipping v8_benches in debug/test profile.");
        return;
    }
    divan::main();
}

const STRINGAT_INDICES: [i64; 4] = [1, 13, 32, 100];
const STRINGAT_INDICES_INBOUNDS: [i64; 4] = [1, 7, 13, 17];

fn code_point_sum(s: &BexStr, indices: &[i64]) -> i64 {
    indices
        .iter()
        .map(|&i| baml::code_point_at(s, i).unwrap_or(0))
        .sum()
}

#[divan::bench]
fn v8_string_char_code_at_non_constant(bencher: Bencher) {
    let string = s("qweruiplkjhgfdsazxccvbnm");
    bencher.bench(|| code_point_sum(black_box(&string), &STRINGAT_INDICES));
}

#[divan::bench]
fn v8_string_char_code_at_non_constant_inbounds(bencher: Bencher) {
    let string = s("qweruiplkjhgfdsazxccvbnm");
    bencher.bench(|| code_point_sum(black_box(&string), &STRINGAT_INDICES_INBOUNDS));
}

const UNICODE_STRING: &str = "qweräϠ\u{FFFD}𝌆krefdäϠ\u{FFFD}𝌆ccäϠ\u{FFFD}𝌆";

#[divan::bench]
fn v8_string_code_point_at_non_constant(bencher: Bencher) {
    let string = s(UNICODE_STRING);
    bencher.bench(|| code_point_sum(black_box(&string), &STRINGAT_INDICES));
}

#[divan::bench]
fn v8_string_code_point_at_non_constant_inbounds(bencher: Bencher) {
    let string = s(UNICODE_STRING);
    bencher.bench(|| code_point_sum(black_box(&string), &STRINGAT_INDICES_INBOUNDS));
}

const STRINGAT_COMP_INPUT: &str = "äϠ\u{FFFD}𝌆 Lorem ipsum test test";

fn stringat_comp(bencher: Bencher, f: impl Fn(&BexStr, i64) -> bool + Sync) {
    let input = s(STRINGAT_COMP_INPUT);
    bencher.bench(|| {
        let mut sum = 0;
        for i in 0..baml::length(&input) {
            sum += i64::from(f(black_box(&input), i));
        }
        sum
    });
}

#[divan::bench]
fn v8_char_code_at_const(bencher: Bencher) {
    stringat_comp(bencher, |s, i| baml::code_point_at(s, i) == Some(116));
}

#[divan::bench]
fn v8_char_code_at_both(bencher: Bencher) {
    stringat_comp(bencher, |s, i| {
        baml::code_point_at(s, i) == baml::code_point_at(s, i)
    });
}

#[divan::bench]
fn v8_char_at_const(bencher: Bencher) {
    let t = s("t");
    stringat_comp(bencher, move |s, i| baml::at(s, i).as_ref() == Some(&t));
}

#[divan::bench]
fn v8_char_at_never(bencher: Bencher) {
    let never = s("𝌆");
    stringat_comp(bencher, move |s, i| baml::at(s, i).as_ref() == Some(&never));
}

#[divan::bench]
fn v8_char_at_both(bencher: Bencher) {
    stringat_comp(bencher, |s, i| baml::at(s, i) == baml::at(s, i));
}

#[divan::bench]
fn v8_string_index_const(bencher: Bencher) {
    let t = s("t");
    stringat_comp(bencher, move |s, i| baml::at(s, i).as_ref() == Some(&t));
}

const SUBSTRING_SUBJECTS: [&str; 6] = [
    "abcde",
    "123456",
    "aqwsde",
    "nbvveqxu",
    "f03ks-120-3;jfkm;ajp3f",
    "sd-93u498thikefnow8y3-0rh1nalksfnwo8y3t19-3r8hoiefnw",
];

fn substring_bench(bencher: Bencher, f: fn(&BexStr) -> BexStr) {
    let subjects: Vec<BexStr> = SUBSTRING_SUBJECTS.iter().map(|x| s(x)).collect();
    bencher.bench(|| {
        let mut sum = BexStr::empty();
        for subject in black_box(&subjects) {
            sum = baml::add(&sum, &f(subject));
        }
        sum
    });
}

#[divan::bench]
fn v8_string_drop_first_slice(bencher: Bencher) {
    substring_bench(bencher, |x| baml::slice(x, 1, i64::MAX));
}

#[divan::bench]
fn v8_string_take_first_slice(bencher: Bencher) {
    substring_bench(bencher, |x| baml::slice(x, 0, 1));
}

#[divan::bench]
fn v8_string_drop_last_slice(bencher: Bencher) {
    substring_bench(bencher, |x| baml::slice(x, 0, -1));
}

#[divan::bench]
fn v8_string_take_last_slice(bencher: Bencher) {
    substring_bench(bencher, |x| baml::slice(x, -1, i64::MAX));
}

#[divan::bench]
fn v8_string_drop_first_and_last_slice(bencher: Bencher) {
    substring_bench(bencher, |x| baml::slice(x, 1, -1));
}

#[divan::bench]
fn v8_string_index_of(bencher: Bencher) {
    let subject = s("aaaaaaaaaaaaaaaab");
    let searches = [s("a"), s("b"), s("c")];
    bencher.bench(|| {
        let mut sum = 0;
        for search in &searches {
            sum += baml::index_of(black_box(&subject), search).unwrap_or(-1);
        }
        sum
    });
}

fn split_bench(bencher: Bencher, subject: BexStr, sep: &str) {
    let sep = s(sep);
    bencher.bench(|| baml::split(black_box(&subject), &sep));
}

fn long_string() -> BexStr {
    s(&"abcde".repeat(0x500))
}

fn long_two_bytes_string() -> BexStr {
    s(&"\u{0427}\u{0428}\u{0429}\u{0430}".repeat(0x500))
}

const SHORT_STRING: &str = "ababaabcdeaaaaaab";
const SHORT_TWO_BYTES_STRING: &str =
    "\u{0429}\u{0428}\u{0428}\u{0429}\u{0429}\u{0429}\u{0428}\u{0429}\u{0429}";

#[divan::bench]
fn v8_short_subject_empty_separator(bencher: Bencher) {
    split_bench(bencher, s(SHORT_STRING), "");
}

#[divan::bench]
fn v8_long_subject_empty_separator(bencher: Bencher) {
    split_bench(bencher, long_string(), "");
}

#[divan::bench]
fn v8_short_two_bytes_subject_empty_separator(bencher: Bencher) {
    split_bench(bencher, s(SHORT_TWO_BYTES_STRING), "");
}

#[divan::bench]
fn v8_long_two_bytes_subject_empty_separator(bencher: Bencher) {
    split_bench(bencher, long_two_bytes_string(), "");
}

#[divan::bench]
fn v8_short_subject(bencher: Bencher) {
    split_bench(bencher, s(SHORT_STRING), "a");
}

#[divan::bench]
fn v8_long_subject(bencher: Bencher) {
    split_bench(bencher, long_string(), "a");
}

#[divan::bench]
fn v8_short_two_bytes_subject(bencher: Bencher) {
    split_bench(bencher, s(SHORT_TWO_BYTES_STRING), "\u{0428}");
}

#[divan::bench]
fn v8_long_two_bytes_subject(bencher: Bencher) {
    split_bench(bencher, long_two_bytes_string(), "\u{0428}");
}

const STARTSWITH_INPUTS: [&str; 6] = [
    "Lorem ipsum dolor sit amet, consectetur adipiscing elit.",
    "Integer eu augue suscipit, accumsan ipsum nec, sagittis sem.",
    "In vitae pellentesque dolor. Curabitur leo nunc, luctus vitae",
    "risus eget, fermentum hendrerit justo.",
    "h",
    "",
];
const STARTSWITH_FIRSTS: [&str; 5] = ["I", "Integer", "Lorem", "risus", "hello"];

fn startswith_inputs() -> Vec<BexStr> {
    let mut v: Vec<BexStr> = STARTSWITH_INPUTS.iter().map(|x| s(x)).collect();
    v.insert(4, s(&"hello".repeat(1024)));
    v
}

#[divan::bench]
fn v8_direct_strings_direct_search(bencher: Bencher) {
    let inputs = startswith_inputs();
    let firsts: Vec<BexStr> = STARTSWITH_FIRSTS.iter().map(|x| s(x)).collect();
    bencher.bench(|| {
        let mut sum = 0;
        for input in black_box(&inputs) {
            for first in &firsts {
                sum += i64::from(baml::starts_with(input, first));
            }
        }
        sum
    });
}

#[divan::bench]
fn v8_cons_strings_direct_search(bencher: Bencher) {
    let inputs = startswith_inputs();
    let firsts: Vec<BexStr> = STARTSWITH_FIRSTS.iter().map(|x| s(x)).collect();
    bencher.bench(|| {
        let mut sum = 0;
        for one in black_box(&inputs) {
            for two in &inputs {
                for first in &firsts {
                    if baml::length(one) + baml::length(two) < 13 {
                        break;
                    }
                    sum += i64::from(baml::starts_with(&baml::add(one, two), first));
                }
            }
        }
        sum
    });
}

#[divan::bench]
fn v8_direct_strings_cons_search(bencher: Bencher) {
    let inputs = startswith_inputs();
    let firsts: Vec<BexStr> = STARTSWITH_FIRSTS.iter().map(|x| s(x)).collect();
    bencher.bench(|| {
        let mut sum = 0;
        for input in black_box(&inputs) {
            for one in &firsts {
                for two in &firsts {
                    if baml::length(one) + baml::length(two) < 13 {
                        break;
                    }
                    sum += i64::from(baml::starts_with(input, &baml::add(one, two)));
                }
            }
        }
        sum
    });
}

const ENDSWITH_INPUTS: [&str; 5] = [
    "I\u{F1}t\u{EB}rn\u{E2}ti\u{F4}n\u{E0}liz\u{E6}ti\u{F8}n\u{2603}\u{1F4A9}\u{FFFD}",
    "Lorem ipsum dolor sit amet, consectetur adipiscing elit.",
    "Integer eu augue suscipit, accumsan ipsum nec, sagittis sem.",
    "In vitae pellentesque dolor. Curabitur leo nunc, luctus vitae",
    "risus eget, fermentum hendrerit justo.",
];

fn startsends_bench(bencher: Bencher, f: fn(&BexStr, &BexStr) -> bool) {
    let inputs: Vec<BexStr> = ENDSWITH_INPUTS.iter().map(|x| s(x)).collect();
    let first = s("I");
    bencher.bench(|| {
        let mut sum = 0;
        for input in black_box(&inputs) {
            sum += i64::from(f(input, &first));
        }
        sum
    });
}

#[divan::bench]
fn v8_starts_with(bencher: Bencher) {
    startsends_bench(bencher, baml::starts_with);
}

#[divan::bench]
fn v8_starts_index(bencher: Bencher) {
    startsends_bench(bencher, |x, first| baml::at(x, 0).as_ref() == Some(first));
}

#[divan::bench]
fn v8_ends_with(bencher: Bencher) {
    startsends_bench(bencher, baml::ends_with);
}

#[divan::bench]
fn v8_ends_index(bencher: Bencher) {
    startsends_bench(bencher, |x, first| {
        baml::at(x, baml::length(x) - 1).as_ref() == Some(first)
    });
}

#[divan::bench]
fn v8_string_repeat(bencher: Bencher) {
    let source = s("abc");
    bencher.bench(|| baml::repeat(black_box(&source), 500));
}

#[divan::bench]
fn v8_string_starts_with(bencher: Bencher) {
    let (str, substr) = (s(&"abc".repeat(500)), s(&"abc".repeat(200)));
    bencher.bench(|| baml::starts_with(black_box(&str), &substr));
}

#[divan::bench]
fn v8_string_ends_with(bencher: Bencher) {
    let (str, substr) = (s(&"abc".repeat(500)), s(&"abc".repeat(200)));
    bencher.bench(|| baml::ends_with(black_box(&str), &substr));
}

#[divan::bench]
fn v8_string_includes(bencher: Bencher) {
    let str = s(&format!(
        "{}{}{}",
        "def".repeat(100),
        "abc".repeat(100),
        "qqq".repeat(100)
    ));
    let substr = s(&"abc".repeat(100));
    bencher.bench(|| baml::includes(black_box(&str), &substr));
}

const MAX_CODE_POINT: i64 = 0xFFFFF;
const K: i64 = 1024;

#[divan::bench]
fn v8_string_from_code_point() -> Vec<Option<BexStr>> {
    (0..=MAX_CODE_POINT)
        .step_by(K as usize)
        .map(|i| baml::from_code_point(black_box(i)))
        .collect()
}

#[divan::bench]
fn v8_string_code_point_at(bencher: Bencher) {
    let all_code_points = baml::from_code_point(0xFFC00).unwrap();
    bencher.bench(|| {
        let mut result = 0;
        for i in (0..=MAX_CODE_POINT).step_by(K as usize) {
            result += baml::code_point_at(black_box(&all_code_points), i).unwrap_or(0);
        }
        result
    });
}

#[divan::bench(args = [8, 10, 12], sample_count = 3, sample_size = 1)]
fn v8_string_code_point_at_sum(bencher: Bencher, doublings: u32) {
    let mut payload = s("abcdefghijklmnopqrstuvwxyz");
    for _ in 0..doublings {
        payload = baml::add(&payload, &payload);
    }
    bencher.bench(|| {
        let mut c = 0;
        let mut j = baml::length(&payload) - 1;
        while j >= 0 {
            c += baml::code_point_at(black_box(&payload), j).unwrap_or(0);
            j -= 1;
        }
        c
    });
}

const LOCALE_CASE_STRING: &str =
    "Îñţérñåţîöñåļîžåţîöñ Ļöçåļîžåţîöñ החןןם שםוןמ Γρεεκ ισ φθν 一二三";

#[divan::bench]
fn v8_string_to_locale_upper_case(bencher: Bencher) {
    let short_string = s(LOCALE_CASE_STRING);
    bencher.bench(|| baml::to_upper_case(black_box(&short_string)));
}

#[divan::bench]
fn v8_string_to_locale_lower_case(bencher: Bencher) {
    let short_string = s(LOCALE_CASE_STRING);
    bencher.bench(|| baml::to_lower_case(black_box(&short_string)));
}

const ITER_ONE_BYTE: &str = "Alphabet-Soup";
const ITER_TWO_BYTE: &str = "\u{5FCD}\u{8005}\u{306E}\u{653B}\u{6483}";
const ITER_SURROGATES: &str = "\u{1F31F}\u{5FCD}\u{8005}\u{306E}\u{653B}\u{6483}\u{1F31F}";

fn spread_bench(bencher: Bencher, string: BexStr) {
    bencher.bench(|| baml::chars(black_box(&string)));
}

fn for_of_bench(bencher: Bencher, string: BexStr) {
    bencher.bench(|| {
        let mut result = BexStr::empty();
        for c in baml::chars(black_box(&string)) {
            result = baml::add(&result, &c);
        }
        result
    });
}

#[divan::bench]
fn v8_spread_one_byte_short(bencher: Bencher) {
    spread_bench(bencher, s(ITER_ONE_BYTE));
}

#[divan::bench]
fn v8_spread_two_byte_short(bencher: Bencher) {
    spread_bench(bencher, s(ITER_TWO_BYTE));
}

#[divan::bench]
fn v8_spread_with_surrogate_pairs_short(bencher: Bencher) {
    spread_bench(bencher, s(ITER_SURROGATES));
}

#[divan::bench]
fn v8_for_of_one_byte_short(bencher: Bencher) {
    for_of_bench(bencher, s(ITER_ONE_BYTE));
}

#[divan::bench]
fn v8_for_of_two_byte_short(bencher: Bencher) {
    for_of_bench(bencher, s(ITER_TWO_BYTE));
}

#[divan::bench]
fn v8_for_of_with_surrogate_pairs_short(bencher: Bencher) {
    for_of_bench(bencher, s(ITER_SURROGATES));
}

#[divan::bench]
fn v8_for_of_one_byte_long(bencher: Bencher) {
    for_of_bench(bencher, s(&"Alphabet-Soup|".repeat(128)));
}

#[divan::bench]
fn v8_for_of_two_byte_long(bencher: Bencher) {
    for_of_bench(bencher, s(&ITER_TWO_BYTE.repeat(128)));
}

#[divan::bench]
fn v8_for_of_with_surrogate_pairs_long(bencher: Bencher) {
    for_of_bench(bencher, s(&format!("{ITER_SURROGATES}|").repeat(128)));
}
