// Recursive divide-and-conquer sum: each level spawns the left half, computes
// the right half itself, then awaits the left. Many short tasks are runnable
// at once, so idle workers steal from busy ones.

function pswc_par_sum(lo: int, hi: int) -> int throws never {
    own len = hi - lo;
    if (len <= 64) {
        own acc = 0;
        own i = lo;
        while (i < hi) {
            acc += i;
            i += 1;
        }
        return acc;
    }
    own mid = lo + len / 2;
    scope {
        own left = spawn { pswc_par_sum(lo, mid) };
        own right_sum = pswc_par_sum(mid, hi);
        (await left) + right_sum
    }
}

test "par_sum_of_one_to_ten_thousand" {
    // 10000 * 10001 / 2
    assert.equal(pswc_par_sum(1, 10001), 50005000)
}

test "par_sum_of_range_below_the_split_threshold" {
    assert.equal(pswc_par_sum(1, 11), 55)
}
