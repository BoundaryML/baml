#![forbid(unsafe_code)]

use std::sync::Arc;

use baml_a::impls;

baml_a::link!(pub struct Package);

/// What `b` reads out of a `RustObject` in its own Rust code.
pub struct Foo {
    pub value: i64,
}

impl impls::root::Namespace for Package {
    type Foo = Foo;
}

impl impls::root::Foo for Foo {
    fn new(value: i64) -> Arc<Self> {
        Arc::new(Self { value })
    }

    fn value(self: Arc<Self>) -> i64 {
        self.value
    }
}
