#![allow(clippy::many_single_char_names)]

use std::{
    io::{ErrorKind, SeekFrom},
    sync::{
        Arc,
        atomic::{AtomicI64, AtomicU8, AtomicUsize, Ordering},
    },
    task::{Wake, Waker},
};

use super::{host_api::*, *};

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

#[track_caller]
fn kind<T: std::fmt::Debug>(res: io::Result<T>) -> ErrorKind {
    res.expect_err("expected an error").kind()
}

fn names(v: &Vfs, path: &str) -> Vec<String> {
    v.read_dir(path)
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect()
}

const RW: OpenOptions = OpenOptions::new().read(true).write(true);

// ── Paths ───────────────────────────────────────────────────────────────────

#[test]
fn new_vfs_has_root_and_tmp() {
    let v = vfs();
    assert!(v.metadata("/").unwrap().is_dir());
    assert!(v.metadata(TEMP_DIR).unwrap().is_dir());
    assert_eq!(names(&v, "/"), ["tmp"]);
    assert_eq!(v.cwd(), "/");
}

#[test]
fn path_normalisation() {
    let mut v = vfs();
    v.create_dir_all("/a/b/c").unwrap();
    v.write("/a/b/f.txt", b"x").unwrap();

    for (path, expect) in [
        ("/a/b/c", "/a/b/c"),
        ("/a/b/c/", "/a/b/c"),
        ("//a///b//c//", "/a/b/c"),
        ("/a/./b/./c/.", "/a/b/c"),
        ("/a/b/c/..", "/a/b"),
        ("/a/b/c/../../b/c", "/a/b/c"),
        ("/..", "/"),
        ("/../../a", "/a"),
        ("/a/b/f.txt", "/a/b/f.txt"),
        ("/", "/"),
    ] {
        assert_eq!(v.canonicalize(path).unwrap(), expect, "{path}");
    }

    // `..` through a file or a missing directory fails, as POSIX resolution does.
    assert_eq!(
        kind(v.canonicalize("/a/b/f.txt/..")),
        ErrorKind::NotADirectory
    );
    assert_eq!(kind(v.canonicalize("/a/missing/../b")), ErrorKind::NotFound);
    // A trailing slash or dot requires a directory.
    assert_eq!(kind(v.metadata("/a/b/f.txt/")), ErrorKind::NotADirectory);
    assert_eq!(kind(v.metadata("/a/b/f.txt/.")), ErrorKind::NotADirectory);
    // A file used as a directory.
    assert_eq!(kind(v.metadata("/a/b/f.txt/x")), ErrorKind::NotADirectory);
    assert_eq!(kind(v.metadata("")), ErrorKind::NotFound);
    assert_eq!(kind(v.metadata("/a\0b")), ErrorKind::InvalidInput);
    assert_eq!(v.absolute("/a/../y/./z/").unwrap(), "/y/z");
}

#[test]
fn relative_paths_use_the_working_directory() {
    let mut v = vfs();
    v.create_dir_all("/work/sub").unwrap();
    v.set_cwd("/work").unwrap();
    assert_eq!(v.cwd(), "/work");
    v.write("note.txt", b"hi").unwrap();
    assert_eq!(v.read("/work/note.txt").unwrap(), b"hi");
    assert_eq!(v.read("./sub/../note.txt").unwrap(), b"hi");
    assert_eq!(v.canonicalize(".").unwrap(), "/work");
    assert_eq!(v.canonicalize("..").unwrap(), "/");
    assert_eq!(kind(v.set_cwd("/work/note.txt")), ErrorKind::NotADirectory);
    assert_eq!(kind(v.set_cwd("/nope")), ErrorKind::NotFound);
}

// ── Error kinds (as std::fs reports them on Linux) ─────────────────────────

