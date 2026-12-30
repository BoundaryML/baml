include!("../prelude.rs");
// doc: 0251b4cb borrow mut add = (x: int) -> |mut total| { total += x; };
fn f() {
    let mut total = 0;
    let mut add = |x: i32| { total += x; };
    add(1);
    print(&total); //~ ERR E0502
    end(add);
    print(&total);
}
