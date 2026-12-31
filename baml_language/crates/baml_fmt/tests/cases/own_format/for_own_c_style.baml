function f() -> int {
    own sum = 0;
    for (own i = 0; i < 3; i += 1) {
        sum += i;
    }
    sum
}
