// A `@baml.json.Flatten` field whose type is a cyclic alias is an error (it must not
// hang resolving the alias to see whether it is a `map<string, json>`).

// The cycle itself is also reported (E0068 on `A` and `B`), as expected.
type A = B
type B = A
class C { x: A @baml.json.Flatten }
