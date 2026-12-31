//! A custom hook that shows an error thrown while constants are initialized.
//! Apart from the other hooks for the reason in `startup`.

use crate::{Program, argv, prints, throws};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
class Leaf {
    v: int
    implements baml.ToString {
        function to_string(self) -> string { `leaf ${self.v}` }
    }
}
class Pair { a: Leaf, b: Leaf }
const START: int = if (baml.env.get("PARITY_INIT") == "throw") { fail(1, 2) } else { 40 };

function fail(a: int, b: int) -> int { throw Pair { a: Leaf { v: a }, b: Leaf { v: b } } }
function start_plus(v: int) -> int { START + v }
"#,
    rows: &[
        argv("start_plus", &["--v", "2"], prints("42")),
        argv(
            "start_plus",
            &["--v", "2"],
            throws("error (initialization failed): Pair { a: leaf 1, b: leaf 2 }\nTraceback "),
        )
        .env(&[("PARITY_INIT", "throw")]),
    ],
};
