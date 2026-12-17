use std::fmt;

struct Point {
    x: i64,
    y: i64,
}

impl fmt::Display for Point {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "({}, {})", self.x, self.y)
    }
}

enum Shape {
    Dot(Point),
    Line(Point, Point),
    Named(String),
}

impl fmt::Display for Shape {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Shape::Dot(ref p) => write!(f, "dot {}", p),
            Shape::Line(ref a, ref b) => {
                f.write_str("line ")?;
                a.fmt(f)?;
                f.write_str(" -> ")?;
                fmt::Display::fmt(b, f)
            }
            Shape::Named(ref name) => name.fmt(f),
        }
    }
}

pub fn render(n: i64) -> String {
    let shapes = vec![
        Shape::Dot(Point { x: n, y: 2 }),
        Shape::Line(Point { x: 0, y: 0 }, Point { x: n, y: n }),
        Shape::Named("tri".to_string()),
    ];
    let mut out = String::new();
    for shape in &shapes {
        out.push_str(&shape.to_string());
        out.push(';');
    }
    format!("{}|{}", out, Point { x: -1, y: n })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders() {
        assert_eq!(render(3), "dot (3, 2);line (0, 0) -> (3, 3);tri;|(-1, 3)");
    }
}