#[test]
fn file_and_directory_error_kinds() {
    let mut v = vfs();
    v.create_dir("/d").unwrap();
    v.write("/d/f", b"1").unwrap();

    assert_eq!(kind(v.read("/missing")), ErrorKind::NotFound);
    assert_eq!(kind(v.read("/d")), ErrorKind::IsADirectory);
    assert_eq!(kind(v.write("/d", b"")), ErrorKind::IsADirectory);
    assert_eq!(kind(v.write("/new/", b"")), ErrorKind::IsADirectory);
    assert_eq!(kind(v.write("/missing/f", b"")), ErrorKind::NotFound);
    assert_eq!(kind(v.write("/d/f/g", b"")), ErrorKind::NotADirectory);

    assert_eq!(kind(v.create_dir("/d")), ErrorKind::AlreadyExists);
    assert_eq!(kind(v.create_dir("/d/f")), ErrorKind::AlreadyExists);
    assert_eq!(kind(v.create_dir("/")), ErrorKind::AlreadyExists);
    assert_eq!(kind(v.create_dir("/x/y")), ErrorKind::NotFound);
    assert_eq!(kind(v.create_dir("/d/f/y")), ErrorKind::NotADirectory);
    assert_eq!(kind(v.create_dir_all("/d/f")), ErrorKind::AlreadyExists);
    assert_eq!(kind(v.create_dir_all("/d/f/y/z")), ErrorKind::NotADirectory);
    v.create_dir_all("/d").unwrap();

    assert_eq!(kind(v.remove_file("/d")), ErrorKind::IsADirectory);
    assert_eq!(kind(v.remove_file("/d/f/")), ErrorKind::NotADirectory);
    assert_eq!(kind(v.remove_file("/d/nope")), ErrorKind::NotFound);
    assert_eq!(kind(v.remove_dir("/d/f")), ErrorKind::NotADirectory);
    assert_eq!(kind(v.remove_dir("/d")), ErrorKind::DirectoryNotEmpty);
    assert_eq!(kind(v.remove_dir("/")), ErrorKind::ResourceBusy);
    assert_eq!(kind(v.remove_dir("/nope")), ErrorKind::NotFound);
    assert_eq!(kind(v.remove_dir_all("/nope")), ErrorKind::NotFound);
    assert_eq!(kind(v.remove_dir_all("/d/f")), ErrorKind::NotADirectory);
    assert_eq!(kind(v.remove_dir_all("/")), ErrorKind::ResourceBusy);
    assert!(v.exists("/d").unwrap());

    assert_eq!(kind(v.read_dir("/d/f")), ErrorKind::NotADirectory);
    assert_eq!(kind(v.read_dir("/nope")), ErrorKind::NotFound);
    assert_eq!(kind(v.set_mode("/nope", 0o600)), ErrorKind::NotFound);
}

#[test]
fn exists_matches_std_fs_exists() {
    let mut v = vfs();
    v.write("/f", b"").unwrap();
    assert!(v.exists("/f").unwrap());
    assert!(v.exists("/tmp").unwrap());
    assert!(!v.exists("/nope").unwrap());
    assert!(!v.exists("/tmp/nope/deeper").unwrap());
    // A file used as a directory is an error, not `false`.
    assert_eq!(kind(v.exists("/f/x")), ErrorKind::NotADirectory);
}

// ── Files and handles ───────────────────────────────────────────────────────

#[test]
fn write_read_metadata_and_mode() {
    let mut v = vfs();
    v.write("/a.txt", b"hello").unwrap();
    let meta = v.metadata("/a.txt").unwrap();
    assert!(meta.is_file());
    assert_eq!(meta.len, 5);
    assert_eq!(meta.mode, DEFAULT_FILE_MODE);
    v.set_mode("/a.txt", 0o100_755).unwrap();
    assert_eq!(v.metadata("/a.txt").unwrap().mode, 0o755);
    v.write("/a.txt", b"hi").unwrap();
    assert_eq!(v.read("/a.txt").unwrap(), b"hi");
    assert!(v.metadata("/tmp").unwrap().is_dir());
    assert_eq!(v.metadata("/tmp").unwrap().len, 0);
}

#[test]
fn modification_times_come_from_the_clock() {
    let mut v = vfs();
    v.write("/f", b"1").unwrap();
    let t1 = v.metadata("/f").unwrap().modified_ns;
    let dir_t1 = v.metadata("/").unwrap().modified_ns;
    v.write("/f", b"2").unwrap();
    let t2 = v.metadata("/f").unwrap().modified_ns;
    assert!(t2 > t1);
    // Reading does not change the time; adding an entry changes the directory's.
    let _ = v.read("/f").unwrap();
    assert_eq!(v.metadata("/f").unwrap().modified_ns, t2);
    v.create_dir("/g").unwrap();
    assert!(v.metadata("/").unwrap().modified_ns > dir_t1);
}

