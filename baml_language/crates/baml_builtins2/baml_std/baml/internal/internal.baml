/// (internal) Clones an opaque runtime handle owned by the `baml` package.
/// Restricted to internal `rust "baml_runtime"` handles (`Permit`, `Semaphore`,
/// `CancelToken`, `Url`, `ReadPipe`, `OsThread`, `HttpBody`).
//baml:internal
//baml:trust_me_bro
function clone_handle<T>(value: T) -> T throws never {
    `
        bb0: {
            _0 = heap.deep_copy(borrow _1);
            return;
        }
    `
}

//baml:internal
//baml:trust_me_bro(suspend)
function spawn_plan<T, E>(own plan: root.spawn.Plan<T, E>) -> root.future.Future<T, E> throws never {
    `
        bb0: {
            _0 = spawn own _1 -> bb1;
        }
        bb1: {
            return;
        }
    `
}

//baml:internal
function spawn_future<T, E>(own body: once () -> T throws E) -> root.future.Future<T, E> throws never {
    spawn_plan(own root.spawn.Plan.new(own body))
}

/// (internal) Best-effort clone of an opaque `unknown` value without aliasing ownership.
//baml:internal
function clone_unknown(value: unknown) -> unknown throws never {
    match (value) {
        borrow c: root.Clone => c.clone(),
        borrow m: map<string, unknown> => clone_unknown_map(m),
        borrow a: unknown[] => {
            own out: unknown[] = [];
            for (borrow item in a) {
                out.push(clone_unknown(item));
            }
            out
        },
        _ => value.to_string(),
    }
}

/// (internal) Best-effort clone of a `map<string, unknown>` without aliasing ownership.
//baml:internal
function clone_unknown_map(m: map<string, unknown>) -> map<string, unknown> throws never {
    own out: map<string, unknown> = {};
    for (own i = 0; i < m.length(); i += 1) {
        match (m._entry_at(i)) {
            null => {
                break;
            },
            borrow pair => {
                own _ = out.set(pair.0, clone_unknown(pair.1));
            },
        }
    }
    out
}
