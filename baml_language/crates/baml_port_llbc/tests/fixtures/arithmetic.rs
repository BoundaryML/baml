//! Arithmetic whose operands are references, and that of `i64`, which BAML's
//! `int` would wrap.

/// Panics only if what makes its argument does.
fn used<T>(_: T) {}

fn digits(xs: &[i32]) -> Vec<i32> {
    xs.iter().map(|x| x % 10).collect()
}

#[test]
fn on_references() {
    assert_eq!(digits(&[12, -13, 40]), vec![2, -3, 0]);
    let (a, b) = (&17i32, &-5i32);
    assert_eq!((a + b, a - b, a * b, a / b, a % b), (12, 22, -85, -3, 2));
    assert_eq!((a + 1, 1 - a, 2 * b, 100 / a, b % 3), (18, -16, -10, 5, -2));
    let (x, y) = (&12u8, &10u8);
    assert_eq!((x & y, x | y, x ^ y), (8, 14, 6));
    let (n, m) = (&7usize, &2usize);
    assert_eq!((n + m, n - m, n * m, n / m, n % m), (9, 5, 14, 3, 1));
    let (f, g) = (&7.5f64, &2.0f64);
    assert_eq!(
        (f + g, f - g, f * g, f / g, f % g),
        (9.5, 5.5, 15.0, 3.75, 1.5)
    );
    assert_eq!(
        (&true & &false, true | &false, &true ^ &true),
        (false, true, false)
    );
    assert_eq!(-a, -17);
    assert_eq!(!x, 243);
    assert_eq!(!&true, false);
}

#[test]
fn assigning() {
    let mut total = 1i32;
    for x in &[5, 6] {
        total += x;
        total *= &2;
        total -= &1;
    }
    assert_eq!(total, 33);
    total /= &4;
    assert_eq!(total, 8);
    total %= &5;
    assert_eq!(total, 3);
    let mut bits = 12u8;
    bits &= &10;
    bits |= &1;
    bits ^= &3;
    assert_eq!(bits, 10);
}

#[test]
#[should_panic]
fn sum_overflows() {
    let (a, b) = (&200u8, &100u8);
    used(a + b);
}

#[test]
#[should_panic]
fn difference_overflows() {
    let (a, b) = (&1usize, &2usize);
    used(a - b);
}

#[test]
#[should_panic]
fn assigned_product_overflows() {
    let mut a = i32::MAX;
    a *= &2;
    used(a);
}

#[test]
#[should_panic]
fn divides_by_zero() {
    let (a, b) = (&1i32, &0i32);
    used(a / b);
}

#[test]
#[should_panic]
fn remainder_by_zero() {
    let (a, b) = (&1usize, &0usize);
    used(a % b);
}

#[test]
#[should_panic]
fn long_sum_overflows() {
    used([i64::MAX, 1].iter().fold(0, |a, b| a + b));
}

#[test]
#[should_panic]
fn long_difference_overflows() {
    let (a, b) = (&i64::MIN, &1i64);
    used(a - b);
}

#[test]
#[should_panic]
fn long_product_overflows() {
    let mut all = 1i64;
    for _ in 0..70 {
        all *= 2;
    }
    used(all);
}

#[test]
#[should_panic]
fn quotient_overflows() {
    let (a, b) = (&i32::MIN, &-1i32);
    used(a / b);
}

#[test]
#[should_panic]
fn remainder_overflows() {
    let (a, b) = (&i64::MIN, &-1i64);
    used(a % b);
}

#[test]
fn long_widths() {
    let (a, b) = (i64::MAX, i64::MIN);
    assert_eq!(
        (a.checked_add(1), b.checked_sub(1), a.checked_mul(2)),
        (None, None, None)
    );
    assert_eq!(
        (a.checked_add(-1), b.checked_add(1)),
        (Some(a - 1), Some(b + 1))
    );
    assert_eq!((a.saturating_add(1), b.saturating_sub(1)), (a, b));
    assert_eq!((b.saturating_mul(2), b.saturating_mul(-2)), (b, a));
    assert_eq!(
        (a.wrapping_add(1), b.wrapping_sub(1), a.wrapping_mul(2)),
        (b, a, -2)
    );
    assert_eq!(a - 1 + 1, a);
    assert_eq!(3i64 * -4, -12);
}

fn negated(n: i32) -> i32 {
    -n
}

fn long_negated(n: i64) -> i64 {
    -n
}

#[test]
fn negations() {
    let (a, b, x) = (i32::MAX, i64::MAX, 2.5f64);
    assert_eq!((-a, -b, -x), (i32::MIN + 1, i64::MIN + 1, -2.5));
}

#[test]
#[should_panic]
fn negation_overflows() {
    used(negated(i32::MIN));
}

#[test]
#[should_panic]
fn long_negation_overflows() {
    used(long_negated(i64::MIN));
}
