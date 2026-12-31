// Filesystem, path and archive primitives an installer relies on: advisory
// locks, atomic replacement, path resolution through symlinks, and archive
// extraction that refuses to escape or overwrite its destination.
//
// Every case works in its own `baml.fs.make_temp_dir`, removed by a `defer` so a
// failing case does not leave it behind.

// ─── Locks and atomic replacement ────────────────────────────────────────────

class InstallAtomicOutcome {
    second_lock_timed_out: bool
    lock_file_kept: bool
    content: string
    is_file: bool
    has_modified_time: bool
    entries: string[]
}

function install_atomic_replacement_fn() -> InstallAtomicOutcome {
    own dir = baml.fs.make_temp_dir("baml_install_atomic_");
    defer { baml.fs.remove_dir_all(dir) }
    own path = baml.path.join([dir, "config.toml"]);
    own lock = baml.path.join([dir, "config.lock"]);
    own guard = baml.fs.lock(lock, 1000);
    defer { guard.close() }
    own second_lock_timed_out = {
        baml.fs.lock(lock, 0);
        false
    } catch (e) {
        own baml.errors.Io { message } => message.includes("Timed out waiting for filesystem lock")
    };
    baml.fs.write_atomic(path, b"old");
    baml.fs.write_atomic(path, b"new");
    own meta = baml.fs.metadata(path);
    own content = baml.fs.read(path);
    guard.close();
    own entries = baml.fs.read_dir(dir).map((e: baml.fs.DirEntry) -> string { e.name });
    entries.sort();
    own outcome = InstallAtomicOutcome {
        second_lock_timed_out: second_lock_timed_out,
        lock_file_kept: baml.fs.exists(lock),
        content: content,
        is_file: meta.is_file,
        has_modified_time: meta.modified_ms != null,
        entries: entries,
    };
    outcome
}

// A held lock makes a zero-timeout acquisition fail with a timeout message.
test "install_held_lock_blocks_a_second_acquisition" {
    assert.is_true(install_atomic_replacement_fn().second_lock_timed_out)
}

// Closing the guard releases the lock: a zero-timeout acquisition then succeeds.
function install_relock_after_close_fn() -> bool {
    own dir = baml.fs.make_temp_dir("baml_install_relock_");
    defer { baml.fs.remove_dir_all(dir) }
    own lock = baml.path.join([dir, "config.lock"]);
    own guard = baml.fs.lock(lock, 1000);
    defer { guard.close() }
    guard.close();
    own reacquired = {
        own next = baml.fs.lock(lock, 0);
        defer { next.close() }
        next.close();
        true
    } catch (e) {
        baml.errors.Io => false
    };
    reacquired
}

test "install_closed_lock_can_be_reacquired" {
    assert.is_true(install_relock_after_close_fn())
}

// Releasing the lock leaves its file on disk.
test "install_lock_file_remains_after_release" {
    assert.is_true(install_atomic_replacement_fn().lock_file_kept)
}

// The second replacement wins, and the result is an ordinary file.
test "install_atomic_replacement_writes_new_content" {
    assert.equal(install_atomic_replacement_fn().content, "new")
}

test "install_atomic_replacement_metadata" {
    own outcome = install_atomic_replacement_fn();
    assert.is_true(outcome.is_file);
    assert.is_true(outcome.has_modified_time)
}

// The temporary file each replacement writes beside the destination is gone
// afterwards: only the destination and the lock file remain.
test "install_atomic_replacement_removes_temporary_files" {
    assert.equal(install_atomic_replacement_fn().entries, ["config.lock", "config.toml"])
}

// ─── Paths ───────────────────────────────────────────────────────────────────

test "install_current_dir_is_absolute" {
    assert.is_true(baml.path.is_absolute(baml.sys.current_dir()))
}

test "install_absolute_of_dot_is_current_dir" {
    assert.equal(baml.path.absolute("."), baml.sys.current_dir())
}

// A relative `base` is itself resolved against the current directory.
test "install_absolute_resolves_relative_base" {
    own cwd = baml.sys.current_dir();
    assert.equal(baml.path.absolute("note", base = "notes"), baml.path.join([cwd, "notes", "note"]))
}

