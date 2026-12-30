include!("../prelude.rs");
// doc: 0bee74ab borrow mut boost = (x: int) -> |mut thrust| { thrust += x; };
fn f() {
    let mut total = 0;
    let mut add = |x: i32| { total += x; };
    add(1);
    print(&total); //~ ERR E0502
    end(add);
    print(&total);
}
