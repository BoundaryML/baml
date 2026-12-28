#[derive(Debug, PartialEq, Clone, Copy)]
struct Id(u32);

#[derive(Debug, PartialEq)]
enum Shape {
    Square(i64),
    Circle(i64),
}

#[test]
fn casts_wrap_and_saturate() {
    let big: u32 = 300;
    assert_eq!(big as u8, 44);
    let neg: i32 = -1;
    assert_eq!(neg as u8, 255);
    assert_eq!(neg as u64, u64::MAX);
    let wide: u64 = u64::MAX;
    assert_eq!(wide as i64, -1);
    assert_eq!(7i64 as f64, 7.0);
    assert_eq!(wide as f64, 18446744073709551615.0);
    assert_eq!(2.9f64 as i32, 2);
    assert_eq!(-2.9f64 as i32, -2);
    assert_eq!(1e20f64 as i32, i32::MAX);
    assert_eq!(f64::NAN as u8, 0);
    assert_eq!(-5.0f64 as u8, 0);
    assert_eq!(65u8 as char, 'A');
}

#[test]
fn iterators_advanced_by_hand() {
    let xs = vec![1, 2, 3];
    let mut it = xs.iter();
    assert_eq!(it.next(), Some(&1));
    assert_eq!(it.next(), Some(&2));
    assert_eq!(xs.len(), 3);
    let mut r = 5..7;
    assert_eq!(r.next(), Some(5));
    assert_eq!(r.next(), Some(6));
    assert_eq!(r.next(), None);
}

#[test]
fn constructors_as_functions() {
    let ids: Vec<Id> = vec![1, 2].into_iter().map(Id).collect();
    assert_eq!(ids, vec![Id(1), Id(2)]);
    let shapes: Vec<Shape> = vec![3].into_iter().map(Shape::Circle).collect();
    assert_eq!(shapes, vec![Shape::Circle(3)]);
    assert_ne!(shapes[0], Shape::Square(3));
}

fn first_or(xs: Option<&[i64]>, fallback: i64) -> i64 {
    match xs {
        None => fallback,
        Some(xs) => {
            let mut total = 0;
            for x in xs {
                total += match xs.first() {
                    None => 0,
                    Some(f) => *x * *f,
                };
            }
            total
        }
    }
}

#[test]
fn decided_matches() {
    assert_eq!(first_or(None, 9), 9);
    assert_eq!(first_or(Some(&[2, 3]), 9), 10);
}
