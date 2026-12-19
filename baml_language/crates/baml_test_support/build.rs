use std::{env, fs, path::PathBuf};

#[path = "build_stdlib_prefix_config.rs"]
mod stdlib_prefix_config;

fn generate_stdlib_prefix() {
    use baml_db::stdlib_prefix::{OptLevel, build_stdlib_prefix};

    println!("cargo:rerun-if-changed=build_stdlib_prefix_config.rs");

    let out_dir =
        PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR for build scripts"));
    let mut interfaces = None;
    for raw in stdlib_prefix_config::OPT_LEVELS {
        let opt = match raw {
            0 => OptLevel::Zero,
            1 => OptLevel::One,
            2 => OptLevel::Two,
            other => panic!("OPT_LEVELS lists {other}, which is not an OptLevel"),
        };
        let prefix = build_stdlib_prefix(opt);
        match &interfaces {
            None => interfaces = Some(prefix.interfaces.clone()),
            Some(first) => assert_eq!(
                first, &prefix.interfaces,
                "stdlib package interfaces differ between optimization levels"
            ),
        }
        let bytes = baml_db::stdlib_prefix::encode_artifact(
            &stdlib_prefix_config::artifact_key(raw),
            vec![prefix],
        );
        fs::write(out_dir.join(format!("stdlib_prefix_{raw}.borsh")), bytes)
            .expect("write stdlib prefix artifact");
    }
}

fn main() {
    generate_stdlib_prefix();
}
