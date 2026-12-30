include!("../prelude.rs");
// doc: 7f97fdd6 print(make());                    // over when `print` returns
struct Loaned(Vec<i32>);
impl std::ops::Deref for Loaned { type Target = Vec<i32>; fn deref(&self) -> &Vec<i32> { &self.0 } }
fn make() -> Loaned { Loaned(vec![1, 2]) }
fn f(spare: Vec<i32>) {
    print(&*make());
    let m = make(); // Rust needs a name here, the temporary would end too early
    let x = smallest(&m, &spare);
    print(x);
}
