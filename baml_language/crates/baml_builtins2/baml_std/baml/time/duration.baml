class Duration {
    _nanoseconds: bigint,

    function abs(self) -> Duration throws never {
        Duration {
            _nanoseconds: self._nanoseconds.abs(),
        }
    }

    function from_nanoseconds(ns: int | bigint) -> Duration throws never {
        Duration {
            _nanoseconds: match (ns) {
                let value: bigint => value,
                let value: int => 0n + value,
            },
        }
    }
    function from_microseconds(us: int | bigint) -> Duration throws never {
        Duration {
            _nanoseconds: match (us) {
                let value: bigint => value,
                let value: int => 0n + value,
            } * 1000n,
        }
    }
    function from_milliseconds(ms: int | bigint) -> Duration throws never {
        Duration {
            _nanoseconds: match (ms) {
                let value: bigint => value,
                let value: int => 0n + value,
            } * 1000000n,
        }
    }
    function from_seconds(s: int | bigint) -> Duration throws never {
        Duration {
            _nanoseconds: match (s) {
                let value: bigint => value,
                let value: int => 0n + value,
            } * 1000000000n,
        }
    }
    function from_minutes(m: int | bigint) -> Duration throws never {
        Duration {
            _nanoseconds: match (m) {
                let value: bigint => value,
                let value: int => 0n + value,
            } * 60000000000n,
        }
    }
    function from_hours(h: int | bigint) -> Duration throws never {
        Duration {
            _nanoseconds: match (h) {
                let value: bigint => value,
                let value: int => 0n + value,
            } * 3600000000000n,
        }
    }

    function to_nanoseconds(self) -> bigint throws never {
        self._nanoseconds
    }
    function to_microseconds(self) -> bigint throws never {
        self._nanoseconds / 1000
    }
    function to_milliseconds(self) -> bigint throws never {
        self._nanoseconds / 1000000
    }
    function to_seconds(self) -> bigint throws never {
        self._nanoseconds / 1000000000
    }
    function to_minutes(self) -> bigint throws never {
        self._nanoseconds / 60000000000
    }
    function to_hours(self) -> bigint throws never {
        self._nanoseconds / 3600000000000
    }
}

implement root.ops.Add<Duration> for Duration {
    type Output = Duration;
    function add(self, other: Duration) -> Duration throws never {
        Duration {
            _nanoseconds: self._nanoseconds + other._nanoseconds,
        }
    }
}

implement root.ops.Subtract<Duration> for Duration {
    type Output = Duration;
    function sub(self, other: Duration) -> Duration throws never {
        Duration {
            _nanoseconds: self._nanoseconds - other._nanoseconds,
        }
    }
}

implement root.ops.Multiply<int> for Duration {
    type Output = Duration;
    function mul(self, other: int) -> Duration throws never {
        Duration {
            _nanoseconds: self._nanoseconds * other,
        }
    }
}

implement root.ops.Multiply<bigint> for Duration {
    type Output = Duration;
    function mul(self, other: bigint) -> Duration throws never {
        Duration {
            _nanoseconds: self._nanoseconds * other,
        }
    }
}

implement root.ops.Divide<int> for Duration {
    type Output = Duration;
    function div(self, other: int) -> Duration throws never {
        Duration {
            _nanoseconds: self._nanoseconds / other,
        }
    }
}

implement root.ops.Divide<bigint> for Duration {
    type Output = Duration;
    function div(self, other: bigint) -> Duration throws never {
        Duration {
            _nanoseconds: self._nanoseconds / other,
        }
    }
}

implement root.ops.Remainder<Duration> for Duration {
    type Output = Duration;
    function rem(self, other: Duration) -> Duration throws never {
        Duration {
            _nanoseconds: self._nanoseconds % other._nanoseconds,
        }
    }
}

implement root.ops.Negate for Duration {
    type Output = Duration;
    function neg(self) -> Duration throws never {
        Duration {
            _nanoseconds: -self._nanoseconds,
        }
    }
}
