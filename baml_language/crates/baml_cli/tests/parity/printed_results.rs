//! What a program prints for a result, and on stderr for an error.

use crate::{Program, argv, prints, refuses, throws};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
const BASE: int = if (baml.env.get("PARITY_INIT") == "throw") { fail("no base") } else { 1 };

function fail(why: string) -> int { throw why }
function chain() -> int { fail("first") catch (e) { _ => throw `second after ${e}` } }
function base(add: int) -> int { BASE + add }
function nan() -> float { 0.0 / 0.0 }
function infinity(sign: float) -> float { sign / 0.0 }
function nan_inside() -> float[] { [0.0 / 0.0] }
function text(v: string) -> string { v }
function no_result() -> null { null }
enum Color { Red, Green }
function only_red(v: Color.Red) -> string { "red" }
function greet(name: string, end: string = "!") -> string { `hello ${name}${end}` }

class Held {
    name: string
    implements baml.Cleanup {
        function cleanup(self) -> void { baml.io.println(self.name) }
    }
}
const HELD: Held? = if (baml.env.get("PARITY_HOLD") == "yes") { Held { name: "cleaned up" } } else { null };
"#,
    rows: &[
        // Text can show every float, and JSON cannot.
        argv("nan", &[], prints("NaN")),
        argv("infinity", &["--sign", "1"], prints("Infinity")),
        argv("infinity", &["--sign", "-1"], prints("-Infinity")),
        argv("nan", &[], throws("error: failed to format return value: ")).env(JSON),
        argv(
            "nan_inside",
            &[],
            throws("error: failed to format return value: "),
        ),
        // `BAML_CLI_OUTPUT_FORMAT=json` prints every result as JSON.
        argv("text", &["--v", "a"], prints("a")),
        argv("text", &["--v", "a"], prints(r#""a""#)).env(JSON),
        argv("no_result", &[], prints("")),
        argv("no_result", &[], prints("null")).env(JSON),
        // The text's own newline is not the final one.
        argv("text", &["--v", "a\n"], prints("a\n")),
        // Errors.
        argv(
            "fail",
            &["--why", "broken"],
            throws(
                r#"error (uncaught exception): broken
Traceback (most recent call last):
  File "baml_src/printed_results/printed_results.baml", line 4, in user.printed_results.fail
broken
"#,
            ),
        ),
        argv(
            "chain",
            &[],
            throws(
                r#"error (uncaught exception): second after first
Traceback (most recent call last):
  File "baml_src/printed_results/printed_results.baml", line 5, in user.printed_results.chain
  File "baml_src/printed_results/printed_results.baml", line 4, in user.printed_results.fail
first

During handling of the above error, another error occurred:

Traceback (most recent call last):
  File "baml_src/printed_results/printed_results.baml", line 5, in user.printed_results.chain
second after first
"#,
            ),
        ),
        argv("base", &["--add", "2"], prints("3")),
        argv("greet", &["--name", "you"], prints("hello you!")).env(&[("BAML_GC_STRESS", "1")]),
        // A usage error does not wait for finalizers, which would print.
        argv("base", &[], refuses("error: ")).env(&[("PARITY_HOLD", "yes")]),
        argv("base", &["--add", "x"], refuses("error: invalid value for `--add`: ")),
        argv("base", &[], refuses("error: missing required parameter `--add`")),
        // Initialization runs before the arguments are looked at.
        argv("base", &["--add", "2"], INIT_FAILURE).env(FAIL_INIT),
        argv("base", &["--add", "x"], INIT_FAILURE).env(FAIL_INIT),
        argv("base", &["--help"], INIT_FAILURE).env(FAIL_INIT),
        // A flag can name the variant that a type allows.
        argv("only_red", &["--v", "Red"], prints("red")),
        argv("only_red", &["--v", "\"Red\""], prints("red")),
        argv("only_red", &["--v", "Green"], refuses("error: invalid value for `--v`: ")),
    ],
};

const JSON: &[(&str, &str)] = &[("BAML_CLI_OUTPUT_FORMAT", "json")];
const FAIL_INIT: &[(&str, &str)] = &[("PARITY_INIT", "throw")];
const INIT_FAILURE: crate::Outcome = throws(
    r#"error (initialization failed): no base
Traceback (most recent call last):
  in user.$init
  File "baml_src/printed_results/printed_results.baml", line 2, in user.$global_init.BASE
  File "baml_src/printed_results/printed_results.baml", line 4, in user.printed_results.fail
no base
"#,
);
