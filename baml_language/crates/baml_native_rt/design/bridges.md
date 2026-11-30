# Bridges: calling compiled BAML from Python, Node and Rust

A bridge lets a program in another language call a BAML function and get a typed result back. This note says how that works when BAML is compiled to machine code. The blocks marked "in outline" are pseudocode: they show who calls what, not exact signatures.

Status, on branch `antoniosarosi/native-bridges-poc`:

| Part | State |
|---|---|
| The compiled program as a shared library, with C functions to call it | Built, behind the runtime feature `host-lib` |
| A support library per language | Built: `baml_native_host` (Rust), `baml_native_python` (pyo3), `baml_native_node` (Node-API) |
| Bindings for the type-shapes fixture, in all three languages | Built by hand, in the shape today's generators emit. The generators are not changed |
| HTTP and TLS from inside the library (`baml.http`) | Built |
| Generators, LLM functions, generics, streaming, cancellation, calls from BAML into the host | Next |

## The decision

**Results are copied.** When a call returns, its result is copied once, straight from BAML memory, into an ordinary host object: a pydantic model, an instance of the generated TypeScript class, a Rust struct. There is no protobuf and no other wire format in between.

User code never holds a reference into BAML memory. That idea, and why it waits, is in [ideas/host-handles-and-refs.md](ideas/host-handles-and-refs.md).

There are three ways to cross a C boundary. This design is the third:

