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

#[cfg(not(target_family = "wasm"))]
mod os;
#[cfg(not(target_family = "wasm"))]
pub use os::*;

#[cfg_attr(not(target_family = "wasm"), allow(dead_code, unreachable_pub))]
mod web;
#[cfg(target_family = "wasm")]
pub use web::*;
