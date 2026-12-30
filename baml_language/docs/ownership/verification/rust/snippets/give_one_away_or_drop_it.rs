include!("../prelude.rs");
// doc: aa8c7d4c immortal table = [1, 2];
static TABLE: Vec<i32> = Vec::new();
fn f() {
    let mine = TABLE; //~ ERR E0507
    let copy = TABLE.clone();
}
