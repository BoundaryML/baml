use std::ffi::OsStr;
use std::path::{Path, PathBuf};

fn describe(name: &str) -> usize {
    let path = Path::new(name);
    let os: &OsStr = path.as_os_str();
    let file = path.file_name().map_or(0, |f| f.len());
    let ext = path.extension().and_then(|e| e.to_str()).map_or(0, |e| e.len());
    let mut owned = PathBuf::from("dir");
    owned.push("x.rs");
    let parts = owned.components().count();
    let shown = owned.display().to_string();
    os.len() + 10 * file + 100 * ext + 1000 * parts + 10000 * shown.len()
        + 1000000 * path.starts_with("src") as usize
}

#[test]
fn walks_paths_as_bytes() {
    assert_eq!(describe("src/lib.rs"), 10 + 60 + 200 + 2000 + 80000 + 1000000);
}
