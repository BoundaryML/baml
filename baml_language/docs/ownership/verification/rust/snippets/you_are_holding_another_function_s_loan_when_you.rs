include!("../prelude.rs");
// doc: 14ee9624 function discounts(mut cart: Cart, prices: int[]) -> int[] lends { prices } {
// Rust ends `item` after its last use. The doc can't tell whether it has cleanup.
fn discounts<'a>(foo: &mut Foo, xs: &'a Vec<i32>) -> &'a Vec<i32> {
    let car = get_mut(&mut foo.items, 0);
    print(car);
    xs //~ ERR accepted:doc-stricter ELSE panic!()
}
