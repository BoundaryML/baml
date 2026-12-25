//! A trait object that is formatted by an `impl Display for dyn Trait`.
use std::fmt;

trait Shape {
    fn name(&self) -> String;
    fn sides(&self) -> u32;
}
impl fmt::Display for dyn Shape + '_ {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        if f.alternate() {
            return write!(f, "{} with {} sides", self.name(), self.sides());
        }
        f.write_str(&self.name())
    }
}

struct Square;
impl Shape for Square {
    fn name(&self) -> String {
        "square".to_string()
    }
    fn sides(&self) -> u32 {
        4
    }
}
struct Polygon {
    sides: u32,
}
impl Shape for Polygon {
    fn name(&self) -> String {
        format!("{}-gon", self.sides)
    }
    fn sides(&self) -> u32 {
        self.sides
    }
}

fn plain(shape: &dyn Shape) -> String {
    format!("a {shape}")
}
fn full(shape: &dyn Shape) -> String {
    format!("a {shape:#}")
}
fn boxed(shape: Box<dyn Shape>) -> String {
    shape.to_string()
}

#[test]
fn objects_format_themselves() {
    assert_eq!(plain(&Square), "a square");
    assert_eq!(plain(&Polygon { sides: 7 }), "a 7-gon");
    assert_eq!(full(&Square), "a square with 4 sides");
    assert_eq!(full(&Polygon { sides: 7 }), "a 7-gon with 7 sides");
    assert_eq!(boxed(Box::new(Polygon { sides: 5 })), "5-gon");
}

fn main() {}
