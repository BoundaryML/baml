fn main() {
    println!("cargo::rustc-check-cfg=cfg(chosen)");
    println!("cargo::rustc-cfg=chosen");
}
