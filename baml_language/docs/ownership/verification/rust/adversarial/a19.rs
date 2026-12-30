include!("../prelude.rs");
// what: views of views: borrow z = Zip{first: xs,..}; borrow w = Zip{first: z.first,..}; drop z; change xs; use w
// doc: reject
// rust: E0502
// kind: agree
fn f(mut xs: Vec<i32>) { let z = zip(&xs, &xs); let w = zip(z.first, z.second); end(z); xs.push(1); print(w.first); }
