//! What a program prints for a result, and on stderr for an error.

use crate::{Program, argv, prints, refuses, throws};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
function fail(why: string) -> int { throw why }
function chain() -> int { fail("first") catch (e) { _ => throw `second after ${e}` } }
function nan() -> float { 0.0 / 0.0 }
function infinity(sign: float) -> float { sign / 0.0 }
function nan_inside() -> float[] { [0.0 / 0.0] }
function text(v: string) -> string { v }
function no_result() -> null { null }
enum Color { Red, Green }
function only_red(v: Color.Red) -> string { "red" }
function greet(name: string, end: string = "!") -> string { `hello ${name}${end}` }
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
  File "baml_src/printed_results/printed_results.baml", line 2, in user.printed_results.fail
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
  File "baml_src/printed_results/printed_results.baml", line 3, in user.printed_results.chain
  File "baml_src/printed_results/printed_results.baml", line 2, in user.printed_results.fail
first

During handling of the above error, another error occurred:

Traceback (most recent call last):
  File "baml_src/printed_results/printed_results.baml", line 3, in user.printed_results.chain
second after first
"#,
            ),
        ),
        argv("greet", &["--name", "you"], prints("hello you!")).env(&[("BAML_GC_STRESS", "1")]),
        // A flag can name the variant that a type allows.
        argv("only_red", &["--v", "Red"], prints("red")),
        argv("only_red", &["--v", "\"Red\""], prints("red")),
        argv("only_red", &["--v", "Green"], refuses("error: invalid value for `--v`: ")),
    ],
};

const JSON: &[(&str, &str)] = &[("BAML_CLI_OUTPUT_FORMAT", "json")];
