//! Constants that read the environment, which the program does before it looks at
//! its arguments. These are apart from the other programs because native x64
//! Windows cannot wait for the environment, so none of its calls run there.

use crate::{Program, argv, prints, refuses, throws};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
const BASE: int = if (baml.env.get("PARITY_INIT") == "throw") { fail("no base") } else { 1 };

function fail(why: string) -> int { throw why }
function base(add: int) -> int { BASE + add }

class Held {
    name: string
    implements baml.Drop {
        function drop(last self) -> void throws never { baml.io.println(self.name) }
    }
}
const HELD: Held? = if (baml.env.get("PARITY_HOLD") == "yes") { Held { name: "cleaned up" } } else { null };
"#,
    rows: &[
        argv("base", &["--add", "2"], prints("3")),
        // A usage error does not wait for finalizers, which would print.
        argv("base", &[], refuses("error: ")).env(&[("PARITY_HOLD", "yes")]),
        argv("base", &["--add", "x"], refuses("error: invalid value for `--add`: ")),
        argv("base", &[], refuses("error: missing required parameter `--add`")),
        // Initialization runs before the arguments are looked at.
        argv("base", &["--add", "2"], INIT_FAILURE).env(FAIL_INIT),
        argv("base", &["--add", "x"], INIT_FAILURE).env(FAIL_INIT),
        argv("base", &["--help"], INIT_FAILURE).env(FAIL_INIT),
    ],
};

const FAIL_INIT: &[(&str, &str)] = &[("PARITY_INIT", "throw")];
const INIT_FAILURE: crate::Outcome = throws(
    r#"error (initialization failed): no base
Traceback (most recent call last):
  in user.$init
  File "baml_src/startup/startup.baml", line 2, in user.$global_init.BASE
  File "baml_src/startup/startup.baml", line 4, in user.startup.fail
no base
"#,
);
