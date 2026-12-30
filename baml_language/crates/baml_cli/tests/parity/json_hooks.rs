//! Results whose classes write their own JSON. A program like this always gets
//! the full codec, so both wasm builds run the same code.

use crate::{Program, WASM_FULL, json, prints, throws};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
class Id {
    v: int
    implements baml.ToJson {
        function to_json(self) -> baml.json.json { `id-${self.v}` }
    }
}
class Holder { id: Id, n: int }

function one() -> Id { Id { v: 1 } }
function two() -> Id[] { [Id { v: 1 }, Id { v: 2 }] }
function nested() -> Holder { Holder { id: Id { v: 3 }, n: 4 } }

class Shown { v: int implements baml.ToString { function to_string(self) -> string { `shown-${self.v}` } } }
function dates() -> baml.time.PlainDate[] { [baml.time.PlainDate.parse("2024-02-29"), baml.time.PlainDate.parse("2024-03-01")] }
function throw_one() -> int { throw [Shown { v: 1 }] }
function throw_two() -> int { throw [Shown { v: 1 }, Shown { v: 2 }] }
"#,
    wasm: WASM_FULL,
    rows: &[
        json!("one", "{}", prints(r#""id-1""#)),
        json!("two", "{}", prints(r#"["id-1","id-2"]"#)).known(
            WASM_FULL,
            throws("deadlock"),
            "waits for a hook that nobody runs",
        ),
        json!("nested", "{}", prints(r#"{"id":"id-3","n":4}"#)),
        json!("dates", r#"{}"#, prints(r#"["2024-02-29","2024-03-01"]"#)).known(
            WASM_FULL,
            throws("deadlock"),
            "waits for a hook that nobody runs",
        ),
        json!("throw_one", r#"{}"#, throws("shown-1")),
        json!("throw_two", r#"{}"#, throws("shown-2")).known(
            WASM_FULL,
            throws("deadlock"),
            "waits for a hook that nobody runs",
        ),
    ],
};
