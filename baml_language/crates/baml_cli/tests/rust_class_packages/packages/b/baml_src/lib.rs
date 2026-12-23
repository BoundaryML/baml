#![forbid(unsafe_code)]

use std::sync::Arc;

use baml_b::{RustObject, impls};

// This crate depends on `a`, which has a `rust class` of its own. Both crates
// implement `RustClass` for their structs.
baml_b::link!(pub struct Package);

pub struct Bar {
    foo: Arc<a::Foo>,
}

impl impls::root::Namespace for Package {
    type Bar = Bar;

    fn make_foo(value: i64) -> RustObject {
        baml_a::rust_object(Arc::new(a::Foo { value }))
    }
}

impl impls::root::Bar for Bar {
    fn wrap(foo: RustObject) -> Arc<Self> {
        let foo = foo.get::<a::Foo>().expect("a Foo of the package `a`");
        Arc::new(Self { foo })
    }

    fn foo_value(self: Arc<Self>) -> i64 {
        self.foo.value
    }
}
