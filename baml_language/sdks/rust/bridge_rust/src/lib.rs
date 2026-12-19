#[allow(dead_code, unreachable_pub)]
mod baml_env;
pub mod baml_value;
mod capi;
mod completion;
pub mod decode;
pub mod dynamic;
pub mod encode;
pub mod error;
mod function;
mod handle;
pub mod host_value;
#[doc(hidden)]
pub mod invocation;
mod json;
pub mod loader;
mod outbound;
pub mod runtime;
mod spec;
#[cfg(test)]
pub(crate) mod test_support;
mod version;
#[doc(hidden)]
pub mod wire;

pub use baml_value::{BamlMapKey, BamlValue, OptionalArg};
pub use encode::{ArgumentError, EncodeError};
pub use error::{DecodeError, Error, SdkError, ThrownValue};
pub use function::{BamlFunction, FunctionArgs};
pub use host_value::{HostCallable, HostCallback, HostParam, HostValue};
pub use indexmap::IndexMap;
pub use json::Json;
pub use num_bigint::BigInt;
pub use serde_json;
pub use spec::{CallOptions, FunctionSpec, Prompt, Stream};

pub type Map<K, V> = indexmap::IndexMap<K, V>;

pub fn get_version() -> &'static str {
    get_toolchain_version()
}

pub fn get_toolchain_version() -> &'static str {
    version::TOOLCHAIN_VERSION
}

pub fn get_bridge_runtime_version() -> &'static str {
    version::BRIDGE_RUNTIME_VERSION
}
