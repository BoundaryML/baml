# baml_bridge

Python runtime bindings for BAML, powered by `bex_engine`.

`baml_bridge` is the runtime layer imported by Python SDK packages generated with
`baml bridge build`. It provides the `BamlRuntime` singleton, protobuf value
encoding/decoding, stream and handle wrappers, and function/method factories.

Most applications consume `baml_bridge` indirectly through a generated SDK
(default package `baml_sdk`). Direct use is primarily for runtime authors and
bridge tests:

```python
from baml_bridge import BamlRuntime

rt = BamlRuntime.initialize_runtime(
    root_path=".",
    files={"main.baml": baml_source},
)
```

## Package name and location

Configure a Python bridge in `baml.toml` under `[bridge.<name>]` (or add one
with `baml bridge add --language python`) and build it with `baml bridge build`.

The generated SDK never hardcodes its own package name, so it imports under
whatever name and location it is installed at. By default, the SDK is written as
`baml_sdk` inside `destination` (which defaults to `.`). Setting `package_name`
lets a library nest its generated SDK inside its own package instead of claiming
top-level `baml_sdk`:

```toml
# baml.toml
[bridge.python]
language = "python/pydantic"
naming_convention = "language"
destination = "src"                    # the import root
package_name = "my_app._generated"     # written to src/my_app/_generated
```

BAML creates missing parent directories but never writes or edits
`my_app/__init__.py`. One process still holds one BAML program: importing two
generated SDKs into the same process replaces the active runtime program.

## Python callback execution

Passing a Python callable to BAML uses the environment of the call that invokes
it. Reusing a callback across threads, event loops, or requests does not retain
its registration environment.

| BAML entry | Python callback | Execution environment |
| --- | --- | --- |
| Synchronous | Synchronous | Calling Python thread, with its current context |
| Synchronous | Coroutine result | Bridge-owned worker loop, with copied caller context |
| Asynchronous | Synchronous or coroutine result | Originating application loop, with copied entry context |

The generated type of a callback parameter or class field accepts both forms:
`typing.Callable[[...], typing.Union[R, typing.Coroutine[typing.Any, typing.Any, R]]]`,
so type checkers accept both plain functions and `async def` callables.

Because a class has one field type regardless of who constructed the instance,
calling a function-typed field on a BAML-returned instance has the same
`R | Coroutine[Any, Any, R]` type even though the runtime callable is a BAML
closure returning a coroutine of `R`. A function that BAML returns directly, or
a BAML closure passed as an argument to a callback, is typed as a BAML closure:
like a generated function, `await closure(...)` returns `R`, optional parameters
are keyword-only, and blocking `closure.call_sync(...)` returns `R` directly.

- **Context isolation**: Each dispatch of an async entry receives a separate
  copy of the entry's `ContextVars`. Mutations inside a callback do not affect
  the awaiting task's context or other dispatches. An async callback does not
  necessarily run in the caller's exact `asyncio.Task`.
- **Synchronous entries**: A synchronous entry blocks its calling thread,
  including any event loop running on that thread. Coroutine callbacks invoked
  from a synchronous entry run on a bridge-owned worker loop and must not await
  resources bound to the blocked thread's loop.
- **Closure round-tripping**: Returned BAML closures support `await closure(...)`
  and `closure.call_sync(...)`. Passing a closure back into BAML preserves its
  native function handle, and each invocation selects its own environment.
- **Cancellation**: Cancelling a BAML call cancels executing coroutine callbacks
  on their owning loops. Callback tasks retain their arguments and context until
  their bodies and async cleanup finish. Cancellation does not interrupt a
  synchronous Python body. A callback that suppresses cancellation may finish
  later, but its result does not revive the cancelled BAML call.

## Unobserved errors of spawned tasks

A BAML `spawn { ... }` task can fail with an error that no code awaits. The
runtime detects such a task during a later garbage collection or at shutdown and
reports its error once to a process-wide handler. The default handler prints the
traceback and terminates the process with exit status `1` (or `SIGTERM` on
Windows); if the task was cancelled, the default handler only prints.

Long-running servers should usually install a handler that logs or reports the
error and returns:

```python
import logging

import baml_bridge


def report(error: BaseException, cancelled: bool) -> None:
    logging.getLogger("baml").error("unobserved BAML spawn error", exc_info=error)


baml_bridge.set_unhandled_spawn_error_handler(report)
```

- `error` is the exception a direct call would raise for the same failure (a
  `BamlError`, a `BamlPanic`, or the exception raised by a Python callback),
  with BAML frames attached to its traceback. `cancelled` is `True` when the
  task was cancelled (either before failing or via `cancel()` at any time,
  including after failure).
- The handler runs on a BAML runtime thread with no running event loop, not on
  the caller's thread or event loop. It must return promptly and must not call
  back into BAML. To hand off work to application code, use
  `loop.call_soon_threadsafe` or a thread-safe queue.
- If the handler itself raises, the bridge prints the task's original error,
  forwards the handler's exception to `sys.unraisablehook`, and the process
  continues.
- `set_unhandled_spawn_error_handler` returns the previously installed handler.
  Passing `None` restores `default_unhandled_spawn_error_handler`, which a
  custom handler may also call directly for fatal errors.

## Thrown values with no Python class

A `BamlError` or `BamlPanic` carries the thrown BAML value as `.value`. When the
generated SDK defines a Python class for that BAML type, `.value` is an instance
of that class. When no Python class exists (for example, when using
`baml_bridge` without a generated SDK, or for a class created at runtime), the
thrown value is decoded as a `baml_bridge.BamlClassInstance`:

```python
from baml_bridge import BamlError, call_function_sync

try:
    # Calling a function while omitting a required argument
    call_function_sync(runtime, "Greet", {})
except BamlError as error:
    error.class_name                # "baml.errors.InvalidArgument"
    error.value.class_name          # the same name, also on nested instances
    error.value.fields["message"]   # fields keyed by their BAML names
```

Returned values differ from thrown values: a typed caller relies on the declared
return type, so returning an instance of a class with no generated Python class
raises an error.

## Requirements

- Python 3.10+
- `protobuf >= 6.31.1`
- `pydantic >= 2`
- `typing-extensions >= 4.14.0`

## License

Apache-2.0
