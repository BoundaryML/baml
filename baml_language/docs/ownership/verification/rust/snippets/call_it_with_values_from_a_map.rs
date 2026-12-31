include!("../prelude.rs");
// doc: 5bebdb51 function run_tool(f: SharedFunction, own args: map<string, unknown>) -> void {
use std::{any::Any, collections::HashMap};
type Args = HashMap<Str, Box<dyn Any>>;
fn run_tool(f: &dyn Fn(Args) -> Box<dyn Any>, args: Args) {
    let result = f(args);
    print(&result);
    print(&args); //~ ERR E0382
}
