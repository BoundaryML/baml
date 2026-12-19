use std::sync::Once;

pub(crate) fn locate_dev_engine() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        if std::env::var_os("BAML_BRIDGE_PATH").is_some() {
            return;
        }
        let exe = std::env::current_exe().expect("current test binary path");
        let name = if cfg!(target_os = "windows") {
            "bridge_cffi.dll"
        } else if cfg!(target_os = "macos") {
            "libbridge_cffi.dylib"
        } else {
            "libbridge_cffi.so"
        };
        let path = exe
            .ancestors()
            .skip(1)
            .map(|dir| dir.join(name))
            .find(|path| path.is_file())
            .unwrap_or_else(|| {
                panic!(
                    "{name} not found above {} — run `cargo build -p bridge_cffi` first \
                     (the nextest setup script does this automatically)",
                    exe.display()
                )
            });
        baml_bridge::loader::set_shared_library_path(path);
    });
}
