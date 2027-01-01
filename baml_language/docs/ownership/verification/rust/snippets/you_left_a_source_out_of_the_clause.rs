include!("../prelude.rs");
// doc: 348df78d function pick(a: int[], b: int[]) -> int[] lends { a } {
fn pick<'a, 'b>(a: &'a Vec<i32>, b: &'b Vec<i32>) -> &'a Vec<i32> {
    if a.len() < b.len() {
        a
    } else {
        b //~ ERR lifetime ELSE a
    }
}
