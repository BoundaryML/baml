// docs:start excerpt-44
function read_two_documents_linear(first_path: string, second_path: string) -> string[] {
    own first = baml.fs.read(first_path);
    own second = baml.fs.read(second_path);
    [first, second]
}
// docs:end excerpt-44



// docs:start excerpt-45
function read_one_document_concurrently(first_path: string, second_path: string) -> string[] {
    own first_future = spawn { baml.fs.read(first_path) };
    own second = baml.fs.read(second_path);
    own first = await first_future;
    [first, second]
}
// docs:end excerpt-45



// docs:start excerpt-46
function read_two_documents(first_path: string, second_path: string) -> string[] {
    own first_future = spawn { baml.fs.read(first_path) };
    own second_future = spawn { baml.fs.read(second_path) };
    own first = await first_future;
    own second = await second_future;
    [first, second]
}
// docs:end excerpt-46



// docs:start excerpt-47
function read_two_documents_all(first_path: string, second_path: string) -> string[] {
    own first_future = spawn { baml.fs.read(first_path) };
    own second_future = spawn { baml.fs.read(second_path) };
    await baml.future.all([first_future, second_future])
}
// docs:end excerpt-47



function read_two_documents_named(first_path: string, second_path: string) -> string[] {
    own first_future = spawn `read ${first_path}` { baml.fs.read(first_path) };
    own second_future = spawn `read ${second_path}` { baml.fs.read(second_path) };
    await baml.future.all([first_future, second_future])
}


// docs:start excerpt-48
function simulate_read(path: string, delay_ms: int) -> string {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(delay_ms));
    `contents of ${path}`
}

function main() -> string[] {
    own notes_delay = int.random(100, 800);
    own outline_delay = int.random(100, 800);
// docs:start excerpt-49
    own notes_future = spawn `read notes.md (${notes_delay} ms)` { simulate_read("notes.md", notes_delay) };
// docs:end excerpt-49

    own outline_future = spawn `read outline.md (${outline_delay} ms)` { simulate_read("outline.md", outline_delay) };
    own notes = await notes_future;
    own outline = await outline_future;
    [notes, outline]
}
// docs:end excerpt-48



// docs:start excerpt-55
function read_documents_in_one_thread(first_path: string, second_path: string) -> string[] {
    own documents_future = spawn "read documents" {
        own first = baml.fs.read(first_path);
        own second = baml.fs.read(second_path);
        [first, second]
    };

    // Do other work while the documents are being read.

    await documents_future
}
// docs:end excerpt-55



// docs:start excerpt-50
function read_all_linear(paths: string[]) -> string[] {
    paths.map((path) -> {
        baml.fs.read(path)
    })
}
// docs:end excerpt-50



// docs:start excerpt-51
function read_all(paths: string[]) -> string[] {
    own futures = paths.map((path) -> {
        spawn `read ${path}` { baml.fs.read(path) }
    });
    await baml.future.all(futures)
}
// docs:end excerpt-51



// docs:start excerpt-52
function read_all_limited(paths: string[], at_once: int) -> string[] {
    own limit = baml.sync.Semaphore.new(at_once);
    own futures = paths.map((path) -> {
        spawn `read ${path}` with limit { baml.fs.read(path) }
    });
    await baml.future.all(futures)
}
// docs:end excerpt-52



// docs:start excerpt-54
class EmptyPathList {
    message: string,
}

function read_all_typed(paths: string[]) -> string[] throws EmptyPathList | _ {
    if (paths.length() == 0) {
        throw EmptyPathList { message: "Provide at least one path" };
    }
    own futures: baml.future.Future<string, _>[] = paths.map((path) -> {
        spawn `read ${path}` { baml.fs.read(path) }
    });
    await baml.future.all(futures)
}
// docs:end excerpt-54



// docs:start excerpt-56
class LookupFailed {
    key: string,
}

function lookup(key: string) -> string {
    if (key == "missing") {
        throw LookupFailed { key };
    }
    `value:${key}`
}

