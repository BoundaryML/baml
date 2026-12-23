/// A 64-bit signed integer, from `-2^63` (`-9_223_372_036_854_775_808`) to
/// `2^63 - 1` (`9_223_372_036_854_775_807`).
///
/// Unlike Python's `int`, an `int` does not grow to fit; use `bigint` for
/// arbitrary precision.
///
/// Literals may be decimal (`42`), hex (`0xFF`), octal (`0o755`), or binary
/// (`0b1010`), with `_` digit separators allowed (`1_000_000`).
///
/// Bit operations such as `leading_zeros` and `count_ones` read `self` as a
/// 64-bit two's-complement word: `(1).leading_zeros()` is `63`.
///
/// Arithmetic wraps (two's complement), as 64-bit integers do in most
/// languages: `int.max_value() + 1` is `int.min_value()`, and both
/// `-int.min_value()` and `int.min_value() / -1` are `int.min_value()`.
/// `int.min_value() % -1` is `0`.
///
/// `<<` discards whatever is shifted past the 64-bit width: `1 << 63` is
/// `int.min_value()` (bit 63 is the sign bit) and `1 << 64` is `0`. A `>>`
/// count of 64 or more saturates to the sign, giving `0` for a non-negative
/// `self` and `-1` for a negative one.
///
/// # Panics
///
/// These panics are catchable, but are not declared in `throws` clauses.
///
/// - `baml.panics.DivisionByZero` if the right operand of `/` or `%` is zero.
/// - `baml.panics.NegativeBitShift` if the count given to `<<` or `>>` is
///   negative.

class Int {
    // ─── Magnitude ────────────────────────────────────────────────────────────

    /// Returns the absolute value of `self`.
    ///
    /// The absolute value of `int.min_value()`, `2^63`, is one past
    /// `int.max_value()`, so it wraps to `int.min_value()` itself, as in most
    /// languages with 64-bit integers.
    ///
    /// # Examples
    ///
    /// ```baml
    /// (-7).abs()             // 7
    /// (3).abs()              // 3
    /// int.min_value().abs()  // int.min_value()
    /// ```
    function abs(self) -> int throws never {
        if (self < 0) {
            -self
        } else {
            self
        }
    }

    // `min` / `max` / `clamp` are NOT declared here. They come from
    // `baml.ops.Compare`, which `int` implements — one definition of "smaller"
    // per type, so `(3).max(x)` cannot mean something different from the `max` a
    // `T extends baml.ops.Compare` bound reaches.
    //
    // ```
    // (3).min(5)          // 3
    // (-2).max(0)         // 0
    // (15).clamp(0, 10)   // 10
    // ```

    // ─── Math ─────────────────────────────────────────────────────────────────

    /// Returns the largest `r` such that `r * r <= self`: the integer square
    /// root of `self`.
    ///
    /// # Throws
    ///
    /// - `baml.errors.InvalidArgument` if `self` is negative.
    ///
    /// # Examples
    ///
    /// ```baml
    /// (10).isqrt()   // 3
    /// (16).isqrt()   // 4
    /// (-1).isqrt()   // throws
    /// ```
    function isqrt(self) -> int throws root.errors.InvalidArgument {
        if (self < 0) {
            throw root.errors.InvalidArgument {
                message: `int.isqrt: negative input (${self}) has no integer square root`,
            };
        }
        if (self == 0) {
            return 0;
        }
        // Start from a power of two strictly >= sqrt(self), so Newton's
        // iteration descends monotonically and never overflows `i64`.
        let shift = (65 - self.leading_zeros()) / 2;
        let x = 1 << shift;
        while (true) {
            let y = (x + self / x) / 2;
            if (y >= x) {
                return x;
            }
            x = y;
        }
    }

