type Disambiguation = "compatible" | "earlier" | "later" | "reject";

class UnknownTimezoneError {
    timezone: string,
}

class AmbiguousTimeError {
    message: string,
}

class TimeZoneOffset {
    _nanoseconds: int,

    function utc() -> TimeZoneOffset throws never {
        TimeZoneOffset { _nanoseconds: 0 }
    }
    function new(hours: int, minutes: int) -> TimeZoneOffset throws root.errors.InvalidArgument {
        if ((hours > 0 && minutes < 0) || (hours < 0 && minutes > 0)) {
            throw root.errors.InvalidArgument {
                message: "TimeZoneOffset.new: hours and minutes must carry the same sign",
            };
        }
        if (hours > 24 || hours < -24 || minutes > 1440 || minutes < -1440) {
            throw root.errors.InvalidArgument {
                message: "TimeZoneOffset out of range: must be within ±24 hours",
            };
        }
        let nanoseconds = (hours * 60 + minutes) * 60 * 1000000000;
        if (nanoseconds > 86400000000000 || nanoseconds < -86400000000000) {
            throw root.errors.InvalidArgument {
                message: "TimeZoneOffset out of range: must be within ±24 hours",
            };
        }
        TimeZoneOffset {
            _nanoseconds: nanoseconds,
        }
    }
    function from_timezone(timezone: string, at: Instant) -> TimeZoneOffset
        throws UnknownTimezoneError
    {
        match (_tz_offset_at(timezone, at._nanoseconds)) {
            null => throw UnknownTimezoneError { timezone: timezone },
            let offset => TimeZoneOffset {
                _nanoseconds: offset ?? 0,
            },
        }
    }

    function local() -> TimeZoneOffset throws UnknownTimezoneError | root.errors.Io {
        TimeZoneOffset.from_timezone(system_timezone(), Instant.now())
    }

    function from_duration(duration: Duration) -> TimeZoneOffset
        throws root.errors.InvalidArgument
    {
        let ns = duration._nanoseconds;
        if (ns < -86400000000000n || ns > 86400000000000n) {
            throw root.errors.InvalidArgument {
                message: "TimeZoneOffset out of range: must be within ±24 hours",
            };
        }
        let offset_ns = ns.to_int() catch (_) {
            root.errors.InvalidArgument => {
                throw root.errors.InvalidArgument {
                    message: "TimeZoneOffset out of range: must be within ±24 hours",
                };
            },
        };
        TimeZoneOffset {
            _nanoseconds: offset_ns,
        }
    }

    function to_duration(self) -> Duration throws never {
        Duration {
            _nanoseconds: 0n + self._nanoseconds,
        }
    }

    function hours(self) -> int throws never {
        self._nanoseconds / 3600000000000
    }
    function minutes(self) -> int throws never {
        self._nanoseconds / 60000000000 % 60
    }
}

//baml:effects Clock
//rust:async
rust "std_time" function system_timezone() -> string throws root.errors.Io

//baml:effects Clock
//rust:async
rust "std_time" function _tz_offset_at(timezone: string, at_ns: bigint) -> int? throws never

//baml:effects Clock
//rust:async
rust "std_time" function _tz_to_instant(
    timezone: string,
    civil_ns: bigint,
    disambiguation: string,
) -> bigint? throws root.errors.Io
