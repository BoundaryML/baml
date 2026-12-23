//! Zero-Tokio async I/O adapter crate (`bex2_async_io`) over [`bex2_netpoll`],
//! [`bex2_blocking`], and `bex2_scheduler`.
//!
//! Exports:
//! - Full-duplex [`AsyncTcpStream`], [`AsyncTcpReadHalf`], [`AsyncTcpWriteHalf`],
//!   [`AsyncTcpListener`], and [`AsyncUdpSocket`] (zero `Mutex`; implements
//!   `hyper::rt::Read` + `hyper::rt::Write` when the `hyper` feature is enabled).
//! - Optional sans-IO `rustls` [`TlsStream<S>`] (`tls` feature; zero `tokio-rustls`,
//!   heap-boxed connection state, implementing `hyper::rt::Read` + `hyper::rt::Write`).
//! - Optional [`BexHyperExecutor`] and [`BexHyperTimer`] (`hyper` feature).
//! - [`BexSleep`], [`sleep`], [`sleep_until`], [`timeout`], and [`spawn_native`] backed
//!   by `bex2_scheduler` (`baml_rt_arm_native_timer` + `NativeFutureTask`, zero Tokio).

#![allow(
    unsafe_code,
    clippy::missing_safety_doc,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

// The tests need the functions that a BAML program gets from the runtime.
#[cfg(test)]
extern crate bex2_runtime;

pub mod hyper_rt;
pub mod net;
#[cfg(feature = "proxy")]
pub mod proxy;
#[cfg(feature = "tls")]
pub mod tls;

pub use bex2_netpoll::PollMode;
#[cfg(feature = "hyper")]
pub use hyper_rt::{BexHyperExecutor, BexHyperTimer};
pub use hyper_rt::{
    BexSleep, ConnectDeadline, Elapsed, NativeTaskHandle, Timeout, sleep, sleep_until,
    spawn_native, timeout,
};
pub use net::{
    AsyncTcpListener, AsyncTcpReadHalf, AsyncTcpStream, AsyncTcpWriteHalf, AsyncUdpSocket,
    resolve_socket_addrs,
};
#[cfg(feature = "tls")]
pub use tls::{MaybeTlsStream, TlsStream, server_name_from_host};
