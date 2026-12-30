include!("../prelude.rs");
// doc: 0826f826 const table = [[1]];
static TABLE: [[i32; 1]; 1] = [[1]];
fn reset() {
    let t = &mut TABLE; //~ ERR E0596
}
fn f() { let row = &TABLE[0]; reset(); print(row); }
