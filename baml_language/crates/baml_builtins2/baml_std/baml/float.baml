class Float {

    function is_nan(self) -> bool throws never {
        self == float.nan()
    }

    function is_infinite(self) -> bool throws never {
        self == float.inf() || self == -float.inf()
    }

    function is_finite(self) -> bool {
        !self.is_nan() && !self.is_infinite()
    }

    //baml:trust_me_bro
    function abs(self) -> float throws never {
        `
            bb0: {
                _0 = float_abs copy _1;
                return;
            }
        `
    }

    rust "std_core" function signum(self) -> float throws never

    //baml:trust_me_bro
    function floor(self) -> float throws never {
        `
            bb0: {
                _0 = float_floor copy _1;
                return;
            }
        `
    }

    //baml:trust_me_bro
    function ceil(self) -> float throws never {
        `
            bb0: {
                _0 = float_ceil copy _1;
                return;
            }
        `
    }

    rust "std_core" function round(self) -> float throws never

    //baml:trust_me_bro
    function trunc(self) -> float throws never {
        `
            bb0: {
                _0 = float_trunc copy _1;
                return;
            }
        `
    }

    function fract(self) -> float throws never {
        self - self.trunc()
    }

    function ifloor(self) -> int throws root.errors.InvalidArgument {
        root._float_to_int(self.floor(), "ifloor")
    }

    function iceil(self) -> int throws root.errors.InvalidArgument {
        root._float_to_int(self.ceil(), "iceil")
    }

    function iround(self) -> int throws root.errors.InvalidArgument {
        root._float_to_int(self.round(), "iround")
    }

    function itrunc(self) -> int throws root.errors.InvalidArgument {
        root._float_to_int(self.trunc(), "itrunc")
    }

    //baml:trust_me_bro
    function sqrt(self) -> float throws never {
        `
            bb0: {
                _0 = float_sqrt copy _1;
                return;
            }
        `
    }

    rust "std_core" function pow(self, exp: float) -> float throws never

    rust "std_core" function log(self, base: float) -> float throws never

    function exp(self) -> float throws never {
        float.e().pow(self)
    }

    function ln(self) -> float throws never {
        self.log(float.e())
    }

    function log2(self) -> float throws never {
        self.log(2.0)
    }

    rust "std_core" function log10(self) -> float throws never

    rust "std_core" function cbrt(self) -> float throws never

    rust "std_core" function hypot(self, other: float) -> float throws never

    rust "std_core" function sin(self) -> float throws never

    rust "std_core" function cos(self) -> float throws never

    rust "std_core" function tan(self) -> float throws never

    rust "std_core" function asin(self) -> float throws never

    rust "std_core" function acos(self) -> float throws never

    rust "std_core" function atan(self) -> float throws never

    rust "std_core" function atan2(self, other: float) -> float throws never

    rust "std_core" function sinh(self) -> float throws never

    rust "std_core" function cosh(self) -> float throws never

    rust "std_core" function tanh(self) -> float throws never

    rust "std_core" function asinh(self) -> float throws never

    rust "std_core" function acosh(self) -> float throws never

    rust "std_core" function atanh(self) -> float throws never

    function to_radians(self) -> float throws never {
        self * float.pi() / 180.0
    }

    function to_degrees(self) -> float throws never {
        self * 180.0 / float.pi()
    }

    rust "std_core" function parse(text: string) -> float throws root.errors.ParseError

    function random(rng: root.random.Rng = root.random.SystemRandom.get()) -> float throws never {
        let bits = (rng.random_int() >> 11) & 9007199254740991;
        bits * (1.0 / 9007199254740992.0)
    }

    function pi() -> float throws never {
        3.141592653589793
    }

    function e() -> float throws never {
        2.718281828459045
    }

    function golden_ratio() -> float throws never {
        1.618033988749895
    }

    function nan() -> float throws never {
        0.0 / 0.0
    }

    function inf() -> float throws never {
        1.0 / 0.0
    }

    function max_finite() -> float throws never {
        1.7976931348623157e308
    }

    function min_finite() -> float throws never {
        -1.7976931348623157e308
    }

    function epsilon() -> float throws never {
        2.220446049250313e-16
    }
}

function _float_to_int(value: float, op: string) -> int throws root.errors.InvalidArgument {
    if (value.is_nan()) {
        throw root.errors.InvalidArgument {
            message: `float.${op}: cannot convert NaN to int`,
        };
    }
    if (value < -9223372036854775808.0 || value >= 9223372036854775808.0) {
        throw root.errors.InvalidArgument {
            message: `float.${op}: ${value} is out of int range`,
        };
    }
    root._trunc_to_int(value)
}

//baml:trust_me_bro
function _trunc_to_int(value: float) -> int throws never {
    `
        bb0: {
            _0 = float_trunc_to_int copy _1;
            return;
        }
    `
}
