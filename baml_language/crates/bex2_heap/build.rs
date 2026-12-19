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
