// Filesystem rules that must be the same whether the program is native or wasm:
// the corpus runs on both. Each case works in its own temporary directory.

function same_dir(name: string, body: (string) -> string throws unknown) -> string throws unknown {
    let dir = baml.fs.make_temp_dir(`baml_same_${name}_`);
    defer { baml.fs.remove_dir_all(dir) }
    body(dir)
}

function same_io_message(action: () -> unknown throws unknown) -> string {
    {
        action();
        "no error"
    } catch (e) {
        baml.errors.Io { message } => message,
        _ => "not an Io error"
    }
}

// ─── Missing parent directories ──────────────────────────────────────────────

class SameRow {
    a: int
}

test "fs_same_writers_create_parent_directories" {
    let found = same_dir("parents", (dir) -> {
        baml.fs.write(`${dir}/1/a/f`, "write");
        baml.fs.write_atomic(`${dir}/2/a/f`, b"atomic");
        baml.fs.open(`${dir}/open w/a/f`, "w").close();
        baml.fs.open(`${dir}/open w+/a/f`, "w+").close();
        baml.fs.open(`${dir}/open a/a/f`, "a").close();
        baml.fs.open(`${dir}/open a+/a/f`, "a+").close();
        baml.fs.open(`${dir}/open x/a/f`, "x").close();
        let rows = baml.csv.write<SameRow>(`${dir}/csv/a/f`, [SameRow { a: 1 }]);
        baml.glob.new("**").scan(dir).join(",") + ` ${rows > 0}`
    });
    assert.equal(found, "1/a/f,2/a/f,csv/a/f,open a/a/f,open a+/a/f,open w/a/f,open w+/a/f,open x/a/f true")
}

test "fs_same_parent_that_is_a_file" {
    let message = same_dir("parent_file", (dir) -> {
        baml.fs.write(`${dir}/f`, "");
        same_io_message(() -> { baml.fs.write(`${dir}/f/g`, "") }).replace(dir, "DIR")
    });
    assert.contains(message, "Failed to create parent directories for 'DIR/f/g': ")
}

// ─── Error prefixes ──────────────────────────────────────────────────────────

test "fs_same_error_prefixes" {
    let messages = same_dir("prefixes", (dir) -> {
        let p = `${dir}/missing`;
        [
            same_io_message(() -> { baml.fs.open(p, "r") }),
            same_io_message(() -> { baml.fs.remove(p) }),
            same_io_message(() -> { baml.fs.size(p) }),
            same_io_message(() -> { baml.fs.metadata(p) }),
            same_io_message(() -> { baml.fs.read_dir(p) }),
            same_io_message(() -> { baml.fs.mkdir(`${p}/x`, baml.fs.MkdirOptions { recursive: false }) }),
            same_io_message(() -> { baml.fs.remove_dir(p) }),
            same_io_message(() -> { baml.fs.rename(p, `${p}2`) }),
            same_io_message(() -> { baml.fs.canonicalize(p) }),
        ].map((m: string) -> string { m.split("'")[0] ?? "" }).join("|")
    });
    assert.equal(
        messages,
        "Failed to open |Failed to remove |Failed to stat |Failed to stat |Failed to read directory |Failed to create directory |Failed to remove directory |Failed to rename |Failed to canonicalize ",
    )
}

test "fs_same_exists_below_a_file_is_an_error" {
    let message = same_dir("exists", (dir) -> {
        baml.fs.write(`${dir}/f`, "");
        same_io_message(() -> { baml.fs.exists(`${dir}/f/x`) }).replace(dir, "DIR")
    });
    assert.contains(message, "Failed to check 'DIR/f/x': ")
}

// ─── Removing ────────────────────────────────────────────────────────────────

test "fs_same_remove_dir_all_of_a_missing_directory" {
    let result = same_dir("remove", (dir) -> {
        baml.fs.mkdir(`${dir}/d/e`, baml.fs.MkdirOptions { recursive: true });
        baml.fs.remove_dir_all(`${dir}/d`);
        baml.fs.remove_dir_all(`${dir}/d`);
        same_io_message(() -> { baml.fs.remove_dir_all(`${dir}/d/e`) })
    });
    assert.equal(result, "no error")
}

