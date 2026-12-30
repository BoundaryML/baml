include!("../prelude.rs");
// doc: ff21ff07 const LAUNCHES = Mutex.new(0);    // error: `LAUNCHES` can change, make it `immortal`
// Rust allows it, and every use silently gets a fresh lock. Here it is an error.
const LAUNCHES: Mutex<i32> = Mutex::new(0); //~ ERR accepted:doc-stricter
