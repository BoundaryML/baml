include!("../prelude.rs");
// doc: bdc01acf fuel.push(fuel.length());         // ok
fn f(mut xs: Vec<usize>) { xs.push(xs.len()); }
