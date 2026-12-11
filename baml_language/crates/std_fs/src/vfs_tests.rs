//! `baml.fs` behaviour on the virtual file system. These mirror the
//! operating-system backend's tests and add VFS-specific cases.

#![allow(clippy::used_underscore_items)]

extern crate bex2_runtime;

use std::{
    future::Future,
    pin::pin,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
    thread::Thread,
};

use super::*;
use crate::bindings::fs::{File::Rust as _, Lock::Rust as _, Rust as _};

struct ThreadWaker(Thread);

impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

fn block_on<F: Future>(fut: F) -> F::Output {
    let mut fut = pin!(fut);
    let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    loop {
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(val) => return val,
            Poll::Pending => std::thread::park(),
        }
    }
}

/// Polls once and requires the future to be ready, as VFS operations are.
fn ready<F: Future>(fut: F) -> F::Output {
    let mut fut = pin!(fut);
    let mut cx = Context::from_waker(Waker::noop());
    match fut.as_mut().poll(&mut cx) {
        Poll::Ready(val) => val,
        Poll::Pending => panic!("VFS operation did not complete on first poll"),
    }
}

fn io_message<T>(res: Result<T, OwnedThrow<Io::Owned>>) -> String {
    match res {
        Err(OwnedThrow::Error(Io::Owned { message })) => message,
        Err(other) => panic!("expected an Io error, got {other:?}"),
        Ok(_) => panic!("expected an Io error, got Ok"),
    }
}

#[test]
fn fs_roundtrip_read_write_metadata_and_atomic() {
    let dir = ready(Natives::make_temp_dir("roundtrip".to_string())).unwrap();
    let path_s = format!("{dir}/hello.txt");
    let atomic_s = format!("{dir}/atomic.txt");
    let sub_s = format!("{dir}/nested/child");

    assert!(!ready(Natives::exists(path_s.clone())).unwrap());
    let written = ready(Natives::write_bytes(
        path_s.clone(),
        b"hello world".to_vec(),
    ))
    .unwrap();
    assert_eq!(written, 11);
    assert!(ready(Natives::exists(path_s.clone())).unwrap());
    assert_eq!(ready(Natives::size(path_s.clone())).unwrap(), 11);
    assert_eq!(ready(Natives::read(path_s.clone())).unwrap(), "hello world");

    let meta = ready(Natives::metadata(path_s.clone())).unwrap();
    assert!(meta.is_file);
    assert!(!meta.is_dir);
    assert!(!meta.is_executable);
    assert!(meta.modified_ms.is_some_and(|ms| ms > 1_600_000_000_000));

    ready(Natives::write_atomic(
        atomic_s.clone(),
        b"atomic payload".to_vec(),
    ))
    .unwrap();
    assert_eq!(ready(Natives::read(atomic_s)).unwrap(), "atomic payload");

    ready(Natives::mkdir(
        sub_s.clone(),
        MkdirOptions::Owned { recursive: true },
    ))
    .unwrap();
    assert!(ready(Natives::metadata(sub_s)).unwrap().is_dir);

    let entries = ready(Natives::read_dir(dir.clone())).unwrap();
    assert!(entries.iter().any(|e| e.name == "hello.txt" && e.is_file));
    assert!(entries.iter().any(|e| e.name == "nested" && e.is_dir));
    assert!(entries.iter().all(|e| !e.is_symlink));

    let canon = ready(Natives::canonicalize(format!("{dir}/nested/../hello.txt"))).unwrap();
    assert_eq!(canon, path_s);

    ready(Natives::remove(path_s.clone())).unwrap();
    assert!(!ready(Natives::exists(path_s)).unwrap());
    ready(Natives::remove_dir_all(dir.clone())).unwrap();
    // Idempotent remove_dir_all on a missing path succeeds.
    ready(Natives::remove_dir_all(dir)).unwrap();
}

