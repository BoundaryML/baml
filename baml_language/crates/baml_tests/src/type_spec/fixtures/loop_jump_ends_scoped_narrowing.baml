// A narrowing that mentions a `type` binding ends at the closing brace of
// the binding's block, and a `break` or `continue` leaves that block too.
function lj_break(v: unknown, t: reflect.Type) -> void {
    own y: unknown = v;
    while (true) {
        type T = t;
        if (y is T) {
            break;
        }
    }
    own z = y;
     // ^ unknown
}

function lj_continue(v: unknown, t: reflect.Type, go: bool) -> void {
    own y: unknown = v;
    while (go) {
        type T = t;
        if (y is T) {
            continue;
        }
        return;
    }
    own z = y;
     // ^ unknown
}

function lj_for_break(v: unknown, t: reflect.Type, xs: int[]) -> void {
    own y: unknown = v;
    for own x in xs {
        type T = t;
        if (y is T) {
            break;
        }
        return;
    }
    own z = y;
     // ^ unknown
}

function lj_update_slot(v: unknown, t: reflect.Type) -> void {
    own y: unknown = v;
    own seen: unknown = 0;
    for (own i = 0; i < 3; seen = { own z = y; i += 1; z }) {
                                     // ^ unknown
        type T = t;
        if (y is T) {
            continue;
        }
        return;
    }
}
