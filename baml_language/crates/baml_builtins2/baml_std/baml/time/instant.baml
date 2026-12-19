class Instant {
    _nanoseconds: bigint,

    //baml:effects Clock
    //rust:async
    rust "std_time" function now() -> Instant throws never

    function elapsed(self) -> Duration throws never {
        Duration {
            _nanoseconds: Instant.now()._nanoseconds - self._nanoseconds,
        }
    }

    //rust:allow_object_writes
    rust "std_time" function parse(s: string) -> Instant throws root.errors.ParseError

    implements root.ToString {
        function to_string(self) -> string throws never {
            self._to_string_impl() catch (_) {
                root.errors.InvalidArgument { message } => {
                    root.sys.panic("Instant.to_string: " + message)
                },
            }
        }
    }

    function _to_string_impl(self) -> string throws root.errors.InvalidArgument {
        let (let days, let time_ns) = _split_civil_nanos(
            self._nanoseconds,
            "Instant.to_string",
        ) catch (_) {
            root.errors.InvalidArgument => {
                throw root.errors.InvalidArgument {
                    message: "Could not serialize Instant with year out of Rfc3339 timestamp range.",
                };
            },
        };
        if (days < -719528) {
            throw root.errors.InvalidArgument {
                message: "Could not serialize Instant with year out of Rfc3339 timestamp range.",
            };
        }
        _format_date(days, "Instant.to_string") + "T" + _format_clock(time_ns) + "Z"
    }
    implements root.FromJson {
        function from_json(j: root.json.json) -> Self throws root.json.DecodeError {
            match (j) {
                string => {
                    Instant.parse(j) catch (_) {
                        root.errors.ParseError { message } => {
                            throw root.json.DecodeError {
                                message: message,
                                path: "",
                            };
                        },
                    }
                },
                _ => {
                    throw root.json.DecodeError {
                        message: "Expected timestamp string",
                        path: "",
                    };
                },
            }
        }
    }
    implements root.FromLlmOutput {
        type Shape = string;

        function from_llm_output(shape: string) -> Self throws root.json.DecodeError {
            Instant.parse(shape) catch (_) {
                root.errors.ParseError { message } => {
                    throw root.json.DecodeError {
                        message: message,
                        path: "",
                    };
                },
            }
        }
    }
    implements root.ToJson {
        function to_json(self) -> root.json.json throws root.json.SerializationError {
            self._to_string_impl() catch (_) {
                root.errors.InvalidArgument { message } => {
                    throw root.json.SerializationError {
                        message: message,
                        path: "",
                        reason: "unserializable",
                    };
                },
            }
        }
    }

    function max(self, other: Instant) -> Instant throws never {
        if (other._nanoseconds > self._nanoseconds) {
            other
        } else {
            self
        }
    }
    function min(self, other: Instant) -> Instant throws never {
        if (other._nanoseconds < self._nanoseconds) {
            other
        } else {
            self
        }
    }
    function abs_diff(self, other: Instant) -> Duration throws never {
        Duration {
            _nanoseconds: (self._nanoseconds - other._nanoseconds).abs(),
        }
    }

    function from_timestamp_nanoseconds(ns: bigint) -> Instant throws never {
        Instant { _nanoseconds: ns }
    }
    function from_timestamp_microseconds(us: bigint) -> Instant throws never {
        Instant {
            _nanoseconds: us * 1000,
        }
    }
    function from_timestamp_milliseconds(ms: bigint) -> Instant throws never {
        Instant {
            _nanoseconds: ms * 1000000,
        }
    }
    function from_timestamp_seconds(s: bigint) -> Instant throws never {
        Instant {
            _nanoseconds: s * 1000000000,
        }
    }

    function to_timestamp_nanoseconds(self) -> bigint throws never {
        self._nanoseconds
    }
    function to_timestamp_microseconds(self) -> bigint throws never {
        self._nanoseconds / 1000
    }
    function to_timestamp_milliseconds(self) -> bigint throws never {
        self._nanoseconds / 1000000
    }
    function to_timestamp_seconds(self) -> bigint throws never {
        self._nanoseconds / 1000000000
    }

    function epoch() -> Instant throws never {
        Instant { _nanoseconds: 0n }
    }

    @@description("An RFC 3339 timestamp, for example 2026-01-01T00:00:00Z")
}

implement root.ops.Add<Duration> for Instant {
    type Output = Instant;
    function add(self, other: Duration) -> Instant {
        Instant {
            _nanoseconds: self._nanoseconds + other._nanoseconds,
        }
    }
}

implement root.ops.Subtract<Duration> for Instant {
    type Output = Instant;
    function sub(self, other: Duration) -> Instant {
        Instant {
            _nanoseconds: self._nanoseconds - other._nanoseconds,
        }
    }
}

implement root.ops.Subtract<Instant> for Instant {
    type Output = Duration;
    function sub(self, other: Instant) -> Duration {
        Duration {
            _nanoseconds: self._nanoseconds - other._nanoseconds,
        }
    }
}
