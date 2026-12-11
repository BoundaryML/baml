//! Adversarial tests of the VFS glob walker: very deep trees, thousands of
//! entries, and pathological patterns.

use baml_native_rt::vfs::Vfs;

use super::*;

fn config() -> ScanConfig {
    ScanConfig {
        cwd: "/".to_owned(),
        dot: false,
        absolute: true,
        follow_symlinks: false,
        throw_on_broken: false,
        only_files: true,
    }
}

/// Runs `f` on a thread with a 1 MiB stack, the default stack of a
/// `wasm32-unknown-unknown` Rust program.
fn on_small_stack(f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(f)
        .unwrap()
        .join()
        .expect("thread panicked");
}

#[test]
fn walks_a_very_deep_tree_without_overflowing_the_stack() {
    on_small_stack(|| {
        const DEPTH: usize = 10_000;
        let mut v = Vfs::new();
        // Built bottom-up with renames so every operation uses a short path.
        v.create_dir("/b0").unwrap();
        v.write("/b0/leaf.baml", b"x").unwrap();
        for i in 1..DEPTH {
            v.create_dir(&format!("/b{i}")).unwrap();
            v.rename(&format!("/b{}", i - 1), &format!("/b{i}/d"))
                .unwrap();
        }
        let pat = GlobPattern::new("**/*.baml").unwrap();
        let found = vfs::run_scan(&v, &pat, &config()).unwrap();
        assert_eq!(found.len(), 1);
        assert!(found[0].ends_with("/d/leaf.baml"));
    });
}

#[test]
fn thousands_of_entries_in_preorder_and_name_order() {
    let mut v = Vfs::new();
    for d in 0..50 {
        for f in 0..100 {
            v.create_dir_all(&format!("/p/d{d:02}")).unwrap();
            v.write(&format!("/p/d{d:02}/f{f:03}.txt"), b"").unwrap();
        }
        v.write(&format!("/p/d{d:02}/.hidden"), b"").unwrap();
    }
    let mut cfg = config();
    cfg.cwd = "/p".to_owned();
    cfg.absolute = false;
    let found = vfs::run_scan(&v, &GlobPattern::new("**/*").unwrap(), &cfg).unwrap();
    assert_eq!(found.len(), 5000);
    let mut sorted = found.clone();
    sorted.sort();
    assert_eq!(found, sorted);
    // Pathological patterns finish quickly (the regex engine is linear).
    let start = std::time::Instant::now();
    let nasty = format!("{}b", "*a".repeat(50));
    let _ = vfs::run_scan(&v, &GlobPattern::new(&nasty).unwrap(), &cfg).unwrap();
    let _ = vfs::run_scan(&v, &GlobPattern::new("**/**/**/**/**/*.txt").unwrap(), &cfg).unwrap();
    assert!(start.elapsed().as_secs() < 10);
}
