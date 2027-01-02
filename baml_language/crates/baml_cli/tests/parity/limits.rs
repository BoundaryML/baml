//! Stack depth, and sizes and capacities at the edge of `int`, which a 32-bit
//! target could get wrong.

use crate::{Program, json, prints, throws};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
class Node { v: int, mut l: Node?, mut r: Node? }
function insert_into(mut n: Node, v: int) -> void {
    if (v < n.v) {
        if (n.l == null) {
            n.l = Node { v: v, l: null, r: null };
        } else {
            match (borrow mut n.l) {
                null => {},
                borrow mut x: Node => { insert_into(mut x, v); },
            }
        }
    } else {
        if (n.r == null) {
            n.r = Node { v: v, l: null, r: null };
        } else {
            match (borrow mut n.r) {
                null => {},
                borrow mut x: Node => { insert_into(mut x, v); },
            }
        }
    }
}
function depth(n: Node?) -> int {
    match (n) {
        null => 0,
        borrow x: Node => {
            let l = depth(x.l);
            let r = depth(x.r);
            1 + if (l > r) { l } else { r }
        },
    }
}
function sorted_tree(n: int) -> int {
    if (n <= 0) { return 0; }
    let tree = Node { v: 0, l: null, r: null };
    for (let i = 1; i < n; i += 1) { insert_into(mut tree, i); }
    depth(tree)
}

function count_calls(n: int) -> int { if (n == 0) { 0 } else { 1 + count_calls(n - 1) } }
function nest_on_main(n: int) -> int { count_calls(n) }
function nest_in_task(n: int) -> int { scope { let f = spawn { count_calls(n) }; await f } }
function overflow_is_caught() -> string {
    let first = count_calls(1000000000) catch_all_panics (e) { _ => -1 };
    let again = count_calls(100000);
    `${first} ${again}`
}

function collect_at(n: int) -> string[] {
    if (n == 0) { baml.sys.collect_garbage(); return []; }
    let mine = `item ${n}`;
    let rest = collect_at(n - 1);
    rest.push(mine);
    rest
}
function collect_while_deep(n: int) -> string {
    let all = collect_at(n);
    `${all.length()} ${all[0]} ${all[n - 1]}`
}

function filled(n: int) -> string {
    { `${baml.Array.filled(n, 0).length()}` } catch_all_panics (e) {
        borrow a: baml.panics.AllocFailure => a.message, _ => "another panic",
    }
}
function zeroes(n: int) -> int { uint8array.zeroes(n).length() }

function semaphore_capacity(n: int) -> int { baml.sync.Semaphore.new(n).capacity() }
function channel_capacity(n: int) -> int { baml.sync.Channel<int>.bounded(n).capacity() ?? -1 }

function zeroes_error(n: int) -> string { uint8array.zeroes(n).length().to_string() catch (e) { baml.panics.AllocFailure => "AllocFailure", baml.errors.InvalidArgument => "InvalidArgument" } }
function at(i: int) -> int { [1, 2, 3].at(i) ?? -1 }
function slice(from: int, to: int) -> string { "abc".slice(from, to) }
"#,
    rows: &[
        json!("sorted_tree", r#"{"n":1500}"#, prints("1500")),
        json!("nest_on_main", r#"{"n":200000}"#, prints("200000")).deep(),
        json!("nest_in_task", r#"{"n":25000}"#, prints("25000")),
        json!("nest_on_main", r#"{"n":1000000}"#, throws("StackOverflow")).deep(),
        json!("nest_in_task", r#"{"n":100000}"#, throws("StackOverflow")),
        json!("overflow_is_caught", "{}", prints("-1 100000")).deep(),
        json!("collect_while_deep", r#"{"n":5000}"#, prints("5000 item 1 item 5000")),
        json!("filled", r#"{"n":3}"#, prints("3")),
        json!("filled", r#"{"n":-1}"#, prints("0")),
        json!("filled", r#"{"n":4611686018427387903}"#, prints("Array.filled: allocation failed")),
        json!("zeroes", r#"{"n":0}"#, prints("0")),
        json!("zeroes", r#"{"n":-1}"#, throws("uint8array.zeroes: negative size")),
        json!(
            "zeroes",
            r#"{"n":4611686018427387903}"#,
            throws(r#"AllocFailure { message: "uint8array.zeroes: allocation failed" }"#)
        ),
        json!("semaphore_capacity", r#"{"n":4294967296}"#, prints("4294967296")),
        json!("channel_capacity", r#"{"n":4294967296}"#, prints("4294967296")),
        json!("zeroes_error", r#"{"n":1125899906842624}"#, prints("AllocFailure")),
        json!("nest_on_main", r#"{"n":1000}"#, prints("1000")),
        json!("nest_on_main", r#"{"n":2500}"#, prints("2500")),
        json!("at", r#"{"i":4294967297}"#, prints("-1")),
        json!("at", r#"{"i":-4294967295}"#, prints("-1")),
        json!("slice", r#"{"from":0,"to":4294967298}"#, prints("abc")),
    ],
};
