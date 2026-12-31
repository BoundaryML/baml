include!("../prelude.rs");
// doc: 12f894b1 class Circle { mut points: int[] }
struct Circle { points: Vec<i32> }
struct Square { sides: Vec<i32> }
enum Shape { C(Circle), S(Square) }
fn f() {
    let mut shape = Shape::C(Circle { points: vec![1] });
    match &shape {
        Shape::C(c) => {
            shape = Shape::S(Square { sides: vec![] }); //~ ERR E0506
            print(&c.points);
        }
        _ => {}
    }
}
