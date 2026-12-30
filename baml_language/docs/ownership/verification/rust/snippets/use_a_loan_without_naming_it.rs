include!("../prelude.rs");
// doc: aefd31fe print(make());                    // over when `print` returns
fn make<'a>() -> Loaned<'a> { Loaned(vec![1, 2], std::marker::PhantomData) }
struct Loaned<'a>(Vec<i32>, std::marker::PhantomData<&'a ()>);
fn f() { print(&make().0); }
