class ZonedDateTime {
    _nanoseconds: bigint,
    _offset_ns: int?,
    _iana: string?,

    function now() -> ZonedDateTime throws root.errors.Io {
        ZonedDateTime.from_instant(Instant.now(), system_timezone())
    }
    function now_in(timezone: TimeZoneOffset | string) -> ZonedDateTime throws never {
        ZonedDateTime.from_instant(Instant.now(), timezone)
    }

    function from_instant(instant: Instant, timezone: TimeZoneOffset | string) -> ZonedDateTime
        throws never
    {
        match (timezone) {
            TimeZoneOffset => {
                ZonedDateTime {
                    _nanoseconds: instant._nanoseconds,
                    _offset_ns: timezone._nanoseconds,
                    _iana: null,
                }
            },
            string => {
                ZonedDateTime {
                    _nanoseconds: instant._nanoseconds,
                    _offset_ns: null,
                    _iana: timezone,
                }
            },
        }
    }
    function to_instant(self) -> Instant throws never {
        Instant {
            _nanoseconds: self._nanoseconds,
        }
    }

    function from_components(
        timezone: TimeZoneOffset | string,
        year: int,
        month: int,
        day: int,
        hour: int = 0,
        minute: int = 0,
        second: int = 0,
        millisecond: int = 0,
        microsecond: int = 0,
        nanosecond: int = 0,
        disambiguation: Disambiguation = "compatible",
    ) -> ZonedDateTime
        throws root.errors.InvalidArgument
            | UnknownTimezoneError
            | AmbiguousTimeError
            | root.errors.Io
    {
        PlainDateTime.from_components(
            year,
            month,
            day,
            hour = hour,
            minute = minute,
            second = second,
            millisecond = millisecond,
            microsecond = microsecond,
            nanosecond = nanosecond,
        )
        .to_zoned(timezone, disambiguation = disambiguation)
    }

    //rust:allow_object_writes
    rust "std_time" function parse(s: string) -> ZonedDateTime throws root.errors.ParseError

    implements root.ToString {
        function to_string(self) -> string throws never {
            _format_zoned(
                self._nanoseconds,
                self.timezone_offset()._nanoseconds,
                self._iana,
            ) catch (_) {
                _ => {
                    root.sys.panic(
                        "ZonedDateTime.to_string: value cannot be formatted (year out of range, unknown timezone, or IO error)",
                    )
                },
            }
        }
    }

    function max(self, other: ZonedDateTime) -> ZonedDateTime throws never {
        if (other._nanoseconds > self._nanoseconds) {
            other
        } else {
            self
        }
    }
    function min(self, other: ZonedDateTime) -> ZonedDateTime throws never {
        if (other._nanoseconds < self._nanoseconds) {
            other
        } else {
            self
        }
    }

    function with_timezone(self, timezone: TimeZoneOffset | string) -> ZonedDateTime throws never {
        ZonedDateTime.from_instant(self.to_instant(), timezone)
    }

    function timezone(self) -> TimeZoneOffset | string throws never {
        match (self._iana) {
            null => TimeZoneOffset {
                _nanoseconds: self._offset_ns ?? 0,
            },
            let iana => iana ?? "",
        }
    }

    function timezone_offset(self) -> TimeZoneOffset throws UnknownTimezoneError {
        match (self._iana) {
            null => TimeZoneOffset {
                _nanoseconds: self._offset_ns ?? 0,
            },
            let iana => match (_tz_offset_at(iana ?? "", self._nanoseconds)) {
                null => throw UnknownTimezoneError {
                    timezone: iana ?? "",
                },
                let offset => TimeZoneOffset {
                    _nanoseconds: offset ?? 0,
                },
            },
        }
    }

    function to_plain(self) -> PlainDateTime throws UnknownTimezoneError {
        PlainDateTime {
            _nanoseconds: self._nanoseconds + self.timezone_offset()._nanoseconds,
        }
    }

