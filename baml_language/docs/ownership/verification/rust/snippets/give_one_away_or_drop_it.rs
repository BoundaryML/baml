include!("../prelude.rs");
// doc: 34d32410 global table = [1, 2];
static TABLE: Vec<i32> = Vec::new();
fn f() {
    let mine = TABLE; //~ ERR E0507
    let copy = TABLE.clone();
}
