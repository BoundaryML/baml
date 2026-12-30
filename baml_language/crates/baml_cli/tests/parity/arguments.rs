//! Command-line flags.

use crate::{Program, WASM, argv, prints, refuses};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
function add(a: int, b: int = 2) -> int { a + b }
"#,
    wasm: WASM,
    rows: &[
        argv("add", &["--a", "1"], prints("3")),
        argv("add", &["--a=1", "--b", "-5"], prints("-4")),
        argv(
            "add",
            &["--a", "x"],
            refuses("error: invalid value for `--a`: expected integer"),
        )
        .known(
            WASM,
            refuses("invalid value for `--a`: expected integer"),
            "leaves out `error: `",
        ),
    ],
};