test "install_parent_of_joined_child" {
    own cwd = baml.sys.current_dir();
    assert.equal(baml.path.parent(baml.path.join([cwd, "child"])), cwd)
}

// `absolute` does not cancel `link/..` lexically: `..` is the parent of the
// link's target, as the OS resolves it. `link` points at `real/inner`, so
// `link/../cli` is `real/cli`, not the top-level `cli`.
function install_absolute_through_symlink_reads_fn() -> string {
    own dir = baml.fs.make_temp_dir("baml_install_symlink_read_");
    defer { baml.fs.remove_dir_all(dir) }
    baml.fs.mkdir(baml.path.join([dir, "real", "inner"]), baml.fs.MkdirOptions { recursive: true });
    baml.fs.write(baml.path.join([dir, "real", "cli"]), "selected");
    baml.fs.write(baml.path.join([dir, "cli"]), "different");
    baml.fs.symlink("real/inner", baml.path.join([dir, "link"]));
    own content = baml.fs.read(baml.path.absolute(baml.path.join([dir, "link", "..", "cli"])));
    content
}

class InstallSymlinkWriteOutcome {
    read_back: string
    in_target_parent: bool
    beside_link: bool
}

// The same holds for a file that does not exist yet: it is created under the
// link target's parent.
function install_absolute_through_symlink_creates_fn() -> InstallSymlinkWriteOutcome {
    own dir = baml.fs.make_temp_dir("baml_install_symlink_create_");
    defer { baml.fs.remove_dir_all(dir) }
    baml.fs.mkdir(baml.path.join([dir, "real", "inner"]), baml.fs.MkdirOptions { recursive: true });
    baml.fs.symlink("real/inner", baml.path.join([dir, "link"]));
    own destination = baml.path.absolute("link/../new", base = dir);
    baml.fs.write(destination, "created");
    own outcome = InstallSymlinkWriteOutcome {
        read_back: baml.fs.read(destination),
        in_target_parent: baml.fs.exists(baml.path.join([dir, "real", "new"])),
        beside_link: baml.fs.exists(baml.path.join([dir, "new"])),
    };
    outcome
}

// Creating a link needs privileges Windows CI does not grant.
testset "install_symlink_paths" {
    if (baml.sys.platform() != "windows") {
        test "install_absolute_paths_keep_symlink_parent_semantics" {
            assert.equal(install_absolute_through_symlink_reads_fn(), "selected")
        }

        test "install_new_file_through_symlink_reads_back" {
            assert.equal(install_absolute_through_symlink_creates_fn().read_back, "created")
        }

        test "install_new_file_through_symlink_lands_in_target_parent" {
            assert.is_true(install_absolute_through_symlink_creates_fn().in_target_parent)
        }

        test "install_new_file_through_symlink_not_beside_link" {
            assert.is_true(!install_absolute_through_symlink_creates_fn().beside_link)
        }
    }
}

// ─── Archives ────────────────────────────────────────────────────────────────

// A zip holding one file, `bin/cli`, with the bytes 00 ff.
function install_zip_fixture() -> uint8array {
    uint8array.from_base64("UEsDBBQAAAAIAE4AQ11y/dtsBAAAAAIAAAAHAAAAYmluL2NsaWP4DwBQSwECFAMUAAAACABOAENdcv3bbAQAAAACAAAABwAAAAAAAAAAAAAAgAEAAAAAYmluL2NsaVBLBQYAAAAAAQABADUAAAApAAAAAAA=")
}

// A tar.gz with the same single entry.
function install_tar_fixture() -> uint8array {
    uint8array.from_base64("H4sIAAAAAAAC/+3NTQpAYBgE4O8obkBKzoOVkoWf8/Oykj0lz7OZaTbT9mPeDX16UhHqqjoz3DOUl37sdRlTVqQXrPPSTHGZfmpLAAAAAAAAAAAAfNAOmyzhUQAoAAA=")
}

// A zip whose only entry is `../escaped.txt`.
function install_traversal_zip_fixture() -> uint8array {
    uint8array.from_base64("UEsDBBQAAAAIAC0AQ12m/eq1CQAAAAcAAAAOAAAALi4vZXNjYXBlZC50eHTLLy0pzkxJBQBQSwECFAMUAAAACAAtAENdpv3qtQkAAAAHAAAADgAAAAAAAAAAAAAAgAEAAAAALi4vZXNjYXBlZC50eHRQSwUGAAAAAAEAAQA8AAAANQAAAAAA")
}

