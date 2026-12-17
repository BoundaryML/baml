pub struct Point {
    pub x: i64,
    pub y: i64,
}

pub enum Shape {
    Circle(i64),
    Rect { w: i64, h: i64 },
    Empty,
}

pub fn area(s: &Shape) -> i64 {
    match s {
        Shape::Circle(r) => 3 * r * r,
        Shape::Rect { w, h } => w * h,
        Shape::Empty => 0,
    }
}

pub fn sum_to(n: i64) -> i64 {
    let mut i = 0;
    let mut total = 0;
    while i < n {
        if i % 2 == 0 {
            total += i;
        } else {
            total -= 1;
        }
        i += 1;
    }
    total
}

pub fn manhattan(p: &Point) -> i64 {
    let dx = if p.x < 0 { -p.x } else { p.x };
    let dy = if p.y < 0 { -p.y } else { p.y };
    dx + dy
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_tiny() {
        assert_eq!(sum_to(5), 6 - 2);
        assert_eq!(area(&Shape::Rect { w: 2, h: 3 }), 6);
        assert_eq!(area(&Shape::Circle(2)), 12);
        assert_eq!(area(&Shape::Empty), 0);
        assert_eq!(manhattan(&Point { x: -3, y: 4 }), 7);
    }
}
