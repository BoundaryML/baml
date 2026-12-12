#![allow(non_snake_case, non_camel_case_types, clippy::unused_async_trait_impl)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

pub mod bindings;
#[cfg(not(test))]
mod glue;

#[cfg(test)]
mod test_backing {
    impl ::baml_native_rt::RustClassBacking for crate::net::TcpStream {
        type Marker = crate::bindings::net::TcpStream::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::net::TcpListener {
        type Marker = crate::bindings::net::TcpListener::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::net::UdpSocket {
        type Marker = crate::bindings::net::UdpSocket::Instance;
    }
}

#[cfg(not(target_family = "wasm"))]
mod os;
#[cfg(not(target_family = "wasm"))]
pub use os::net;
#[cfg(target_family = "wasm")]
mod web;
#[cfg(target_family = "wasm")]
pub use web::net;
