include!("../prelude.rs");
// doc: d2b4fed6 function open_writer(prices: int[]) -> void {
fn cursor(xs: &Vec<i32>) {
    let mut c = CursorV { items: xs, at: 0 }; //~ ERR E0308
}
