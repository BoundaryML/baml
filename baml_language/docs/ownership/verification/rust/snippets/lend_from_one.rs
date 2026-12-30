include!("../prelude.rs");
// doc: dc893411 global CURRENCIES = ["USD", "EUR"];
static CURRENCIES: [&str; 2] = ["USD", "EUR"];
fn currencies() -> &'static [&'static str] { &CURRENCIES }
