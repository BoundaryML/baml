include!("../prelude.rs");
// doc: 55e9985a const MAX_ITEMS = 7;
static MAX_ITEMS: i32 = 7;
static CURRENCIES: [&str; 2] = ["USD", "EUR"];
fn f() { std::thread::spawn(|| { print(&MAX_ITEMS); print(&CURRENCIES); }); }
