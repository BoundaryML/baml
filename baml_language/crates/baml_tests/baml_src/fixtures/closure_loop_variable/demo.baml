function sum_array(arr: int[]) -> int {
    own sum = 0;
    own total = [];
    for (own i in arr) {
        total.push(() -> {
        sum += i;
        })
    }
    for (own cb in total) {
        cb();
    }
    sum
}
