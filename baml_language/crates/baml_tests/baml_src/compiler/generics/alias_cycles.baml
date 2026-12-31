// An alias that stands for itself through a generic alias has no meaning,
// wherever that alias is declared. One that recurs through a list does.

test "an alias cycle through a generic alias is an error" {
    let lib = "type Id<T> = T\ntype Wrap<T> = T[]";
    let packages = { "app": root.compiler.CompileFixturePackage({ "main.baml": lib }) };
    let message = "recursive type alias cycle: Bad";
    root.compiler.AssertHasMessage({ "main.baml": lib + "\ntype Bad = Id<Bad>" }, message);
    root.compiler.AssertHasMessage({ "main.baml": "type Bad = app.Id<Bad>" }, message, packages = packages);
    root.compiler.AssertCompiles({ "main.baml": "type Good = int | app.Wrap<Good>" }, packages = packages)
}
