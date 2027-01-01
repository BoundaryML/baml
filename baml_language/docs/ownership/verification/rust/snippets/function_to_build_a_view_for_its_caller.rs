include!("../prelude.rs");
// doc: 32dd7e27 function zip<T>(a: T[], b: T[]) -> Zip<T, T> lends mut { a, b } {
fn zip2<'a, T>(a: &'a Vec<T>, b: &'a Vec<T>) -> ZipV<'a, T, T> { let z = ZipV { first: a, second: b, curr: 0 }; z }
fn f(xs: Vec<i32>, ys: Vec<i32>) { let mut z = zip2(&xs, &ys); z.curr += 1; }
