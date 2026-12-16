//! Sets `cfg(stackless)` for the stackless execution model.
//!
//! The stackless model (see `WASM_BACKEND.md`, "Suspension") is used on every
//! wasm target and, for testing, on native targets built with
//! `RUSTFLAGS="--cfg baml_stackless"`. Code that depends on the execution
//! model tests `cfg(stackless)`; code that is genuinely wasm-specific tests
//! `target_family = "wasm"`.

fn main() {
    println!("cargo::rustc-check-cfg=cfg(stackless)");
    println!("cargo::rerun-if-changed=build.rs");
    let wasm = std::env::var("CARGO_CFG_TARGET_FAMILY")
        .is_ok_and(|families| families.split(',').any(|f| f == "wasm"));
    let requested = std::env::var_os("CARGO_CFG_BAML_STACKLESS").is_some();
    if wasm || requested {
        println!("cargo::rustc-cfg=stackless");
    }
}
