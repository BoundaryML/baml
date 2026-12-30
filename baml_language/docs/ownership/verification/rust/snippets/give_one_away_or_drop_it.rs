include!("../prelude.rs");
// doc: 630c2263 global table = [1, 2];
static TABLE: Vec<i32> = Vec::new();
fn f() {
    let mine = TABLE; //~ ERR E0507
    let copy = TABLE.clone();
}
