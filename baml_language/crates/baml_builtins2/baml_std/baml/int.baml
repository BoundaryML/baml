class Int {

    function abs(self) -> int throws never {
        if (self < 0) {
            -self
        } else {
            self
        }
    }

    function isqrt(self) -> int throws root.errors.InvalidArgument {
        if (self < 0) {
            throw root.errors.InvalidArgument {
                message: `int.isqrt: negative input (${self}) has no integer square root`,
            };
        }
        if (self == 0) {
            return 0;
        }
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

    //baml:trust_me_bro
    function leading_zeros(self) -> int throws never {
        `
            bb0: {
                _0 = int_clz copy _1;
                return;
            }
        `
    }

    function leading_ones(self) -> int throws never {
        (-1 ^ self).leading_zeros()
    }

    //baml:trust_me_bro
    function trailing_zeros(self) -> int throws never {
        `
            bb0: {
                _0 = int_ctz copy _1;
                return;
            }
        `
    }

    function trailing_ones(self) -> int throws never {
        (-1 ^ self).trailing_zeros()
    }

    function count_zeros(self) -> int throws never {
        64 - self.count_ones()
    }

    //baml:trust_me_bro
    function count_ones(self) -> int throws never {
        `
            bb0: {
                _0 = int_popcnt copy _1;
                return;
            }
        `
    }

    rust "std_core" function parse(text: string) -> int throws root.errors.ParseError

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

    function max_value() -> int throws never {
        9223372036854775807
    }

    function min_value() -> int throws never {
        -9223372036854775808
    }
}
