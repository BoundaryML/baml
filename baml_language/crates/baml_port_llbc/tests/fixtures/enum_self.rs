//! An enum's impl of a trait whose methods name `Self`: the variant classes
//! implement the interface, and none of them can take or give the enum.

pub trait Make {
    fn make(n: u32) -> Result<Self, String>
    where
        Self: Sized;
    fn twice(n: u32) -> Result<Self, String>
    where
        Self: Sized,
    {
        Self::make(n * 2)
    }
    fn size(&self) -> u32;
    fn larger(&self, other: &Self) -> bool
    where
        Self: Sized,
    {
        self.size() > other.size()
    }
    fn scaled<N: Clone>(&self, by: u32, label: &N) -> Option<(Self, N)>
    where
        Self: Sized;
}

pub enum Shape {
    Dot,
    Line(u32),
    Rect { w: u32, h: u32 },
}

impl Make for Shape {
    fn make(n: u32) -> Result<Self, String> {
        match n {
            0 => Ok(Shape::Dot),
            1..=9 => Ok(Shape::Line(n)),
            10..=99 => Ok(Shape::Rect { w: n, h: n }),
            _ => Err("too big".to_string()),
        }
    }
    fn size(&self) -> u32 {
        match self {
            Shape::Dot => 0,
            Shape::Line(n) => *n,
            Shape::Rect { w, h } => w * h,
        }
    }
    fn larger(&self, other: &Self) -> bool {
        self.size() >= other.size() + 2
    }
    fn scaled<N: Clone>(&self, by: u32, label: &N) -> Option<(Self, N)> {
        match self {
            Shape::Dot => None,
            Shape::Line(n) => Some((Shape::Line(n * by), label.clone())),
            Shape::Rect { w, h } => Some((Shape::Rect { w: w * by, h: *h }, label.clone())),
        }
    }
}

pub struct Unit(u32);

impl Make for Unit {
    fn make(n: u32) -> Result<Self, String> {
        Ok(Unit(n))
    }
    fn size(&self) -> u32 {
        self.0
    }
    fn scaled<N: Clone>(&self, by: u32, label: &N) -> Option<(Self, N)> {
        Some((Unit(self.0 * by), label.clone()))
    }
}

pub fn made<T: Make>(n: u32) -> u32 {
    match T::twice(n) {
        Ok(t) => t.size(),
        Err(_) => 1000,
    }
}

pub fn grown<T: Make>(t: &T) -> u32 {
    match t.scaled(3, &7u32) {
        Some((more, add)) if more.larger(t) => more.size() + add,
        _ => t.size(),
    }
}

/// Used as a trait object too; where its methods name `Self`, they take or
/// give just that.
pub trait Area {
    fn area(&self) -> u32;
    fn fits(&self, inside: &Self) -> bool
    where
        Self: Sized,
    {
        self.area() <= inside.area()
    }
    fn doubled(&self) -> Self
    where
        Self: Sized;
}

impl Area for Shape {
    fn area(&self) -> u32 {
        self.size()
    }
    fn doubled(&self) -> Self {
        match self {
            Shape::Dot => Shape::Line(1),
            Shape::Line(n) => Shape::Rect { w: *n, h: 2 },
            Shape::Rect { w, h } => Shape::Rect { w: w * 2, h: *h },
        }
    }
}

impl Area for Unit {
    fn area(&self) -> u32 {
        self.0
    }
    fn fits(&self, inside: &Self) -> bool {
        self.0 < inside.0
    }
    fn doubled(&self) -> Self {
        Unit(self.0 * 2)
    }
}

pub fn total(all: &[Box<dyn Area>]) -> u32 {
    all.iter().map(|m| m.area()).sum()
}

pub fn fits_double<T: Area>(t: &T) -> bool {
    t.fits(&t.doubled()) && !t.doubled().fits(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_enum() {
        assert_eq!(made::<Shape>(0), 0);
        assert_eq!(made::<Shape>(2), 4);
        assert_eq!(made::<Shape>(5), 100);
        assert_eq!(made::<Shape>(50), 1000);
    }

    #[test]
    fn takes_and_gives_enum() {
        assert_eq!(grown(&Shape::Dot), 0);
        assert_eq!(grown(&Shape::Line(1)), 10);
        assert_eq!(grown(&Shape::Rect { w: 1, h: 1 }), 10);
        assert_eq!(grown(&Unit(2)), 13);
    }

    #[test]
    fn enum_as_object() {
        let all: Vec<Box<dyn Area>> = vec![
            Box::new(Shape::Line(4)),
            Box::new(Unit(5)),
            Box::new(Shape::Rect { w: 2, h: 3 }),
        ];
        assert_eq!(total(&all), 15);
        assert!(fits_double(&Shape::Line(4)));
        assert!(fits_double(&Shape::Dot));
        assert!(fits_double(&Unit(5)));
        assert!(!fits_double(&Unit(0)));
    }

    #[test]
    fn makes_struct() {
        assert_eq!(made::<Unit>(7), 14);
    }
}
