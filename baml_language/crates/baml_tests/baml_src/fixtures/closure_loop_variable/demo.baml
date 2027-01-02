function sum_array(arr: int[]) -> int {
    own sum = baml.sync.Mutex.new(0);
    own total: (() -> void throws never)[] = [];
    for (borrow i in arr) {
        own s = sum.clone();
        total.push(() -> |own s| {
            s.with((g) -> {
            g += i;
            })
        })
    }
    for (borrow cb in total) {
        cb();
    }
    sum.with((g) -> {
    g
    })
}
