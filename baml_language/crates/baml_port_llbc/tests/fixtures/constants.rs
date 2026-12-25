//! What a constant or a static holds stays the same when a copy changes.


use std::cell::Cell;
use std::sync::LazyLock;

#[derive(Clone, Debug, PartialEq)]
struct Limits {
    max: usize,
    names: [u8; 3],
}

const DEFAULTS: Limits = Limits { max: 3, names: [1, 2, 3] };
static SHARED: Limits = Limits { max: 5, names: [4, 5, 6] };
static LAZY: LazyLock<Vec<String>> = LazyLock::new(|| {
    let mut v = vec![];
    for i in 0..3 {
        v.push(format!("n{i}"));
    }
    v
});
const SLOT: Cell<i32> = Cell::new(1);

fn built() -> Limits {
    let mut v = DEFAULTS;
    v.max += 1;
    v.names[0] = 9;
    v
}

fn cloned() -> Limits {
    let mut v = SHARED.clone();
    v.max += 1;
    v.names[1] = 0;
    v
}

#[test]
fn constants_stay() {
    assert_eq!(built().max, 4);
    assert_eq!(built().max, 4);
    assert_eq!(built().names, [9, 2, 3]);
    assert_eq!(DEFAULTS.names, [1, 2, 3]);
}

#[test]
fn statics_stay() {
    assert_eq!(cloned().max, 6);
    assert_eq!(cloned().names, [4, 0, 6]);
    assert_eq!(SHARED.max, 5);
    assert_eq!(SHARED.names, [4, 5, 6]);
}

#[test]
fn lazy_stays() {
    let mut v = LAZY.clone();
    v.push("x".to_string());
    assert_eq!(v.len(), 4);
    assert_eq!(LAZY.len(), 3);
    let first = &LAZY[0];
    assert_eq!(first, "n0");
}

fn doc() -> &'static str {
    static DOC: LazyLock<String> = LazyLock::new(|| {
        let mut doc = String::new();
        doc.push_str("long ");
        doc.push_str("help");
        doc
    });
    &DOC
}

#[test]
fn a_static_in_a_function() {
    assert_eq!(doc(), "long help");
    assert_eq!(doc().len(), 9);
}

#[test]
fn a_const_cell_is_new_each_time() {
    SLOT.set(5);
    assert_eq!(SLOT.get(), 1);
    let s = SLOT;
    s.set(7);
    assert_eq!(s.get(), 7);
}
