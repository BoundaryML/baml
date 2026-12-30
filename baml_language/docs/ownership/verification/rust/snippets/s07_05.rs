include!("../prelude.rs");
// doc: 855d4715 function fresh(a: int[], b: int[]) -> mut Zip<int, int> loans { a, b } {
// `mut Zip loans { looks }` = the view by value. `same` would have to turn `&ZipV` into that.
fn fresh<'a>(a: &'a Vec<i32>, b: &'a Vec<i32>) -> ZipV<'a, i32, i32> { let z = ZipV { first: a, second: b, curr: 0 }; z }
fn same<'a>(z: &'a ZipV<'a, i32, i32>) -> ZipV<'a, i32, i32> {
    *z //~ ERR E0507 ELSE panic!()
}
