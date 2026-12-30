include!("../prelude.rs");
// doc: d8d133b2 class Boosters {
// "The result can change" = both fields are `&mut` in the result type.
struct Two<'a> { left: &'a mut Vec<i32>, right: &'a mut Vec<i32> }
struct TwoLooks<'a> { left: &'a Vec<i32>, right: &'a Vec<i32> }
fn both<'a>(xs: &'a mut Vec<i32>) -> Two<'a> {
    let t = TwoLooks { left: xs, right: xs };
    t //~ ERR E0308 ELSE panic!()
}
