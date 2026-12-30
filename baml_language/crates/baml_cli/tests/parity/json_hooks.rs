//! Results whose classes write their own JSON. A program like this always gets
//! the full codec, so both wasm builds run the same code.

use crate::{Program, json, prints};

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
"#,
    own_hooks: true,
    rows: &[
        json!("one", "{}", prints(r#""id-1""#)),
        json!("two", "{}", prints(r#"["id-1","id-2"]"#)),
        json!("nested", "{}", prints(r#"{"id":"id-3","n":4}"#)),
    ],
};
