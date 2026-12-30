include!("../prelude.rs");
// doc: e81e74c7 function zip<T>(a: T[], b: T[]) -> Zip<T, T> {
fn zip2<T>(a: &Vec<T>, b: &Vec<T>) -> Zip<T, T> {
    let z = Zip { first: *a, second: *b, curr: 0 }; //~ ERR E0507 ELSE let z = panic!();
    z
}
