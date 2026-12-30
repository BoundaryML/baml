include!("../prelude.rs");
// doc: 65caa4f9 function add_freebie(mut prices: int[]) -> void {
fn reset(xs: &mut Vec<i32>) { xs.push(0); }
fn f(mut xs: Vec<i32>) { reset(&mut xs); print(&xs); }
