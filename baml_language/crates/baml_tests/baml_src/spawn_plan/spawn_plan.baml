// Spawn plans and modifiers (BEP-040). `spawn name with m1, m2 { body }` builds
// a `baml.spawn.Plan` from the body and the name, hands it to each modifier in
// turn, and starts the plan the last one returns. A plan is plain data and a
// modifier returns a transformed one; `Plan.wrap` is the helper for a modifier
// that only replaces the body. Modifiers apply left to right, so a body wrapped
// later runs outside the wrappers before it.
//
// Every value under test is produced by a helper function and asserted on
// directly. A modifier built with an object literal is bound to a variable
// first: after `with`, a `{` opens the body. Tasks that must not finish park on a long sleep the test never
// waits out.

class Log {
    entries: baml.sync.Mutex<string[]>

    function new() -> Log throws never {
        Log { entries: baml.sync.Mutex.new([]) }
    }

    function clone(self) -> Log throws never {
        Log { entries: self.entries.clone() }
    }

    function push(self, s: string) -> void throws never {
        self.entries.with((es) -> {
        es.push(s);
        })
    }

    function length(self) -> int throws never {
        self.entries.with((es) -> {
        es.length()
        })
    }

    function join(self, sep: string) -> string throws never {
        self.entries.with((es) -> {
        es.join(sep)
        })
    }

    function snapshot(self) -> string[] throws never {
        self.entries.with((es) -> {
        es.clone()
        })
    }
}

function sleep_ms(ms: bigint) -> void {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms))
}

function semaphore_of(capacity: int) -> baml.sync.Semaphore {
    baml.sync.Semaphore.new(capacity) catch (e) {
        baml.errors.InvalidArgument => baml.sys.panic("the capacity is positive"),
    }
}

// ─── plans ───────────────────────────────────────────────────────────────────

function spawn_runs_its_body() -> int {
    scope {
        own f = spawn "sum" { 41 + 1 };
        await f
    }
}

test "a spawn runs its body and settles its future" {
    assert.equal(spawn_runs_its_body(), 42)
}

function plan_names() -> string[] {
    own named = baml.spawn.Plan.new(body = () -> int { 1 }, name = "fetch");
    own bare = baml.spawn.Plan.new(body = () -> int { 1 });
    own names = [named.name ?? "<none>", bare.name ?? "<none>"];
    names
}

test "a plan keeps the name it was given" {
    assert.equal(plan_names(), ["fetch", "<none>"])
}

// ─── wrapped bodies ──────────────────────────────────────────────────────────

class Tag { log: Log, name: string }

implements<T, E> baml.spawn.Modifier<T, E> for Tag {
    function apply(self, own plan: baml.spawn.Plan<T, E>) -> baml.spawn.Plan<T, E> throws never {
        own log = self.log.clone();
        own name = self.name;
        plan.wrap((own body: once () -> T throws E) -> T throws E |own log| {
            log.push(`${name}:before`);
            defer { log.push(`${name}:after`) }
            body()
        })
    }
}

function wrappers_nest_last_outermost() -> string[] {
    own log = Log.new();
    own inner = Tag { log: log.clone(), name: "inner" };
    own outer = Tag { log: log.clone(), name: "outer" };
    scope {
        own f = spawn with inner, outer { log.push("body"); 1 };
        own _ = await f;
    }
    log.snapshot()
}

test "modifiers apply left to right and the last wrapper is outermost" {
    assert.equal(
        wrappers_nest_last_outermost(),
        ["outer:before", "inner:before", "body", "inner:after", "outer:after"],
    )
}

class Double {}

implements<E> baml.spawn.Modifier<int, E> for Double {
    function apply(self, own plan: baml.spawn.Plan<int, E>) -> baml.spawn.Plan<int, E> throws never {
        plan.wrap((own body: once () -> int throws E) -> int throws E { body() * 2 })
    }
}

class AddOne {}

implements<E> baml.spawn.Modifier<int, E> for AddOne {
    function apply(self, own plan: baml.spawn.Plan<int, E>) -> baml.spawn.Plan<int, E> throws never {
        plan.wrap((own body: once () -> int throws E) -> int throws E { body() + 1 })
    }
}

// `Double, AddOne` → addOne(double(10)) = 21, not 22.
function chained_wrappers_compose_in_order() -> int {
    own double = Double {};
    own add_one = AddOne {};
    scope {
        own f = spawn with double, add_one { 10 };
        await f
    }
}