| Style | What crosses | For BAML |
|---|---|---|
| Message | One call carrying a serialized blob (today's bridges, protobuf) | Two conversions per value: BAML to bytes, bytes to host object |
| Struct | A C struct per type | BAML objects are not C structs, and the collector moves them |
| **Handle** | A token for an object that stays inside the runtime, and functions to read it (as CPython's C API, JNI, SQLite) | One conversion: read the object where it is, build the host object |

Handles are used only inside the bindings.

## The picture

```
 ┌─ your process ────────────────────────────────────────────────────────────┐
 │                                                                           │
 │  your code            r = await greet(person)        unchanged            │
 │      │                                                                    │
 │  bindings             today's generated classes and functions             │
 │      │                                                                    │
 │  support library      one per language: joins the event loop,             │
 │      │                copies values in and out                            │
 │      │                                                                    │
 │  core                 baml_native_host: Library, Session, BamlValue       │
 │      │                                                                    │
 │ ─────┼──── C functions: baml_lib_* ───────────────────────────────────────│
 │      ▼                                                                    │
 │  libprogram.dylib     your BAML, compiled, and the Rust runtime           │
 │                                                                           │
 └───────────────────────────────────────────────────────────────────────────┘
```

What the user writes does not change:

```python
o = Outer(inner=Inner(value=9))          # a pydantic model
r = await round_trip_outer(o)            # a pydantic model
```

```ts
const o = new Outer({ inner: new Inner({ value: 9 }) });
const r = await round_trip_outer(o);
```

```rust
let o = Outer { inner: Inner { value: 9 } };
let r = round_trip_outer(&o).await?;
```

## What is in the `.dylib`

`native_pack --lib <source dir> <out.dylib>` compiles a BAML program into one shared library:

```
 libprogram.dylib
 ┌───────────────────────────────────────────────────────────────────────┐
 │ C functions            baml_lib_*: the only way in                    │
 ├───────────────────────────────────────────────────────────────────────┤
 │ your BAML, compiled    machine code, one C entry per exported function│
 │ export table           names, numbers, types, one interface hash      │
 ├───────────────────────────────────────────────────────────────────────┤
 │ the Rust runtime                                                      │
 │   scheduler            tasks: each call runs as a task on its own     │
 │                        stack, and can pause there                     │
 │   heap and collector   BAML objects; the collector moves them         │
 │   handle table         the objects the host is holding                │
 │   I/O thread           network, files, environment (Tokio)            │
 └───────────────────────────────────────────────────────────────────────┘
```

What it does **not** have:

- **No `main`.** The host program owns the process.
- **No thread that runs BAML.** BAML code runs only when the host calls `baml_lib_turn()`, on the host's thread.
- **One thread of its own, for I/O.** It never runs BAML. When a reply arrives it calls the host's `wake` function: "give me a turn".

The library is 1.56 MB, or 4.55 MB when the program calls `baml.http` (then the runtime with HTTP and TLS is linked).

Where the code is:

| Piece | Where | What it is |
|---|---|---|
| Library form | `baml_compiler2_native`: `native_pack --lib`, `link.rs` | A `.dylib` linked against the runtime built without `main` (feature `host-lib`) |
| Export entry | `codegen/host.rs` | Per exported function, an entry with the C convention: reads the arguments, calls the function under a catch-all, returns the result or what was thrown |
| Host shim | `codegen/host.rs` | Compiled code every host-started task begins in, so no Rust frame sits under a paused task |
| Export table, the interface | `codegen/host.rs`, `interface.rs` | Numbers, names, types and the hash, as data |
| The turn | `baml_native_rt/src/sched/host.rs` | The scheduler's loop, returning where an executable would sleep |
| Values, checks, handles | `sched/host/values.rs`, `types.rs`, `table.rs` | Reads, builds, the type check, the handle table |

## A turn

A call does not return its result. It **starts**, and it finishes in some later **turn**.

> **A turn** is one call of `baml_lib_turn()`. The library runs every task that can run, on the caller's thread, until each one has finished or is waiting. Then it reports what finished and returns. Between turns, no BAML runs.

In outline, inside the library:

```
turn():
    make runnable: tasks the I/O thread finished something for, tasks whose timer is due
    while some task can run:
        switch to its stack; run it until it finishes or waits     (I/O, a timer, another task)
    for each call that ended:          on_done(call, status, value)
    for each failure nobody awaits:    on_unhandled(call, error)
    return the time until the next BAML timer, or "none"           (a turn never sleeps)
```

And the host's side. Every bridge is this loop, written for its language:

```
id = call_start(function, arguments)     # queues a task; runs nothing
loop:
    next = turn()                        # BAML runs here, on this thread
    if on_done reported id: break
    wait until wake() is called or `next` has passed
```

In Python and Node the last line is "return to the event loop". The loop calls back when the socket or timer fires, so the host's thread is free while BAML waits.

Three calls, over time:

```
 add(1, 2)        host        start ─ turn ─ done
                  BAML                [run]

 nap(50 ms)       host        start ─ turn ──── 50 ms, free ──── turn ─ done
                  BAML                [run, sleeps]              [resumes]

 http_get(url)    host        start ─ turn ──── free ─────────── turn ─ done
                  BAML                [run, sends]               [resumes]
                  I/O thread               [request ...... reply] └─ wake()
```

How a call can end, as `on_done` says:

| Status | Meaning | Value |
|---|---|---|
| 0 returned | The function returned | Its result |
| 1 threw | It threw, and nothing caught it | What it threw |
| 2 stuck | It can never finish: nothing can run, no timer is set, no I/O can complete | `null` |
| 3 panicked | A `baml.panics` error reached the top, `baml.panics.Exit` included | The panic |

Rules:

- `on_done` and `on_unhandled` are called inside `turn()`, on the caller's thread, after the tasks have run. `wake` may come from any thread. A callback must not call into the library.
- A task the call spawned that fails, with nothing awaiting it, is reported through `on_unhandled` when the last task of its call has ended.
- `baml.panics.Exit` does not end the host's process. Two things in BAML code still can; see the limits.

## Values and handles

A value is two words, `{tag, payload}`, the same 16 bytes a heap slot holds.

| What | Tag | Payload |
|---|---|---|
| `int`, `float`, `bool`, `null` | As in memory, for example `INT` = 2 | The value itself |
| Any object (string, instance, array, map, enum value) | Its real tag, with bit 61 set | A **handle** |

A handle is a slot in a table inside the library. The collector moves objects, so the host cannot keep an address. It keeps the slot, and the collector rewrites the slot when the object moves.

```
 bindings ──▶ handle slot ──▶ Person       the slot is rewritten when Person moves
```

Reading a result, in outline, for `class Person { name string  age int }`:

```
(tag, h) = the value on_done gave          # tag says INSTANCE, h is a handle
name = field_get(h, 0)                     # an object: a new handle
age  = field_get(h, 1)                     # an int: the value itself
n = string_len(name); string_copy(name, buffer, n)
handle_free(name); handle_free(h)
→ Person(name = buffer, age = age)         # an ordinary host object; BAML memory is not referenced
```

Building the same `Person` as an argument:

```
name = string_new("Ada")                   # a handle
p    = instance_new(PERSON, [name, int 36])     # each field checked against its declared type
id   = call_start(GREET, [p])                   # each argument checked against its parameter
handle_free(name); handle_free(p)
```

Compiled code trusts static types, so the library checks everything the host hands in:

- **Where:** each argument in `call_start`, each field in `instance_new`.
- **How:** deep, against the type the compiler recorded. An instance is checked by its class alone, because its fields were checked when it was made.
- **Arrays and maps are accepted once.** One array placed in an `int[]` field and in an `(int | string)[]` field could be written through one and read through the other.
- **A mismatch is refused**, nothing is stored, and `baml_lib_last_error` says why.

Inside the library, every build function checks all its inputs, allocates once, and only then turns handles into addresses: an allocation can move every object.

## The C functions

In `baml_native_rt/src/sched/host.rs` and `src/sched/host/`. The library exports these and nothing else.

| Function | Does | May collect |
|---|---|---|
| `baml_lib_abi_version()` | The version of this interface (2) | no |
| `baml_lib_init(callbacks)` | Builds the scheduler, the handle table and the interface. `callbacks` holds `on_done`, `on_unhandled`, `wake` | no |
| `baml_lib_find(name, len)` | The number of an exported function, or -1 | no |
| `baml_lib_export_count()`, `baml_lib_export_info(...)` | Per export: arity, signature hash, signature text | no |
| `baml_lib_interface_hash()` | One hash for the whole exported interface | no |
| `baml_lib_interface_json(buf, cap)` | The interface as JSON | no |
| `baml_lib_call_start(fn, args, n)` | Checks the arguments, queues a task for the call; returns the call id, or 0 | yes |
| `baml_lib_turn()` | Runs every runnable task, then reports what ended | yes |
| `baml_lib_last_error(buf, cap)` | Why the last refusal refused | no |
| `baml_lib_string_new`, `_string_len`, `_string_copy` | Make a string; read one by copying it out | `new`: yes |
| `baml_lib_class_of(h)` | The number of an instance's class, or of an enum value's enum | no |
| `baml_lib_field_get(h, field, out)` | A field by its position in declaration order | no |
| `baml_lib_array_len(h)`, `_array_get(h, i, out)` | An array's length and elements | no |
| `baml_lib_map_len(h)`, `_map_next(h, cursor, key, value)` | A map's length; its entries in insertion order | no |
| `baml_lib_variant_index(h)`, `_variant(enum, index, out)` | An enum value's position; the value at a position | no |
| `baml_lib_instance_new(class, fields, n, bad_field)` | An instance, all fields at once | yes |
| `baml_lib_array_new(values, n)` | An array, all elements at once | yes |
| `baml_lib_map_new(keys, values, n)` | A map with string keys, all entries at once | yes |
| `baml_lib_handle_tag`, `_describe`, `_handle_free` | An object's tag; its text form; release a handle | no |
| `baml_lib_collect`, `_debug_*` | Test aids | |

- Every function that takes a handle checks it. A wrong one gets the function's error value, never undefined behaviour.
- No function consumes a handle. The host frees every handle it was given, including those a read returns.
- A freed slot is reused. A handle kept after it was freed may name another object: that is safe (the checks still run) but not detected.

## The interface as data

The compiler (`interface.rs`) writes down what the library exports, and one hash of it:

- **Functions:** number, name, parameters (name, type, has a default), result type, throws type.
- **Classes and enums** the signatures reach: number, fields in order, variants in order.
- **Types as trees**, so no host parses type text: `"int"`, `{"class": 3}`, `{"list": T}`, `{"union": [...]}`.

Bindings carry the hash they were made for. At load, a library with another hash is refused.

A throws type that cannot cross does not block its function: its errors arrive as text.

What cannot cross is refused **when packing**, per function, with the reason printed: generics, tuples, bigint, uint8array, function values, `json`, media, maps with non-string keys, recursive aliases, classes of the standard library. `native_pack --lib --describe` prints the interface as JSON.

## The three bridges

All three have the same shape. Only the top two rows differ:

```
              Rust                    Python                       Node
 bindings     structs, async fn       today's generated package    today's generated package
 support      futures layer           baml_native_python (pyo3)    baml_native_node (Node-API)
                    └───────────────────────┬───────────────────────────┘
 core               baml_native_host: Library, Session, BamlValue, Interface
 C functions        baml_lib_*
 library            libprogram.dylib
```

### The core: `baml_native_host`

Safe Rust over the C functions. It has no event loop and no thread of its own; each language supplies those.

| Piece | What it is |
|---|---|
| `Library::load(path, hash, wake)` | Opens the library, refuses another interface hash, starts the runtime. `wake` is called from any thread when the library wants a turn. One library per process |
| `Library::interface()` | The interface as a typed tree. Bindings plan their copies from it |
| `Library::session()` | The library's lock, held by this thread: a `Session` |
| `Session::start(export, args)` | Starts a call; returns its id |
| `Session::turn(each)` | Runs one turn, then hands `each` every event while the lock is still held, so values are copied on the spot. Returns the time until the next BAML timer |
| `BamlValue` | A handle. Freed on drop, and it cannot leave its session, so no handle leaks into user code |

In outline:

```rust
let lib = Library::load("libprogram.dylib", HASH, || my_loop.wake())?;

let s = lib.session();                               // the lock; BAML will run on this thread
let p = s.instance(PERSON, [s.string("Ada"), s.int(36)])?;
let id = s.start(GREET, [p])?;

let next_timer = s.turn(|event| match event {        // one turn
    Ended { call, outcome, value } => { /* copy `value` into a host object, now */ }
    Unhandled { call, error }      => { /* report it */ }
});
```

### Rust

The support library is the crate's `futures` layer: a call is a Rust future, and whichever thread polls it gives the library its turn.

```
 your async fn                                any executor (tokio, ...)
      │  round_trip(&x).await
      ▼
 futures::call(..) ── build the arguments, start the call ──▶ a Call<T, E>

 Call<T, E>, a Future ── poll ──▶ my call ended?   copy the result → Ready
                                  a turn is owed?  lock the library, run one, look again
                                  otherwise        keep my waker   → Pending

 I/O thread ── wake ──────────▶ a turn is owed; wake ONE waiting Call
 timer thread ── BAML timer due ▶ the same
```

In outline:

```rust
fn call(library, export, args) -> Call<T, E> {            // what a generated function calls
    let s = library.session();                            // the lock
    let id = s.start(export, args.to_baml(&s));           // queued; nothing has run yet
    turn_owed = true;
    Call { id }
}

impl Future for Call<T, E> {
    fn poll(&mut self, cx) -> Poll<Result<T, Error<E>>> {
        loop {
            if let Some(ended) = results.remove(self.id) {
                return Poll::Ready(T::from_baml(ended.value));
            }
            waiting.insert(self.id, cx.waker());          // before the turn, so no wake is lost
            if !take(turn_owed) { return Poll::Pending; }
            library.session().turn(|ended| results.insert(ended.call, ended));   // BAML runs on this thread
        }
    }
}
```

A generated binding is then straight-line code:

```rust
impl FromBaml for Inner {                       // read each field once, build the struct
    fn from_baml(v: BamlValue) -> Result<Self> { Ok(Inner { value: v.field(0)?.int()? }) }
}
pub async fn round_trip_inner(x: &Inner) -> Result<Inner, Error<Infallible>> {
    futures::call(library(), ROUND_TRIP_INNER, (x,)).await
}
```

| Rule | |
|---|---|
| Threads | Any executor works, a multi-thread one included. BAML runs on whichever thread polls, one at a time |
| Wakes | One waiting call is woken per wake. If it is dropped, it wakes another |
| Dropping a `Call` | Does not cancel the BAML call. Its result is freed when it arrives |
| User code under the lock | None. Wakers and the unhandled hook run after the session is dropped |
| Errors | `Error<E>`: `Thrown` (the declared type), `Runtime`, `Panic`, `Stuck`, `Sdk` |

Differs from today's SDK: no `_sync` twin, no per-call options, cancellation, streams or generics. Code: `baml_native_host/src`, bindings for the fixture in `tests/type_shapes/bindings.rs`.

### Python

The support library is `baml_native_python`: a pyo3 module on the core, and a small package `baml_native` that gives generated code `load`, `set_type_map` and `define_function` with the signatures today's `baml_bridge` has.

```
 asyncio loop thread                                      I/O thread (inside the .dylib)
 ───────────────────                                      ──────────────────────────────
 await f(x)
   └ first step: build args, start, turn ──▶ BAML runs (GIL released)
        ended already?  return the result       no future, no trip round the loop
        otherwise       wait on a loop future
                                                          a reply arrives
 add_reader(socket) ◀─────────── one byte ─────────────── wake()
   └ turn ──▶ BAML resumes ──▶ copy the result ──▶ future.set_result(...)

 call_later(next BAML timer) ── turn
```

In outline:

```python
class Call:                                   # what f(x) returns: a coroutine object
    def step(self):                           # first await
        args = build(self.args, plan.params)          # by declared type, today's rules
        self.id = session.start(export, args)
        ended = turn()                                # BAML runs now
        if self.id in ended:
            return ended[self.id]                     # finished in its first turn
        self.future = loop.create_future()            # otherwise wait for a later turn
        yield from self.future

def turn():                                   # also called by the socket reader and by call_later
    with gil_released():
        events, next_timer = session.turn()
    for call, value in events:
        result = copy(value, plan.result)             # one native walk: int, str, list, dict, models
        settle(call, result)                          # future.set_result, or keep it for a sync caller
    loop.call_later(next_timer, turn)

def f_sync(x):                                # the same, with no loop
    id = start(x)
    while id not in results:
        turn(); wait_for_wake_or_timer()              # GIL released; Ctrl-C ends it
    return results.pop(id)
```

| | How |
|---|---|
| Results | Built directly: `int`, `str`, `list`, `dict`, enum members, pydantic models. A model is filled without validation (`__dict__` and pydantic's private slots), unless it has validators, extra fields or private attributes; then `model_validate` |
| Arguments | Read by the parameter's declared type, by the rules of today's encoder. `test_arguments.py` runs against both SDKs with the same answers |
| Errors | Today's classes: a throw is `BamlError` (typed when the declared type fits), a panic `BamlPanic`, a refusal `TypeError` |
| An async call | A coroutine object, so `await`, `asyncio.run`, `create_task`, `gather` and `wait_for` all take it |
| Cancelling the awaiting task | Does not stop the BAML call. Its result is freed when it arrives |
| Threads and loops | The thread that loads the library owns it; another thread gets `RuntimeError`. One loop at a time; the reader moves to a new loop when the old one is closed or idle |
| The GIL | Released while BAML runs in a turn |

The bindings are today's generated package with 81 lines changed, all imports or the init call (`tests/type_shapes/setup.sh` makes and lists them). Today's 136 tests for the fixture run unchanged: 79 pass, 57 are skipped because their function is not in the library.

Differs from today's SDK:

- `baml.panics.Exit` raises `BamlPanic`. It does not end the process.
- A stuck call raises `BamlPanic` (`baml.panics.Stuck`). Today such a call never ends.
- No `_baml=` options, cancellation of the BAML call, streams, generics or instance methods.
- Today's `baml_bridge` stays installed for the error classes, the type map, and the standard library's handle and media classes.

### Node

The support library is `baml_native_node`: a Node-API addon on the core, and `js/`, a runtime that generated code imports as `@boundaryml/baml-bridge` because it exports the same names.

```
 JavaScript, main thread                                  the library
 ───────────────────────                                  ───────────
 f(a) ── start(export, [a]) ──────▶ build args by declared type, call_start
 microtask ── turn() ─────────────▶ BAML runs; results are copied inside the turn
              ◀── [delay, id, status, value, ...]
 setTimeout(delay) ── turn() ─────▶ a BAML timer is due
 onWake() ── turn() ──────────────▶     ◀── wake() from the I/O thread,
                                            through a thread-safe function
 f_sync(a) ── start, drive(id) ───▶ turns until id ends, sleeping in between
```

In outline:

```js
function f(a) {                                   // what defineFunction("user.ns.f", "async") returns
  const id = native.start(exportIndex, [a]);
  scheduleTurn();                                 // one microtask for all calls started together
  return new Promise((resolve, reject) => pending.set(id, { resolve, reject }));
}

function turn() {
  const [delay, ...ended] = native.turn();        // BAML runs here
  for (const [id, status, value] of ended) settle(pending.take(id), status, value);
  if (delay >= 0) timer = setTimeout(turn, delay);
}

function f_sync(a) {
  const id = native.start(exportIndex, [a]);
  return native.drive(id);                        // blocks; settles other calls that end meanwhile
}
```

| | How |
|---|---|
| Results | An `int` is a number, a map a null-prototype object, an enum value its generated member. A class instance is built by one call into a small JavaScript function made once per class, the fastest of three ways measured |
| Arguments | Read by the parameter's declared type, by the rules of today's encoder, its union rule included. `js/parity` runs the same cases against both bridges |
| Errors | Today's classes and messages: `BamlError`, `BamlPanic`, and `InvalidArg` errors for refusals |
| Exit | The thread-safe function and the timer keep the process alive only while calls are pending |
| Environments | The first JavaScript environment that loads the library owns it. A `worker_threads` worker, or a second copy of the runtime, gets a `BamlClientError` |
| User code under the lock | A constructor or getter that calls a binding while a value is being copied gets an error, not a deadlock |
| Depth | Arguments and results nest at most 200 levels. Deeper, or cyclic, is refused |

The bindings are today's generated package. Only `_inlinedbaml.ts` (the library's path and hash in place of bytecode) and two lines of `index.ts` change. `scripts/test.sh` runs today's tests for the fixture unedited, with the bridge's own: 116 pass and 63 fail. The 63 are all today's tests: they call functions that do not pack (45) or features that are stubs (15), or hit one of three known differences.

Differs from today's SDK:

- A panic's `.value` is text, not an object: the standard library's classes are not in the interface.
- A stuck call rejects with `BamlPanic`. Today such a call never settles.
- `worker_threads` are not supported.
- Instance methods, media, streams, tracing and `$baml` options are stubs that throw when used.
- No `.bamlTrace` on errors.

## A real HTTP call (built)

A BAML function in the library can send HTTP itself, with the runtime's own `baml.http` (`reqwest` and `rustls` on the library's I/O thread). The test functions are in `baml_native_host/tests/type_shapes/bridge_test.baml`:

```baml
class HttpReply { status int  body string }

function http_get(url: string, timeout_ms: int) -> HttpReply {
  let request = baml.http.Request.from_url(url).set_method("GET")
    .set_timeout(baml.time.Duration.from_milliseconds(timeout_ms));
  let response = baml.http.send(request);
  HttpReply { status: response.status_code, body: response.text() }
}

function http_post_json(url: string, greeting: Greeting) -> Echo {
  // the body is baml.json.stringify(greeting); the reply is read with baml.json.decode<Echo>
}
```

`http.Response` is a class of the standard library and cannot cross, so the functions return classes of their own.

| | |
|---|---|
| Linking | The runtime with `baml.http` is linked only when a function calls it, as for executables: 1.56 MB without, 4.55 MB with |
| Waiting | A request pauses its task. The I/O thread's `wake` gives the host a turn when the reply comes. 100 requests at once, to a server that delays each reply 300 ms, finish in about 1 s from all three languages |
| Errors | A refused connection is `baml.errors.Io`, a timeout `baml.errors.Timeout`, the class names today's SDKs give. In Python and Node the same test files run against both |
| TLS | One request to `https://example.com/`, by hand, from each language: 200. In Python, today's `baml_bridge` with its own TLS code was loaded in the same process; nothing clashed |
| Speed | One local round trip from Python: 78 µs, against 135 µs with today's SDK (#1285) |

Tests, each with its own loopback server: `baml_native_host/tests/http.rs`, `test_http.py`, `http_parity.test.ts`.

## Measured

One session on one Mac (Apple M5 Max), through `perfq --bench`.

- **"Today's"** is the generated SDK of the same BAML sources over today's VM, release builds, called by the same script.
- **Time** is the median of interleaved rounds. **Instructions** per call come from running two sizes and taking the difference.
- **Arrays** are per element. "Out" is a result, "in" an argument.

**Rust** (#1264; `crates/baml_native_host/scripts/bench.sh`):

| One call after another | Today's | Native | Native vs today |
|---|---|---|---|
| `round_trip_int` | 21.3 µs · 213,294 instr. | 90.7 ns · 2,579 | 234× |
| `round_trip_inner` (one-`int` class) | 26.2 µs · 263,545 | 161 ns · 4,629 | 163× |
| `round_trip_complex_profile` | 214 µs · 4,210,191 | 10.1 µs · 235,332 | 21× |
| `int[]` of 100,000 out, per element | 218 ns · 2,991 | 71.3 ns · 213 | 3.1× |
| `int[]` of 100,000 in | 198 ns · 2,226 | 9.1 ns · 209 | 22× |
| `Point[]` of 10,000 out | 1,576 ns · 27,287 | 115 ns · 1,085 | 14× |
| `Point[]` of 10,000 in | 2,063 ns · 43,672 | 67.8 ns · 1,809 | 30× |

**Python** (#1265 to #1271; `tests/type_shapes/bench_run.py`; models filled without validation, GIL released):

| One call after another | Today's, async | Native, async | Today's, sync | Native, sync | Native vs today, sync |
|---|---|---|---|---|---|
| `round_trip_int` | 43.9 µs · 368,312 | 309 ns · 8,256 | 29.2 µs · 321,119 | 204 ns · 5,686 | 143× |
| `round_trip_inner` | 55.9 µs · 535,448 | 739 ns · 20,393 | 38.6 µs · 488,610 | 643 ns · 17,618 | 60× |
| `round_trip_complex_profile` | 478 µs · 9,523,193 | 19.9 µs · 467,248 | 458 µs · 9,460,427 | 19.4 µs · 466,022 | 24× |

| Arrays, sync, per element | Today's | Native | Pure Python, same objects | Native vs today |
|---|---|---|---|---|
| `int[]` of 100,000 out | 326 ns | 78 ns · 512 instr. | 13 ns | 4.2× |
| `int[]` of 100,000 in | 514 ns · 9,010 net | 12 ns · 122 net | 7 ns | 43× |
| `Point[]` of 10,000 out | 3,406 ns | 347 ns · 6,698 | 333 ns | 9.8× |
| `Point[]` of 10,000 in | 5,294 ns · 138,998 net | 99 ns · 1,795 net | 37 ns | 53× |

Today's SDK validates every model. Like for like, sync (the same jobs), with the native bridge making models three ways and pure Python building the same objects each way:

| | Today's | Native: `model_validate` | Native: `model_construct` | Native: native construct | Python: validate | Python: `model_construct` | Python: native construct |
|---|---|---|---|---|---|---|---|
| `round_trip_inner` | 38.6 µs | 851 ns | 1,060 ns | 643 ns | 324 ns | 549 ns | 224 ns |
| `round_trip_complex_profile` | 458 µs | 27.3 µs | 33.9 µs | 19.4 µs | 27.5 µs | 35.4 µs | 21.1 µs |
| `Point[]` out, per element | 3,406 ns | 563 ns | 827 ns | 347 ns | 438 ns | 707 ns | 333 ns |

- With validation kept, the bridge alone takes the profile from 458 µs to 27.3 µs (17×), the cost of pydantic validation with no bridge at all (27.5 µs). Skipping validation takes it to 19.4 µs.
- The native construct sets `__dict__`, `__pydantic_fields_set__`, `__pydantic_extra__` and `__pydantic_private__` with the generic setter after `object.__new__`; it depends on those four pydantic v2 slots. Models it would build wrong (extra fields allowed, private attributes, validators, `model_post_init`) are made with `model_validate`.
- Releasing the GIL during a turn costs 27 to 30 ns on `round_trip_int` and nothing measurable on long calls, while another Python thread gets about 14 times more done during them (#1181 to #1185, before the merge).

**Node** (#1272, #1273; `crates/baml_native_node/scripts/bench.sh`; microtask turn):

| Async, one `await f()` after another | Today's | Native | Plain JavaScript, no bridge | Native vs today |
|---|---|---|---|---|
| `round_trip_int` | 28.1 µs · 371,748 | 488 ns · 18,078 | 0 ns | 58× |
| `round_trip_inner` | 35.9 µs · 494,649 | 774 ns · 27,264 | 10 ns | 46× |
| `round_trip_complex_profile` | 325 µs · 8,711,567 | 31.9 µs · 1,012,843 | 407 ns | 10× |
| `int[]` of 100,000 out, per element | 344 ns | 131 ns | 0.9 ns | 2.6× |
| `int[]` of 100,000 in | 413 ns | 30 ns | 0.4 ns | 14× |
| `Point[]` of 10,000 out | 1,210 ns | 196 ns | 12.5 ns | 6.2× |
| `Point[]` of 10,000 in | 3,689 ns | 254 ns | 0.9 ns | 15× |

- Sync against sync: `round_trip_int` 11.1 µs today, 399 ns native (28×); `round_trip_inner` 17.5 µs and 673 ns (26×); the profile 313 µs and 32.5 µs (9.6×).
- The eager turn costs the same as the microtask turn (512 against 488 ns for `round_trip_int`).
- Instances are built by one call into a per-class function taking the values in order: 788 ns for `round_trip_inner`, against 830 ns setting each property from native code and 798 ns for `new C({..})`.

Where the time goes:

- A call through the C functions alone costs about 1,000 instructions; Rust's bindings add the lock, the map of waiting calls and the executor (2,579 for `round_trip_int`). Python adds the coroutine object and the GIL release (5,686 sync); Node the promise, the generated wrapper and about ten Node-API calls (18,078).
- Reading costs one C call per field and per element, and a string read allocates; that is most of `int[]` out in every language.
- Arguments in Python and Node are read the way today's encoders read them (an instance or a plain object, unknown keys refused, unions by rank), which costs more than reading declared fields only.

## Limits today

| Limit | Consequence |
|---|---|
| One library per process, one thread or loop at a time | Two BAML libraries cannot be loaded together. Rust: the core's lock serializes calls. Python: the loading thread owns the library, other threads get `RuntimeError`, one asyncio loop at a time. Node: the first JavaScript environment owns it; workers get `BamlClientError` |
| A turn runs on the host's thread | A long BAML computation blocks that thread (Python releases the GIL during it) |
| Generic classes and functions with type parameters are refused when packing | Type arguments would have to cross; the table leaves room for them |
| bigint, uint8array, tuples, functions, `json`, media, maps whose keys are not strings, classes of the standard library do not cross | Refused when packing, with the reason. About 60% of the type-shapes fixture packs |
| Values of classes outside the interface cannot be read | A standard-library panic arrives as text (`.value`), a thrown tuple cannot be read |
| An array does not record its element type | A result typed `int[] \| string[]` cannot be told apart when it is empty. A type test between array types does not compile natively yet |
| An array or a map from the host can be passed once | Bindings build a fresh one for each place, which is what copying does anyway |
| The trace of a throw is dropped | Errors arrive as a value and its text, without a BAML traceback |
| `baml.panics.Exit` | Raises a panic in the host; today's SDKs end the process |
| A stuck call | Raises a panic; today's SDKs never settle it. Its tasks stay parked for the life of the process |
| Nesting | Arguments and results nest at most 200 levels; today's wire refuses at 33 |
| Not built in the bindings | Per-call options, cancellation of the BAML call (a dropped or cancelled caller only frees the result), streams, instance methods (Python's `define_function` does not bind `self`), media, tracing, Node workers |
| Python, sync calls only | A task spawned by a call that returned advances during later calls; one waiting only on I/O advances when a loop is joined or at the next call |
| Two calls cannot share state through the program | A global is a `const`, and reading one is not compiled natively yet |
| A `spawn` with semaphores or cancel tokens ends the host's process | It reaches `baml_rt_spawn_unsupported`, which exits |
| A stack overflow in a frame too large to throw from ends the host's process | As in an executable (`unwind.rs`) |
| A handle kept after it is freed may name another object | Safe, but not detected: no generations |
| Describing a value stops 32 objects deep | A value that holds itself is written with a marker, `<nested too deep>` |
| HTTP in the library | Linked only when a function calls `baml.http`: about 3 MB more, and the TLS library sets itself up when the library loads. The library also names `@rpath/libiconv.2.dylib`, which macOS resolves through its fallback path |
| Timers end about 3 ms late | Executables do too |
| arm64 macOS only | As for all native code today |

## Next

- What both languages asked of the core: a string read without extra copies; bulk reads of scalar arrays; builders that take slices; a turn that hands its events back after it returns (so Python can release the GIL for the C turn alone); values of classes outside the interface (a structured description of a thrown value's class).
- Generics: type arguments travel first in the values a call or an instance takes.
- LLM functions: the standard library's LLM code does not compile natively yet. `baml.http` and `baml.json` do, inside the library (above), so the transport an LLM call needs is there.
- The generators: emit what the hand-written bindings show (Rust, Python, TypeScript).
- Per-call options, cancellation, streaming.
- Calls from BAML into the host.

## Try it

```sh
cd baml_language
# Rust: the futures layer over a small library
cargo build --release -p baml_compiler2_native --example native_pack --example native_host
target/release/examples/native_pack --lib \
  crates/baml_compiler2_native/examples/native_host/bridge.baml libbridge.dylib \
  add nap env_or greet fail
target/release/examples/native_host libbridge.dylib
# Python: pack the fixture, generate both packages, build both runtimes, test
crates/baml_native_python/tests/type_shapes/setup.sh
(cd target/native_python/tests && PYTHONPATH=../native ../venv/bin/python -m pytest)
```

Try it, from `baml_language`, after building `native_pack`, the addon and today's bridge in release:

```sh
crates/baml_native_node/scripts/stage.sh    # pack the fixture, generate both packages
crates/baml_native_node/scripts/test.sh     # today's tests, parity, the bridge's own: default, eager turn, the two other builds, BAML_GC_STRESS=1
crates/baml_native_node/scripts/bench.sh prepare && crates/baml_native_node/scripts/bench.sh time
```
