use super::*;

fn config(cwd: &str) -> ScanConfig {
    ScanConfig {
        cwd: cwd.to_owned(),
        dot: false,
        absolute: false,
        follow_symlinks: false,
        throw_on_broken: false,
        only_files: true,
    }
}

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

#[test]
fn glob_patterns_match_paths() {
    let p = GlobPattern::new("**/*.baml").unwrap();
    assert!(p.is_match("main.baml"));
    assert!(p.is_match("a/b/main.baml"));
    assert!(!p.is_match("main.rs"));
    let p = GlobPattern::new("src/{a,b}?.txt").unwrap();
    assert!(p.is_match("src/a1.txt"));
    assert!(p.is_match("src/bZ.txt"));
    assert!(!p.is_match("src/c1.txt"));
    let p = GlobPattern::new("!*.tmp").unwrap();
    assert!(p.is_match("keep.txt"));
    assert!(!p.is_match("drop.tmp"));
    assert!(GlobPattern::new("[a-z]*").unwrap().is_match("x1"));
}

/// The same tree, built on whichever file system the test uses.
const TREE: &[(&str, &[u8])] = &[
    ("a.baml", b""),
    ("b.txt", b""),
    ("src/c.baml", b""),
    ("src/deep/d.baml", b""),
    (".hidden/e.baml", b""),
    ("src/.f.baml", b""),
];

fn check_scan(scan: impl Fn(&GlobPattern, &ScanConfig) -> Result<Vec<String>, String>, root: &str) {
    let pat = GlobPattern::new("**/*.baml").unwrap();
    assert_eq!(
        sorted(scan(&pat, &config(root)).unwrap()),
        ["a.baml", "src/c.baml", "src/deep/d.baml"]
    );

    let mut with_dot = config(root);
    with_dot.dot = true;
    assert_eq!(
        sorted(scan(&pat, &with_dot).unwrap()),
        [
            ".hidden/e.baml",
            "a.baml",
            "src/.f.baml",
            "src/c.baml",
            "src/deep/d.baml"
        ]
    );

    let mut dirs = config(root);
    dirs.only_files = false;
    let all = GlobPattern::new("src/*").unwrap();
    assert_eq!(
        sorted(scan(&all, &dirs).unwrap()),
        ["src/c.baml", "src/deep"]
    );

    let mut abs = config(root);
    abs.absolute = true;
    let one = GlobPattern::new("src/deep/*.baml").unwrap();
    // Results use forward slashes on every platform.
    assert_eq!(
        scan(&one, &abs).unwrap(),
        [format!("{}/src/deep/d.baml", root.replace('\\', "/"))]
    );

    let dot_rel = GlobPattern::new("./src/*.baml").unwrap();
    assert_eq!(scan(&dot_rel, &config(root)).unwrap(), ["src/c.baml"]);

    let missing = scan(&pat, &config(&format!("{root}/missing")));
    assert!(missing.unwrap_err().starts_with("Walk error"));
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn os_scan() {
    let root = std::env::temp_dir().join(format!("baml_std_glob_test_{}", std::process::id()));
    for (path, data) in TREE {
        let full = root.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, data).unwrap();
    }
    let root_s = root.to_string_lossy().into_owned();
    check_scan(os::run_scan, &root_s);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn vfs_scan() {
    use baml_native_rt::vfs::Vfs;

    let mut v = Vfs::new();
    for (path, data) in TREE {
        let full = format!("/proj/{path}");
        v.create_dir_all(full.rsplit_once('/').unwrap().0).unwrap();
        v.write(&full, data).unwrap();
    }
    check_scan(|p, c| vfs::run_scan(&v, p, c), "/proj");

    // Relative roots resolve against the VFS working directory; `/` works as a root.
    v.set_cwd("/proj").unwrap();
    let pat = GlobPattern::new("src/deep/*.baml").unwrap();
    assert_eq!(
        vfs::run_scan(&v, &pat, &config(".")).unwrap(),
        ["src/deep/d.baml"]
    );
    let mut abs = config("/");
    abs.absolute = true;
    let rooted = GlobPattern::new("/proj/*.baml").unwrap();
    assert_eq!(vfs::run_scan(&v, &rooted, &abs).unwrap(), ["/proj/a.baml"]);
    // A file as the root yields nothing, as walkdir does.
    assert!(
        vfs::run_scan(&v, &pat, &config("/proj/a.baml"))
            .unwrap()
            .is_empty()
    );
}