#[test]
fn handle_read_write_seek() {
    let mut v = vfs();
    let f = v.open("/s.bin", RW.create(true).truncate(true)).unwrap();
    assert_eq!(v.file_write(f, b"abcdef").unwrap(), 6);
    v.file_flush(f).unwrap();
    assert_eq!(v.file_seek(f, SeekFrom::Start(2)).unwrap(), 2);
    assert_eq!(v.file_read(f, 2).unwrap(), b"cd");
    assert_eq!(v.file_read_to_end(f).unwrap(), b"ef");
    assert!(v.file_read(f, 4).unwrap().is_empty());
    assert_eq!(v.file_seek(f, SeekFrom::End(-1)).unwrap(), 5);
    assert_eq!(v.file_seek(f, SeekFrom::Current(-2)).unwrap(), 3);
    assert_eq!(
        kind(v.file_seek(f, SeekFrom::Current(-4))),
        ErrorKind::InvalidInput
    );
    assert_eq!(v.file_seek(f, SeekFrom::Current(0)).unwrap(), 3);
    assert_eq!(v.file_write(f, b"XY").unwrap(), 2);
    assert_eq!(v.read("/s.bin").unwrap(), b"abcXYf");

    // Seeking past the end and writing zero-fills the gap.
    assert_eq!(v.file_seek(f, SeekFrom::End(3)).unwrap(), 9);
    v.file_write(f, b"!").unwrap();
    assert_eq!(v.read("/s.bin").unwrap(), b"abcXYf\0\0\0!");
    v.close(f);
    assert_eq!(kind(v.file_read(f, 1)), ErrorKind::PermissionDenied);
    assert_eq!(kind(v.file_flush(f)), ErrorKind::PermissionDenied);
    // Closing twice is harmless.
    v.close(f);
    assert_eq!(v.open_file_count(), 0);
}

#[test]
fn open_modes() {
    let mut v = vfs();
    v.write("/f", b"0123").unwrap();

    // Read-only handles cannot write; write-only handles cannot read.
    let r = v.open("/f", OpenOptions::new().read(true)).unwrap();
    assert_eq!(kind(v.file_write(r, b"x")), ErrorKind::PermissionDenied);
    v.close(r);
    let w = v.open("/f", OpenOptions::new().write(true)).unwrap();
    assert_eq!(kind(v.file_read(w, 1)), ErrorKind::PermissionDenied);
    // Plain write mode overwrites from the start without truncating.
    v.file_write(w, b"ab").unwrap();
    v.close(w);
    assert_eq!(v.read("/f").unwrap(), b"ab23");

    // Append writes at the end regardless of position.
    let a = v
        .open("/f", OpenOptions::new().read(true).append(true))
        .unwrap();
    v.file_seek(a, SeekFrom::Start(0)).unwrap();
    v.file_write(a, b"Z").unwrap();
    assert_eq!(v.read("/f").unwrap(), b"ab23Z");
    v.file_seek(a, SeekFrom::Start(0)).unwrap();
    assert_eq!(v.file_read_to_end(a).unwrap(), b"ab23Z");
    v.close(a);

    // Truncate empties an existing file.
    let t = v
        .open("/f", OpenOptions::new().write(true).truncate(true))
        .unwrap();
    v.close(t);
    assert_eq!(v.read("/f").unwrap(), b"");

    // create_new fails on an existing file; plain open fails on a missing one.
    assert_eq!(
        kind(v.open("/f", OpenOptions::new().write(true).create_new(true))),
        ErrorKind::AlreadyExists
    );
    assert_eq!(
        kind(v.open("/g", OpenOptions::new().read(true))),
        ErrorKind::NotFound
    );
    let n = v
        .open("/g", OpenOptions::new().write(true).create_new(true))
        .unwrap();
    v.close(n);
    assert!(v.exists("/g").unwrap());

    // Invalid flag combinations, as std::fs::OpenOptions rejects them.
    for opts in [
        OpenOptions::new(),
        OpenOptions::new().read(true).truncate(true),
        OpenOptions::new().read(true).create(true),
        OpenOptions::new().append(true).truncate(true),
    ] {
        assert_eq!(
            kind(v.open("/f", opts)),
            ErrorKind::InvalidInput,
            "{opts:?}"
        );
    }
}

