include!("../prelude.rs");
// doc: dfbae25b prices.for_each((x) -> |mut prices| { prices.push(x); });  // error: `prices` is lent for change in the same call
fn f(mut xs: Vec<i32>) {
    for_each(&xs, |x| { xs.push(x); }); //~ ERR E0502
}
