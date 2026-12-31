// callees structurally resolve before the function-shape demand
function fgp_deep_copy() -> int throws never {
    own x = 0
    own inc = () -> int { x += 1; x }
    own inc2 = baml.deep_copy(inc)
     // ^^^^ () -> int throws never
    inc()
    own n = inc2()
     // ^ int
    n
}
function fgp_push_only() -> int throws never {
    own sum = 0
    own total = []
    for (own i in [1, 2, 3]) {
        total.push(() -> void { sum += i })
    }
    for (own cb in total) {
        cb()
    }
    own done = sum
     // ^^^^ int
    done
}
