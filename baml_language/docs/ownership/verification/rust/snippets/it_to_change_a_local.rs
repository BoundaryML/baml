include!("../prelude.rs");
// doc: c6635538 prices.for_each((x) -> |mut total| { total += x; });
fn f(xs: Vec<i32>) { let mut total = 0; for_each(&xs, |x| { total += x; }); print(&total); }
