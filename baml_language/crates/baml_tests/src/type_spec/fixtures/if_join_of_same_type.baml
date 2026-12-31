function h(c: bool) -> int {
    own v = if c { 1 } else { 2 };
     // ^ int
    v
}
