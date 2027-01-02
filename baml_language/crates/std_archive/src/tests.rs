use std::io::{Cursor, Write};

use super::*;
use crate::{bindings::archive::Rust as _, scan::open_zip_without_duplicates};

fn make_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut buf = Cursor::new(Vec::new());
    {
        let mut w = zip::ZipWriter::new(&mut buf);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, body) in entries {
            w.start_file(*name, opts).unwrap();
            w.write_all(body).unwrap();
        }
        w.finish().unwrap();
    }
    buf.into_inner()
}

#[test]
fn rejects_duplicate_zip_even_with_trailing_decoy_eocd() {
    let valid = make_zip(&[("a.txt", b"one"), ("b.txt", b"two")]);
    assert!(open_zip_without_duplicates(&valid).is_ok());

    // Craft a valid-looking ZIP with two identical "a.txt" central directory
    // entries by patching the second entry's filename from "b.txt" to "a.txt"
    // (both local header and central directory).
    let mut dup = valid;
    for i in 0..dup.len().saturating_sub(5) {
        if &dup[i..i + 5] == b"b.txt" {
            dup[i..i + 5].copy_from_slice(b"a.txt");
        }
    }
    // Append a trailing decoy EOCD claiming 0 entries on mismatched disk
    // (disk_number=1, disk_with_cd=0) so `zip` rejects it and falls back
    // to the real EOCD containing the duplicate.
    let mut decoy = [0u8; 22];
    decoy[0..4].copy_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
    decoy[4..6].copy_from_slice(&1u16.to_le_bytes());
    decoy[6..8].copy_from_slice(&0u16.to_le_bytes());
    dup.extend_from_slice(&decoy);

    let err = open_zip_without_duplicates(&dup).unwrap_err();
    assert!(
        err.contains("duplicate"),
        "expected duplicate error, got: {err}"
    );
}

fn tar_header(name: &str, kind: tar::EntryType, size: usize) -> tar::Header {
    let mut header = tar::Header::new_ustar();
    header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
    header.set_entry_type(kind);
    header.set_size(size as u64);
    header.set_mode(0o640);
    header.set_mtime(1_000_000_000);
    header.set_cksum();
    header
}

