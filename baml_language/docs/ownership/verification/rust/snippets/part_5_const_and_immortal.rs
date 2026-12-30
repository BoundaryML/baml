include!("../prelude.rs");
// doc: 108f6d2c const MAX_CREW = 7;
static MAX_CREW: i32 = 7;
static SNACKS: [&str; 2] = ["hay", "clover"];
fn f() { std::thread::spawn(|| { print(&MAX_CREW); print(&SNACKS); }); }
