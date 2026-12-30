include!("../prelude.rs");
// doc: ba6742f9 function countdown(mut step: mut (int) -> void) -> void {
fn countdown(step: &mut dyn FnMut(i32)) { step(2); step(1); }
fn f(mut total: i32) { countdown(&mut |n| { total += n; }); print(&total); }
