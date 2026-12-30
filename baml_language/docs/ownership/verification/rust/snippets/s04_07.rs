include!("../prelude.rs");
// doc: b5bda125 function pick(a: int[], b: int[]) -> int[] loans { a } {
fn pick<'a, 'b>(a: &'a Vec<i32>, b: &'b Vec<i32>) -> &'a Vec<i32> {
    if a.len() < b.len() {
        a
    } else {
        b //~ ERR lifetime ELSE a
    }
}
