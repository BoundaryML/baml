//! `TZ`, the system time zone and the wall clock.

use crate::{Program, json, prints, throws};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
function zone() -> string { baml.time.system_timezone() }
function finer_than_a_millisecond() -> bool {
    for (let i in [1, 2, 3, 4, 5, 6, 7, 8]) {
        if (baml.time.Instant.now()._nanoseconds % 1000000n != 0n) { return true; }
    }
    false
}
"#,
    own_hooks: true,
    rows: &[
        json!("zone", "{}", prints("America/New_York")).env(&[("TZ", "America/New_York")]),
        json!("zone", "{}", prints("America/New_York")).env(&[("TZ", ":America/New_York")]),
        json!("zone", "{}", prints("America/New_York")).env(&[("TZ", "america/new_york")]),
        json!("zone", "{}", prints("UTC")).env(&[("TZ", "")]),
        json!("zone", "{}", throws("Nope/Zone")).env(&[("TZ", "Nope/Zone")]),
        json!("zone", "{}", throws("EST5EDT4,M3.2.0,M11.1.0"))
            .env(&[("TZ", "EST5EDT4,M3.2.0,M11.1.0")]),
        json!("finer_than_a_millisecond", "{}", prints("true")),
    ],
};
