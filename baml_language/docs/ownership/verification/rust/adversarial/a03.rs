include!("../prelude.rs");
// what: LAUNDER: borrow p = Pair{l: xs, r: xs}; loan p from f(mut xs) -> Pair loans { mut xs }; change p.l and p.r from two tasks
// doc: reject
// rust: E0308
// kind: agree (was HOLE 1, fixed)
struct PairL<'a> { l: &'a Vec<i32>, r: &'a Vec<i32> } // plain `borrow`: both fields are looks
struct PairM<'a> { l: &'a mut Vec<i32>, r: &'a mut Vec<i32> } // "every place is mut, so the result is changeable"
fn both<'a>(xs: &'a mut Vec<i32>) -> PairM<'a> { let p = PairL { l: xs, r: xs }; PairM { l: p.l, r: p.r } }
fn f(mut xs: Vec<i32>) { let p = both(&mut xs); std::thread::scope(|s| { s.spawn(|| p.l.push(1)); s.spawn(|| p.r.push(2)); }); }
