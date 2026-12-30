include!("../prelude.rs");
// doc: c8a25590 class Boosters {
// A literal needs both fields, so the passing version fills `right` from another list.
struct Boosters<'a> { left: &'a mut Vec<i32>, right: &'a mut Vec<i32> }
fn f(mut fuel: Vec<i32>, mut spare: Vec<i32>) {
    let t = Boosters {
        left: &mut fuel,
        right: &mut fuel, //~ ERR E0499 ELSE right: &mut spare,
    };
    end(t);
}