function handle_task_error() -> string {
    own lookup_future = spawn "missing lookup" { lookup("missing") };
    (await lookup_future) catch (e) {
        LookupFailed => `not found: ${e.key}`,
    }
}
// docs:end excerpt-56



// docs:start excerpt-53
function cancel_task() -> string {
    own read_future = spawn "slow read" {
        baml.sys.sleep(baml.time.Duration.from_seconds(60n));
        "finished"
    };
    own requested = read_future.cancel();
    (await read_future) catch (e) {
        baml.panics.Cancelled => {
            if (requested) {
                "cancelled"
            } else {
                "already cancelled"
            }
        },
    }
}
// docs:end excerpt-53



// docs:start excerpt-57
class Traced {}

implements<T, E> baml.spawn.Modifier<T, E> for Traced {
    function apply(self, plan: baml.spawn.Plan<T, E>) -> baml.spawn.Plan<T, E> throws never {
        own name = plan.name ?? "unnamed task";
        plan.wrap((body: () -> T throws E) -> T throws E {
            log.info(`${name} started`);
            defer { log.info(`${name} finished`); }
            body()
        })
    }
}

function read_all_traced(paths: string[]) -> string[] {
    own traced = Traced {};
    own futures = paths.map((path) -> {
        spawn `read ${path}` with traced { baml.fs.read(path) }
    });
    await baml.future.all(futures)
}
// docs:end excerpt-57



// docs:start excerpt-58
class Fallback<T> {
    value: T,
}

implements<T, E> baml.spawn.Modifier<T, E> for Fallback<T> {
    type Error = never

    function apply(self, plan: baml.spawn.Plan<T, E>) -> baml.spawn.Plan<T, never> throws never {
        plan.wrap((body: () -> T throws E) -> T throws never {
            body() catch (e) {
                _ => self.value,
            }
        })
    }
}

function read_or_empty(path: string) -> string {
    own empty = Fallback { value: "" };
    own read_future: baml.future.Future<string, never> = spawn with empty { baml.fs.read(path) };
    await read_future
}
// docs:end excerpt-58



// docs:start excerpt-59
class ProviderPool {
    limit: baml.sync.Semaphore,
    token: baml.spawn.CancelToken,
}

implements<T, E> baml.spawn.Modifier<T, E> for ProviderPool {
    function apply(self, plan: baml.spawn.Plan<T, E>) -> baml.spawn.Plan<T, E> throws never {
        plan.with(self.limit).with(self.token)
    }
}

function read_all_pooled(pool: ProviderPool, paths: string[]) -> string[] {
    own futures = paths.map((path) -> {
        spawn `read ${path}` with pool { baml.fs.read(path) }
    });
    await baml.future.all(futures)
}
// docs:end excerpt-59



// docs:start excerpt-60
function read_when_available(path: string) -> string {
    while (true) {
        own contents = {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(50));
            baml.fs.read(path)
        } catch (e) {
            baml.panics.Cancelled => throw e,
            unknown => null,
        };
        if (contents != null) {
            return contents;
        }
    }
}
// docs:end excerpt-60



function limited_tasks() -> int[] {
    own limit = baml.sync.Semaphore.new(1) catch (e) {
        baml.errors.InvalidArgument => baml.sys.panic("one is positive"),
    };
    // Holds the only slot, so both reads below wait in line.
    own holder = spawn "holder" with limit {
        baml.sys.sleep(baml.time.Duration.from_seconds(60n))
    };
    own first_future = spawn "limited first" with limit { 1 };
    own second_future = spawn "limited second" with limit { 2 };
    own queued = limit.queued_count();
    holder.cancel();
    own values = await baml.future.all([first_future, second_future]);
    [queued, values[0], values[1]]
}


test "concurrency behavior" {
    assert.equal(main(), ["contents of notes.md", "contents of outline.md"]);
    assert.equal(handle_task_error(), "not found: missing");
    assert.equal(cancel_task(), "cancelled");
    assert.equal(limited_tasks(), [2, 1, 2]);
}
