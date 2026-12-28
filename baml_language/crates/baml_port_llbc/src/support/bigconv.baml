/// `u64` and `usize` are `bigint`; these convert at the boundary with `int`.
function to_bigint(n: int) -> bigint {
  0n + n
}

function to_int(n: bigint) -> int throws never {
  n.to_int() catch (e) {
    _ => baml.sys.panic("integer out of range"),
  }
}
