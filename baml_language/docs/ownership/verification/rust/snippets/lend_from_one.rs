include!("../prelude.rs");
// doc: 3b71be41 const CURRENCIES = ["USD", "EUR"];
static CURRENCIES: [&str; 2] = ["USD", "EUR"];
fn currencies() -> &'static [&'static str] { &CURRENCIES }
