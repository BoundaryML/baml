include!("../prelude.rs");
// doc: 63a2c2c4 function refuel(mut fuel: int[]) -> void {
fn reset(xs: &mut Vec<i32>) { xs.push(0); }
fn f(mut xs: Vec<i32>) { reset(&mut xs); print(&xs); }
