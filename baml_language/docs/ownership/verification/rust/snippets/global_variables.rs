include!("../prelude.rs");
// doc: f65e25d5 global MAX_ITEMS = 7;
static MAX_ITEMS: i32 = 7;
static CURRENCIES: [&str; 2] = ["USD", "EUR"];
fn f() { std::thread::spawn(|| { print(&MAX_ITEMS); print(&CURRENCIES); }); }