    function year(self) -> int throws root.errors.InvalidArgument | UnknownTimezoneError {
        self.to_plain().year()
    }
    function month(self) -> int throws root.errors.InvalidArgument | UnknownTimezoneError {
        self.to_plain().month()
    }
    function day(self) -> int throws root.errors.InvalidArgument | UnknownTimezoneError {
        self.to_plain().day()
    }
    function hour(self) -> int throws root.errors.InvalidArgument | UnknownTimezoneError {
        self.to_plain().hour()
    }
    function minute(self) -> int throws root.errors.InvalidArgument | UnknownTimezoneError {
        self.to_plain().minute()
    }
    function second(self) -> int throws root.errors.InvalidArgument | UnknownTimezoneError {
        self.to_plain().second()
    }
    function millisecond(self) -> int throws root.errors.InvalidArgument | UnknownTimezoneError {
        self.to_plain().millisecond()
    }

    implements root.FromJson {
        function from_json(j: root.json.json) -> Self throws root.json.DecodeError {
            match (j) {
                string => {
                    ZonedDateTime.parse(j) catch (_) {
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
                        message: "Expected RFC 3339 / RFC 9557 timestamp string",
                        path: "",
                    };
                },
            }
        }
    }
    implements root.FromLlmOutput {
        type Shape = string;

        function from_llm_output(shape: string) -> Self throws root.json.DecodeError {
            ZonedDateTime.parse(shape) catch (_) {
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
            _format_zoned(
                self._nanoseconds,
                self.timezone_offset()._nanoseconds,
                self._iana,
            ) catch (_) {
                root.errors.InvalidArgument { message } => {
                    throw root.json.SerializationError {
                        message: message,
                        path: "",
                        reason: "unserializable",
                    };
                },
                UnknownTimezoneError { timezone } => {
                    throw root.json.SerializationError {
                        message: "unknown timezone: " + timezone,
                        path: "",
                        reason: "unserializable",
                    };
                },
            }
        }
    }

    @@description(
        "An RFC 3339 timestamp with its UTC offset, optionally followed by an IANA timezone in brackets, for example 2026-03-18T13:04:27-07:00[America/Los_Angeles]",
    )
}

function _format_zoned(epoch_ns: bigint, offset_ns: int, iana: string?) -> string
    throws root.errors.InvalidArgument
{
    let civil = epoch_ns + offset_ns;
    let (let days, let time_ns) = _split_civil_nanos(civil, "ZonedDateTime.to_string");
    let date_time = _format_date(days, "ZonedDateTime.to_string") + "T" + _format_clock(time_ns);
    let offset_str = if (offset_ns == 0 && iana == null) {
        "Z"
    } else {
        let sign = if (offset_ns < 0) { "-" } else { "+" };
        let abs_ns = if (offset_ns < 0) {
            -offset_ns
        } else {
            offset_ns
        };
        let hours = abs_ns / 3600000000000;
        let minutes = abs_ns / 60000000000 % 60;
        `${sign}${_pad2(hours)}:${_pad2(minutes)}`
    };
    match (iana) {
        null => date_time + offset_str,
        let tz: string => `${date_time}${offset_str}[${tz}]`,
    }
}

implement root.ops.Add<Duration> for ZonedDateTime {
    type Output = ZonedDateTime;
    function add(self, other: Duration) -> ZonedDateTime {
        ZonedDateTime {
            _nanoseconds: self._nanoseconds + other._nanoseconds,
            _offset_ns: self._offset_ns,
            _iana: self._iana,
        }
    }
}

implement root.ops.Subtract<Duration> for ZonedDateTime {
    type Output = ZonedDateTime;
    function sub(self, other: Duration) -> ZonedDateTime {
        ZonedDateTime {
            _nanoseconds: self._nanoseconds - other._nanoseconds,
            _offset_ns: self._offset_ns,
            _iana: self._iana,
        }
    }
}

implement root.ops.Subtract<ZonedDateTime> for ZonedDateTime {
    type Output = Duration;
    function sub(self, other: ZonedDateTime) -> Duration {
        Duration {
            _nanoseconds: self._nanoseconds - other._nanoseconds,
        }
    }
}
