include!("../prelude.rs");
// doc: d8c59555 class Halves {
// A literal needs both fields, so the passing version fills `right` from another list.
struct Halves<'a> { left: &'a mut Vec<i32>, right: &'a mut Vec<i32> }
fn f(mut prices: Vec<i32>, mut sale: Vec<i32>) {
    let t = Halves {
        left: &mut prices,
        right: &mut prices, //~ ERR E0499 ELSE right: &mut sale,
    };
    end(t);
}
