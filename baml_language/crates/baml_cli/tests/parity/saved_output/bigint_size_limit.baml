// Bigint operations whose result would exceed the bigint size limit
// (2^28 bits) raise `baml.panics.AllocFailure`, as the bytecode VM does,
// instead of allocating the result (which aborted the WebAssembly runtime).

function shl(a: bigint, n: bigint) -> bigint { a << n }

function mul(a: bigint, b: bigint) -> bigint { a * b }

function add(a: bigint, b: bigint) -> bigint { a + b }

function bits_of(f: () -> bigint throws never) -> string {
  `${f().abs().ilog(2n)}` catch_all_panics (e) {
    baml.panics.AllocFailure => "AllocFailure",
    baml.panics.NegativeBitShift => "NegativeBitShift",
    _ => "other",
  }
}

function bigint_size_limit() -> string {
  let big = shl(1n, 200000000n);
  let results = [
    bits_of(() -> bigint { shl(1n, 1000000000n) }),
    bits_of(() -> bigint { shl(0n, 1000000000n) }),
    bits_of(() -> bigint { shl(5n, 18446744073709551616n) }),
    bits_of(() -> bigint { shl(1n, -1n) }),
    bits_of(() -> bigint { shl(1n, 64n) }),
    bits_of(() -> bigint { shl(-1n, 70n) }),
    bits_of(() -> bigint { shl(3n, 1000000n) }),
    bits_of(() -> bigint { shl(1n, 268435455n) }),
    bits_of(() -> bigint { shl(2n, 268435455n) }),
    bits_of(() -> bigint { big }),
    bits_of(() -> bigint { mul(big, big) }),
    bits_of(() -> bigint { mul(big, 1n << 60n) }),
    bits_of(() -> bigint {
      let top = shl(1n, 268435455n);
      add(top, top)
    }),
  ];
  results.join("\n")
}
