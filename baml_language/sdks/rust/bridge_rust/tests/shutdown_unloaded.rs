use baml_bridge::{loader, runtime};

#[test]
fn shutdown_without_a_loaded_engine_is_a_no_op() {
    #[expect(unsafe_code)]
    unsafe {
        std::env::set_var("BAML_BRIDGE_PATH", "/nonexistent/bridge_cffi");
        std::env::set_var("BAML_BRIDGE_DISABLE_DOWNLOAD", "true");
    }
    runtime::shutdown().expect("nothing to shut down");

    assert!(loader::preload().is_err(), "the engine cannot load here");
    runtime::shutdown().expect("nothing to shut down after a failed load");
}
