include!("../prelude.rs");
// what: VIEW SWAP: two whole views with different sources swapped through a mut parameter, then one source changed
// doc: reject
// rust: E0505
// kind: agree (was GAP, fixed)
fn swap<T>(a: &mut T, b: &mut T) { std::mem::swap(a, b) }
fn f(xs: Vec<i32>) { let t = vec![1]; let mut z1 = zip(&xs, &xs); let mut z2 = zip(&t, &t); swap(&mut z1, &mut z2); end(z2); archive(t); print(z1.first); }
