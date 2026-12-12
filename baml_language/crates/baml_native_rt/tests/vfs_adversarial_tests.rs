//! Adversarial tests of the in-memory virtual file system
//! (`baml_native_rt::vfs`), aimed at semantics the unit tests do not reach:
//! the change log seen by a mirroring host, handles across renames and
//! unlinks, deep trees, and odd paths.

#![allow(clippy::unwrap_used)]

// Links the definitions of the `baml_native_rt_*` hooks.
extern crate bex2_runtime;

use std::{
    io::{ErrorKind, SeekFrom},
    sync::atomic::{AtomicI64, AtomicU8, Ordering},
};

use baml_native_rt::vfs::{Change, ChangeKind, MAX_CHANGES, OpenOptions, TEMP_DIR, Vfs, host_api};

static CLOCK: AtomicI64 = AtomicI64::new(1_000);
static RANDOM: AtomicU8 = AtomicU8::new(0);

fn test_clock() -> i64 {
    CLOCK.fetch_add(1_000, Ordering::Relaxed)
}

fn test_random(buf: &mut [u8]) {
    for b in buf {
        *b = RANDOM.fetch_add(7, Ordering::Relaxed);
    }
}

fn vfs() -> Vfs {
    Vfs::with_sources(test_clock, test_random)
}

const RW: OpenOptions = OpenOptions::new().read(true).write(true);
const WC: OpenOptions = OpenOptions::new().write(true).create(true);

/// Replays a change log onto a model of the host's mirror: the set of paths
/// that exist, given the paths that existed before.
fn replay(mirror: &mut Vec<String>, changes: &[Change]) {
    for c in changes {
        match c.kind {
            ChangeKind::Write | ChangeKind::Mkdir => {
                if !mirror.contains(&c.path) {
                    mirror.push(c.path.clone());
                }
            }
            ChangeKind::Remove => {
                let prefix = format!("{}/", c.path);
                mirror.retain(|p| *p != c.path && !p.starts_with(&prefix));
            }
            ChangeKind::Rename => {
                let to = c.to.clone().unwrap();
                let prefix = format!("{}/", c.path);
                let to_prefix = format!("{to}/");
                mirror.retain(|p| *p != to && !p.starts_with(&to_prefix));
                for p in mirror.iter_mut() {
                    if *p == c.path {
                        p.clone_from(&to);
                    } else if let Some(rest) = p.strip_prefix(&prefix) {
                        *p = format!("{to}/{rest}");
                    }
                }
            }
            ChangeKind::Overflow => panic!("unexpected overflow"),
        }
    }
    mirror.sort();
}

