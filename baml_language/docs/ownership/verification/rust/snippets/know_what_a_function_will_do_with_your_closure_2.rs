include!("../prelude.rs");
// doc: c42c4ebf function swap_it(mut f: once () -> void, own list: Item[]) -> void {
fn swap_it(f: &mut Box<dyn FnOnce()>, list: Vec<Car>) {
    *f = Box::new(move || archive(list));
}
fn f(new_items: Vec<Car>) {
    let mut hello: Box<dyn Fn()> = Box::new(|| print("hi"));
    swap_it(&mut hello, new_items); //~ ERR E0308
}
