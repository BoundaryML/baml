pub trait Shape {
    type Unit;
    fn area(&self) -> i64;
    fn unit(&self) -> Self::Unit;
    fn double_area(&self) -> i64 {
        self.area() * 2
    }
}

pub trait Named: Shape {
    fn name(&self) -> String;
    fn label(&self) -> String {
        format!("{}={}", self.name(), self.area())
    }
}

pub trait Zero {
    fn zero() -> Self;
}

pub struct Square {
    pub side: i64,
}

pub struct Rect {
    pub w: i64,
    pub h: i64,
}

impl Shape for Square {
    type Unit = i64;
    fn area(&self) -> i64 {
        self.side * self.side
    }
    fn unit(&self) -> i64 {
        1
    }
}

impl Named for Square {
    fn name(&self) -> String {
        "square".to_string()
    }
}

impl Shape for Rect {
    type Unit = bool;
    fn area(&self) -> i64 {
        self.w * self.h
    }
    fn unit(&self) -> bool {
        true
    }
    fn double_area(&self) -> i64 {
        self.area() + self.area()
    }
}

impl Zero for i64 {
    fn zero() -> i64 {
        0
    }
}

impl Zero for Square {
    fn zero() -> Square {
        Square { side: 0 }
    }
}

pub fn total<S: Shape>(shapes: &[S]) -> i64 {
    let mut t = 0;
    for s in shapes {
        t += s.double_area();
    }
    t
}

pub fn first_unit<S: Shape>(s: &S) -> S::Unit {
    s.unit()
}

pub fn describe<N: Named>(n: &N) -> String {
    n.label()
}

pub fn zero_of<Z: Zero>() -> Z {
    Z::zero()
}

#[test]
fn trait_dispatch() {
    assert_eq!(total(&[Square { side: 2 }, Square { side: 3 }]), 26);
    assert_eq!(total(&[Rect { w: 2, h: 5 }]), 20);
    assert_eq!(first_unit(&Square { side: 1 }), 1);
    assert!(first_unit(&Rect { w: 1, h: 1 }));
    assert_eq!(describe(&Square { side: 3 }), "square=9");
    assert_eq!(zero_of::<i64>(), 0);
    assert_eq!(zero_of::<Square>().side, 0);
}
