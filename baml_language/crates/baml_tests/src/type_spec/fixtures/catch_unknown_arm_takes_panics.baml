// A written `unknown` arm takes panics too
//
// `unknown` is the union of all types, so an arm that names it handles every
// panic beside the errors: its binding is not only the error, and it covers a
// `catch_all_panics` by itself.
function risky(n: int) -> string throws string {
    if (n == 7) {
        throw "seven"
    }
    string.from(10 / n)
}

function partial(n: int) -> int throws never {
    let r = risky(n) catch (e) {
     // ^ int | string
        unknown => {
            let c = e;
             // ^ string | baml.panics.Panic
            0
        }
    };
    0
}

function every_panic(n: int) -> int throws never {
    let r = risky(n) catch_all_panics (e) {
     // ^ int | string
        let x: unknown => 0
    };
    0
}

// A list pattern takes lists alone.
function lists() -> int throws int[] {
    throw [1]
}

function list_pattern() -> int throws int[] {
    lists() catch (e) {
        [let x, ..] => {
            let y = x;
             // ^ int
            y
        }
    }
}