fn make_tar(entries: &[(tar::Header, &[u8])]) -> Vec<u8> {
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut tar = tar::Builder::new(gz);
    for (header, body) in entries {
        tar.append(header, *body).unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap()
}

fn files(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let entries: Vec<_> = entries
        .iter()
        .map(|(name, body)| (tar_header(name, tar::EntryType::Regular, body.len()), *body))
        .collect();
    make_tar(&entries)
}

const NO_LIMIT: u64 = u64::MAX;

fn extract_to(data: &[u8], format: Format, out: &Path) -> Result<(), String> {
    extract_up_to(i64::MAX, data, format, out)
}

fn extract_up_to(limit: i64, data: &[u8], format: Format, out: &Path) -> Result<(), String> {
    let out = out.to_str().unwrap().to_owned();
    match futures::executor::block_on(Natives::_extract(data.to_vec(), format, out, limit)) {
        Ok(()) => Ok(()),
        Err(OwnedThrow::Error(io)) => Err(io.message),
        Err(OwnedThrow::Panic(_)) => panic!("the filesystem is available"),
    }
}

/// No archive that names a place outside its folder, on any platform, or names
/// one place twice, may be listed, read, or extracted, and none of it is written.
#[test]
fn unsafe_and_ambiguous_names_are_rejected_before_writing() {
    let cases: &[(&[&str], &str)] = &[
        (&["../x"], "Unsafe"),
        (&["a/../../x"], "Unsafe"),
        (&["/x"], "Unsafe"),
        (&["C:/x"], "Unsafe"),
        (&["./C:/x"], "Unsafe"),
        (&["a/C:x"], "Unsafe"),
        (&[r"a\..\x"], "Unsafe"),
        (&["a", "a/b"], "Conflicting"),
        (&["a/b", "a"], "Conflicting"),
        (&["a", "./a"], "Duplicate"),
        (&["a/b/c", "a//b/./c"], "Duplicate"),
        (&["."], "Conflicting"),
    ];
    let dir = tempfile::tempdir().unwrap();
    for (names, expected) in cases {
        let mut entries: Vec<(&str, &[u8])> = vec![("good", b"1")];
        entries.extend(names.iter().map(|name| (*name, &b"2"[..])));
        for (data, format) in [
            (files(&entries), Format::TarGz),
            (make_zip(&entries), Format::Zip),
        ] {
            let out = dir.path().join("out");
            for error in [
                super::entries(&data, format, NO_LIMIT).unwrap_err(),
                read_file(&data, format, "good", NO_LIMIT).unwrap_err(),
                extract_to(&data, format, &out).unwrap_err(),
            ] {
                assert!(error.starts_with(expected), "{names:?}: {error}");
            }
            assert!(!out.join("good").exists(), "{names:?}");
        }
    }
}

#[test]
fn extracts_bodies_of_every_size() {
    let big: Vec<u8> = (0..700_001_u32).map(|n| (n % 251) as u8).collect();
    let entries: &[(&str, &[u8])] = &[
        ("empty", b""),
        ("a/one", b"1"),
        ("a/chunk", &big[..256 * 1024]),
        ("a/b/more", &big[..=256 * 1024]),
        ("last", &big),
    ];
    let stored = make_zip(entries);
    let mut deflated = Cursor::new(Vec::new());
    let mut writer = zip::ZipWriter::new(&mut deflated);
    for (name, body) in entries {
        writer
            .start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(body).unwrap();
    }
    writer.finish().unwrap();

    for (data, format) in [
        (files(entries), Format::TarGz),
        (stored.clone(), Format::Zip),
        (deflated.into_inner(), Format::Zip),
    ] {
        let dir = tempfile::tempdir().unwrap();
        extract_to(&data, format, dir.path()).unwrap();
        for (name, body) in entries {
            assert!(std::fs::read(dir.path().join(name)).unwrap() == *body);
            assert!(read_file(&data, format, name, NO_LIMIT).unwrap() == *body);
        }
    }

    let mut corrupt = stored;
    let at = corrupt
        .windows(5)
        .position(|w| w == [1, 2, 3, 4, 5])
        .unwrap();
    corrupt[at] ^= 1;
    let dir = tempfile::tempdir().unwrap();
    let error = extract_to(&corrupt, Format::Zip, dir.path()).unwrap_err();
    assert!(error.contains("checksum"), "{error}");
}

#[test]
fn links_are_not_extracted() {
    let mut link = tar_header("link", tar::EntryType::Symlink, 0);
    link.set_link_name("/etc").unwrap();
    link.set_cksum();
    let file = tar_header("file", tar::EntryType::Regular, 1);
    let data = make_tar(&[(link, b""), (file, b"1")]);
    let dir = tempfile::tempdir().unwrap();
    extract_to(&data, Format::TarGz, dir.path()).unwrap();
    assert!(dir.path().join("file").exists());
    assert!(dir.path().join("link").symlink_metadata().is_err());
    assert_eq!(
        super::entries(&data, Format::TarGz, NO_LIMIT).unwrap_err(),
        "Unsafe archive link"
    );
}

#[test]
fn an_old_tar_names_a_folder_with_a_trailing_slash() {
    let mut folder = tar_header("folder/", tar::EntryType::Regular, 0);
    folder.as_mut_bytes()[257..265].fill(0); // Not ustar.
    folder.set_cksum();
    let data = make_tar(&[(folder, b"")]);
    assert!(
        super::entries(&data, Format::TarGz, NO_LIMIT)
            .unwrap()
            .is_empty()
    );
    let dir = tempfile::tempdir().unwrap();
    extract_to(&data, Format::TarGz, dir.path()).unwrap();
    assert!(dir.path().join("folder").is_dir());
}

/// A small archive must not make the program hold a huge name in memory.
#[test]
fn extended_tar_headers_are_limited() {
    let name = vec![b'a'; 17 * 1024 * 1024];
    let mut long = tar::Header::new_gnu();
    long.set_entry_type(tar::EntryType::GNULongName);
    long.set_size(name.len() as u64);
    long.set_cksum();
    let file = tar_header("file", tar::EntryType::Regular, 0);
    let error = super::entries(
        &make_tar(&[(long, &name), (file, b"")]),
        Format::TarGz,
        NO_LIMIT,
    )
    .unwrap_err();
    assert!(error.contains("tar headers of one member"), "{error}");

    // Bodies have no limit.
    let body = vec![0; 80 * 1024 * 1024];
    let data = files(&[("zeros", &body), ("after", b"1")]);
    let dir = tempfile::tempdir().unwrap();
    extract_to(&data, Format::TarGz, dir.path()).unwrap();
    assert_eq!(
        dir.path().join("zeros").metadata().unwrap().len(),
        body.len() as u64
    );
    assert_eq!(
        read_file(&data, Format::TarGz, "after", NO_LIMIT).unwrap(),
        b"1"
    );
}

/// A sparse member can claim any length without storing it.
#[test]
fn sparse_members_are_skipped_without_reading_their_holes() {
    let mut sparse = tar::Header::new_gnu();
    sparse.as_mut_bytes()[..6].copy_from_slice(b"sparse");
    sparse.set_entry_type(tar::EntryType::GNUSparse);
    sparse.set_size(0);
    sparse.set_mode(0o644);
    let gnu = sparse.as_gnu_mut().unwrap();
    let huge = 1_u64 << 62;
    for field in [&mut gnu.sparse[0].offset, &mut gnu.realsize] {
        field[0] = 0x80;
        field[4..].copy_from_slice(&huge.to_be_bytes());
    }
    gnu.sparse[0].numbytes[..2].copy_from_slice(b"0\0");
    sparse.set_cksum();
    let file = tar_header("file", tar::EntryType::Regular, 1);
    let data = make_tar(&[(sparse, b""), (file, b"1")]);
    assert_eq!(
        super::entries(&data, Format::TarGz, NO_LIMIT).unwrap(),
        ["file".to_owned()]
    );
    assert_eq!(
        read_file(&data, Format::TarGz, "file", NO_LIMIT).unwrap(),
        b"1"
    );
}

/// Only what needs the name of a member fails for a name that is not UTF-8.
#[test]
fn names_that_are_not_utf8() {
    let mut odd = tar_header("odd", tar::EntryType::Regular, 1);
    odd.as_mut_bytes()[0] = 0xff;
    odd.set_cksum();
    let file = tar_header("file", tar::EntryType::Regular, 1);
    let data = make_tar(&[(odd, b"1"), (file, b"2")]);
    assert_eq!(
        read_file(&data, Format::TarGz, "file", NO_LIMIT).unwrap(),
        b"2"
    );
    assert_eq!(
        super::entries(&data, Format::TarGz, NO_LIMIT).unwrap_err(),
        "Path is not valid UTF-8"
    );
}

/// The limit is on all files together, whichever of them is asked for.
#[test]
fn expansion_is_limited_before_writing() {
    let entries: &[(&str, &[u8])] = &[("a", &[0; 60_000]), ("b", &[0; 40_000])];
    for (data, format) in [
        (files(entries), Format::TarGz),
        (make_zip(entries), Format::Zip),
    ] {
        let dir = tempfile::tempdir().unwrap();
        for error in [
            super::entries(&data, format, 99_999).unwrap_err(),
            read_file(&data, format, "a", 99_999).unwrap_err(),
            extract_up_to(99_999, &data, format, dir.path()).unwrap_err(),
            extract_up_to(-1, &data, format, dir.path())
                .unwrap_err()
                .replace("limit of 0 ", "limit of 99999 "),
        ] {
            assert!(error.contains("limit of 99999 bytes"), "{error}");
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

        assert_eq!(super::entries(&data, format, 100_000).unwrap().len(), 2);
        assert_eq!(
            read_file(&data, format, "b", 100_000).unwrap().len(),
            40_000
        );
        extract_up_to(100_000, &data, format, dir.path()).unwrap();
    }
}

/// A ZIP that says its file is 10 bytes long, with 100,000.
#[test]
fn a_false_size_does_not_get_past_the_limit() {
    let mut zip = Cursor::new(Vec::new());
    let mut writer = zip::ZipWriter::new(&mut zip);
    writer
        .start_file("a", zip::write::SimpleFileOptions::default())
        .unwrap();
    writer.write_all(&[0; 100_000]).unwrap();
    writer.finish().unwrap();
    let mut data = zip.into_inner();
    let real = 100_000_u32.to_le_bytes();
    let mut found = 0;
    for at in 0..data.len() - 4 {
        if data[at..at + 4] == real {
            data[at..at + 4].copy_from_slice(&10_u32.to_le_bytes());
            found += 1;
        }
    }
    assert_eq!(found, 2, "the local and the central header");

    let dir = tempfile::tempdir().unwrap();
    for error in [
        read_file(&data, Format::Zip, "a", 50_000).unwrap_err(),
        extract_up_to(50_000, &data, Format::Zip, dir.path()).unwrap_err(),
    ] {
        assert!(error.contains("limit of 50000 bytes"), "{error}");
    }
    assert_eq!(dir.path().join("a").metadata().unwrap().len(), 0);
}

/// Long names, which are stored as members of their own, count as well.
#[test]
fn extended_tar_headers_count_towards_the_limit() {
    let name = vec![b'a'; 200_000];
    let mut long = tar::Header::new_gnu();
    long.set_entry_type(tar::EntryType::GNULongName);
    long.set_size(name.len() as u64);
    long.set_cksum();
    let file = tar_header("file", tar::EntryType::Regular, 0);
    let data = make_tar(&[(long, &name), (file, b"")]);
    let error = super::entries(&data, Format::TarGz, 100_000).unwrap_err();
    assert!(error.contains("limit of 100000 bytes"), "{error}");
}
