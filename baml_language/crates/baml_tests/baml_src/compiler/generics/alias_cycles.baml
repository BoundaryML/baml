// An alias that stands for itself through a generic alias has no meaning,
// wherever that alias is declared. One that recurs through a list does.

test "an alias cycle through a generic alias is an error" {
    own lib = "type Id<T> = T\ntype Wrap<T> = T[]";
    own packages = { "app": root.compiler.CompileFixturePackage({ "main.baml": lib }) };
    own message = "recursive type alias cycle: Bad";
    root.compiler.AssertHasMessage({ "main.baml": lib + "\ntype Bad = Id<Bad>" }, message);
    root.compiler.AssertHasMessage({ "main.baml": "type Bad = app.Id<Bad>" }, message, packages = packages);
    root.compiler.AssertCompiles({ "main.baml": "type Good = int | app.Wrap<Good>" }, packages = packages)
}

test "an alias that has to be read to find out what it is is an error" {
    own lib = "interface I<T> { type Out }\nclass Y { n: int }\n";
    own alias = "type A = null | (Y as I<A>).Out";
    own message = "recursive type alias cycle: A";
    root.compiler.AssertHasMessage({ "main.baml": lib + "implement I<int> for Y { type Out = string }\n" + alias }, message);
    root.compiler.AssertHasMessage({ "main.baml": lib + "implement<T> I<T> for Y { type Out = T[] }\n" + alias }, message)
}

// No value of either class can be made, which is not an error.
test "classes that require each other are allowed" {
    root.compiler.AssertCompiles({ "main.baml": "class A { b: B }\nclass B { a: A }" })
}

// Each default is known only through another type.
interface Shelf {
    type Row = Self.Item[]
    type Item = int
    type Label = (Tagged as Labelled).Label
    function first(self) -> Self.Item throws never
}
interface Labelled { type Label }
class Tagged { implements Labelled { type Label = string } }
class Books {
    implements Shelf {
        function first(self) -> int throws never { 7 }
    }
}
type ShelfOrInt = Shelf | int
type Shelves = Shelf | Shelves[]

function first_of(value: ShelfOrInt) -> int throws never {
    match (value) {
        borrow n: int => n,
        borrow shelf: Shelf => shelf.first()
    }
}

function count(value: Shelves) -> int throws never {
    match (value) {
        borrow many: Shelves[] => many.length(),
        borrow shelf: Shelf => shelf.first()
    }
}

test "an alias of an interface with defaults can be used at run time" {
    assert.equal(first_of(3), 3);
    assert.equal(first_of(Books {}), 7);
    assert.equal(count([Books {}, []]), 2);
    assert.equal(count(Books {}), 7)
}
