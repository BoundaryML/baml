// `baml.panics.Panic` and any user `//baml:in_class_only` interface can only
// be implemented in a class body: an out-of-body `implement` is E0126 whether
// its subject is a class, a primitive or an enum.

class A { x: int }
implement baml.panics.Panic for A {}

//baml:in_class_only
interface Redacted {}

class Secret { value: string }
implement Redacted for Secret {}

implement baml.panics.Panic for string {}

enum E { A }
implement baml.panics.Panic for E {}
