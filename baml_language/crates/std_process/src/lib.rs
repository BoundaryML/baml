#![allow(non_snake_case, non_camel_case_types, clippy::unused_async_trait_impl)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

pub mod bindings;
#[cfg(not(test))]
mod glue;

#[cfg(test)]
mod test_backing {
    impl ::baml_native_rt::RustClassBacking for crate::sys::_SubprocessState {
        type Marker = crate::bindings::sys::_SubprocessState::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::sys::ReadPipe {
        type Marker = crate::bindings::sys::ReadPipe::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::sys::WritePipe {
        type Marker = crate::bindings::sys::WritePipe::Instance;
    }
}

#[cfg(not(target_family = "wasm"))]
mod os;
#[cfg(not(target_family = "wasm"))]
pub use os::{Natives, sys};
#[cfg(target_family = "wasm")]
mod web;
#[cfg(target_family = "wasm")]
pub use web::{Natives, sys};
