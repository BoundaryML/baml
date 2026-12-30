include!("../prelude.rs");
// doc: 79200306 function headline(mut rocket: Rocket, fuel: int[]) -> int[] loans { fuel } {
// Rust ends `lamb` after its last use. The doc can't tell whether it has cleanup.
fn headline<'a>(foo: &mut Foo, xs: &'a Vec<i32>) -> &'a Vec<i32> {
    let car = get_mut(&mut foo.items, 0);
    print(car);
    xs //~ ERR accepted:doc-stricter ELSE panic!()
}