#[test]
fn file_handle_read_write_seek_and_close() {
    let handle = ready(Natives::open("/stream.bin".to_string(), Mode::WPlus)).unwrap();
    assert_eq!(ready(handle._write_some(b"abcdef".to_vec())).unwrap(), 6);
    ready(handle._flush()).unwrap();
    assert_eq!(ready(handle.seek_from(Whence::Start, 2)).unwrap(), 2);
    assert_eq!(ready(handle._read(2)).unwrap(), Some(b"cd".to_vec()));
    assert_eq!(ready(handle._bytes()).unwrap(), b"ef".to_vec());
    assert_eq!(ready(handle._read(4)).unwrap(), None);
    assert_eq!(ready(handle._read(0)).unwrap(), Some(Vec::new()));
    assert!(ready(handle.seek_from(Whence::Start, -1)).is_err());
    assert_eq!(ready(handle.seek_from(Whence::End, -1)).unwrap(), 5);
    assert_eq!(ready(handle.seek_from(Whence::Current, -5)).unwrap(), 0);

    ready(handle.close()).unwrap();
    // Idempotent close succeeds; operations after close fail with Io.
    ready(handle.close()).unwrap();
    assert_eq!(io_message(ready(handle._read(4))), "File handle is closed");
    assert!(ready(handle._write_some(b"x".to_vec())).is_err());
    assert!(ready(handle.seek_from(Whence::Start, 0)).is_err());
    assert_eq!(vfs::global().open_file_count(), 0);
}

#[test]
fn open_modes_follow_the_os_backend() {
    ready(Natives::write_bytes("/m.txt".to_string(), b"0123".to_vec())).unwrap();

    let r = ready(Natives::open("/m.txt".to_string(), Mode::R)).unwrap();
    assert!(ready(r._write_some(b"x".to_vec())).is_err());
    assert_eq!(ready(r._bytes()).unwrap(), b"0123");
    drop(r);

    let rp = ready(Natives::open("/m.txt".to_string(), Mode::RPlus)).unwrap();
    ready(rp._write_some(b"ab".to_vec())).unwrap();
    assert_eq!(ready(rp._bytes()).unwrap(), b"23");
    drop(rp);
    assert_eq!(ready(Natives::read("/m.txt".to_string())).unwrap(), "ab23");

    let a = ready(Natives::open("/m.txt".to_string(), Mode::A)).unwrap();
    ready(a._write_some(b"Z".to_vec())).unwrap();
    assert!(ready(a._read(1)).is_err());
    drop(a);
    assert_eq!(ready(Natives::read("/m.txt".to_string())).unwrap(), "ab23Z");

    let ap = ready(Natives::open("/m.txt".to_string(), Mode::APlus)).unwrap();
    ready(ap.seek_from(Whence::Start, 0)).unwrap();
    ready(ap._write_some(b"!".to_vec())).unwrap();
    ready(ap.seek_from(Whence::Start, 0)).unwrap();
    assert_eq!(ready(ap._bytes()).unwrap(), b"ab23Z!");
    drop(ap);

    let w = ready(Natives::open("/m.txt".to_string(), Mode::W)).unwrap();
    drop(w);
    assert_eq!(ready(Natives::size("/m.txt".to_string())).unwrap(), 0);

    match ready(Natives::open("/missing/x".to_string(), Mode::R)) {
        Err(OpenError::Io(Io::Owned { message })) => {
            assert_eq!(
                message,
                "Failed to open '/missing/x': No such file or directory"
            );
        }
        _ => panic!("expected OpenError::Io"),
    }
    // Dropping handles closed them.
    assert_eq!(vfs::global().open_file_count(), 0);
}

#[test]
fn errors_have_the_os_backend_shape() {
    ready(Natives::mkdir(
        "/d".to_string(),
        MkdirOptions::Owned { recursive: false },
    ))
    .unwrap();
    ready(Natives::write_bytes("/d/f".to_string(), Vec::new())).unwrap();

    assert_eq!(
        io_message(ready(Natives::mkdir(
            "/d".to_string(),
            MkdirOptions::Owned { recursive: false }
        ))),
        "Failed to create directory '/d': File exists"
    );
    assert_eq!(
        io_message(ready(Natives::remove_dir("/d".to_string()))),
        "Failed to remove directory '/d': Directory not empty"
    );
    assert_eq!(
        io_message(ready(Natives::remove("/d".to_string()))),
        "Failed to remove '/d': Is a directory"
    );
    assert_eq!(
        io_message(ready(Natives::size("/nope".to_string()))),
        "Failed to stat '/nope': No such file or directory"
    );
    assert_eq!(
        io_message(ready(Natives::rename(
            "/nope".to_string(),
            "/x".to_string()
        ))),
        "Failed to rename '/nope' to '/x': No such file or directory"
    );
    assert_eq!(
        io_message(ready(Natives::exists("/d/f/x".to_string()))),
        "Failed to check '/d/f/x': Not a directory"
    );
    assert!(matches!(
        ready(Natives::read("/d".to_string())),
        Err(ReadError::Io(_))
    ));
}

#[test]
fn read_rejects_invalid_utf8() {
    ready(Natives::write_bytes("/bin".to_string(), vec![0xff, 0xfe])).unwrap();
    assert!(matches!(
        ready(Natives::read("/bin".to_string())),
        Err(ReadError::ParseError(_))
    ));
}

