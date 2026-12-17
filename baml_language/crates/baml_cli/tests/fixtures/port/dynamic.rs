use std::sync::Arc;

trait Shape {
    fn area(&self) -> usize;
    fn grow(&self, by: usize) -> usize;
}

struct Square {
    side: usize,
}

struct Rect {
    w: usize,
    h: usize,
}

struct Scaled<T> {
    inner: T,
    factor: usize,
}

impl Shape for Square {
    fn area(&self) -> usize {
        self.side * self.side
    }
    fn grow(&self, by: usize) -> usize {
        (self.side + by) * (self.side + by)
    }
}

impl Shape for Rect {
    fn area(&self) -> usize {
        self.w * self.h
    }
    fn grow(&self, by: usize) -> usize {
        (self.w + by) * (self.h + by)
    }
}

impl<T: Shape> Shape for Scaled<T> {
    fn area(&self) -> usize {
        self.inner.area() * self.factor
    }
    fn grow(&self, by: usize) -> usize {
        self.inner.grow(by) * self.factor
    }
}

fn largest(shapes: &[Box<dyn Shape>]) -> usize {
    let mut best = 0;
    for s in shapes {
        let a = s.area();
        if a > best {
            best = a;
        }
    }
    best
}

fn describe(shape: &dyn Shape, by: usize) -> usize {
    shape.grow(by) - shape.area()
}

fn measure(n: usize) -> usize {
    let shapes: Vec<Box<dyn Shape>> = vec![
        Box::new(Square { side: n }),
        Box::new(Rect { w: n, h: 2 }),
        Box::new(Scaled {
            inner: Square { side: 2 },
            factor: n,
        }),
    ];
    let shared: Arc<dyn Shape> = Arc::new(Rect { w: 3, h: n });
    largest(&shapes) + describe(&Square { side: n }, 1) + shared.area()
}

#[test]
fn dispatches_through_trait_objects() {
    assert_eq!(measure(5), 25 + 11 + 15);
    assert_eq!(measure(1), 4 + 3 + 3);
}
