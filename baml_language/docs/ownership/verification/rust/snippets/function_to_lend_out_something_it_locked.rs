include!("../prelude.rs");
// doc: 17751706 function board(airlock: Mutex<Rocket>) -> Lamb[] lends mut { airlock } {
struct Crew<'a>(std::sync::MutexGuard<'a, Foo>);
impl<'a> std::ops::Deref for Crew<'a> { type Target = Vec<Car>; fn deref(&self) -> &Vec<Car> { &self.0.items } }
impl<'a> std::ops::DerefMut for Crew<'a> { fn deref_mut(&mut self) -> &mut Vec<Car> { &mut self.0.items } }
fn board(bx: &Mutex<Foo>) -> Crew<'_> { let inside = bx.lock().unwrap(); Crew(inside) }
fn f() {
    let bx = Mutex::new(foo_());
    let mut crew = board(&bx);
    crew[0].name = "Woolly";
    drop(crew);
}
