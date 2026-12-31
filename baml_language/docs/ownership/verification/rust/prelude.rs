// Shared by every case. `string` = &'static str (copies silently, as in the doc).
// BAML uses one type for an owned object and a view of it. Rust needs two: Zip/ZipV, Cursor/CursorV.
use std::sync::Mutex;
type Str = &'static str;
struct Car { name: Str }
struct Foo { items: Vec<Car>, name: Str }
impl Foo {
    fn new(car: Car) -> Foo { Foo { items: vec![car], name: "garage" } }
    fn car_counts(&self) -> usize { self.items.len() }
    fn register(&mut self, index: usize, name: Str) { self.items[index].name = name; }
}
// `loans { mut self.items }`: Rust can't name a field in a signature, so the field is passed itself.
fn get_mut(items: &mut Vec<Car>, index: usize) -> &mut Car { &mut items[index] }
struct Zip<T, U> { first: Vec<T>, second: Vec<U>, curr: i32 }
struct ZipV<'a, T, U> { first: &'a Vec<T>, second: &'a Vec<U>, curr: i32 }
impl<'a, T, U> Iterator for ZipV<'a, T, U> {
    type Item = (&'a T, &'a U);
    fn next(&mut self) -> Option<Self::Item> {
        let i = self.curr as usize; self.curr += 1;
        Some((self.first.get(i)?, self.second.get(i)?))
    }
}
struct Cursor { items: Vec<i32>, at: i32 }
struct CursorV<'a> { items: &'a mut Vec<i32>, at: i32 }
impl<'a> CursorV<'a> { fn step(&mut self) { self.items.push(self.at); self.at += 1; } }
fn zip<'a, T>(a: &'a Vec<T>, b: &'a Vec<T>) -> ZipV<'a, T, T> { ZipV { first: a, second: b, curr: 0 } }
fn smallest<'a, T>(a: &'a Vec<T>, b: &'a Vec<T>) -> &'a Vec<T> { if a.len() < b.len() { a } else { b } }
fn for_each(xs: &Vec<i32>, mut f: impl FnMut(i32)) { for x in xs { f(*x) } }
fn print<T: ?Sized>(_: &T) {}
fn archive<T>(_: T) {}
fn end<T>(_: T) {} // `drop x` of a borrow, or a use that keeps a borrow alive to this point
fn foo_() -> Foo { Foo::new(Car { name: "kai" }) }
