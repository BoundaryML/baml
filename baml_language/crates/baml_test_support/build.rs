//! Precompute the stdlib typed-interface artifact once for Rust tests.

use std::{env, fs, path::PathBuf};

#[path = "build_stdlib_prefix_config.rs"]
mod stdlib_prefix_config;

fn generate_stdlib_prefix() {
    use baml_db::stdlib_prefix::{build_stdlib_prefix, encode_artifact};

    println!("cargo:rerun-if-changed=build_stdlib_prefix_config.rs");

    let out_dir =
        PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR for build scripts"));
    let prefix = build_stdlib_prefix();
    let bytes = encode_artifact(&stdlib_prefix_config::artifact_key(), &prefix);
    fs::write(out_dir.join("stdlib_prefix.borsh"), bytes).expect("write stdlib prefix artifact");
}

fn main() {
    generate_stdlib_prefix();
}
