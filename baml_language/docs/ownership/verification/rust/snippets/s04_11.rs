include!("../prelude.rs");
// doc: 9ba9e240 class Hatch {
// The clause names only `crew`, so only `crew` is borrowed for 'a.
struct Out<'a> { open: &'a mut bool, crew: &'a mut Vec<Car> }
impl<'a> Drop for Out<'a> { fn drop(&mut self) { *self.open = false; } }
fn spacewalk<'a>(open: &mut bool, crew: &'a mut Vec<Car>) -> Out<'a> {
    *open = true;
    Out { open, crew } //~ ERR E0621 ELSE panic!()
}
