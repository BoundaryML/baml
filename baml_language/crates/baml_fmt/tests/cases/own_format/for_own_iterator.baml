function f(items: int[]) -> int {
    own sum = 0;
    for (own item in items) {
        sum += item;
    }
    sum
}
