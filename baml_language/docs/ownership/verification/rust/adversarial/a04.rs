include!("../prelude.rs");
// what: same laundering, written with two `mut` fields filled directly from one source
// doc: reject
// rust: E0499
// kind: agree
struct PairM<'a> { l: &'a mut Vec<i32>, r: &'a mut Vec<i32> }
fn both<'a>(xs: &'a mut Vec<i32>) -> PairM<'a> { PairM { l: xs, r: xs } }
