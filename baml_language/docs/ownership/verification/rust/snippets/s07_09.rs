include!("../prelude.rs");
// doc: 385a9e94 class Pump {
fn f(mut xs: Vec<i32>) { let mut c = CursorV { items: &mut xs, at: 0 }; c.step(); end(c); print(&xs); }
