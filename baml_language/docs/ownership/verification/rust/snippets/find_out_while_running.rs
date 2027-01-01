include!("../prelude.rs");
// doc: 59615f8e function keep_if_possible<T>(value: T) -> bool {
// Rust can't ask this about a bare `T`, so the caller passes the answer along.
fn keep_if_possible<T>(value: &T, clone: Option<fn(&T) -> T>) -> bool {
    match clone { Some(c) => { let kept = c(value); true } None => false }
}
