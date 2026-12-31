include!("../prelude.rs");
// doc: 4dbb2bb1 function run_tool(f: AnyFunctionLook, own args: map<string, unknown>) -> void {
use std::{any::Any, collections::HashMap};
type Args = HashMap<Str, Box<dyn Any>>;
fn run_tool(f: &dyn Fn(Args) -> Box<dyn Any>, args: Args) {
    let result = f(args);
    print(&result);
    print(&args); //~ ERR E0382
}