#[test]
fn chmod_records_the_mode_and_symlink_is_unavailable() {
    ready(Natives::write_bytes("/run.sh".to_string(), Vec::new())).unwrap();
    ready(Natives::chmod("/run.sh".to_string(), 0o755)).unwrap();
    assert!(
        ready(Natives::metadata("/run.sh".to_string()))
            .unwrap()
            .is_executable
    );
    assert_eq!(vfs::global().metadata("/run.sh").unwrap().mode, 0o755);
    assert!(matches!(
        ready(Natives::chmod("/run.sh".to_string(), 0o17777)),
        Err(ChmodError::InvalidArgument(_))
    ));
    assert!(matches!(
        ready(Natives::chmod("/nope".to_string(), 0o644)),
        Err(ChmodError::Io(_))
    ));

    match ready(Natives::symlink("/run.sh".to_string(), "/link".to_string())) {
        Err(OwnedThrow::Panic(OwnedPanic::HostUnavailable(p))) => {
            assert_eq!(p.resource, "filesystem");
        }
        other => panic!("expected HostUnavailable, got {other:?}"),
    }
}

#[test]
fn make_temp_dir_validates_prefix() {
    let a = ready(Natives::make_temp_dir("t".to_string())).unwrap();
    let b = ready(Natives::make_temp_dir("t".to_string())).unwrap();
    assert_ne!(a, b);
    assert!(a.starts_with("/tmp/t"));
    assert!(matches!(
        ready(Natives::make_temp_dir("a/b".to_string())),
        Err(MakeTempDirError::InvalidArgument(_))
    ));
}

#[test]
fn lock_acquire_contend_and_release() {
    let path_s = "/locks/sub/app.lock".to_string();
    let held = ready(Natives::lock(path_s.clone(), 100)).unwrap();
    assert!(ready(Natives::exists(path_s.clone())).unwrap());

    // Contended with a zero timeout fails immediately; with a timeout it waits.
    assert_eq!(
        io_message(ready(Natives::lock(path_s.clone(), 0))),
        "Timed out waiting for filesystem lock"
    );
    let started = std::time::Instant::now();
    assert_eq!(
        io_message(block_on(Natives::lock(path_s.clone(), 30))),
        "Timed out waiting for filesystem lock"
    );
    assert!(started.elapsed() >= std::time::Duration::from_millis(30));

    ready(held.close());
    let reacquired = ready(Natives::lock(path_s.clone(), 100)).unwrap();
    // Dropping a lock releases it too.
    drop(reacquired);
    let again = ready(Natives::lock(path_s, 100)).unwrap();
    ready(again.close());
    ready(again.close());
}

#[test]
fn lock_waiter_wakes_when_the_holder_releases() {
    let path_s = "/w.lock".to_string();
    let held = ready(Natives::lock(path_s.clone(), 100)).unwrap();
    let mut waiting = pin!(Natives::lock(path_s, 60_000));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(waiting.as_mut().poll(&mut cx).is_pending());
    ready(held.close());
    match waiting.as_mut().poll(&mut cx) {
        Poll::Ready(Ok(lock)) => ready(lock.close()),
        _ => panic!("waiter should take the released lock"),
    }
}

#[test]
fn lock_reports_path_errors() {
    ready(Natives::write_bytes("/file".to_string(), Vec::new())).unwrap();
    let msg = io_message(ready(Natives::lock("/file/x.lock".to_string(), 0)));
    assert!(
        msg.starts_with("Failed to create parent directories for '/file/x.lock'"),
        "{msg}"
    );
}

#[test]
fn lock_path_with_dot_dot_creates_parents_as_the_os_backend_does() {
    // The operating-system backend creates `Path::parent` of the lock path,
    // here `/lockdirs/a/b/..`, which creates `/lockdirs/a/b`.
    let lock = ready(Natives::lock("/lockdirs/a/b/../c.lock".to_string(), 0)).unwrap();
    let v = vfs::global();
    assert!(v.metadata("/lockdirs/a/b").unwrap().is_dir());
    assert!(v.metadata("/lockdirs/a/c.lock").unwrap().is_file());
    drop(v);
    drop(lock);
}

#[test]
fn program_writes_reach_the_change_log() {
    let _ = vfs::global().drain_changes();
    ready(Natives::write_bytes("/out.txt".to_string(), b"x".to_vec())).unwrap();
    let changes = vfs::global().drain_changes();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].kind, vfs::ChangeKind::Write);
    assert_eq!(changes[0].path, "/out.txt");
}
