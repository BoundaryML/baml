include!("../prelude.rs");
// doc: 570eccd7 function hook_up(mut fuel: int[]) -> mut Pump loans { fuel } {
// Rust has no clause to get wrong: `&'a mut` in the parameter always means `loans { mut fuel }`.
// So the body passes, and a caller who trusts "only a look" is the one rejected: see adversarial/b04.
fn hook_up<'a>(fuel: &'a mut Vec<i32>) -> CursorV<'a> {
    let pump = CursorV { items: fuel, at: 0 };
    pump //~ ERR accepted:no-clause ELSE panic!()
}
