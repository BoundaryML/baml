include!("../prelude.rs");
// doc: 9ba69d1d class Circle { mut points: int[] }
struct Circle { points: Vec<i32> }
struct Square { sides: Vec<i32> }
enum Shape { C(Circle), S(Square) }
fn f() {
    let mut shape = Shape::C(Circle { points: vec![1] });
    match &mut shape { Shape::C(c) => c.points.push(2), Shape::S(s) => print(&s.sides) }
    print(&shape);
}