#[test]
fn directories_open_read_only() {
    let mut v = vfs();
    v.create_dir("/d").unwrap();
    let d = v.open("/d", OpenOptions::new().read(true)).unwrap();
    assert_eq!(kind(v.file_read(d, 1)), ErrorKind::IsADirectory);
    v.close(d);
    assert_eq!(
        kind(v.open("/d", OpenOptions::new().write(true))),
        ErrorKind::IsADirectory
    );
    assert_eq!(
        kind(v.open("/", OpenOptions::new().append(true))),
        ErrorKind::IsADirectory
    );
    assert_eq!(
        kind(v.open("/new/", OpenOptions::new().write(true).create(true))),
        ErrorKind::IsADirectory
    );
}

#[test]
fn removed_file_stays_readable_through_open_handle() {
    let mut v = vfs();
    v.write("/f", b"data").unwrap();
    let h = v.open("/f", RW).unwrap();
    v.remove_file("/f").unwrap();
    assert!(!v.exists("/f").unwrap());
    assert_eq!(v.file_read_to_end(h).unwrap(), b"data");
    v.file_write(h, b"!").unwrap();
    v.file_seek(h, SeekFrom::Start(0)).unwrap();
    assert_eq!(v.file_read_to_end(h).unwrap(), b"data!");
    // A new file at the same path is a different file.
    v.write("/f", b"new").unwrap();
    assert_eq!(v.read("/f").unwrap(), b"new");
    let inodes_before = v.inodes.len();
    v.close(h);
    assert_eq!(v.inodes.len(), inodes_before - 1);
}

#[test]
fn write_atomic_replaces_contents_in_one_step() {
    let mut v = vfs();
    v.write("/f", b"old").unwrap();
    let h = v.open("/f", OpenOptions::new().read(true)).unwrap();
    v.write_atomic("/f", b"new").unwrap();
    assert_eq!(v.read("/f").unwrap(), b"new");
    // The handle opened before the replace still sees the old file.
    assert_eq!(v.file_read_to_end(h).unwrap(), b"old");
    v.close(h);
    v.write_atomic("/fresh", b"x").unwrap();
    assert_eq!(v.read("/fresh").unwrap(), b"x");
    v.create_dir("/d").unwrap();
    assert_eq!(kind(v.write_atomic("/d", b"")), ErrorKind::IsADirectory);
    assert_eq!(kind(v.write_atomic("/no/f", b"")), ErrorKind::NotFound);
}

#[test]
fn large_files() {
    let mut v = vfs();
    let big: Vec<u8> = (0..8 * 1024 * 1024u32)
        .map(|i| u8::try_from(i % 251).unwrap())
        .collect();
    v.write("/big", &big).unwrap();
    assert_eq!(v.metadata("/big").unwrap().len, big.len() as u64);
    assert_eq!(v.read("/big").unwrap(), big);

    let h = v.open("/big", OpenOptions::new().read(true)).unwrap();
    let mut assembled = Vec::new();
    loop {
        let chunk = v.file_read(h, 1 << 20).unwrap();
        if chunk.is_empty() {
            break;
        }
        assert!(chunk.len() <= 1 << 20);
        assembled.extend_from_slice(&chunk);
    }
    assert_eq!(assembled, big);
    v.close(h);

    // A write far past the end that cannot be allocated fails instead of aborting.
    let w = v.open("/big", OpenOptions::new().write(true)).unwrap();
    v.file_seek(w, SeekFrom::Start(u64::MAX / 4)).unwrap();
    assert!(v.file_write(w, b"x").is_err());
    v.close(w);
}

// ── Rename and remove ───────────────────────────────────────────────────────

