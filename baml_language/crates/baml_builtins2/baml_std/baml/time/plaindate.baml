class PlainDate {
    _days: int,

    function from_components(year: int, month: int, day: int) -> PlainDate
        throws root.errors.InvalidArgument
    {
        if (year < -9999 || year > 9999) {
            throw root.errors.InvalidArgument {
                message: `year ${year} is out of range [-9999, 9999]`,
            };
        }
        if (month < 1 || month > 12) {
            throw root.errors.InvalidArgument {
                message: `month ${month} is out of range [1, 12]`,
            };
        }
        if (day < 1 || day > _days_in_month(year, month)) {
            throw root.errors.InvalidArgument {
                message: `invalid date ${year}-${_pad2(month)}-${_pad2(day)}: day ${day} is out of range`,
            };
        }
        PlainDate {
            _days: _days_from_civil(year, month, day),
        }
    }
    function parse(s: string) -> PlainDate throws root.errors.ParseError {
        let days: int = _parse_date_days(s) else {
            throw root.errors.ParseError {
                message: `PlainDate.parse: cannot parse "${s}" as an ISO 8601 calendar date`,
            };
        };
        PlainDate { _days: days }
    }
    implements root.ToString {
        function to_string(self) -> string throws never {
            self._to_string_impl() catch (_) {
                root.errors.InvalidArgument { message } => {
                    root.sys.panic("PlainDate.to_string: " + message)
                },
            }
        }
    }

    function _to_string_impl(self) -> string throws root.errors.InvalidArgument {
        _format_date(self._days, "PlainDate.to_string")
    }

    function to_plain_datetime(
        self,
        time: PlainTime = PlainTime { _nanoseconds: 0 },
    ) -> PlainDateTime throws never {
        PlainDateTime {
            _nanoseconds: (0n + self._days) * 86400000000000n + time._nanoseconds,
        }
    }

    function year(self) -> int throws root.errors.InvalidArgument {
        let (let y, _, _) = _civil_from_days(self._days, "PlainDate.year");
        y
    }
    function month(self) -> int throws root.errors.InvalidArgument {
        let (_, let m, _) = _civil_from_days(self._days, "PlainDate.month");
        m
    }
    function day(self) -> int throws root.errors.InvalidArgument {
        let (_, _, let d) = _civil_from_days(self._days, "PlainDate.day");
        d
    }

    implements root.FromJson {
        function from_json(j: root.json.json) -> Self throws root.json.DecodeError {
            match (j) {
                string => {
                    PlainDate.parse(j) catch (_) {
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
                        message: "Expected ISO 8601 date string",
                        path: "",
                    };
                },
            }
        }
    }
    implements root.FromLlmOutput {
        type Shape = string;

        function from_llm_output(shape: string) -> Self throws root.json.DecodeError {
            PlainDate.parse(shape) catch (_) {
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

    @@description("An ISO 8601 date, for example 1979-05-27")
}

function _is_leap_year(year: int) -> bool throws never {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

function _days_in_month(year: int, month: int) -> int throws never {
    match (month) {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => if (_is_leap_year(year)) { 29 } else { 28 },
        _ => 0,
    }
}

function _pad2(n: int) -> string throws never {
    if (n < 10) {
        `0${n}`
    } else {
        `${n}`
    }
}

function _pad4(n: int) -> string throws never {
    if (n < 10) {
        `000${n}`
    } else if (n < 100) {
        `00${n}`
    } else if (n < 1000) {
        `0${n}`
    } else {
        `${n}`
    }
}

function _days_from_civil(year: int, month: int, day: int) -> int throws never {
    let y = if (month <= 2) { year - 1 } else { year };
    let era = if (y >= 0) { y / 400 } else { (y - 399) / 400 };
    let yoe = y - era * 400;
    let mp = if (month > 2) { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

function _civil_from_days(days: int, what: string) -> (int, int, int)
    throws root.errors.InvalidArgument
{
    if (days < -4371587 || days > 2932896) {
        throw root.errors.InvalidArgument {
            message: `${what}: date is outside the supported year range`,
        };
    }
    let z = days + 719468;
    let era = if (z >= 0) {
        z / 146097
    } else {
        (z - 146096) / 146097
    };
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if (mp < 10) { mp + 3 } else { mp - 9 };
    let year = if (month <= 2) { y + 1 } else { y };
    (year, month, day)
}

function _format_date(days: int, what: string) -> string throws root.errors.InvalidArgument {
    let (let year, let month, let day) = _civil_from_days(days, what);
    let y_str = if (year < 0) {
        "-" + _pad4(-year)
    } else {
        _pad4(year)
    };
    `${y_str}-${_pad2(month)}-${_pad2(day)}`
}

function _parse_date_days(s: string) -> int? throws never {
    let neg = false;
    let rest = s;
    if (s.starts_with("-")) {
        neg = true;
        rest = s.slice(1, s.length());
    } else if (s.starts_with("+")) {
        rest = s.slice(1, s.length());
    }
    if (rest.length() != 10 || rest.at(4) != "-" || rest.at(7) != "-") {
        return null;
    }
    let y_str = rest.slice(0, 4);
    let m_str = rest.slice(5, 7);
    let d_str = rest.slice(8, 10);
    if (!y_str.is_ascii_numeric() || !m_str.is_ascii_numeric() || !d_str.is_ascii_numeric()) {
        return null;
    }
    let year_abs = int.parse(y_str) catch (_) {
        root.errors.ParseError => {
            return null;
        },
    };
    let month = int.parse(m_str) catch (_) {
        root.errors.ParseError => {
            return null;
        },
    };
    let day = int.parse(d_str) catch (_) {
        root.errors.ParseError => {
            return null;
        },
    };
    let year = if (neg) { -year_abs } else { year_abs };
    if (month < 1 || month > 12 || day < 1 || day > _days_in_month(year, month)) {
        return null;
    }
    _days_from_civil(year, month, day)
}
