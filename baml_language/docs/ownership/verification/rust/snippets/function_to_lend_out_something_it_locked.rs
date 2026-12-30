include!("../prelude.rs");
// doc: e7be39f3 function open_cart(shared: Mutex<Cart>) -> Item[] lends mut { shared } {
struct Crew<'a>(std::sync::MutexGuard<'a, Foo>);
impl<'a> std::ops::Deref for Crew<'a> { type Target = Vec<Car>; fn deref(&self) -> &Vec<Car> { &self.0.items } }
impl<'a> std::ops::DerefMut for Crew<'a> { fn deref_mut(&mut self) -> &mut Vec<Car> { &mut self.0.items } }
fn open_cart(bx: &Mutex<Foo>) -> Crew<'_> { let inside = bx.lock().unwrap(); Crew(inside) }
fn f() {
    let bx = Mutex::new(foo_());
    let mut items = open_cart(&bx);
    items[0].name = "Poster";
    drop(items);
}
