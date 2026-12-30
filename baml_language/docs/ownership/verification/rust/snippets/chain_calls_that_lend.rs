include!("../prelude.rs");
// doc: e0b7b749 class Filter {
struct Filter<'a> { list: &'a Vec<i32>, keep: &'a dyn Fn(i32) -> bool }
impl<'a> Filter<'a> { fn all(&self) -> Vec<i32> { self.list.clone() } }
fn filter<'a>(list: &'a Vec<i32>, keep: &'a dyn Fn(i32) -> bool) -> Filter<'a> { Filter { list, keep } }
fn f(xs: Vec<i32>) {
    let big = filter(&xs.clone(), &|x| x > 9).all();
    let f = filter(&xs.clone(), &|x| x > 9); let n = f.all(); //~ ERR E0716
}
