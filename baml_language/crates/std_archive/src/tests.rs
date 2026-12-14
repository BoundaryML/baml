use std::{
    future::Future,
    io::Write as _,
    pin::pin,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
    thread::Thread,
};

use super::*;
use crate::bindings::archive::Rust as _;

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

fn zip_bytes(files: &[(&str, &[u8], u32)]) -> Vec<u8> {
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for &(name, data, mode) in files {
        let opts = zip::write::SimpleFileOptions::default().unix_permissions(mode);
        if name.ends_with('/') {
            out.add_directory(name, opts).unwrap();
        } else {
            out.start_file(name, opts).unwrap();
            out.write_all(data).unwrap();
        }
    }
    out.finish().unwrap().into_inner()
}

fn tar_gz_bytes(files: &[(&str, &[u8], u32)]) -> Vec<u8> {
    let enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut b = tar::Builder::new(enc);
    for &(name, data, mode) in files {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(mode);
        h.set_entry_type(tar::EntryType::Regular);
        b.append_data(&mut h, name, data).unwrap();
    }
    b.into_inner().unwrap().finish().unwrap()
}

const FILES: &[(&str, &[u8], u32)] = &[
    ("a.txt", b"alpha", 0o644),
    ("dir/b.sh", b"#!/bin/sh", 0o755),
];

fn io_message<T: std::fmt::Debug>(res: Result<T, OwnedThrow<Io::Owned>>) -> String {
    match res {
        Err(OwnedThrow::Error(Io::Owned { message })) => message,
        other => panic!("expected an Io error, got {other:?}"),
    }
}

#[test]
fn entries_and_read_file() {
    for (format, data) in [
        (Format::Zip, zip_bytes(FILES)),
        (Format::TarGz, tar_gz_bytes(FILES)),
    ] {
        assert_eq!(
            block_on(Natives::entries(data.clone(), format)).unwrap(),
            ["a.txt", "dir/b.sh"]
        );
        assert_eq!(
            block_on(Natives::read_file(
                data.clone(),
                format,
                "./dir/b.sh".to_string()
            ))
            .unwrap(),
            b"#!/bin/sh"
        );
        assert_eq!(
            io_message(block_on(Natives::read_file(
                data,
                format,
                "nope".to_string()
            ))),
            "Archive does not contain file nope"
        );
    }
    assert_eq!(
        io_message(block_on(Natives::entries(
            zip_bytes(&[("../evil", b"", 0o644)]),
            Format::Zip
        ))),
        "Unsafe archive path: ../evil"
    );
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn extract_to_the_operating_system() {
    let root = std::env::temp_dir().join(format!("baml_std_archive_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for (i, (format, data)) in [
        (Format::Zip, zip_bytes(FILES)),
        (Format::TarGz, tar_gz_bytes(FILES)),
    ]
    .into_iter()
    .enumerate()
    {
        let dest = root.join(i.to_string());
        let dest_s = dest.to_str().unwrap().to_string();
        block_on(Natives::extract(data.clone(), format, dest_s.clone())).unwrap();
        assert_eq!(std::fs::read(dest.join("dir/b.sh")).unwrap(), b"#!/bin/sh");
        assert_eq!(
            io_message(block_on(Natives::extract(data, format, dest_s))),
            "Archive destination must be an empty directory, not a symlink"
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn extract_to_the_virtual_file_system() {
    use baml_native_rt::vfs;

    // The exported `extract` uses the VFS only on wasm, so drive it directly.
    let extract =
        |data: Vec<u8>, format: Format, dest: String| -> Result<(), OwnedThrow<Io::Owned>> {
            extract_to_vfs(&data, format.as_str(), &dest).map_err(io_err)
        };

    for (dest, format, data) in [
        (
            "/out/zip",
            Format::Zip,
            zip_bytes(&[
                ("d/", b"", 0o755),
                ("d/x", b"", 0o644),
                ("a.txt", b"alpha", 0o644),
                ("dir/b.sh", b"#!/bin/sh", 0o755),
            ]),
        ),
        ("/out/tgz", Format::TarGz, tar_gz_bytes(FILES)),
    ] {
        extract(data.clone(), format, dest.to_string()).unwrap();
        let v = vfs::global();
        assert_eq!(v.read(&format!("{dest}/a.txt")).unwrap(), b"alpha");
        assert_eq!(v.read(&format!("{dest}/dir/b.sh")).unwrap(), b"#!/bin/sh");
        assert_eq!(v.metadata(&format!("{dest}/dir/b.sh")).unwrap().mode, 0o755);
        assert_eq!(v.metadata(&format!("{dest}/a.txt")).unwrap().mode, 0o644);
        drop(v);
        assert_eq!(
            io_message(extract(data, format, dest.to_string())),
            "Archive destination must be an empty directory, not a symlink"
        );
    }
    assert!(vfs::global().metadata("/out/zip/d").unwrap().is_dir());

    // Relative destinations resolve against the VFS working directory.
    vfs::global().set_cwd("/out").unwrap();
    extract(tar_gz_bytes(FILES), Format::TarGz, "rel".to_string()).unwrap();
    assert!(vfs::global().exists("/out/rel/a.txt").unwrap());
}
