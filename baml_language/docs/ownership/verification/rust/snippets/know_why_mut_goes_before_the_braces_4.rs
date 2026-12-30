include!("../prelude.rs");
// doc: 3fae8f59 function open_writer(mut prices: int[]) -> Writer lends mut { prices } {
// Rust has no clause to get wrong: `&'a mut` in the parameter always means `loans { mut prices }`.
// So the body passes, and a caller who trusts "only a look" is the one rejected: see adversarial/b04.
fn open_writer<'a>(prices: &'a mut Vec<i32>) -> CursorV<'a> {
    let writer = CursorV { items: prices, at: 0 };
    writer //~ ERR accepted:no-clause ELSE panic!()
}