    /// Returns `self ** exp`, saturating instead of wrapping on overflow:
    /// `int.max_value()` for positive overflow, `int.min_value()` for negative.
    ///
    /// `0 ** 0` is `1`, by convention. A negative `exp` gives `0`, because the
    /// exact value `1 / self ** -exp` lies in `(-1, 1)` for `|self| > 1` and
    /// rounds toward zero. That holds uniformly: for `self == 1` or
    /// `self == -1` the exact value is `±1`, and the result is still `0`.
    ///
    /// # Examples
    ///
    /// ```baml
    /// (2).pow(10)      // 1024
    /// (2).pow(0)       // 1
    /// (0).pow(0)       // 1   (convention)
    /// (2).pow(-1)      // 0
    /// (-2).pow(3)      // -8
    /// (10).pow(100)    // saturates to int.max_value()
    /// ```
    function pow(self, exp: int) -> int throws never {
        if (exp < 0) {
            return 0;
        }
        if (exp == 0 || self == 1) {
            return 1;
        }
        if (self == 0) {
            return 0;
        }
        if (self == -1) {
            return if ((exp & 1) == 0) { 1 } else { -1 };
        }
        let saturated = if (self > 0 || (exp & 1) == 0) {
            int.max_value()
        } else {
            int.min_value()
        };
        if (exp >= 64) {
            return saturated;
        }
        let acc = 1;
        let base = self;
        let e = exp;
        while (e > 0) {
            if ((e & 1) == 1) {
                let next = acc * base;
                if ((acc == -1 && base == int.min_value()) || next / acc != base) {
                    return saturated;
                }
                acc = next;
            }
            e = e >> 1;
            if (e > 0) {
                let next_base = base * base;
                if (next_base / base != base) {
                    return saturated;
                }
                base = next_base;
            }
        }
        acc
    }

    /// Returns the largest `n` such that `base ** n <= self`: the logarithm of
    /// `self` in `base`, rounded down.
    ///
    /// # Throws
    ///
    /// - `baml.errors.InvalidArgument` if `self <= 0` or `base < 2`.
    ///
    /// # Examples
    ///
    /// ```baml
    /// (1000).ilog(10)   // 3
    /// (1024).ilog(2)    // 10
    /// (1).ilog(10)      // 0
    /// (0).ilog(10)      // throws
    /// (10).ilog(1)      // throws
    /// ```
    function ilog(self, base: int) -> int throws root.errors.InvalidArgument {
        if (self <= 0) {
            throw root.errors.InvalidArgument {
                message: `int.ilog: undefined for non-positive input (self = ${self})`,
            };
        }
        if (base < 2) {
            throw root.errors.InvalidArgument {
                message: `int.ilog: base must be >= 2, got ${base}`,
            };
        }
        if (base == 2) {
            return 63 - self.leading_zeros();
        }
        let n = self;
        let count = 0;
        while (n >= base) {
            n = n / base;
            count += 1;
        }
        count
    }

    // ─── Bit operations ───────────────────────────────────────────────────────
    //
    // All bit operations interpret `int` as a 64-bit two's-complement value
    // (e.g. `count_zeros` of a small positive value counts the high sign bits
    // too).

    /// Returns the number of leading zero bits.
    ///
    /// # Examples
    ///
    /// ```baml
    /// (0).leading_zeros()  // 64
    /// (1).leading_zeros()  // 63
    /// (-1).leading_zeros() // 0   (all ones)
    /// ```
    //baml:trust_me_bro
    function leading_zeros(self) -> int throws never {
        `
            bb0: {
                _0 = int_clz copy _1;
                return;
            }
        `
    }

    /// Returns the number of leading one bits.
    ///
    /// # Examples
    ///
    /// ```baml
    /// (0).leading_ones()   // 0
    /// (-1).leading_ones()  // 64
    /// ```
    function leading_ones(self) -> int throws never {
        (-1 ^ self).leading_zeros()
    }

    /// Returns the number of trailing zero bits.
    ///
    /// # Examples
    ///
    /// ```baml
    /// (0).trailing_zeros()  // 64
    /// (8).trailing_zeros()  // 3   (binary 1000)
    /// (1).trailing_zeros()  // 0
    /// ```
    //baml:trust_me_bro
    function trailing_zeros(self) -> int throws never {
        `
            bb0: {
                _0 = int_ctz copy _1;
                return;
            }
        `
    }

    /// Returns the number of trailing one bits.
    ///
    /// # Examples
    ///
    /// ```baml
    /// (7).trailing_ones()   // 3   (binary 111)
    /// (8).trailing_ones()   // 0
    /// (-1).trailing_ones()  // 64
    /// ```
    function trailing_ones(self) -> int throws never {
        (-1 ^ self).trailing_zeros()
    }