/// Every path in the VFS except `/` and `/tmp`, sorted.
fn tree(v: &Vfs) -> Vec<String> {
    fn walk(v: &Vfs, dir: &str, out: &mut Vec<String>) {
        for e in v.read_dir(dir).unwrap() {
            let p = if dir == "/" {
                format!("/{}", e.name)
            } else {
                format!("{dir}/{}", e.name)
            };
            out.push(p.clone());
            if v.metadata(&p).unwrap().is_dir() {
                walk(v, &p, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(v, "/", &mut out);
    out.retain(|p| p != TEMP_DIR);
    out.sort();
    out
}

// ── Change log as seen by a mirroring host ──────────────────────────────────

#[test]
fn write_through_handle_after_rename_is_logged_under_the_new_path() {
    let mut v = vfs();
    let id = v.open("/a.txt", WC).unwrap();
    v.rename("/a.txt", "/b.txt").unwrap();
    v.file_write(id, b"data").unwrap();
    v.close(id);
    let mut mirror = Vec::new();
    replay(&mut mirror, &v.drain_changes());
    assert_eq!(mirror, tree(&v), "host mirror diverged from the VFS");
}

#[test]
fn write_through_handle_in_renamed_directory_is_logged_under_the_new_path() {
    let mut v = vfs();
    v.create_dir("/d").unwrap();
    let id = v.open("/d/f", WC).unwrap();
    v.rename("/d", "/e").unwrap();
    v.file_write(id, b"x").unwrap();
    v.close(id);
    let mut mirror = Vec::new();
    replay(&mut mirror, &v.drain_changes());
    assert_eq!(mirror, tree(&v), "host mirror diverged from the VFS");
}

#[test]
fn write_through_handle_after_unlink_does_not_recreate_the_path() {
    let mut v = vfs();
    let id = v.open("/gone", WC).unwrap();
    v.remove_file("/gone").unwrap();
    v.file_write(id, b"still writable").unwrap();
    v.close(id);
    assert!(!v.exists("/gone").unwrap());
    let mut mirror = Vec::new();
    replay(&mut mirror, &v.drain_changes());
    assert_eq!(mirror, tree(&v), "host mirror diverged from the VFS");
}

#[test]
fn write_through_handle_after_write_atomic_replaced_the_file() {
    // The handle refers to the old inode; the path now names a new file.
    let mut v = vfs();
    v.write("/f", b"old").unwrap();
    let id = v.open("/f", RW).unwrap();
    v.write_atomic("/f", b"new").unwrap();
    v.drain_changes();
    v.file_write(id, b"OLD").unwrap();
    v.close(id);
    assert_eq!(v.read("/f").unwrap(), b"new");
    // Nothing visible at any path changed, so nothing should be logged for
    // the write through the stale handle.
    assert_eq!(v.drain_changes(), Vec::<Change>::new());
}

#[test]
fn zero_length_write_past_end_does_not_extend_the_file() {
    // POSIX `write` of zero bytes does not change the file size.
    let mut v = vfs();
    let id = v.open("/z", WC).unwrap();
    v.file_seek(id, SeekFrom::Start(1 << 20)).unwrap();
    assert_eq!(v.file_write(id, b"").unwrap(), 0);
    v.close(id);
    assert_eq!(v.metadata("/z").unwrap().len, 0);
}

#[test]
fn sparse_write_is_zero_filled_and_logged() {
    let mut v = vfs();
    let id = v.open("/s", WC).unwrap();
    v.drain_changes();
    v.file_seek(id, SeekFrom::Start(10)).unwrap();
    v.file_write(id, b"x").unwrap();
    v.close(id);
    let data = v.read("/s").unwrap();
    assert_eq!(data.len(), 11);
    assert!(data[..10].iter().all(|&b| b == 0));
    assert_eq!(v.drain_changes().len(), 1);
}

#[test]
fn append_ignores_a_moved_cursor_and_reads_at_the_limit() {
    let mut v = vfs();
    v.write("/a", b"0123").unwrap();
    let id = v
        .open("/a", OpenOptions::new().read(true).append(true))
        .unwrap();
    v.file_seek(id, SeekFrom::Start(1)).unwrap();
    v.file_write(id, b"45").unwrap();
    assert_eq!(v.read("/a").unwrap(), b"012345");
    // The cursor is at the end after an append.
    assert_eq!(v.file_read(id, 10).unwrap(), b"");
    v.file_seek(id, SeekFrom::Start(6)).unwrap();
    assert_eq!(v.file_read(id, 0).unwrap(), b"");
    v.file_seek(id, SeekFrom::End(-6)).unwrap();
    assert_eq!(v.file_read(id, 6).unwrap(), b"012345");
    assert_eq!(v.file_read(id, 6).unwrap(), b"");
    assert_eq!(
        v.file_seek(id, SeekFrom::End(-7)).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        v.file_seek(id, SeekFrom::Current(i64::MIN))
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    v.file_seek(id, SeekFrom::Start(u64::MAX >> 1)).unwrap();
    assert_eq!(v.file_read(id, 4).unwrap(), b"");
    v.close(id);
}

#[test]
fn write_at_maximum_position_fails_cleanly() {
    let mut v = vfs();
    let id = v.open("/m", RW.create(true)).unwrap();
    v.file_seek(id, SeekFrom::Start(i64::MAX as u64)).unwrap();
    assert!(v.file_write(id, b"x").is_err());
    v.close(id);
    assert_eq!(v.metadata("/m").unwrap().len, 0);
}

// ── Deep trees and long paths ───────────────────────────────────────────────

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

/// Depth of the deep-tree tests: a path of about 20 KB.
const DEPTH: usize = 10_000;

/// Builds `/deep/d/d/.../leaf`, `depth` directories below `/deep`, bottom-up
/// with renames so that every operation uses a short path.
fn deep_tree(v: &mut Vfs, depth: usize) {
    v.create_dir("/b0").unwrap();
    v.write("/b0/leaf", b"x").unwrap();
    for i in 1..depth {
        v.create_dir(&format!("/b{i}")).unwrap();
        v.rename(&format!("/b{}", i - 1), &format!("/b{i}/d"))
            .unwrap();
    }
    v.create_dir("/deep").unwrap();
    v.rename(&format!("/b{}", depth - 1), "/deep/d").unwrap();
}

#[test]
fn removing_a_very_deep_tree_does_not_overflow_the_stack() {
    on_small_stack(|| {
        let mut v = vfs();
        deep_tree(&mut v, DEPTH);
        v.remove_dir_all("/deep").unwrap();
        assert!(!v.exists("/deep").unwrap());
    });
}

#[test]
fn clearing_a_very_deep_tree_does_not_overflow_the_stack() {
    on_small_stack(|| {
        let mut v = vfs();
        deep_tree(&mut v, DEPTH);
        v.clear();
        assert!(!v.exists("/deep").unwrap());
    });
}

#[test]
fn path_edge_cases() {
    let mut v = vfs();
    // `..` above the root stays at the root.
    assert_eq!(v.canonicalize("/../../..").unwrap(), "/");
    assert_eq!(v.canonicalize("////tmp//.//").unwrap(), "/tmp");
    // Embedded NUL is rejected everywhere, never truncated.
    assert_eq!(
        v.write("/a\0b", b"").unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        v.rename("/tmp", "/x\0").unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        v.make_temp_dir("a\0").unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    // A very long single component works.
    let long = format!("/{}", "n".repeat(100_000));
    v.write(&long, b"x").unwrap();
    assert_eq!(v.read(&long).unwrap(), b"x");
    // Rename onto self, onto an ancestor, into a descendant.
    v.create_dir_all("/p/q/r").unwrap();
    v.rename("/p/q", "/p/./q").unwrap();
    assert_eq!(
        v.rename("/p/q", "/p/q/r/s").unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(
        v.rename("/p/q/r", "/p").unwrap_err().kind(),
        ErrorKind::DirectoryNotEmpty
    );
    assert_eq!(
        v.rename("/p", "/").unwrap_err().kind(),
        ErrorKind::ResourceBusy
    );
    assert!(v.metadata("/p/q/r").unwrap().is_dir());
}

#[test]
fn removing_a_directory_with_open_files_keeps_their_data() {
    let mut v = vfs();
    v.create_dir_all("/d/e").unwrap();
    v.write("/d/e/f", b"hello").unwrap();
    let id = v.open("/d/e/f", RW).unwrap();
    v.remove_dir_all("/d").unwrap();
    assert_eq!(v.file_read(id, 100).unwrap(), b"hello");
    v.file_write(id, b"!").unwrap();
    v.file_seek(id, SeekFrom::Start(0)).unwrap();
    assert_eq!(v.file_read(id, 100).unwrap(), b"hello!");
    v.close(id);
    v.close(id);
    assert_eq!(v.open_file_count(), 0);
}

#[test]
fn locks_survive_unlink_clear_and_double_unlock() {
    let mut v = vfs();
    let a = v.try_lock("/locks/x.lock").unwrap();
    assert_eq!(
        v.try_lock("/locks/x.lock").unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    v.clear();
    // The lock file is gone; a new one can be locked.
    let b = v.try_lock("/locks/x.lock").unwrap();
    v.unlock(a);
    v.unlock(a);
    assert_eq!(
        v.try_lock("/locks/x.lock").unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    v.unlock(b);
    let c = v.try_lock("/locks/x.lock").unwrap();
    v.unlock(c);
    assert_eq!(v.try_lock("/").unwrap_err().kind(), ErrorKind::IsADirectory);
}

#[test]
fn temp_dir_name_collisions_are_retried() {
    // A random source that always returns the same bytes collides after the
    // first directory.
    fn fixed(buf: &mut [u8]) {
        buf.fill(1);
    }
    let mut v = Vfs::with_sources(test_clock, fixed);
    let first = v.make_temp_dir("p").unwrap();
    assert_eq!(
        v.make_temp_dir("p").unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    assert_eq!(v.metadata(&first).unwrap().mode, 0o700);
    // `/tmp` removed by the program is recreated.
    v.remove_dir_all(TEMP_DIR).unwrap();
    v.make_temp_dir("q").unwrap();
}

#[test]
fn change_log_overflow_then_drain_during_mutation() {
    let mut v = vfs();
    for i in 0..MAX_CHANGES + 10 {
        v.create_dir(&format!("/d{i}")).unwrap();
    }
    let first = v.drain_changes();
    assert_eq!(first.len(), MAX_CHANGES + 1);
    assert_eq!(first.last().unwrap().kind, ChangeKind::Overflow);
    // Draining resets the overflow: the next overflow is reported again.
    for i in 0..=MAX_CHANGES {
        v.remove_dir(&format!("/d{i}")).unwrap();
    }
    let second = v.drain_changes();
    assert_eq!(second.len(), MAX_CHANGES + 1);
    assert_eq!(second.last().unwrap().kind, ChangeKind::Overflow);
}

#[test]
fn host_api_rejects_and_reports() {
    // The host writes through the global VFS.
    assert_eq!(
        host_api::error_code(&host_api::remove("/", true).unwrap_err()),
        -7
    );
    assert_eq!(
        host_api::error_code(&host_api::remove("/", false).unwrap_err()),
        -7
    );
    host_api::write_file("/h/x", b"1").unwrap();
    // Creating the parent `/h/x` fails because it is a file (`mkdir -p`
    // reports `EEXIST`, `open` would report `ENOTDIR`); either is fine.
    let code = host_api::error_code(&host_api::write_file("/h/x/y", b"1").unwrap_err());
    assert!(code == -2 || code == -3, "{code}");
    assert_eq!(
        host_api::error_code(&host_api::set_cwd("/h/x").unwrap_err()),
        -3
    );
    assert_eq!(
        host_api::error_code(&host_api::mkdir("/h/x").unwrap_err()),
        -2
    );
    // A trailing slash names a directory: writing a file there must fail
    // rather than create a file named `d`.
    assert!(host_api::write_file("/h/d/", b"1").is_err());
    assert!(host_api::stat("/h/d").is_err());
}
