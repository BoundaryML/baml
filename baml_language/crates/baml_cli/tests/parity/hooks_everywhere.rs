//! Custom hooks in every place a call can run them: while the arguments are
//! decoded, and while the result or an error is rendered, several in one call.

use crate::{Program, argv, prints, refuses, throws};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
class In {
    v: int
    implements baml.FromJson {
        function from_json(j: baml.json.json) -> Self throws baml.json.DecodeError {
            In { v: baml.json.to<int>(j) }
        }
    }
}
class Leaf {
    v: int
    implements baml.ToString {
        function to_string(self) -> string { `leaf ${self.v}` }
    }
}
class Pair { a: Leaf, b: Leaf }
class Broken {
    v: int
    implements baml.ToString {
        function to_string(self) -> string { `${1 / (self.v - 1)}` }
    }
}
const START: int = if (baml.env.get("PARITY_INIT") == "throw") { fail(1, 2) } else { 0 };

function fail(a: int, b: int) -> int { throw Pair { a: Leaf { v: a }, b: Leaf { v: b } } }
function fail_broken() -> int { throw Broken { v: 1 } }
function sum(a: In, b: In) -> int { START + a.v * 10 + b.v }
function first_two(list: In[]) -> int { list[0].v * 10 + list[1].v }
"#,
    own_hooks: true,
    rows: &[
        argv("sum", &["--a", "4", "--b", "2"], prints("42")),
        argv("sum", &["--json-args", r#"{"a":4,"b":2}"#], prints("42")),
        argv("first_two", &["--list", "[4,2,0]"], prints("42")),
        argv(
            "sum",
            &["--a", "4", "--b", "\"x\""],
            refuses("error: invalid value for `--b`: "),
        ),
        argv(
            "fail",
            &["--a", "1", "--b", "2"],
            throws("error (uncaught exception): Pair { a: leaf 1, b: leaf 2 }\nTraceback "),
        ),
        argv(
            "fail_broken",
            &[],
            throws("error (uncaught exception): <unprintable exception>\n"),
        ),
        argv(
            "sum",
            &["--a", "4", "--b", "2"],
            throws("error (initialization failed): Pair { a: leaf 1, b: leaf 2 }\nTraceback "),
        )
        .env(&[("PARITY_INIT", "throw")]),
    ],
};
