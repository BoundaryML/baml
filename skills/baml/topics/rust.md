# Rust functions

A BAML package can declare a function or class whose body is Rust. Use it for what BAML can't do itself: a Rust library, the GPU, audio, single key presses in a terminal, a system API. Prefer it to starting a Python or shell helper, which the built binary would not contain. It is not the default way to make BAML faster: `baml build` already compiles BAML to machine code, so measure first.

Before you write one, look for it in the standard library with `baml describe baml`: HTTP, TCP, files, processes, time, crypto, CSV and archives are there.

## Steps

1. Give the Rust code a package of its own: `baml new clock` in a workspace. Packages that only depend on it contain no Rust.
2. Declare what you need in BAML (see below).
3. Run `baml check`. The first time, it writes `Cargo.toml`, `rust-toolchain.toml` and `baml_src/lib.rs`, with a `baml_todo!` for each function to fill in. It needs [rustup](https://rustup.rs).
4. Write the bodies. Add libraries to the package's `Cargo.toml`.
5. Run `baml check --rust --strict`, which compiles the Rust and fails if a `baml_todo!` is left.
6. Run `baml test --native`. Without `--native`, a package with Rust functions can't run.

Once `lib.rs` exists, `baml check` doesn't add stubs to it. After you change a declaration, `baml check --rust` reports each signature that no longer matches and what is missing. Commit the Cargo files and the `.rs` files. `.baml/` is generated: don't edit it or commit it.

## Example

`packages/clock/baml_src/clock.baml`:

```text
class KeyError {
    message: string,
}

/// Microseconds on a clock that never goes back.
rust function now_us() -> int throws never

/// Counts key presses.
rust class Keys {
    rust function open(device: string) -> Keys throws KeyError
    rust function press(self, key: string) -> int throws never
}

/// Slow work, off the BAML threads.
//rust:async
rust function checksum(data: uint8array) -> int throws never

test "clock" {
    assert.is_true(now_us() > 0);
    assert.equal(Keys.open("kbd").press("w"), 1);
    assert.equal(checksum(b"abc"), 294)
}
```

`packages/clock/baml_src/lib.rs`:

```rust
use std::sync::{
    Arc, LazyLock,
    atomic::{AtomicI64, Ordering},
};
use std::time::Instant;

use baml_clock::{AsyncBaml, BamlBytes, BamlStr, Throws, impls, root::KeyError};

baml_clock::link!(pub struct Package);

pub struct Keys {
    presses: AtomicI64,
}

impl impls::root::Keys for Keys {
    fn open(device: BamlStr) -> Result<Arc<Self>, Throws<KeyError>> {
        if device.is_empty() {
            return Err(KeyError {
                message: "no device".into(),
            }
            .into());
        }
        Ok(Arc::new(Self {
            presses: AtomicI64::new(0),
        }))
    }

    fn press(self: Arc<Self>, _key: BamlStr) -> i64 {
        self.presses.fetch_add(1, Ordering::Relaxed) + 1
    }
}

impl impls::root::Namespace for Package {
    type Keys = Keys;

    fn now_us() -> i64 {
        static START: LazyLock<Instant> = LazyLock::new(Instant::now);
        START.elapsed().as_micros() as i64 + 1
    }

    async fn checksum(baml: &mut AsyncBaml<'_>, data: BamlBytes) -> Result<i64, Throws> {
        Ok(baml
            .spawn_blocking(move || data.iter().map(|&byte| i64::from(byte)).sum())
            .await)
    }
}
```

## Rules

- **Keep it small.** Rust does the one thing BAML can't. Decisions, rules and state stay in BAML, where they are easy to test and change.
- **Fewer, larger calls.** Pass a class or a list, not 24 numbers: it is easier to read, and two arguments can't be swapped by mistake.
- **Declare `throws`.** `throws never` is a promise. If the library can fail, declare an error class and return it from Rust. Don't `unwrap()`: a panic is not an error the caller can handle by type.
- **Never block.** For slow work (disk, heavy computation, waiting), put `//rust:async` above the declaration. The Rust function is then `async`; run the work in `baml.spawn_blocking(...)`.
- **A `rust class` can be used by several tasks at once**, so its fields need `Mutex` or atomics.
- **Changing a BAML list or object from Rust** needs `//rust:allow_object_writes` above the declaration.

## Types

| BAML | Rust |
|---|---|
| `int`, `float`, `bool` | `i64`, `f64`, `bool` |
| `string` | `BamlStr` (`"text".into()`) |
| `uint8array` | `BamlBytes` |
| `T?` | `Option<T>` |
| a class of the package | `root::Name`, with the same fields |
| `throws MyError` | `Result<T, Throws<root::MyError>>` |

For anything else, read the stub that `baml check` writes, or the trait in `.baml/rust/generated/baml_<package>/src/lib.rs`: it has the exact signature. A complete workspace, with callbacks, files and sockets, is in [`examples/rust_ext`](https://github.com/BoundaryML/baml/tree/canary/examples/rust_ext).

## Objects that must stay on one thread

Some native objects (audio devices, windows) can only be used on the thread that made them. Take a `baml.sys.OsThread` as a parameter, and keep the object in a `Pinned<T>`: `thread.pin_async(|| make_it()).await` creates it there, and `pinned.with_async(|it| ...).await` uses it there. A library that wants its own event loop, such as a window toolkit, runs inside `OsThread::main()` with `enter_loop_async`.
