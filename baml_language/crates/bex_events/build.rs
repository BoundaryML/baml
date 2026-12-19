#![allow(unsafe_code)]

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let value_proto = "src/value/proto/bamlvalue.proto";
    println!("cargo:rerun-if-changed={value_proto}");

    unsafe { std::env::set_var("PROTOC", protoc_bin_vendored::protoc_bin_path()?) };
    prost_build::compile_protos(&[value_proto], &["src/value/proto"])?;
    Ok(())
}
