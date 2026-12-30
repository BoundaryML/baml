include!("../prelude.rs");
// doc: ed95f6f9 borrow x = {
// rustc points at the borrow of `t` and names the end of `t`; the doc marks the line that lets it out.
fn f() {
    let x: &Vec<i32> = {
        let t = vec![1, 2];
        let y = &t;
        y //~ ERR E0597 @earlier ELSE &vec![]
    };
    print(x);
}