    /// Returns the total number of zero bits.
    ///
    /// # Examples
    ///
    /// ```baml
    /// (0).count_zeros()   // 64
    /// (-1).count_zeros()  // 0
    /// ```
    function count_zeros(self) -> int throws never {
        64 - self.count_ones()
    }

    /// Returns the total number of one bits, also known as the population
    /// count or "popcount".
    ///
    /// # Examples
    ///
    /// ```baml
    /// (0).count_ones()   // 0
    /// (7).count_ones()   // 3
    /// (-1).count_ones()  // 64
    /// ```
    //baml:trust_me_bro
    function count_ones(self) -> int throws never {
        `
            bb0: {
                _0 = int_popcnt copy _1;
                return;
            }
        `
    }

    // ─── Parsing ──────────────────────────────────────────────────────────────

    /// Parses `text` as a base ten signed integer.
    ///
    /// Accepts an optional leading `+` or `-` followed by one or more ASCII
    /// digits, and nothing else: no surrounding whitespace, no underscores, no
    /// other numeric formats. The value must fit the 64-bit `int` range.
    ///
    /// # Throws
    ///
    /// - `baml.errors.ParseError` if `text` is empty, holds a non-digit
    ///   character, or names a value outside the `int` range.
    ///
    /// # Examples
    ///
    /// ```baml
    /// int.parse("42")       // 42
    /// int.parse("-7")       // -7
    /// int.parse("+0")       // 0
    /// int.parse("")         // throws — empty
    /// int.parse("12a")      // throws — non-digit
    /// int.parse(" 5 ")      // throws — whitespace; trim first
    /// int.parse("99999999999999999999")  // throws — out of range
    /// ```
    rust "std_core" function parse(text: string) -> int throws root.errors.ParseError

    /// Returns a uniformly distributed random integer in the half-open range
    /// `[lower, upper)`, drawn from `rng`.
    ///
    /// `rng` defaults to `random.SystemRandom`, the host's cryptographic entropy
    /// source; pass a seeded generator to make the draw reproducible. Even the
    /// widest representable half-open range works. Rejection sampling avoids
    /// modulo bias, so one result may consume several values from `rng`.
    ///
    /// # Throws
    ///
    /// - `baml.errors.InvalidArgument` if `lower >= upper`, which would leave
    ///   the range empty.
    ///
    /// # Examples
    ///
    /// ```baml
    /// int.random(0, 10)         // some value in {0, 1, ..., 9}
    /// int.random(-5, 5)         // some value in {-5, -4, ..., 4}
    /// int.random(0, 1)          // always 0  (single-element range)
    /// int.random(5, 5)          // throws — empty range
    /// int.random(10, 0)         // throws — lower > upper
    ///
    /// // Reproducible: the same seed replays the same values.
    /// let rng = baml.random.Xoshiro256PlusPlus.new(seed = my_seed);
    /// int.random(0, 10, rng = rng)
    /// ```
    function random(
        lower: int,
        upper: int,
        rng: root.random.Rng = root.random.SystemRandom.get(),
    ) -> int throws root.errors.InvalidArgument {
        if (lower >= upper) {
            throw root.errors.InvalidArgument {
                message: `int.random: lower (${lower}) must be less than upper (${upper})`,
            };
        }
        // Draws span all 2^64 ints; reject the remainder above the largest
        // multiple of `range` so every value in `[lower, upper)` is uniform.
        let span = 1n << 64n;
        let lower_big = 0n + lower;
        let range = 0n + upper - lower_big;
        let zone = span / range * range;
        let min_big = 0n + int.min_value();
        while (true) {
            let u = 0n + rng.random_int() - min_big;
            if (u < zone) {
                let value = lower_big + (u % range);
                return value.to_int() catch (_) {
                    root.errors.InvalidArgument => lower,
                };
            }
        }
    }

    // ─── Constants (as zero-arg static methods) ───────────────────────────────

    /// Returns the largest representable `int`, `2^63 - 1`
    /// (`9_223_372_036_854_775_807`).
    function max_value() -> int throws never {
        9223372036854775807
    }

    /// Returns the smallest representable `int`, `-2^63`
    /// (`-9_223_372_036_854_775_808`). `int.min_value().abs()` wraps to
    /// `int.min_value()`.
    function min_value() -> int throws never {
        -9223372036854775808
    }
}
