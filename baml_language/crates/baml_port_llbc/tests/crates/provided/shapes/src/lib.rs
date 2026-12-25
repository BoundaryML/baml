//! A crate kept in Rust whose trait gives methods to the types that
//! implement it, as `zerocopy::IntoBytes::as_bytes` is given.

pub trait Shape {
    fn sides(&self) -> u32;

    fn name() -> &'static str;

    fn perimeter(&self, side: u32) -> u32 {
        self.sides() * side
    }

    fn describe(&self) -> String {
        format!("{} with {} sides", Self::name(), self.sides())
    }

    fn plural() -> String {
        format!("{}s", Self::name())
    }
}

#[derive(Default)]
pub struct Square;

impl Shape for Square {
    fn sides(&self) -> u32 {
        4
    }

    fn name() -> &'static str {
        "square"
    }
}

pub struct Polygon {
    sides: u32,
}

impl Polygon {
    pub fn new(sides: u32) -> Polygon {
        Polygon { sides }
    }
}

impl Shape for Polygon {
    fn sides(&self) -> u32 {
        self.sides
    }

    fn name() -> &'static str {
        "polygon"
    }

    fn describe(&self) -> String {
        format!("a {}-gon", self.sides)
    }
}