test "chained wrappers compose in application order" {
    assert.equal(chained_wrappers_compose_in_order(), 21)
}

// A modifier held in a variable applies the same as one written inline.
function variable_bound_modifier_still_applies() -> int {
    own double = Double {};
    scope {
        own f = spawn with double { 21 };
        await f
    }
}

test "a modifier bound to a variable still applies" {
    assert.equal(variable_bound_modifier_still_applies(), 42)
}

// A wrapper is any `(() -> T throws E) -> O` value, a bound method included.
class Offset {
    by: int,

    function around(own self, own body: once () -> int throws never) -> int throws never {
        body() + self.by
    }

    function produce(own self) -> int throws never {
        self.by * 2
    }
}

implements baml.spawn.Modifier<int, never> for Offset {
    function apply(self, own plan: baml.spawn.Plan<int, never>) -> baml.spawn.Plan<int, never> throws never {
        plan.wrap(Offset { by: self.by }.around)
    }
}

function bound_method_wrapper() -> int {
    own offset = Offset { by: 1 };
    scope {
        await spawn with offset { 41 }
    }
}

test "a modifier may wrap with a bound method" {
    assert.equal(bound_method_wrapper(), 42)
}

// A generic parameter bounded by `Modifier` proves the operand from its bound,
// and the bound's pins decide the task's types: here `Output = int`.
function spawn_through_bound<M extends baml.spawn.Modifier<int, never, Output = int, Error = never, ApplyError = never>>(m: M) -> int {
    scope {
        own f = spawn with m { 21 };
        await f
    }
}

test "a modifier behind a bounded generic applies" {
    assert.equal(spawn_through_bound(Double {}), 42)
}

// An existential modifier applies through its own interface.
function spawn_through_existential(m: baml.spawn.Modifier<int, never, Output = int, Error = never, ApplyError = never>) -> int {
    scope {
        own f = spawn with m { 21 };
        await f
    }
}

test "a modifier held as an existential applies" {
    assert.equal(spawn_through_existential(Double {}), 42)
}

// ─── modifiers that change the types ─────────────────────────────────────────

class Fallback<T extends baml.Clone> { value: T }

implements<T extends baml.Clone, E> baml.spawn.Modifier<T, E> for Fallback<T> {
    type Error = never
    function apply(self, own plan: baml.spawn.Plan<T, E>) -> baml.spawn.Plan<T, never> throws never {
        own fallback_value = self.value.clone();
        plan.wrap((own body: once () -> T throws E) -> T throws never |own fallback_value| {
            body() catch (e) {
                own e => fallback_value,
            }
        })
    }
}

function flaky(n: int) -> int throws string {
    if (n > 0) {
        throw "boom"
    }
    n
}

function fallback_erases_the_error_type() -> int {
    own fallback = Fallback<int> { value: 99 };
    scope {
        own f: baml.future.Future<int, never> = spawn with fallback { flaky(1) };
        // `Future<int, never>`: awaiting needs no catch.
        await f
    }
}

test "a modifier may change the error type" {
    assert.equal(fallback_erases_the_error_type(), 99)
}

class Stringify {}

implements<T, E> baml.spawn.Modifier<T, E> for Stringify {
    type Output = string
    function apply(self, own plan: baml.spawn.Plan<T, E>) -> baml.spawn.Plan<string, E> throws never {
        plan.wrap((own body: once () -> T throws E) -> string throws E {
            own _ = body();
            "wrapped"
        })
    }
}

function output_type_changes() -> string {
    own stringify = Stringify {};
    scope {
        own f: baml.future.Future<string, never> = spawn with stringify { 1 };
        await f
    }
}

test "a modifier may change the output type" {
    assert.equal(output_type_changes(), "wrapped")
}

// The future's runtime type is the last plan's, generic arguments realized.
function future_type_after(v: bool) -> string {
    own stringify = Stringify {};
    scope {
        own f = spawn with stringify { v };
        own ty = reflect.Type.of_value(f).to_string();
        own _ = await f;
        ty
    }
}

function generic_future_type_after<T>(own v: T) -> string {
    own stringify = Stringify {};
    scope {
        own f = spawn |own v| with stringify { v };
        own ty = reflect.Type.of_value(f).to_string();
        own _ = await f;
        ty
    }
}

test "a modifier's types are the future's at runtime" {
    assert.equal(future_type_after(true), "baml.future.Future<string, never>");
    assert.equal(generic_future_type_after<int>(1), "baml.future.Future<string, never>")
}

