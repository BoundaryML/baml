include!("../prelude.rs");
// doc: ba5dad33 prices.for_each((x) -> { total += x; });  // error: write `|mut total|`
// "Anything not listed is a look": the capture is `&total`.
fn f(xs: Vec<i32>) {
    let mut total = 0;
    let look = &total;
    for_each(&xs, |x: i32| { *look += x; }); //~ ERR E0596
}
