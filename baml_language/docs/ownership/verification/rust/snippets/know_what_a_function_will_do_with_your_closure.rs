include!("../prelude.rs");
// doc: efec83f7 function call_twice(mut step: mut (int) -> void) -> void {
fn call_twice(step: &mut dyn FnMut(i32)) { step(2); step(1); }
fn f(mut total: i32) { call_twice(&mut |n| { total += n; }); print(&total); }