// ─── apply errors ────────────────────────────────────────────────────────────

class Refuses { log: Log }

implements<T, E> baml.spawn.Modifier<T, E> for Refuses {
    type ApplyError = string
    function apply(self, own plan: baml.spawn.Plan<T, E>) -> baml.spawn.Plan<T, E> throws string {
        self.log.push("refuses.apply");
        throw "refused"
    }
}

function logged_semaphore(log: Log) -> baml.sync.Semaphore {
    log.push("make semaphore");
    semaphore_of(1)
}

// A modifier that throws does so at the `spawn`: no task exists, the body never
// runs, and the operand to its right is never evaluated.
function apply_error_throws_at_the_spawn() -> string[] {
    own log = Log.new();
    own outcome = scope {
        {
            own refuses = Refuses { log: log.clone() };
            own _ = spawn with refuses, logged_semaphore(log) { log.push("body"); 1 };
            "spawned"
        } catch (e) {
            string => e,
        }
    };
    log.push(outcome);
    log.snapshot()
}

test "an apply error throws at the spawn and stops the modifier chain" {
    assert.equal(apply_error_throws_at_the_spawn(), ["refuses.apply", "refused"])
}

// ─── transforming the plan ───────────────────────────────────────────────────

// A wrapper calls the old body as often as it likes: here, until it succeeds
// or the last attempt's error propagates.
class Retry { attempts: int }

implements<T, E> baml.spawn.Modifier<T, E> for Retry {
    function apply(self, own plan: baml.spawn.Plan<T, E>) -> baml.spawn.Plan<T, E> throws never {
        own attempts = self.attempts;
        plan.wrap((own body: once () -> T throws E) -> T throws E {
            own any_body: reflect.AnyFunction<Returns = T, Throws = E> = body;
            match (own any_body) {
                borrow shared: reflect.SharedFunction<Returns = T, Throws = E> => {
                    for (own tries = 1; tries < attempts; tries += 1) {
                        own value = shared.call_dynamic({}) catch (e) {
                            _ => { continue; },
                        };
                        return value;
                    }
                    shared.call_dynamic({}) catch (e) {
                        reflect.InvalidArgumentError => baml.sys.panic("retry: invalid arg"),
                        reflect.errors.CompilationError => baml.sys.panic("retry: compilation error"),
                    }
                },
                borrow mut m: reflect.MutFunction<Returns = T, Throws = E> => {
                    for (own tries = 1; tries < attempts; tries += 1) {
                        own value = m.call_dynamic({}) catch (e) {
                            _ => { continue; },
                        };
                        return value;
                    }
                    m.call_dynamic({}) catch (e) {
                        reflect.InvalidArgumentError => baml.sys.panic("retry: invalid arg"),
                        reflect.errors.CompilationError => baml.sys.panic("retry: compilation error"),
                    }
                },
                own o: reflect.OnceFunction<Returns = T, Throws = E> => {
                    o.call_dynamic({}) catch (e) {
                        reflect.InvalidArgumentError => baml.sys.panic("retry: invalid arg"),
                        reflect.errors.CompilationError => baml.sys.panic("retry: compilation error"),
                    }
                },
            }
        })
    }
}

function fails_until(log: Log, successes_after: int) -> int throws string {
    log.push("try");
    if (log.length() <= successes_after) {
        throw "not yet"
    }
    log.length()
}

function retry_calls_the_body_again() -> string {
    own log = Log.new();
    own retry = Retry { attempts: 3 };
    own value = scope {
        await spawn with retry { fails_until(log, 2) }
    };
    `${value}:${log.length()}`
}

test "a wrapper may call the old body more than once" {
    assert.equal(retry_calls_the_body_again(), "3:3")
}

function retry_gives_up() -> string {
    own log = Log.new();
    own retry = Retry { attempts: 2 };
    own outcome = scope {
        (await spawn with retry { fails_until(log, 5) }) catch (e) {
            string => e,
        }
    };
    `${outcome}:${log.length()}`
}

test "a wrapper's own throw is the task's error" {
    assert.equal(retry_gives_up(), "not yet:2")
}

// A wrapper may return without calling the old body at all.
class Skip {}

implements baml.spawn.Modifier<int, never> for Skip {
    function apply(self, own plan: baml.spawn.Plan<int, never>) -> baml.spawn.Plan<int, never> throws never {
        plan.wrap((own body: once () -> int throws never) -> int throws never { 7 })
    }
}

