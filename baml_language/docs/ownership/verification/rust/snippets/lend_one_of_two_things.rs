include!("../prelude.rs");
// doc: aedd0055 function lighter<T>(a: T[], b: T[]) -> T[] lends { a, b } {
fn smallest2<'a, T>(a: &'a Vec<T>, b: &'a Vec<T>) -> &'a Vec<T> { if a.len() < b.len() { a } else { b } }
fn f(xs: Vec<i32>, mut ys: Vec<i32>) {
    let x = smallest2(&xs, &ys);
    ys.push(1); //~ ERR E0502
    print(x);
}
