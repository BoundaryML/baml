include!("../prelude.rs");
// what: peek(a) -> int[] loans { a } { borrow z = Zip{first: a,..}; loan z.first } (local view, outer source)
// doc: accept
// rust: ok
// kind: agree (was unclear, fixed)
fn peek(a: &Vec<i32>) -> &Vec<i32> { let z = zip(a, a); z.first }