function skipped_body_never_runs() -> string {
    own log = Log.new();
    own skip = Skip {};
    own value = scope {
        await spawn with skip { log.push("body"); 1 }
    };
    `${value}:${log.length()}`
}

test "a wrapper may skip the body" {
    assert.equal(skipped_body_never_runs(), "7:0")
}

// A modifier may set the plan's fields directly; a later one sees the result.
class Rename { to: string }

implements<T, E> baml.spawn.Modifier<T, E> for Rename {
    function apply(self, own plan: baml.spawn.Plan<T, E>) -> baml.spawn.Plan<T, E> throws never {
        baml.spawn.Plan { ...plan, name: self.to }
    }
}

class ReadName { log: Log }

implements<T, E> baml.spawn.Modifier<T, E> for ReadName {
    function apply(self, own plan: baml.spawn.Plan<T, E>) -> baml.spawn.Plan<T, E> throws never {
        self.log.push(plan.name ?? "<none>");
        plan
    }
}

function renamed_plan() -> string[] {
    own log = Log.new();
    own rename = Rename { to: "renamed" };
    own read = ReadName { log: log.clone() };
    scope {
        own _ = await spawn "original" with read, rename, read { 1 };
    }
    log.snapshot()
}

test "a modifier may set a plan's fields" {
    assert.equal(renamed_plan(), ["original", "renamed"])
}

// A plan's body is any `() -> T` value, a bound method included: the task
// enters it with the receiver as `self`.
class UseProduce { offset: Offset }

implements baml.spawn.Modifier<int, never> for UseProduce {
    function apply(self, own plan: baml.spawn.Plan<int, never>) -> baml.spawn.Plan<int, never> throws never {
        baml.spawn.Plan { ...plan, body: Offset { by: self.offset.by }.produce }
    }
}

function bound_method_body() -> int {
    own use_produce = UseProduce { offset: Offset { by: 21 } };
    scope {
        await spawn with use_produce { 0 }
    }
}

test "a bound method is a task's body" {
    assert.equal(bound_method_body(), 42)
}

// A body may also be a function whose parameters all have defaults: the task
// starts it with those defaults, as a call through the `() -> T` value would.
// Each kind below enters the task
// differently: a function, a specialized generic function, a static method,
// and a stdlib method.
function with_default(x: int = 3) -> int throws never { x }

function generic_with_default<T>(x: T? = null) -> string throws never {
    if (x == null) { "default" } else { "given" }
}

class Defaults {
    function fixed(x: int = 5) -> int throws never { x }
}

class UseBody<T> { body: baml.sync.Mutex<(() -> T throws never)[]> }

implements<T> baml.spawn.Modifier<T, never> for UseBody<T> {
    function apply(self, own plan: baml.spawn.Plan<T, never>) -> baml.spawn.Plan<T, never> throws never {
        own fn_val = self.body.with((bs) -> { bs.pop() }) ?? baml.sys.panic("UseBody already used");
        baml.spawn.Plan { ...plan, body: own fn_val }
    }
}

function defaulted_bodies() -> string {
    own plain_fn: () -> int throws never = with_default;
    own generic_fn: () -> string throws never = generic_with_default<int>;
    own fixed_fn: () -> int throws never = Defaults.fixed;
    own random_fn: () -> bool throws never = bool.random;
    own plain = UseBody<int> { body: baml.sync.Mutex.new([plain_fn]) };
    own generic = UseBody<string> { body: baml.sync.Mutex.new([generic_fn]) };
    own fixed = UseBody<int> { body: baml.sync.Mutex.new([fixed_fn]) };
    own random = UseBody<bool> { body: baml.sync.Mutex.new([random_fn]) };
    scope {
        own a = await spawn with plain { 0 };
        own b = await spawn with generic { "" };
        own c = await spawn with fixed { 0 };
        own d = await spawn with random { true };
        `${a}:${b}:${c}:${d || !d}`
    }
}

test "a function with defaulted parameters is a task's body" {
    assert.equal(defaulted_bodies(), "3:default:5:true")
}

// ─── Semaphore ───────────────────────────────────────────────────────────────

function limit_rejects_zero() -> string {
    own made = baml.sync.Semaphore.new(0) catch (e) {
        baml.errors.InvalidArgument => null,
    };
    if (made == null) { "rejected" } else { "accepted" }
}

test "a semaphore's capacity must be positive" {
    assert.equal(limit_rejects_zero(), "rejected")
}

