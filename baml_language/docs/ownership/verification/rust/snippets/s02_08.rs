include!("../prelude.rs");
// doc: ed184bb4 function top_up(mut to: int[], from: int[]) -> void {
fn append(to: &mut Vec<i32>, from: &Vec<i32>) { to.push(from.len() as i32); }
fn f(mut xs: Vec<i32>) {
    append(&mut xs, &xs); //~ ERR E0502
}