test "fs_same_remove_dir_all_keeps_a_regular_file" {
    let result = same_dir("remove_file", (dir) -> {
        baml.fs.write(`${dir}/f`, "kept");
        let message = same_io_message(() -> { baml.fs.remove_dir_all(`${dir}/f`) });
        `${message.starts_with("Failed to remove directory")} ${baml.fs.read(`${dir}/f`) catch (e) { _ => "gone" }}`
    });
    assert.equal(result, "true kept")
}

// ─── Unix files ──────────────────────────────────────────────────────────────

testset "fs_same_unix" {
    if (baml.sys.platform() != "windows") {
        test "fs_same_write_atomic_keeps_permissions" {
            let result = same_dir("mode", (dir) -> {
                baml.fs.write(`${dir}/f`, "old");
                baml.fs.chmod(`${dir}/f`, 0o755);
                baml.fs.write_atomic(`${dir}/f`, b"new");
                `${baml.fs.metadata(`${dir}/f`).is_executable} ${baml.fs.read_dir(dir).length()}`
            });
            assert.equal(result, "true 1")
        }

        // Linux reports these files as empty.
        test "fs_same_read_a_file_without_a_size" {
            let path = "/proc/sys/kernel/ostype";
            if (baml.fs.exists(path)) {
                let file = baml.fs.open(path, "r");
                defer { file.close() }
                assert.equal(file.text(), "Linux\n");
                assert.equal(baml.fs.read(path), "Linux\n")
            }
        }

        test "fs_same_write_to_a_device" {
            let file = baml.fs.open("/dev/null", "w");
            file.write("x");
            file.flush();
            file.close();
            baml.fs.write("/dev/null", "x");
        }

        test "fs_same_byte_order_mark_in_a_name" {
            let names = same_dir("bom", (dir) -> {
                // A relative path, so that the mark comes first.
                let name = `baml_same_bom_${baml.sys.pid()}`;
                baml.fs.write(`\u{feff}${name}`, "") catch (e) { _ => 0 };
                defer { baml.fs.remove(`\u{feff}${name}`) catch (e) { _ => null } }
                `${baml.fs.exists(`\u{feff}${name}`)} ${baml.fs.exists(name)}`
            });
            assert.equal(names, "true false")
        }

        test "glob_same_backslash_in_a_name" {
            let found = same_dir("backslash", (dir) -> {
                baml.fs.write(`${dir}/bs/a\\b`, "");
                baml.glob.new("**").scan(dir).join(",")
            });
            assert.equal(found, "bs/a\\b")
        }

        test "glob_same_symlinks" {
            let result = same_dir("links", (dir) -> {
                baml.fs.write(`${dir}/a/f`, "");
                baml.fs.symlink("a", `${dir}/b`);
                baml.fs.symlink("missing", `${dir}/c`);
                let follow = baml.glob.ScanOptions { cwd: dir, follow_symlinks: true };
                let strict = baml.glob.ScanOptions {
                    cwd: dir,
                    follow_symlinks: true,
                    throw_error_on_broken_symlink: true,
                };
                let glob = baml.glob.new("**");
                let found = [glob.scan(dir).join(","), glob.scan(follow).join(",")];
                found.push(same_io_message(() -> { glob.scan(strict) }).split(dir)[0] ?? "");
                baml.fs.symlink("..", `${dir}/a/up`);
                found.push(same_io_message(() -> { glob.scan(follow) }).replace(dir, "DIR").replace(dir, "DIR"));
                found.join("|")
            });
            assert.equal(
                result,
                "a/f|a/f,b/f|Broken symlink: |Walk error: DIR/a/up: symbolic link points to a folder that contains it",
            )
        }

        test "glob_same_dangling_root" {
            let result = same_dir("dangling", (dir) -> {
                baml.fs.symlink("missing", `${dir}/link`);
                let glob = baml.glob.new("**");
                let strict = baml.glob.ScanOptions {
                    cwd: `${dir}/link`,
                    throw_error_on_broken_symlink: true,
                };
                let found = glob.scan(`${dir}/link`).length();
                `${found} ${same_io_message(() -> { glob.scan(strict) }).split(dir)[0] ?? ""}`
            });
            assert.equal(result, "0 Broken symlink: ")
        }

        test "archive_same_extract_does_not_follow_a_symlink_destination" {
            let result = same_dir("link", (dir) -> {
                baml.fs.mkdir(`${dir}/real`, baml.fs.MkdirOptions { recursive: false });
                baml.fs.symlink("real", `${dir}/link`);
                let messages = ["link", "link/", "link/."].map((name: string) -> string {
                    same_io_message(() -> { baml.archive.extract(install_zip_fixture(), "zip", `${dir}/${name}`) })
                });
                messages.push(`${baml.fs.read_dir(`${dir}/real`).length()}`);
                messages.join("|")
            });
            let refused = "Archive destination must be an empty directory, not a symlink";
            assert.equal(result, `${refused}|${refused}|${refused}|0`)
        }

        test "archive_same_extract_keeps_mode_and_time" {
            let result = same_dir("attributes", (dir) -> {
                baml.archive.extract(same_attributes_fixture(), "tar.gz", `${dir}/out`);
                let cli = baml.fs.metadata(`${dir}/out/bin/cli`);
                let notes = baml.fs.metadata(`${dir}/out/notes`);
                `${cli.is_executable} ${cli.modified_ms ?? 0} ${notes.is_executable} ${notes.modified_ms ?? 0}`
            });
            assert.equal(result, "true 1000000000000 false 1500000000000")
        }
    }
}

