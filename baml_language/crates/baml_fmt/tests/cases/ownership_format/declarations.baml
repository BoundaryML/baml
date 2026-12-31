class Cart {
    /// What is in it.
    mut   items: Item[],
    @tag
    mut // how much
    total : int,
    function add(  mut self, own item:Item) -> void { }
    function first(mut self)->Item lends   mut{mut self.items}  throws Empty { self.items[0] }
    implements baml.Drop { function drop(last   self) -> void throws never { } }
}
interface Shelf {
    mut size: int
    function top(self) -> Item lends {self , } throws never;
}
type A = (mut item: Item,own Item) -> void
type B = mut (int)->void
type C = (mut ((int) -> void), own (int) -> void) -> once () -> int
type D = (a: Cart) -> Item lends { a.items, mut a } throws E
function none() -> Item lends { } { item }
function long_enough_to_break(first_cart: Cart, second_cart: Cart) -> ItemWithALongName lends { first_cart.items, second_cart.items } throws EmptyCart {
    item
}
