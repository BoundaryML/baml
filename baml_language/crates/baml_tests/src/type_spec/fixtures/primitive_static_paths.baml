// A3 (S15 ledger): `float.nan()` / `int.max_value()` - a primitive
// KEYWORD head maps
// through the receiver-class table (`float` -> `baml.Float`) into the
// existing S11 type-qualified static-method path.
function f() -> float throws never {
    own n = float.nan();
     // ^ float
    own m = int.max_value();
     // ^ int
    n
}
