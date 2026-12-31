include!("../prelude.rs");
// doc: 09ebc7ee global table = [[1]];
static TABLE: [[i32; 1]; 1] = [[1]];
fn f() {
    let t = &mut TABLE; //~ ERR E0596
}
