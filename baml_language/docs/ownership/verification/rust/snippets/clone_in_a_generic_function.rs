include!("../prelude.rs");
// doc: 4eb4aed6 function twice<T extends Clone>(value: T) -> T[] {
fn twice<T: Clone>(value: &T) -> Vec<T> { vec![value.clone(), value.clone()] }
fn again<T>(value: &T) -> T {
    value.clone() //~ ERR E0308 ELSE todo!()
}