// The format is a runtime value of the literal union, not only a literal at the
// call site.
function install_archive_format(compressed: bool) -> "tar.gz" | "zip" {
    if (compressed) { "tar.gz" } else { "zip" }
}

class InstallArchiveOutcome {
    entries: string[]
    member: uint8array
    extracted: uint8array
}

// Lists, reads and extracts the `bin/cli` fixture in the chosen format.
function install_archive_roundtrip_fn(compressed: bool) -> InstallArchiveOutcome {
    own dir = baml.fs.make_temp_dir("baml_install_archive_");
    defer { baml.fs.remove_dir_all(dir) }
    own data = if (compressed) { install_tar_fixture() } else { install_zip_fixture() };
    own format = install_archive_format(compressed);
    own destination = baml.path.join([dir, "out"]);
    own entries = baml.archive.entries(data, format);
    own member = baml.archive.read_file(data, format, "bin/cli");
    baml.archive.extract(data, format, destination);
    own file = baml.fs.open(baml.path.join([destination, "bin", "cli"]), "r");
    defer { file.close() }
    own extracted = file.bytes();
    file.close();
    InstallArchiveOutcome { entries: entries, member: member, extracted: extracted }
}

test "install_zip_entries" {
    assert.equal(install_archive_roundtrip_fn(false).entries, ["bin/cli"])
}

test "install_zip_read_file" {
    assert.equal(install_archive_roundtrip_fn(false).member, b"\x00\xff")
}

test "install_zip_extract" {
    assert.equal(install_archive_roundtrip_fn(false).extracted, b"\x00\xff")
}

test "install_tar_gz_entries" {
    assert.equal(install_archive_roundtrip_fn(true).entries, ["bin/cli"])
}

test "install_tar_gz_read_file" {
    assert.equal(install_archive_roundtrip_fn(true).member, b"\x00\xff")
}

test "install_tar_gz_extract" {
    assert.equal(install_archive_roundtrip_fn(true).extracted, b"\x00\xff")
}

// Extracting into a destination that is no longer empty is refused.
function install_extract_into_nonempty_rejected_fn() -> bool {
    own dir = baml.fs.make_temp_dir("baml_install_nonempty_");
    defer { baml.fs.remove_dir_all(dir) }
    own destination = baml.path.join([dir, "archive"]);
    baml.archive.extract(install_zip_fixture(), "zip", destination);
    own rejected = {
        baml.archive.extract(install_zip_fixture(), "zip", destination);
        false
    } catch (e) {
        baml.errors.Io => true
    };
    rejected
}

test "install_extract_into_nonempty_destination_is_rejected" {
    assert.is_true(install_extract_into_nonempty_rejected_fn())
}

class InstallTraversalOutcome {
    rejected: bool
    escaped: bool
}

// An entry whose path climbs out of the destination is refused, and nothing is
// written outside it.
function install_extract_traversal_fn() -> InstallTraversalOutcome {
    own dir = baml.fs.make_temp_dir("baml_install_traversal_");
    defer { baml.fs.remove_dir_all(dir) }
    own rejected = {
        baml.archive.extract(install_traversal_zip_fixture(), "zip", baml.path.join([dir, "rejected"]));
        false
    } catch (e) {
        baml.errors.Io => true
    };
    own escaped = baml.fs.exists(baml.path.join([dir, "escaped.txt"]));
    InstallTraversalOutcome { rejected: rejected, escaped: escaped }
}

test "install_extract_rejects_path_traversal" {
    assert.is_true(install_extract_traversal_fn().rejected)
}

test "install_extract_traversal_writes_nothing_outside" {
    assert.is_true(!install_extract_traversal_fn().escaped)
}

// Archives holding `marker` and two entries that normalize to `bin/cli`. Every
// operation on such an archive is refused, including reading the unrelated
// `marker`, so which duplicate wins never matters.

