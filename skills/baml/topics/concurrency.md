# Concurrency and resources

- **Concurrency = green threads.** `spawn { … }` returns a `Future`; `await` collects it. Combine many with `baml.future.all` / `all_settled` / `race` / `any`. `all_settled` returns `Success<T>`, `Failure<E>`, or `Panicked` for each input; input cancellation is a `Panicked` outcome. A task that throws or panics with nobody awaiting it is still reported: it fails `baml test` (as `testing::unhandled_spawn_error`) and `baml run`. Configure a spawn with a `with` clause: `spawn with limit, token { … }`. Each value listed is a `baml.spawn.Modifier` that transforms the plan the spawn builds, left to right. `baml.sync.Semaphore.new(n)` caps concurrency (excess spawns queue; a running task takes a slot with `sem.with(fn)`), `baml.spawn.CancelToken.new()` makes a token: `tok.cancel()` cancels every task spawned `with tok`, and awaiting one throws `baml.panics.Cancelled` (catchable); `tok.is_cancelled()` checks it, and `CancelToken.any([a, b])` fires when any input fires (cancelling it doesn't cancel the inputs). `baml.spawn.Root.new()` detaches the task from its spawner's cancellation. Use it to parallelize LLM and HTTP calls. Tasks run in parallel even between awaits, so guard an object's own state with `baml.sync.atomic(self, () -> { ... })`, or several objects at once with `baml.sync.atomic([a, b], ...)` (re-entrant; only other `atomic` blocks on the same key are excluded, code outside them is not protected). `baml describe spawn` / `baml describe baml.sync` / `baml describe baml.future`.
- **Resource safety.** `defer { … }` runs a block at scope exit, LIFO, on *every* path (return / throw / panic / fall-through), like Go. A class method named `function cleanup(self) -> void` is a **finalizer**: it runs at most once per instance whether you call it, `defer` it, or the GC reclaims it.

## Example: resource safety + structured concurrency (defer, cleanup, error context, spawn options, futures, while-let)

```baml
class DbConn {
    log: string[],
    // `cleanup` is a magic method (recognized by name): runs at most once per
    // instance - whether called explicitly, deferred, or reclaimed by the GC.
    function cleanup(self) -> void {
        self.log.push("closed");
    }
}

function use_conn() -> string[] {
    let c = DbConn { log: [] };
    {
        defer { c.cleanup() } // deferred blocks run LIFO at scope exit,
        defer { c.log.push("commit") } // on every path (return / throw / fall-through)
        c.log.push("query")
    };
    c.log // ["query", "commit", "closed"]
}

function fail_a() -> string {
    throw baml.errors.Io {
        message: "disk full",
    };
}

function fail_b() -> string {
    throw baml.errors.InvalidArgument {
        message: "bad retry config",
    };
}

// `catch (e, ctx)` binds the error AND its baml.errors.Context; throwing while handling
// chains the new error onto the one being handled, so root_cause() walks to the origin.
function root_cause_demo() -> string {
    fail_a() catch (e, ctx) {
        baml.errors.Io => {
            fail_b() catch (e2, ctx2) {
                baml.errors.InvalidArgument => {
                    match (ctx2.root_cause().error) { // ctx.to_string() renders the full chain
                        let io: baml.errors.Io => io.message, // "disk full" - the original cause
                        _ => "unknown",
                    }
                },
            }
        },
    }
}

// spawn returns a Future; baml.future.all/all_settled/race/any combine many.
function concurrent_squares(xs: int[]) -> int {
    // all run concurrently
    let futures = xs.map((x) -> {
        spawn {
            x * x
        }
    });
    let squares = await baml.future.all(futures);
    squares.reduce((a, b) -> { a + b }, 0)
}

// The same shape parallelizes HTTP and LLM calls: results come back in order.
function fetch_all(urls: string[]) -> string[] {
    await baml.future.all(urls.map((u) -> {
        spawn {
            baml.http.fetch(u).text()
        }
    }))
}

// Each value after `with` is a `baml.spawn.Modifier`: a Semaphore caps concurrency (excess
// spawns queue), a CancelToken cancels cooperatively, a Root detaches from the spawner.
function rate_limited() -> int {
    let g = baml.sync.Semaphore.new(2);
    let a = spawn with g { 1 };
    let b = spawn with g { 2 };
    (await a) + (await b)
}

// Cancelling a token cancels its tasks; awaiting one throws baml.panics.Cancelled.
function cancel_demo() -> int {
    let tok = baml.spawn.CancelToken.new();
    let slow = spawn with tok {
        baml.sys.sleep(baml.time.Duration.from_seconds(60n));
        42
    };
    tok.cancel();
    (await slow) catch (e) {
        baml.panics.Cancelled => 0,
    }
}

// while-let drains an optional-returning source; the loop exits when the pattern fails.
function drain(stack: string[]) -> string {
    let out: string[] = [];
    while let item: string = stack.pop() {
        out.push(item);
    }
    out.join("")
}

test "resources + concurrency" {
    assert.equal(use_conn(), ["query", "commit", "closed"]);
    assert.equal(root_cause_demo(), "disk full");
    assert.equal(concurrent_squares([1, 2, 3]), 14);
    assert.equal(rate_limited(), 3);
    assert.equal(cancel_demo(), 0);
    assert.equal(drain(["a", "b", "c"]), "cba")
}
```
