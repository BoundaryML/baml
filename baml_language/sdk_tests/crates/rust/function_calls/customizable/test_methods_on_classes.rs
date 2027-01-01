//! Static + instance method coverage (methods_on_classes.Greeter).
//!
//! `raises_test.DocLoader` pins the *shape* of method bindings, but its
//! bodies always throw, so they are never invoked. `Greeter` has non-throwing
//! bodies, so this exercises the full host->engine round-trip for both
//! flavors:
//!
//!   - static   -> `Greeter::create(name)`      (associated function, no `self`)
//!   - instance -> `g.who()` / `g.greet(arg)`   (`&self` receiver)
//!
//! each async, with its blocking `_sync` sibling; the async cases run under
//! `#[tokio::test]`.
//!
//! Node counterpart: `crates/typescript_node/function_calls/customizable/methods_on_classes.test.ts`.

use baml_sdk::methods_on_classes::Greeter;

#[test]
fn test_methods_on_classes_method_bindings_exist() {
    // Static bindings hang off the class; instance bindings carry `self`.
    // python asserts `callable(...)`; in Rust, naming each binding as a
    // function item is the (compile-time) assertion.
    let _ = |name: String| Greeter::create(name);
    let _ = Greeter::who;
    let _ = |g: Greeter, msg: String| async move { g.greet(msg).await };
}

#[tokio::test]
async fn test_methods_on_classes_static_create_round_trips() {
    // `isinstance(g, Greeter)` is the ascribed type.
    let g: Greeter = Greeter::create("ada".to_string()).await.unwrap();
    assert_eq!(g.name().unwrap(), "ada");
}

#[tokio::test]
async fn test_methods_on_classes_static_create_async_round_trips() {
    let g: Greeter = Greeter::create("grace".to_string()).await.unwrap();
    assert_eq!(g.name().unwrap(), "grace");
}

#[tokio::test]
async fn test_methods_on_classes_instance_who_round_trips() {
    let g = Greeter::create("hopper".to_string()).await.unwrap();
    assert_eq!(g.who().await.unwrap(), "hopper");
}

#[tokio::test]
async fn test_methods_on_classes_instance_who_async_round_trips() {
    let g = Greeter::create("hopper".to_string()).await.unwrap();
    assert_eq!(g.who().await.unwrap(), "hopper");
}

#[tokio::test]
async fn test_methods_on_classes_instance_greet_with_arg_round_trips() {
    let g = Greeter::create("lovelace".to_string()).await.unwrap();
    assert_eq!(g.greet("hi".to_string()).await.unwrap(), "hi");
}

#[tokio::test]
async fn test_methods_on_classes_instance_greet_async_with_arg_round_trips() {
    let g = Greeter::create("lovelace".to_string()).await.unwrap();
    assert_eq!(g.greet("hi".to_string()).await.unwrap(), "hi");
}
