class Bigint {

    function abs(self) -> bigint throws never {
        if (self < 0n) {
            -self
        } else {
            self
        }
    }

    rust "std_core" function isqrt(self) -> bigint throws root.errors.InvalidArgument

    //rust:allow_object_writes
    rust "std_core" function pow(self, exp: bigint) -> bigint throws never

    rust "std_core" function ilog(self, base: bigint) -> bigint throws root.errors.InvalidArgument

    rust "std_core" function to_int(self) -> int throws root.errors.InvalidArgument

    rust "std_core" function parse(text: string) -> bigint throws root.errors.ParseError

    function random(
        lower: bigint,
        upper: bigint,
        rng: root.random.Rng = root.random.SystemRandom.get(),
    ) -> bigint throws root.errors.InvalidArgument {
        if (lower >= upper) {
            throw root.errors.InvalidArgument {
                message: "bigint.random: lower ("
                    + string.from(lower)
                    + ") must be less than upper ("
                    + string.from(upper)
                    + ")",
            };
        }
        let width = bigint._random_byte_count(lower, upper);
        let r = bigint._random_in_range(rng.random(width), lower, upper);
        while (r == upper) {
            r = bigint._random_in_range(rng.random(width), lower, upper);
        }
        r
    }

    rust "std_core" function _random_byte_count(lower: bigint, upper: bigint) -> int throws never

    rust "std_core" function _random_in_range(
        draw: uint8array,
        lower: bigint,
        upper: bigint,
    ) -> bigint throws never
}