#[test]
fn rename_files_and_directories() {
    let mut v = vfs();
    v.create_dir_all("/src/inner").unwrap();
    v.write("/src/inner/f", b"f").unwrap();
    v.write("/a", b"a").unwrap();
    v.write("/b", b"b").unwrap();

    // File over file replaces it.
    v.rename("/a", "/b").unwrap();
    assert!(!v.exists("/a").unwrap());
    assert_eq!(v.read("/b").unwrap(), b"a");

    // Same path is a no-op.
    v.rename("/b", "/b").unwrap();
    v.rename("/b", "//./b").unwrap();
    assert_eq!(v.read("/b").unwrap(), b"a");

    // Directory moves with its contents.
    v.rename("/src", "/dst").unwrap();
    assert_eq!(v.read("/dst/inner/f").unwrap(), b"f");
    assert!(!v.exists("/src").unwrap());

    // Directory over an empty directory replaces it; over a non-empty one fails.
    v.create_dir("/empty").unwrap();
    v.rename("/dst", "/empty").unwrap();
    assert_eq!(v.read("/empty/inner/f").unwrap(), b"f");
    v.create_dir_all("/full/x").unwrap();
    assert_eq!(
        kind(v.rename("/empty", "/full")),
        ErrorKind::DirectoryNotEmpty
    );

    // Type mismatches.
    assert_eq!(kind(v.rename("/b", "/full")), ErrorKind::IsADirectory);
    assert_eq!(kind(v.rename("/full", "/b")), ErrorKind::NotADirectory);
    assert_eq!(kind(v.rename("/b", "/c/")), ErrorKind::NotADirectory);
    assert_eq!(kind(v.rename("/b/", "/c")), ErrorKind::NotADirectory);

    // Into its own subtree.
    assert_eq!(
        kind(v.rename("/full", "/full/x/y")),
        ErrorKind::InvalidInput
    );
    // Missing source or destination parent.
    assert_eq!(kind(v.rename("/nope", "/z")), ErrorKind::NotFound);
    assert_eq!(kind(v.rename("/b", "/no/z")), ErrorKind::NotFound);
    assert_eq!(kind(v.rename("/", "/z")), ErrorKind::ResourceBusy);
}

#[test]
fn rename_keeps_open_handles_working() {
    let mut v = vfs();
    v.write("/f", b"abc").unwrap();
    let h = v.open("/f", RW).unwrap();
    v.rename("/f", "/g").unwrap();
    v.file_seek(h, SeekFrom::End(0)).unwrap();
    v.file_write(h, b"d").unwrap();
    v.close(h);
    assert_eq!(v.read("/g").unwrap(), b"abcd");
}

#[test]
fn recursive_remove_frees_the_tree() {
    let mut v = vfs();
    let base = v.inodes.len();
    v.create_dir_all("/t/a/b/c").unwrap();
    for i in 0..10 {
        v.write(&format!("/t/a/f{i}"), b"x").unwrap();
        v.write(&format!("/t/a/b/c/g{i}"), b"y").unwrap();
    }
    v.remove_dir_all("/t").unwrap();
    assert!(!v.exists("/t").unwrap());
    assert_eq!(v.inodes.len(), base);
    v.create_dir("/e").unwrap();
    v.remove_dir("/e").unwrap();
    assert_eq!(v.inodes.len(), base);
}

#[test]
fn read_dir_lists_sorted_entries_with_types() {
    let mut v = vfs();
    v.create_dir("/d").unwrap();
    v.write("/d/b.txt", b"").unwrap();
    v.create_dir("/d/a").unwrap();
    v.write("/d/C", b"").unwrap();
    let entries = v.read_dir("/d").unwrap();
    assert_eq!(
        entries,
        vec![
            DirEntry {
                name: "C".into(),
                file_type: FileType::File
            },
            DirEntry {
                name: "a".into(),
                file_type: FileType::Dir
            },
            DirEntry {
                name: "b.txt".into(),
                file_type: FileType::File
            },
        ]
    );
}

// ── Temp dirs, locks, clear ─────────────────────────────────────────────────

