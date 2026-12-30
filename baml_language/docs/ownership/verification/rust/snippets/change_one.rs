include!("../prelude.rs");
// doc: ae2df6ab const table = [[1]];
static TABLE: [[i32; 1]; 1] = [[1]];
fn f() {
    let t = &mut TABLE; //~ ERR E0596
}
