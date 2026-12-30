include!("../prelude.rs");
// doc: b9a6db29 immortal table = [[1]];
static TABLE: [[i32; 1]; 1] = [[1]];
fn f() {
    let t = &mut TABLE; //~ ERR E0596
}
