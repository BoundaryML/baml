include!("../prelude.rs");
// doc: 46586498 function make() -> int[] loans { } {
fn make<'a>() -> &'a Vec<i32> {
    let out = vec![1, 2];
    &out //~ ERR E0515 ELSE panic!()
}
