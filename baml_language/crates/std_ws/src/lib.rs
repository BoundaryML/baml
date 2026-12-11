#![allow(non_snake_case, non_camel_case_types)]

pub mod bindings;
#[cfg(not(test))]
mod glue;

#[cfg(test)]
mod test_backing {
    impl ::baml_native_rt::RustClassBacking for crate::ws::WebSocket {
        type Marker = crate::bindings::ws::WebSocket::Instance;
    }
}

#[cfg(not(target_family = "wasm"))]
mod os;
#[cfg(not(target_family = "wasm"))]
pub use os::{Natives, ws};
#[cfg(target_family = "wasm")]
mod web;
#[cfg(target_family = "wasm")]
pub use web::{Natives, ws};
