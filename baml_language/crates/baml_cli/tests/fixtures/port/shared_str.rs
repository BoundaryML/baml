use std::rc::Rc;
use std::sync::Arc;

fn names(n: usize) -> usize {
    let a: Arc<str> = Arc::from("hello");
    let b = a.clone();
    let c: Rc<[u8]> = Rc::from(&b"xyz"[..]);
    let d: Box<str> = "ab".into();
    a.len() + b.len() * n + c.len() * 100 + c[2] as usize * 1000 + d.len() * 1000000
}

#[test]
fn shares_unsized_values() {
    assert_eq!(names(2), 5 + 10 + 300 + 122000 + 2000000);
}
