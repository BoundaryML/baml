function unwind_then_defer_throw(events: baml.sync.Mutex<string[]>) -> void throws string {
    defer {
        events.with((ev) -> {
            ev.push("defer-ran");
        });
        throw "cleanup-err";
    }
    throw "orig-err";
}

function with_throwing_defer(
    events: baml.sync.Mutex<string[]>,
    f: once (mut int[]) -> void throws never,
) -> void throws string {
    own data = [1];
    defer {
        events.with((ev) -> {
            ev.push("with-defer:" + data.length().to_string());
        });
        throw "with-flush-failed";
    }
    f(mut data);
}

function pure_lend_throwing_defer(xs: int[], events: baml.sync.Mutex<string[]>) -> int lends { xs }
    throws string
{
    defer {
        events.with((ev) -> {
            ev.push("pure-lend-defer:" + xs.length().to_string());
        });
        throw "pure-lend-failed";
    }
    lend xs[0];
}

function run_case() -> string throws never {
    own events = baml.sync.Mutex.new<string[]>([]);

    // 1. defer throwing while unwinding preserves original error in `ctx.cause`.
    own c0 = {
        unwind_then_defer_throw(events);
        "no-throw"
    } catch (e, ctx) {
        borrow s: string => {
            own cause_str = match (ctx.cause) {
                borrow c: baml.errors.Context => match (c.error) {
                    borrow cs: string => cs,
                    _ => "non-string-cause",
                },
                _ => "no-cause",
            };
            s + "<-" + cause_str
        },
    };

    // 2. Callback defer throw caught by caller.
    own c1 = {
        with_throwing_defer(events, (x) -> {
            x.push(2);
        });
        "no-throw"
    } catch (e) {
        borrow s: string => "with1:" + s,
    };

    // 3. Second callback defer throw with inner catch.
    own c2 = {
        with_throwing_defer(events, (x) -> {
            x.push(2);
            x.push(3);
        });
        "no-throw"
    } catch (e) {
        borrow s: string => "with2:" + s,
    };

    // 4. Pure `lend` with throwing disjoint `defer` throws BEFORE returning lent ref.
    own nums = [10, 20, 30];
    own c3 = {
        borrow v = pure_lend_throwing_defer(nums, events);
        "got:" + v.to_string()
    } catch (e) {
        borrow s: string => "pure-lend:" + s,
    };

    events.with((ev) -> { ev.join(",") }) + "|" + c0 + "|" + c1 + "|" + c2 + "|" + c3
}

test "defer throw cause and lend cleanup catch" {
    assert.equal(
        run_case(),
        "defer-ran,with-defer:2,with-defer:3,pure-lend-defer:3|cleanup-err<-orig-err|with1:with-flush-failed|with2:with-flush-failed|pure-lend:pure-lend-failed",
    )
}