// ─── Archives and globs ──────────────────────────────────────────────────────

// A tar.gz with `bin/cli` (0755, from 2001) and `notes` (0600, from 2017).
function same_attributes_fixture() -> uint8array {
    uint8array.from_base64("H4sIAAAAAAAC/+3TQQrCMBBA0Vl7CosH6GSSNOexIjRQKph6f6NdCLpuQfrfZsJsZpPf56m9jFnWpFWK8T2r76nqTDT50MUQl32yEOWosoFHmc/3elL26dS0ff0CZTgIdmi6zdey8o1X4t1v95/+1cR5500thaX/+qL/LQyZBgAAAAAAAAAAAAAAAP7ZE4nZc38AKAAA")
}

// A zip with two entries named `same.txt`.
function same_duplicate_zip_fixture() -> uint8array {
    uint8array.from_base64("UEsDBBQAAAAAAAAAIVDxhmx6AwAAAAMAAAAIAAAAc2FtZS50eHRvbmVQSwMEFAAAAAAAAAAhUGaKyhEDAAAAAwAAAAgAAABzYW1lLnR4dHR3b1BLAQIUAxQAAAAAAAAAIVDxhmx6AwAAAAMAAAAIAAAAAAAAAAAAAACAAQAAAABzYW1lLnR4dFBLAQIUAxQAAAAAAAAAIVBmisoRAwAAAAMAAAAIAAAAAAAAAAAAAACAASkAAABzYW1lLnR4dFBLBQYAAAAAAgACAGwAAABSAAAAAAA=")
}

test "archive_same_duplicate_names_are_rejected" {
    let result = same_dir("duplicate", (dir) -> {
        let zip = same_duplicate_zip_fixture();
        [
            same_io_message(() -> { baml.archive.entries(zip, "zip") }),
            same_io_message(() -> { baml.archive.extract(zip, "zip", `${dir}/out`) }),
            `${baml.fs.exists(`${dir}/out/same.txt`)}`,
        ].join("|")
    });
    assert.equal(result, "Archive contains duplicate entries|Archive contains duplicate entries|false")
}

test "glob_same_order_and_absolute_root" {
    let found = same_dir("order", (dir) -> {
        for (let name in ["b/2", "b/1", "a", "c", "b.x"]) { baml.fs.write(`${dir}/${name}`, "") }
        let abs = baml.glob.new("**/1").scan(baml.glob.ScanOptions { cwd: `${dir}/./b/`, absolute: true });
        `${baml.glob.new("**").scan(dir).join(",")} ${abs.join(",").replace(dir, "DIR")}`
    });
    assert.equal(found, "a,b/1,b/2,b.x,c DIR/b/1")
}

test "glob_same_root_that_is_a_file" {
    let found = same_dir("file_root", (dir) -> {
        baml.fs.write(`${dir}/f`, "");
        `${baml.glob.new("**").scan(`${dir}/f`).length()}`
    });
    assert.equal(found, "0")
}
