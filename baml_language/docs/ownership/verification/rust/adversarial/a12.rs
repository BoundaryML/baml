include!("../prelude.rs");
// what: wipe(mut z: Zip<int,int>) { z = Zip{first: [], second: [], curr: 0} } on a view of xs; xs is untouched
// doc: accept
// rust: ok
// kind: agree (was GAP; the doc now says the view is replaced, not written through)
fn wipe<'a>(z: &mut ZipV<'a, i32, i32>) { let e: &'static Vec<i32> = Box::leak(Box::new(vec![])); *z = zip(e, e); }
fn f(xs: Vec<i32>) { let mut z = zip(&xs, &xs); wipe(&mut z); print(&xs); }
