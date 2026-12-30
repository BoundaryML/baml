// A narrowing that mentions a `let type` binding ends at the closing brace of
// the binding's block, and a `break` or `continue` leaves that block too.
function lj_break(v: unknown, t: reflect.Type) -> void {
    let y: unknown = v;
    while (true) {
        let type T = t;
        if (y is T) {
            break;
        }
    }
    let z = y;
     // ^ unknown
}

function lj_continue(v: unknown, t: reflect.Type, go: bool) -> void {
    let y: unknown = v;
    while (go) {
        let type T = t;
        if (y is T) {
            continue;
        }
        return;
    }
    let z = y;
     // ^ unknown
}

function lj_for_break(v: unknown, t: reflect.Type, xs: int[]) -> void {
    let y: unknown = v;
    for let x in xs {
        let type T = t;
        if (y is T) {
            break;
        }
        return;
    }
    let z = y;
     // ^ unknown
}

function lj_update_slot(v: unknown, t: reflect.Type) -> void {
    let y: unknown = v;
    let seen: unknown = 0;
    for (let i = 0; i < 3; seen = { let z = y; i += 1; z }) {
                                     // ^ unknown
        let type T = t;
        if (y is T) {
            continue;
        }
        return;
    }
}
