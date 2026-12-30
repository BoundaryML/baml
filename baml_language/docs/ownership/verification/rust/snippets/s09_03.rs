include!("../prelude.rs");
// doc: 23b03674 fuel.for_each((x) -> { thrust += x; });  // error: write `|mut thrust|`
// "Anything not listed is a look": the capture is `&total`.
fn f(xs: Vec<i32>) {
    let mut total = 0;
    let look = &total;
    for_each(&xs, |x: i32| { *look += x; }); //~ ERR E0596
}
