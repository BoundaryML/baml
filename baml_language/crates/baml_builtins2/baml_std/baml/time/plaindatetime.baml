class PlainDateTime {
    _nanoseconds: bigint,

    function from_components(
        year: int,
        month: int,
        day: int,
        hour: int = 0,
        minute: int = 0,
        second: int = 0,
        millisecond: int = 0,
        microsecond: int = 0,
        nanosecond: int = 0,
    ) -> PlainDateTime throws root.errors.InvalidArgument {
        let date = PlainDate.from_components(year, month, day);
        let time_ns = _clock_nanos(hour, minute, second, millisecond, microsecond, nanosecond);
        PlainDateTime {
            _nanoseconds: (0n + date._days) * 86400000000000n + time_ns,
        }
    }

    function parse(s: string) -> PlainDateTime throws root.errors.ParseError {
        let sep: int = s.index_of("T") else {
            throw root.errors.ParseError {
                message: `PlainDateTime.parse: cannot parse "${s}" as a zoneless ISO 8601 datetime`,
            };
        };
        let date_str = s.slice(0, sep);
        let time_str = s.slice(sep + 1, s.length());
        let days: int = _parse_date_days(date_str) else {
            throw root.errors.ParseError {
                message: `PlainDateTime.parse: cannot parse "${s}" as a zoneless ISO 8601 datetime`,
            };
        };
        let time_ns: int = _parse_time_nanos(time_str) else {
            throw root.errors.ParseError {
                message: `PlainDateTime.parse: cannot parse "${s}" as a zoneless ISO 8601 datetime`,
            };
        };
        PlainDateTime {
            _nanoseconds: (0n + days) * 86400000000000n + time_ns,
        }
    }

    implements root.ToString {
        function to_string(self) -> string throws never {
            self._to_string_impl() catch (_) {
                root.errors.InvalidArgument { message } => {
                    root.sys.panic("PlainDateTime.to_string: " + message)
                },
            }
        }
    }

    function _to_string_impl(self) -> string throws root.errors.InvalidArgument {
        let (let days, let time_ns) =
            _split_civil_nanos(self._nanoseconds, "PlainDateTime.to_string");
        _format_date(days, "PlainDateTime.to_string") + "T" + _format_clock(time_ns)
    }

    function to_zoned(
        self,
        timezone: TimeZoneOffset | string,
        disambiguation: Disambiguation = "compatible",
    ) -> ZonedDateTime throws UnknownTimezoneError | AmbiguousTimeError | root.errors.Io {
        match (timezone) {
            TimeZoneOffset => {
                ZonedDateTime {
                    _nanoseconds: self._nanoseconds - timezone._nanoseconds,
                    _offset_ns: timezone._nanoseconds,
                    _iana: null,
                }
            },
            string => {
                if (disambiguation == "reject") {
                    match (_tz_to_instant(timezone, self._nanoseconds, "earlier")) {
                        null => throw UnknownTimezoneError { timezone: timezone },
                        let earlier => {
                            match (_tz_to_instant(timezone, self._nanoseconds, "later")) {
                                null => throw UnknownTimezoneError { timezone: timezone },
                                let later => {
                                    if (earlier == later) {
                                        ZonedDateTime {
                                            _nanoseconds: earlier ?? 0n,
                                            _offset_ns: null,
                                            _iana: timezone,
                                        }
                                    } else {
                                        throw AmbiguousTimeError {
                                            message: "wall-clock time is ambiguous or skipped in timezone "
                                                + timezone,
                                        };
                                    }
                                },
                            }
                        },
                    }
                } else {
                    match (_tz_to_instant(timezone, self._nanoseconds, disambiguation)) {
                        null => throw UnknownTimezoneError { timezone: timezone },
                        let resolved => {
                            ZonedDateTime {
                                _nanoseconds: resolved ?? 0n,
                                _offset_ns: null,
                                _iana: timezone,
                            }
                        },
                    }
                }
            },
        }
    }

    function max(self, other: PlainDateTime) -> PlainDateTime throws never {
        if (other._nanoseconds > self._nanoseconds) {
            other
        } else {
            self
        }
    }
    function min(self, other: PlainDateTime) -> PlainDateTime throws never {
        if (other._nanoseconds < self._nanoseconds) {
            other
        } else {
            self
        }
    }

    function to_plain_date(self) -> PlainDate throws root.errors.InvalidArgument {
        let day_ns = 86400000000000n;
        let rem = self._nanoseconds % day_ns;
        let days_big = if (rem < 0n) {
            self._nanoseconds / day_ns - 1n
        } else {
            self._nanoseconds / day_ns
        };
        let days = days_big.to_int() catch (_) {
            root.errors.InvalidArgument => {
                throw root.errors.InvalidArgument {
                    message: "PlainDateTime.to_plain_date: value is outside the supported year range",
                };
            },
        };
        PlainDate { _days: days }
    }
    function to_plain_time(self) -> PlainTime throws never {
        PlainTime {
            _nanoseconds: _wrap_into_day(self._nanoseconds),
        }
    }

    function year(self) -> int throws root.errors.InvalidArgument {
        let (let days, _) = _split_civil_nanos(self._nanoseconds, "PlainDateTime.year");
        let (let y, _, _) = _civil_from_days(days, "PlainDateTime.year");
        y
    }
    function month(self) -> int throws root.errors.InvalidArgument {
        let (let days, _) = _split_civil_nanos(self._nanoseconds, "PlainDateTime.month");
        let (_, let m, _) = _civil_from_days(days, "PlainDateTime.month");
        m
    }
    function day(self) -> int throws root.errors.InvalidArgument {
        let (let days, _) = _split_civil_nanos(self._nanoseconds, "PlainDateTime.day");
        let (_, _, let d) = _civil_from_days(days, "PlainDateTime.day");
        d
    }
    function hour(self) -> int throws root.errors.InvalidArgument {
        let (_, let time_ns) = _split_civil_nanos(self._nanoseconds, "PlainDateTime.hour");
        time_ns / 3600000000000
    }
    function minute(self) -> int throws root.errors.InvalidArgument {
        let (_, let time_ns) = _split_civil_nanos(self._nanoseconds, "PlainDateTime.minute");
        time_ns / 60000000000 % 60
    }
    function second(self) -> int throws root.errors.InvalidArgument {
        let (_, let time_ns) = _split_civil_nanos(self._nanoseconds, "PlainDateTime.second");
        time_ns / 1000000000 % 60
    }
    function millisecond(self) -> int throws root.errors.InvalidArgument {
        let (_, let time_ns) = _split_civil_nanos(self._nanoseconds, "PlainDateTime.millisecond");
        time_ns / 1000000 % 1000
    }

    implements root.FromJson {
        function from_json(j: root.json.json) -> Self throws root.json.DecodeError {
            match (j) {
                string => {
                    PlainDateTime.parse(j) catch (_) {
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
                        message: "Expected zoneless ISO 8601 string",
                        path: "",
                    };
                },
            }
        }
    }
    implements root.FromLlmOutput {
        type Shape = string;

        function from_llm_output(shape: string) -> Self throws root.json.DecodeError {
            PlainDateTime.parse(shape) catch (_) {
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

    @@description(
        "An ISO 8601 date and time with no timezone, for example 1979-05-27T07:32:00",
    )
}

implement root.ops.Add<Duration> for PlainDateTime {
    type Output = PlainDateTime;
    function add(self, other: Duration) -> PlainDateTime {
        PlainDateTime {
            _nanoseconds: self._nanoseconds + other._nanoseconds,
        }
    }
}

implement root.ops.Subtract<Duration> for PlainDateTime {
    type Output = PlainDateTime;
    function sub(self, other: Duration) -> PlainDateTime {
        PlainDateTime {
            _nanoseconds: self._nanoseconds - other._nanoseconds,
        }
    }
}

implement root.ops.Subtract<PlainDateTime> for PlainDateTime {
    type Output = Duration;
    function sub(self, other: PlainDateTime) -> Duration {
        Duration {
            _nanoseconds: self._nanoseconds - other._nanoseconds,
        }
    }
}

function _split_civil_nanos(civil_ns: bigint, what: string) -> (int, int)
    throws root.errors.InvalidArgument
{
    let day_ns = 86400000000000n;
    let rem = civil_ns % day_ns;
    let days_big = civil_ns / day_ns;
    let time_big = if (rem < 0n) {
        days_big = days_big - 1n;
        rem + day_ns
    } else {
        rem
    };
    let days = days_big.to_int() catch (_) {
        root.errors.InvalidArgument => {
            throw root.errors.InvalidArgument {
                message: `${what}: value is outside the supported year range`,
            };
        },
    };
    if (days < -4371587 || days > 2932896) {
        throw root.errors.InvalidArgument {
            message: `${what}: value is outside the supported year range`,
        };
    }
    let time_ns = time_big.to_int() catch (_) {
        root.errors.InvalidArgument => 0,
    };
    (days, time_ns)
}
