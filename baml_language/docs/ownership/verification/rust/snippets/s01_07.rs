include!("../prelude.rs");
// doc: 02480ae6 if (stage > 3) {
fn f(stage: i32, fuel: Vec<i32>) { if stage > 3 { let spare = &fuel; print(spare); } print(&fuel); }
