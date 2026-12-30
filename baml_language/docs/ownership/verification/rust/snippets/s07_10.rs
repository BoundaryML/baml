include!("../prelude.rs");
// doc: b1557a91 function hook_up(fuel: int[]) -> void {
fn cursor(xs: &Vec<i32>) {
    let mut c = CursorV { items: xs, at: 0 }; //~ ERR E0308
}