#[test]
fn temp_dirs_are_unique_and_private() {
    let mut v = vfs();
    let a = v.make_temp_dir("job-").unwrap();
    let b = v.make_temp_dir("job-").unwrap();
    assert_ne!(a, b);
    assert!(a.starts_with("/tmp/job-"));
    assert_eq!(a.len(), "/tmp/job-".len() + 6);
    assert_eq!(v.metadata(&a).unwrap().mode, 0o700);
    assert_eq!(kind(v.make_temp_dir("a/b")), ErrorKind::InvalidInput);
    // The temp root is recreated if it was removed.
    v.remove_dir_all(TEMP_DIR).unwrap();
    assert!(v.make_temp_dir("x").is_ok());
}

struct CountWake(AtomicUsize);

impl Wake for CountWake {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn locks_contend_and_release() {
    let mut v = vfs();
    let l1 = v.try_lock("/locks/app.lock").unwrap();
    assert!(v.metadata("/locks/app.lock").unwrap().is_file());
    assert_eq!(
        kind(v.try_lock("/locks/../locks/app.lock")),
        ErrorKind::WouldBlock
    );
    // Other files lock independently.
    let l2 = v.try_lock("/locks/other.lock").unwrap();

    let counter = Arc::new(CountWake(AtomicUsize::new(0)));
    let waker = Waker::from(counter.clone());
    v.wait_for_unlock(&waker);
    v.wait_for_unlock(&waker);
    v.unlock(l1);
    assert_eq!(counter.0.load(Ordering::Relaxed), 1);
    let l3 = v.try_lock("/locks/app.lock").unwrap();
    v.unlock(l1);
    assert_eq!(kind(v.try_lock("/locks/app.lock")), ErrorKind::WouldBlock);
    v.unlock(l3);
    v.unlock(l2);
    // The lock file keeps its contents.
    v.write("/locks/app.lock", b"pid").unwrap();
    let l4 = v.try_lock("/locks/app.lock").unwrap();
    assert_eq!(v.read("/locks/app.lock").unwrap(), b"pid");
    v.unlock(l4);
    v.create_dir("/locks/dir").unwrap();
    assert_eq!(kind(v.try_lock("/locks/dir")), ErrorKind::IsADirectory);
}

#[test]
fn clear_resets_everything_but_open_handles() {
    let mut v = vfs();
    v.create_dir_all("/a/b").unwrap();
    v.write("/a/b/f", b"keep").unwrap();
    v.set_cwd("/a").unwrap();
    let h = v.open("/a/b/f", OpenOptions::new().read(true)).unwrap();
    v.clear();
    assert_eq!(names(&v, "/"), ["tmp"]);
    assert_eq!(v.cwd(), "/");
    assert!(v.drain_changes().is_empty());
    assert_eq!(v.file_read_to_end(h).unwrap(), b"keep");
    v.close(h);
}

// ── Change log ──────────────────────────────────────────────────────────────

fn change(kind: ChangeKind, path: &str) -> Change {
    Change {
        kind,
        path: path.to_owned(),
        to: None,
    }
}

#[test]
fn change_log_records_program_writes() {
    let mut v = vfs();
    v.create_dir_all("/p/q").unwrap();
    v.write("/p/q/f", b"1").unwrap();
    let h = v.open("/p/q/f", RW).unwrap();
    v.file_write(h, b"2").unwrap();
    v.file_write(h, b"3").unwrap();
    v.close(h);
    v.rename("/p/q/f", "/p/g").unwrap();
    v.remove_file("/p/g").unwrap();
    v.remove_dir_all("/p").unwrap();
    let _ = v.read_dir("/").unwrap();
    assert_eq!(
        v.drain_changes(),
        vec![
            change(ChangeKind::Mkdir, "/p"),
            change(ChangeKind::Mkdir, "/p/q"),
            change(ChangeKind::Write, "/p/q/f"),
            Change {
                kind: ChangeKind::Rename,
                path: "/p/q/f".into(),
                to: Some("/p/g".into()),
            },
            change(ChangeKind::Remove, "/p/g"),
            change(ChangeKind::Remove, "/p"),
        ]
    );
    assert!(v.drain_changes().is_empty());

    v.quietly(|v| v.write("/quiet", b"").unwrap());
    assert!(v.drain_changes().is_empty());
}

#[test]
fn change_log_overflow_is_reported_once() {
    let mut v = vfs();
    for i in 0..=MAX_CHANGES {
        v.write(&format!("/f{}", i % 2), b"x").unwrap();
    }
    let changes = v.drain_changes();
    assert_eq!(changes.len(), MAX_CHANGES + 1);
    assert_eq!(changes.last().unwrap().kind, ChangeKind::Overflow);
    v.write("/after", b"").unwrap();
    assert_eq!(v.drain_changes(), vec![change(ChangeKind::Write, "/after")]);
}

// ── Host API and encodings ──────────────────────────────────────────────────

#[test]
fn host_api_round_trip_is_not_logged() {
    write_file("/proj/src/main.baml", b"fn").unwrap();
    assert_eq!(read_file("/proj/src/main.baml").unwrap(), b"fn");
    let meta = stat("/proj/src").unwrap();
    assert!(meta.is_dir());
    assert_eq!(
        list_dir("/proj").unwrap(),
        vec![DirEntry {
            name: "src".into(),
            file_type: FileType::Dir
        }]
    );
    mkdir("/proj/out/deep").unwrap();
    set_cwd("/proj").unwrap();
    write_file("rel.txt", b"r").unwrap();
    assert_eq!(read_file("/proj/rel.txt").unwrap(), b"r");
    assert_eq!(
        error_code(&remove("/proj", false).unwrap_err()),
        -5,
        "non-recursive remove of a non-empty directory"
    );
    remove("/proj/rel.txt", false).unwrap();
    remove("/proj", true).unwrap();
    assert!(drain_changes().is_empty());

    global().write("/prog", b"x").unwrap();
    assert_eq!(drain_changes(), vec![change(ChangeKind::Write, "/prog")]);
    clear();
    assert_eq!(error_code(&read_file("/prog").unwrap_err()), -1);
}

#[test]
fn encodings() {
    let meta = Metadata {
        file_type: FileType::File,
        len: 0x0102,
        mode: 0o644,
        modified_ns: -2,
    };
    let rec = encode_stat(&meta);
    assert_eq!(&rec[0..4], &1u32.to_le_bytes());
    assert_eq!(&rec[4..8], &0o644u32.to_le_bytes());
    assert_eq!(&rec[8..16], &0x0102u64.to_le_bytes());
    assert_eq!(&rec[16..24], &(-2i64).to_le_bytes());

    let listing = encode_dir_listing(&[
        DirEntry {
            name: "a".into(),
            file_type: FileType::Dir,
        },
        DirEntry {
            name: "bé".into(),
            file_type: FileType::File,
        },
    ]);
    assert_eq!(
        listing,
        [
            &2u32.to_le_bytes()[..],
            &[2],
            &1u32.to_le_bytes(),
            b"a",
            &[1],
            &3u32.to_le_bytes(),
            "bé".as_bytes(),
        ]
        .concat()
    );

    let changes = encode_changes(&[
        change(ChangeKind::Write, "/w"),
        Change {
            kind: ChangeKind::Rename,
            path: "/x".into(),
            to: Some("/yy".into()),
        },
    ]);
    assert_eq!(
        changes,
        [
            &2u32.to_le_bytes()[..],
            &[1],
            &2u32.to_le_bytes(),
            b"/w",
            &[4],
            &2u32.to_le_bytes(),
            b"/x",
            &3u32.to_le_bytes(),
            b"/yy",
        ]
        .concat()
    );

    for (k, code) in [
        (ErrorKind::NotFound, -1),
        (ErrorKind::AlreadyExists, -2),
        (ErrorKind::NotADirectory, -3),
        (ErrorKind::IsADirectory, -4),
        (ErrorKind::DirectoryNotEmpty, -5),
        (ErrorKind::InvalidInput, -6),
        (ErrorKind::ResourceBusy, -7),
        (ErrorKind::Other, -8),
    ] {
        assert_eq!(error_code(&io::Error::from(k)), code);
    }
}

// ── create_dir_all and the working directory ────────────────────────────────

#[test]
fn create_dir_all_steps_out_of_directories_it_creates() {
    let mut v = vfs();
    // As `std::fs::create_dir_all` does: `b` is created, then `..` leaves it.
    v.create_dir_all("/a/b/../c").unwrap();
    assert_eq!(names(&v, "/a"), ["b", "c"]);
    v.set_cwd("/a").unwrap();
    v.create_dir_all("x/./y/../../z/").unwrap();
    assert_eq!(names(&v, "/a"), ["b", "c", "x", "z"]);
    assert_eq!(names(&v, "/a/x"), ["y"]);
    // `..` at the root stays at the root.
    v.create_dir_all("/../../r").unwrap();
    assert!(v.metadata("/r").unwrap().is_dir());
    assert_eq!(
        v.drain_changes(),
        vec![
            change(ChangeKind::Mkdir, "/a"),
            change(ChangeKind::Mkdir, "/a/b"),
            change(ChangeKind::Mkdir, "/a/c"),
            change(ChangeKind::Mkdir, "/a/x"),
            change(ChangeKind::Mkdir, "/a/x/y"),
            change(ChangeKind::Mkdir, "/a/z"),
            change(ChangeKind::Mkdir, "/r"),
        ]
    );
    // A file before `..` is still an error, as on the operating system.
    v.write("/a/f", b"").unwrap();
    assert_eq!(
        kind(v.create_dir_all("/a/f/../g")),
        ErrorKind::NotADirectory
    );
    assert_eq!(kind(v.create_dir_all("")), ErrorKind::NotFound);
    assert_eq!(kind(v.create_dir_all("/a/\0")), ErrorKind::InvalidInput);
}

#[test]
fn create_dir_all_of_a_deep_path_is_linear_when_not_logging() {
    // 20,000 levels: quadratic path building would take seconds and
    // allocate gigabytes.
    let mut v = vfs();
    let depth = 20_000;
    let path = "/d".repeat(depth);
    v.quietly(|v| v.create_dir_all(&path)).unwrap();
    assert!(v.drain_changes().is_empty());
    assert!(v.metadata(&path).unwrap().is_dir());
    v.quietly(|v| v.remove_dir_all("/d")).unwrap();
}

#[test]
fn working_directory_follows_renamed_ancestors() {
    let mut v = vfs();
    v.create_dir_all("/p/q/r").unwrap();
    v.set_cwd("/p/q/r").unwrap();
    v.rename("/p", "/moved").unwrap();
    assert_eq!(v.cwd(), "/moved/q/r");
    v.write("f", b"x").unwrap();
    assert_eq!(v.read("/moved/q/r/f").unwrap(), b"x");
    // Renaming the working directory itself.
    v.rename("/moved/q/r", "/moved/s").unwrap();
    assert_eq!(v.cwd(), "/moved/s");
    assert_eq!(v.read("f").unwrap(), b"x");
    // A sibling whose name shares a prefix is not an ancestor.
    v.create_dir_all("/moved/s2").unwrap();
    v.rename("/moved/s2", "/other").unwrap();
    assert_eq!(v.cwd(), "/moved/s");
    // `..` from the moved working directory reaches its new parent.
    assert_eq!(v.canonicalize("..").unwrap(), "/moved");
}

#[test]
fn removed_working_directory_fails_relative_paths() {
    let mut v = vfs();
    v.create_dir_all("/w").unwrap();
    v.set_cwd("/w").unwrap();
    v.remove_dir("/w").unwrap();
    assert_eq!(kind(v.read_dir(".")), ErrorKind::NotFound);
    // Recreating the path does not revive it: the working directory is the
    // removed directory, as on POSIX.
    v.create_dir("/w").unwrap();
    assert_eq!(kind(v.write("f", b"")), ErrorKind::NotFound);
    assert_eq!(kind(v.create_dir_all("x")), ErrorKind::NotFound);
    assert!(v.exists("/w/f").is_ok_and(|e| !e));
    // An empty directory renamed over the working directory replaces it.
    v.set_cwd("/w").unwrap();
    v.create_dir("/e").unwrap();
    v.rename("/e", "/w").unwrap();
    assert_eq!(kind(v.read_dir(".")), ErrorKind::NotFound);
    // Absolute paths are unaffected, and setting a new working directory works.
    assert!(v.metadata("/w").unwrap().is_dir());
    v.set_cwd("/").unwrap();
    assert_eq!(names(&v, "w"), Vec::<String>::new());
}
