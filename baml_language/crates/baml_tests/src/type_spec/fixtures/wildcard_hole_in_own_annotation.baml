// TYPE_SYSTEM.md (Interfaces section): `_` in a binding annotation is a
// real inference hole filled exactly from the initializer.
function f() -> int {
    own x: _ = 1;
     // ^ int
    x
 // ^ int
}
