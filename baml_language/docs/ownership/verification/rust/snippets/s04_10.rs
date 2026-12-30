include!("../prelude.rs");
// doc: e8a20579 class Hatch {
// `defer` after a loan is a guard's Drop.
struct Hatch { open: bool, crew: Vec<Car> }
struct Out<'a>(&'a mut Hatch);
impl<'a> std::ops::Deref for Out<'a> { type Target = Vec<Car>; fn deref(&self) -> &Vec<Car> { &self.0.crew } }
impl<'a> std::ops::DerefMut for Out<'a> { fn deref_mut(&mut self) -> &mut Vec<Car> { &mut self.0.crew } }
impl<'a> Drop for Out<'a> { fn drop(&mut self) { self.0.open = false; } }
fn spacewalk(hatch: &mut Hatch) -> Out<'_> { hatch.open = true; Out(hatch) }
fn f(lamb: Car) {
    let mut hatch = Hatch { open: false, crew: vec![lamb] };
    let mut outside = spacewalk(&mut hatch);
    outside[0].name = "Baaz";
    drop(outside);
    print(&hatch.open);
}
