include!("../prelude.rs");
// doc: d5ebe8aa function use(own f: AnyFunction) -> void {
enum AnyFunction { Look(Box<dyn Fn()>), Mut(Box<dyn FnMut()>), Once(Box<dyn FnOnce()>) }
fn use_(f: AnyFunction) {
    match f {
        AnyFunction::Look(g) => { g(); g(); }
        AnyFunction::Mut(mut g) => { g(); g(); }
        AnyFunction::Once(g) => g(),
    }
}
fn hurry(f: &AnyFunction) {
    f(); //~ ERR E0618
}