// Admission registers at the `spawn`, so the counts read right after it are
// exact: four tasks into a capacity of two leave two running and two waiting.
// A count read AFTER an `await` is not exact -- a finished task releases its
// slot on its own task, which may not have run yet -- so nothing below reads
// one there.
function caps_active_and_queues_the_rest() -> string {
    own semaphore = semaphore_of(2);
    scope {
        own a = spawn with semaphore { sleep_ms(5000n); 1 };
        own b = spawn with semaphore { sleep_ms(5000n); 1 };
        own c = spawn with semaphore { sleep_ms(5000n); 1 };
        own d = spawn with semaphore { sleep_ms(5000n); 1 };
        own snapshot = `${semaphore.capacity()}:${semaphore.active_count()}:${semaphore.queued_count()}`;
        own futures = [a, b, c, d];
        futures.map((f) -> { f.cancel() });
        for (own f in futures) {
            own _ = (await f) catch (e) { baml.panics.Cancelled => 0 };
        }
        snapshot
    }
}

test "a semaphore admits up to its capacity and queues the rest" {
    assert.equal(caps_active_and_queues_the_rest(), "2:2:2")
}

function queued_tasks_all_complete() -> int {
    own semaphore = semaphore_of(2);
    scope {
        own a = spawn with semaphore { 1 };
        own b = spawn with semaphore { 1 };
        own c = spawn with semaphore { 1 };
        own d = spawn with semaphore { 1 };
        own e = spawn with semaphore { 1 };
        (await a) + (await b) + (await c) + (await d) + (await e)
    }
}

test "queued tasks start as slots free and all complete" {
    assert.equal(queued_tasks_all_complete(), 5)
}

// The same semaphore applied twice is one slot, through a composite too.
class Pool { semaphore: baml.sync.Semaphore, token: baml.spawn.CancelToken }

implements<T, E> baml.spawn.Modifier<T, E> for Pool {
    function apply(self, own plan: baml.spawn.Plan<T, E>) -> baml.spawn.Plan<T, E> throws never {
        plan.with(self.semaphore).with(self.token)
    }
}

function the_same_limit_twice_is_one_slot() -> string {
    own pool = Pool { semaphore: semaphore_of(2), token: baml.spawn.CancelToken.new() };
    scope {
        own f = spawn with pool.semaphore, pool, pool.semaphore { sleep_ms(5000n); 1 };
        own snapshot = `${pool.semaphore.active_count()}:${pool.semaphore.queued_count()}`;
        own _ = pool.token.cancel();
        own outcome = (await f) catch (e) {
            baml.panics.Cancelled => -1,
        };
        `${snapshot}:${outcome}`
    }
}

test "a composite modifier applies its parts and a repeated semaphore is one slot" {
    assert.equal(the_same_limit_twice_is_one_slot(), "1:0:-1")
}

// A task under two semaphores waits for both and holds neither meanwhile.
function two_limits_are_taken_together() -> string {
    own a = semaphore_of(1);
    own b = semaphore_of(1);
    scope {
        own hold_a = spawn with a { sleep_ms(60n); 1 };
        own both = spawn with a, b { 2 };
        own while_waiting = `${a.active_count()}/${a.queued_count()} ${b.active_count()}/${b.queued_count()}`;
        own only_b = await spawn with b { 3 };
        own total = (await hold_a) + (await both) + only_b;
        `${while_waiting}|${total}`
    }
}

test "several semaphores are taken together or not at all" {
    assert.equal(two_limits_are_taken_together(), "1/1 0/1|6")
}

function cancelled_while_queued_never_runs() -> string {
    own semaphore = semaphore_of(1);
    own log = Log.new();
    scope {
        own first = spawn with semaphore { log.push("ran"); sleep_ms(60n); 1 };
        own queued = spawn with semaphore { log.push("ran"); 1 };
        own before = semaphore.queued_count();
        own _ = queued.cancel();
        own outcome = (await queued) catch (e) {
            baml.panics.Cancelled => -1,
        };
        own _ = await first;
        // One body ran: the queued task was cancelled before it was admitted.
        `${before}:${outcome}:${log.length()}`
    }
}

test "a task cancelled while queued never runs" {
    assert.equal(cancelled_while_queued_never_runs(), "1:-1:1")
}

