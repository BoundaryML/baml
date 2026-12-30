include!("../prelude.rs");
// doc: 7f4c5008 const SNACKS = ["hay", "clover"];
static SNACKS: [&str; 2] = ["hay", "clover"];
fn menu() -> &'static [&'static str] { &SNACKS }
