class PlainTime {
    _nanoseconds: int,

    function from_components(
        hour: int,
        minute: int = 0,
        second: int = 0,
        millisecond: int = 0,
        microsecond: int = 0,
        nanosecond: int = 0,
    ) -> PlainTime throws root.errors.InvalidArgument {
        PlainTime {
            _nanoseconds: _clock_nanos(hour, minute, second, millisecond, microsecond, nanosecond),
        }
    }
    function parse(s: string) -> PlainTime throws root.errors.ParseError {
        let time_ns: int = _parse_time_nanos(s) else {
            throw root.errors.ParseError {
                message: `PlainTime.parse: cannot parse "${s}" as an ISO 8601 time-of-day`,
            };
        };
        PlainTime {
            _nanoseconds: time_ns,
        }
    }

    implements root.ToString {
        function to_string(self) -> string throws never {
            self._to_string_impl()
        }
    }

    function _to_string_impl(self) -> string throws never {
        _format_clock(_wrap_into_day(0n + self._nanoseconds))
    }

    function to_plain_datetime(self, date: PlainDate) -> PlainDateTime throws never {
        date.to_plain_datetime(time = self)
    }

    function hour(self) -> int throws never {
        self._nanoseconds / 3600000000000
    }
    function minute(self) -> int throws never {
        self._nanoseconds / 60000000000 % 60
    }
    function second(self) -> int throws never {
        self._nanoseconds / 1000000000 % 60
    }
    function millisecond(self) -> int throws never {
        self._nanoseconds / 1000000 % 1000
    }

    implements root.FromJson {
        function from_json(j: root.json.json) -> Self throws root.json.DecodeError {
            match (j) {
                string => {
                    PlainTime.parse(j) catch (_) {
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
                        message: "Expected ISO 8601 time string",
                        path: "",
                    };
                },
            }
        }
    }
    implements root.FromLlmOutput {
        type Shape = string;

        function from_llm_output(shape: string) -> Self throws root.json.DecodeError {
            PlainTime.parse(shape) catch (_) {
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
            root.json.from(self.to_string())
        }
    }

    @@description("An ISO 8601 time of day, for example 07:32:00")
}

implement root.ops.Add<Duration> for PlainTime {
    type Output = PlainTime;
    function add(self, other: Duration) -> PlainTime {
        PlainTime {
            _nanoseconds: _wrap_into_day(self._nanoseconds + other._nanoseconds),
        }
    }
}

implement root.ops.Subtract<Duration> for PlainTime {
    type Output = PlainTime;
    function sub(self, other: Duration) -> PlainTime {
        PlainTime {
            _nanoseconds: _wrap_into_day(self._nanoseconds - other._nanoseconds),
        }
    }
}

implement root.ops.Subtract<PlainTime> for PlainTime {
    type Output = Duration;
    function sub(self, other: PlainTime) -> Duration {
        Duration {
            _nanoseconds: 0n + (self._nanoseconds - other._nanoseconds),
        }
    }
}

function _wrap_into_day(total_ns: bigint) -> int throws never {
    let day_ns = 86400000000000n;
    let wrapped = ((total_ns % day_ns) + day_ns) % day_ns;
    { wrapped.to_int() } catch (e) {
        root.errors.InvalidArgument => {
            root.sys.panic(
                "unreachable: nanoseconds wrapped into [0, 24h) exceed int range",
            )
        },
    }
}

function _clock_nanos(
    hour: int,
    minute: int,
    second: int,
    millisecond: int,
    microsecond: int,
    nanosecond: int,
) -> int throws root.errors.InvalidArgument {
    if (hour < 0 || hour > 23) {
        throw root.errors.InvalidArgument {
            message: `hour ${hour} is out of range [0, 23]`,
        };
    }
    if (minute < 0 || minute > 59) {
        throw root.errors.InvalidArgument {
            message: `minute ${minute} is out of range [0, 59]`,
        };
    }
    if (second < 0 || second > 59) {
        throw root.errors.InvalidArgument {
            message: `second ${second} is out of range [0, 59]`,
        };
    }
    if (millisecond < 0 || millisecond > 999) {
        throw root.errors.InvalidArgument {
            message: `millisecond ${millisecond} is out of range [0, 999]`,
        };
    }
    if (microsecond < 0 || microsecond > 999) {
        throw root.errors.InvalidArgument {
            message: `microsecond ${microsecond} is out of range [0, 999]`,
        };
    }
    if (nanosecond < 0 || nanosecond > 999) {
        throw root.errors.InvalidArgument {
            message: `nanosecond ${nanosecond} is out of range [0, 999]`,
        };
    }
    hour * 3600000000000
        + minute * 60000000000
        + second * 1000000000
        + millisecond * 1000000
        + microsecond * 1000
        + nanosecond
}

function _format_clock(time_ns: int) -> string throws never {
    let h = time_ns / 3600000000000;
    let m = time_ns / 60000000000 % 60;
    let s = time_ns / 1000000000 % 60;
    let sub = time_ns % 1000000000;
    let base = `${_pad2(h)}:${_pad2(m)}:${_pad2(s)}`;
    if (sub == 0) {
        return base;
    }
    let raw = `${sub}`;
    let padded = "0".repeat(9 - raw.length()) + raw;
    let end = 9;
    while (end > 0 && padded.at(end - 1) == "0") {
        end -= 1;
    }
    base + "." + padded.slice(0, end)
}

function _parse_time_nanos(s: string) -> int? throws never {
    let len = s.length();
    if (len < 8 || s.at(2) != ":" || s.at(5) != ":") {
        return null;
    }
    let h_str = s.slice(0, 2);
    let m_str = s.slice(3, 5);
    let sec_str = s.slice(6, 8);
    if (!h_str.is_ascii_numeric() || !m_str.is_ascii_numeric() || !sec_str.is_ascii_numeric()) {
        return null;
    }
    let hour = int.parse(h_str) catch (_) {
        root.errors.ParseError => {
            return null;
        },
    };
    let minute = int.parse(m_str) catch (_) {
        root.errors.ParseError => {
            return null;
        },
    };
    let second = int.parse(sec_str) catch (_) {
        root.errors.ParseError => {
            return null;
        },
    };
    if (hour > 23 || minute > 59 || second > 59) {
        return null;
    }
    let subsec_ns = 0;
    if (len > 8) {
        if (s.at(8) != "." || len == 9) {
            return null;
        }
        let frac = s.slice(9, len);
        if (!frac.is_ascii_numeric()) {
            return null;
        }
        let frac_len = frac.length();
        let padded = if (frac_len >= 9) {
            frac.slice(0, 9)
        } else {
            frac + "0".repeat(9 - frac_len)
        };
        subsec_ns = int.parse(padded) catch (_) {
            root.errors.ParseError => {
                return null;
            },
        };
    }
    hour * 3600000000000 + minute * 60000000000 + second * 1000000000 + subsec_ns
}
