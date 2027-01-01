include!("../prelude.rs");
// doc: 51534588 class Editor {
struct Editor<'a> { items: &'a mut Vec<Car> }
impl<'a> Drop for Editor<'a> { fn drop(&mut self) { print(self.items); } }
fn edit(foo: &mut Foo) -> Editor<'_> { Editor { items: &mut foo.items } }
fn f(mut foo: Foo) {
    let mut editor = edit(&mut foo);
    editor.items[0].name = "lamp";
    drop(editor);
}
