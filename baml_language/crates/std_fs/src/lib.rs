#![allow(non_snake_case, non_camel_case_types)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

pub mod bindings;
#[cfg(not(test))]
mod glue;

#[cfg(test)]
mod test_backing {
    impl ::baml_native_rt::RustClassBacking for crate::fs::File {
        type Marker = crate::bindings::fs::File::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::fs::Lock {
        type Marker = crate::bindings::fs::Lock::Instance;
    }
}

// The exported natives use the operating system on native targets and the
// virtual file system on wasm. Native test builds compile both backends and
// export handle types that wrap either one, so the VFS backend is tested on
// native without changing what a native build exports.
#[cfg(not(target_family = "wasm"))]
#[cfg_attr(test, allow(unreachable_pub))]
mod os;
#[cfg(all(not(target_family = "wasm"), not(test)))]
pub use os::{Natives, fs};

#[cfg(any(test, target_family = "wasm"))]
#[cfg_attr(test, allow(unreachable_pub))]
mod vfs;
#[cfg(target_family = "wasm")]
pub use vfs::{Natives, fs};

#[cfg(all(test, not(target_family = "wasm")))]
#[path = "test_handles.rs"]
pub mod fs;

/// Converts a backend's handle into the exported handle type. The two are the
/// same type except in native test builds, where the exported type wraps both
/// backends' handles.
fn exported<T, U: From<T>>(handle: T) -> U {
    U::from(handle)
}

use crate::bindings::{OwnedThrow, errors::Io};

const MAX_READ_LIMIT: usize = 16 * 1024 * 1024;

fn io_owned(message: String) -> OwnedThrow<Io::Owned> {
    OwnedThrow::Error(Io::Owned { message })
}
