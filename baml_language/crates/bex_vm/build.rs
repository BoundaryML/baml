fn main() {
    let out_dir = std::env::var("OUT_DIR").unwrap();
    // One generated dispatch surface per stdlib package with Rust-implemented
    // builtins. Adding a `rust function` to a package's `.baml` source adds a
    // required trait method, so forgetting the Rust side is a compile error.
    for (package, file) in [
        ("baml", "nativefunctions_generated.rs"),
        ("ai", "aifunctions_generated.rs"),
        ("reflect", "reflectfunctions_generated.rs"),
        ("trace", "tracefunctions_generated.rs"),
        ("sap", "sapfunctions_generated.rs"),
    ] {
        let (mut vm_builtins, _io_builtins, mut class_defs) =
            baml_builtins2_codegen::extract_native_builtins_for(package)
                .unwrap_or_else(|e| panic!("{e}"));
        if package == "baml" {
            // Native-only stdlib namespaces (implemented exclusively in `std_*`
            // crates for the `bex2` / Cranelift runtime) are not wired into the
            // legacy VM.
            vm_builtins.retain(|b| !b.path.starts_with("baml.url."));
            class_defs.retain(|c| c.namespace_prefix != "baml.url");
        }
        let code =
            baml_builtins2_codegen::generate_native_trait_for(package, &vm_builtins, &class_defs);
        std::fs::write(format!("{out_dir}/{file}"), code).unwrap();
    }
}
