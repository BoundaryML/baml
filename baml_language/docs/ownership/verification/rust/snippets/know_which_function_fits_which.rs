include!("../prelude.rs");
// doc: 734419ce function call_two_times(mut step: mut (int) -> void) -> void {
fn call_two_times(step: &mut Box<dyn FnMut(i32)>) { step(2); step(1); }
fn f() {
    let mut show: Box<dyn Fn(i32)> = Box::new(|n| print(&n));
    call_two_times(&mut show); //~ ERR E0308
    call_two_times(&mut (Box::new(move |n| show(n)) as Box<dyn FnMut(i32)>));
}