// A zip with `marker`, `bin/cli` and `bin/./cli`.
function install_duplicate_zip_fixture() -> uint8array {
    uint8array.from_base64("UEsDBBQAAAAAAAAAIQBH3dx5AgAAAAIAAAAGAAAAbWFya2Vyb2tQSwMEFAAAAAAAAAAhABn/RQ8IAAAACAAAAAcAAABiaW4vY2xpdmVyaWZpZWRQSwMEFAAAAAAAAAAhAPdiZ54IAAAACAAAAAkAAABiaW4vLi9jbGlyZXBsYWNlZFBLAQIUAxQAAAAAAAAAIQBH3dx5AgAAAAIAAAAGAAAAAAAAAAAAAACkgQAAAABtYXJrZXJQSwECFAMUAAAAAAAAACEAGf9FDwgAAAAIAAAABwAAAAAAAAAAAAAApIEmAAAAYmluL2NsaVBLAQIUAxQAAAAAAAAAIQD3YmeeCAAAAAgAAAAJAAAAAAAAAAAAAACkgVMAAABiaW4vLi9jbGlQSwUGAAAAAAMAAwCgAAAAggAAAAAA")
}

// A tar.gz with `marker` and `bin/cli` twice.
function install_duplicate_tar_fixture_a() -> uint8array {
    uint8array.from_base64("H4sIAAAAAAAC/+3TPQ6DMAxAYR+FGzSpIjhPgFSKoIDMz/mbdqpghqrK+xZbXjy9p9cuqJzKJKVzn5nsZ3L/2t/3yjorhZELrPPiNb2UPI2dIGN1HG5NH3/bvzWH/quS/q+wBY2PGFpKoH/6z4+GqfcN/QMAAAAAAAAAAADAv3sBE4hQtwAoAAA=")
}

// A tar.gz with `marker`, `bin/cli` and `bin/./cli`.
function install_duplicate_tar_fixture_b() -> uint8array {
    uint8array.from_base64("H4sIAAAAAAAC/+3UTQ7CIBBA4TlKT6AgpD0PVkxIa9uMP+cXXRndmRRjeN9mJmxYvTkFHaLKqkzWev+c2fvMdi/7472z3kpjpIDr+RI0fyl1mgdBxfZp2vZj+m3/1nz037X0X8ItajqmeKCEevvfrHwBvujfOUf/JWhcxtDTPwAAAAAAAAAAAAD8uzv1ORb2ACgAAA==")
}

class InstallDuplicateOutcome {
    member_rejected: bool
    unrelated_rejected: bool
    extraction_rejected: bool
}

function install_duplicate_paths_fn(data: uint8array, format: "tar.gz" | "zip") -> InstallDuplicateOutcome {
    own dir = baml.fs.make_temp_dir("baml_install_duplicate_");
    defer { baml.fs.remove_dir_all(dir) }
    own member_rejected = {
        baml.archive.read_file(data, format, "bin/cli");
        false
    } catch (e) {
        baml.errors.Io => true
    };
    own unrelated_rejected = {
        baml.archive.read_file(data, format, "marker");
        false
    } catch (e) {
        baml.errors.Io => true
    };
    own extraction_rejected = {
        baml.archive.extract(data, format, baml.path.join([dir, "out"]));
        false
    } catch (e) {
        baml.errors.Io => true
    };
    InstallDuplicateOutcome {
        member_rejected: member_rejected,
        unrelated_rejected: unrelated_rejected,
        extraction_rejected: extraction_rejected,
    }
}

test "install_zip_duplicate_paths_rejected" {
    own outcome = install_duplicate_paths_fn(install_duplicate_zip_fixture(), "zip");
    assert.is_true(outcome.member_rejected);
    assert.is_true(outcome.unrelated_rejected);
    assert.is_true(outcome.extraction_rejected)
}

test "install_tar_gz_repeated_paths_rejected" {
    own outcome = install_duplicate_paths_fn(install_duplicate_tar_fixture_a(), "tar.gz");
    assert.is_true(outcome.member_rejected);
    assert.is_true(outcome.unrelated_rejected);
    assert.is_true(outcome.extraction_rejected)
}

test "install_tar_gz_duplicate_normalized_paths_rejected" {
    own outcome = install_duplicate_paths_fn(install_duplicate_tar_fixture_b(), "tar.gz");
    assert.is_true(outcome.member_rejected);
    assert.is_true(outcome.unrelated_rejected);
    assert.is_true(outcome.extraction_rejected)
}