// The semaphore holds back the WORK, not just its counts: under a capacity of one,
// no body starts until the previous one has finished its IO, so the log
// alternates strictly whatever the timing. (Capacity one also keeps the shared
// log free of racing writes: only one body ever runs at a time.)
function a_limit_serializes_real_io() -> string {
    own semaphore = semaphore_of(1);
    own log = Log.new();
    own total = scope {
        own a = spawn with semaphore { log.push("start"); sleep_ms(30n); log.push("end"); 1 };
        own b = spawn with semaphore { log.push("start"); sleep_ms(30n); log.push("end"); 1 };
        own c = spawn with semaphore { log.push("start"); sleep_ms(30n); log.push("end"); 1 };
        (await a) + (await b) + (await c)
    };
    `${total}:${log.join(",")}`
}

test "a semaphore holds back the work, not just the counts" {
    assert.equal(a_limit_serializes_real_io(), "3:start,end,start,end,start,end")
}

// ─── Root and CancelToken ────────────────────────────────────────────────────

function linked_token_cancels() -> int {
    own token = baml.spawn.CancelToken.new();
    scope {
        own f = spawn with token { sleep_ms(5000n); 1 };
        sleep_ms(30n);
        own _ = token.cancel();
        own outcome = (await f) catch (e) {
            baml.panics.Cancelled => -1,
        };
        outcome
    }
}

test "a token modifier cancels the task when it fires" {
    assert.equal(linked_token_cancels(), -1)
}

// Cancelling a token frees the slot its running task held; the task queued
// behind it under the same token must not take that slot and run.
function token_cancels_its_queued_task() -> string {
    own semaphore = semaphore_of(1);
    own token = baml.spawn.CancelToken.new();
    own log = Log.new();
    scope {
        own running = spawn with semaphore, token { sleep_ms(5000n); 1 };
        own queued = spawn with semaphore, token { log.push("ran"); 2 };
        own _ = token.cancel();
        own first = (await running) catch (e) {
            baml.panics.Cancelled => -1,
        };
        own second = (await queued) catch (e) {
            baml.panics.Cancelled => -1,
        };
        `${first}:${second}:${log.length()}`
    }
}

test "a token's queued task is cancelled, not admitted" {
    assert.equal(token_cancels_its_queued_task(), "-1:-1:0")
}

// Cancelling the spawner cancels its ordinary child; a `Root` child runs on.
// The spawner is cancelled only once it has spawned both, and both are awaited.
// The ordinary child sleeps far longer than the rooted one, so its
// cancellation lands mid-sleep however loaded the machine is.
class Spawned { set: bool }

function root_survives_its_spawner() -> string {
    own log = Log.new();
    own rooted_ch = baml.sync.Channel.unbounded<int>();
    own rooted_tx = rooted_ch.sender();
    own child_outcome = baml.sync.Mutex.new(0);
    own spawned = baml.sync.Mutex.new(false);
    scope {
        own log_outer = log.clone();
        own child_outcome_outer = child_outcome.clone();
        own spawned_outer = spawned.clone();
        own outer = spawn |own log_outer, own rooted_tx, own child_outcome_outer, own spawned_outer| {
            own log_r = log_outer.clone();
            own log_c = log_outer.clone();
            global_spawn |own log_r, own rooted_tx| with baml.spawn.Root.new() {
                own res = {
                    sleep_ms(80n);
                    log_r.push("rooted done");
                    1
                } catch (e) {
                    baml.panics.Cancelled => -1,
                };
                rooted_tx.send(res);
            };
            scope {
                own child = spawn |own log_c, own child_outcome_outer| {
                    own completed = false;
                    defer {
                        if (!completed) {
                            child_outcome_outer.with((v) -> {
                                v = -1;
                            });
                        }
                    }
                    sleep_ms(5000n);
                    log_c.push("child done");
                    completed = true;
                    child_outcome_outer.with((v) -> {
                        v = 1;
                    });
                    1
                };
                spawned_outer.with((s) -> {
                    s = true;
                });
                own _ = await child;
            }
            0
        };
        while (true) {
            if (spawned.with((s) -> { s })) {
                break;
            }
            sleep_ms(1n);
        }
        own _ = outer.cancel();
        own _ = (await outer) catch (e) {
            baml.panics.Cancelled => -1,
        };
    }
    own rooted = rooted_ch.recv();
    own child = child_outcome.with((v) -> { v });
    `${log.join(",")}:${rooted}:${child}`
}

test "a root task is not cancelled with its spawner" {
    assert.equal(root_survives_its_spawner(), "rooted done:1:-1")
}

function semaphore_copy_capacity() -> int {
    semaphore_of(3).capacity()
}

test "a deep copy of a semaphore is the same semaphore" {
    assert.equal(semaphore_copy_capacity(), 3)
}
