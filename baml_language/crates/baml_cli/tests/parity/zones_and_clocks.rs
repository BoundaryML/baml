//! `TZ`, the system time zone and the wall clock, and timezone rules.

use crate::{Program, json, prints, throws};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
function zone() -> string { baml.time.system_timezone() }
function offset(s: string, zone: string) -> int {
    let o = baml.time.TimeZoneOffset.from_timezone(zone, baml.time.Instant.parse(s));
    o.hours() * 60 + o.minutes()
}
function finer_than_a_millisecond() -> bool {
    for (let i in [1, 2, 3, 4, 5, 6, 7, 8]) {
        if (baml.time.Instant.now()._nanoseconds % 1000000n != 0n) { return true; }
    }
    false
}
"#,
    rows: &[
        json!("zone", "{}", prints("America/New_York")).env(&[("TZ", "America/New_York")]),
        json!("zone", "{}", prints("America/New_York")).env(&[("TZ", ":America/New_York")]),
        json!("zone", "{}", prints("America/New_York")).env(&[("TZ", "america/new_york")]),
        json!("zone", "{}", prints("UTC")).env(&[("TZ", "")]),
        json!("zone", "{}", throws("Nope/Zone")).env(&[("TZ", "Nope/Zone")]),
        json!("zone", "{}", throws("EST5EDT4,M3.2.0,M11.1.0"))
            .env(&[("TZ", "EST5EDT4,M3.2.0,M11.1.0")]),
        // Both zones changed their rules in 2026, so older data gives -480 and 60.
        json!(
            "offset",
            r#"{"s":"2026-12-15T12:00:00Z","zone":"America/Vancouver"}"#,
            prints("-420")
        ),
        json!(
            "offset",
            r#"{"s":"2026-12-15T12:00:00Z","zone":"Africa/Casablanca"}"#,
            prints("0")
        ),
        json!("finer_than_a_millisecond", "{}", prints("true")),
    ],
};
