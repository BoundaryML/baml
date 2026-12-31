function f() -> int {
    own nm = "n";
    own a = spawn nm { 7 };
    own b = spawn nm with baml.spawn.Root.new() { 8 };
    (await a) + (await b)
}
