include!("../prelude.rs");
// doc: faabc405 function replace<T>(mut place: T, own new: T) -> T {
fn replace<T>(place: &mut T, new: T) -> T {
    let old = *place; //~ ERR E0507 ELSE let old = std::mem::replace(place, new); return old;
    *place = new;
    old
}
