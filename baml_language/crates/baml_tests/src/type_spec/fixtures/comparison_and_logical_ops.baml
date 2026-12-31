function cmp(a: int, b: int) -> bool {
    own lt = a < b;
     // ^^ bool
    own eq = a == b;
     // ^^ bool
    own ne = !eq;
     // ^^ bool
    lt && ne
 // ^^^^^^^^ bool
}
