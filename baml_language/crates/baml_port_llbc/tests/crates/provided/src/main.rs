//! Methods a trait of a crate kept in Rust gives its types: each use is
//! called on the trait, for the type it is of.

use shapes::{Polygon, Shape, Square};

fn fence(shape: &Square, side: u32) -> u32 {
    shape.perimeter(side) * 2
}

fn report(sides: u32) -> String {
    let shape = Polygon::new(sides);
    format!("{}: {}", shape.describe(), shape.perimeter(3))
}

fn names() -> String {
    format!("{} and {}", Square::plural(), <Polygon as Shape>::plural())
}

fn main() {
    let square = Square::default();
    println!("{}", square.describe());
    println!("{}", fence(&square, 5));
    println!("{}", report(5));
    println!("{}", names());
}
