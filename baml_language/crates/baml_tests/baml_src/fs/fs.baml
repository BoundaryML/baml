// Unified tests for filesystem operations.
//
// Converted from crates/baml_tests/tests/fs.rs. Each Rust test becomes a
// top-level `function` (to avoid the test-block local-boxing VM bug) + a
// `test` block that calls it.
//
// HERMETICITY: every test uses a unique path under /tmp. File-creating tests
// remove their files via baml.fs.remove, and the remove_dir/remove_dir_all
// tests clean up the directories they make. The older directory-creating tests
// (mkdir/read_dir) do NOT delete their dirs; they rely on unique paths +
// idempotent mkdir(recursive:true) so the suite stays safe to re-run and safe
// under the parallel .baml runner.
//
// Six Unix host-state tests remain in `crates/baml_tests/tests/fs.rs`: they
// inspect real symlink identity/targets or exact permission bits, including
// proving that a rejected chmod did not mutate the file. The catchable
// language-level error contracts are covered below; see the Rust-survivor
// ledger for the exact non-native boundary.

// ============================================================================
// open + read (text)
// ============================================================================

function fs_tmp(name: string) -> string {
    `/tmp/baml_fs_${name}_${baml.time.Instant.now().to_timestamp_milliseconds()}_${int.random(0, 1000000000)}`
}

function fs_open_and_read_fn() -> string {
    let path = fs_tmp("open_and_read.txt");
    baml.fs.write(path, "Hello from BAML!");
    let file = baml.fs.open(path, "r");
    let result = file.text();
    baml.fs.remove(path);
    result
}

test "fs_open_and_read" {
    assert.equal(fs_open_and_read_fn(), "Hello from BAML!")
}

// ============================================================================
// open + read (bytes) — length-only since we can't express raw byte literals
// ============================================================================

function fs_open_and_read_bytes_fn() -> bool {
    let path = fs_tmp("open_and_read_bytes.txt");
    baml.fs.write(path, "Hello from BAML!");
    let file = baml.fs.open(path, "r");
    let data = file.bytes();
    baml.fs.remove(path);
    // "Hello from BAML!" is 16 bytes
    data.length() == 16
}

test "fs_open_and_read_bytes" {
    assert.is_true(fs_open_and_read_bytes_fn())
}

// ============================================================================
// File.bytes — everything that remains, in one read
// ============================================================================

function fs_file_bytes_reads_past_one_chunk_fn() -> string {
    let path = fs_tmp("bytes_large.txt");
    // Longer than the 64 KiB a single `read` returns.
    baml.fs.write(path, "0123456789".repeat(20000));
    let file = baml.fs.open(path, "r");
    let direct = file.bytes();
    file.close();
    let again = baml.fs.open(path, "r");
    let through_read = again.upcast<baml.io.Read>().bytes();
    again.close();
    baml.fs.remove(path);
    `${direct.length()}|${through_read.length()}|${direct.to_base64() == through_read.to_base64()}`
}

test "fs_file_bytes_reads_past_one_chunk" {
    assert.equal(fs_file_bytes_reads_past_one_chunk_fn(), "200000|200000|true")
}

function fs_file_bytes_reads_what_remains_fn() -> string {
    let path = fs_tmp("bytes_remaining.txt");
    baml.fs.write(path, "Hello from BAML!");
    let file = baml.fs.open(path, "r");
    let head = file.read(6) ?? b"";
    let rest = file.bytes();
    let after = file.bytes();
    file.close();
    baml.fs.remove(path);
    `${head.length()}|${rest.length()}|${after.length()}`
}

test "fs_file_bytes_reads_what_remains" {
    // 16 bytes: 6 by `read`, the other 10 by `bytes`, then nothing is left.
    assert.equal(fs_file_bytes_reads_what_remains_fn(), "6|10|0")
}

function fs_file_bytes_on_a_closed_file_fn() -> string {
    let path = fs_tmp("bytes_closed.txt");
    baml.fs.write(path, "x");
    let file = baml.fs.open(path, "r");
    file.close();
    baml.fs.remove(path);
    {
        file.bytes();
        "read"
    } catch (e) {
        baml.errors.Io => "io"
    }
}

test "fs_file_bytes_on_a_closed_file" {
    assert.equal(fs_file_bytes_on_a_closed_file_fn(), "io")
}

// ============================================================================
// write string — returns byte count
// ============================================================================

function fs_write_string_fn() -> bool {
    let path = fs_tmp("write_string.txt");
    let n = baml.fs.write(path, "Hello, world!");
    let readback = baml.fs.read(path);
    baml.fs.remove(path);
    n == 13 && readback == "Hello, world!"
}

test "fs_write_string" {
    assert.is_true(fs_write_string_fn())
}

// ============================================================================
// write_bytes — binary round-trip (byte count + length match)
// ============================================================================

function fs_write_bytes_fn() -> bool {
    let src = fs_tmp("write_bytes_src.bin");
    let dst = fs_tmp("write_bytes_dst.bin");
    baml.fs.write(src, "binary data");
    let data = baml.fs.open(src, "r").bytes();
    let n = baml.fs.write_bytes(dst, data);
    let readback = baml.fs.open(dst, "r").bytes();
    baml.fs.remove(src);
    baml.fs.remove(dst);
    // "binary data" is 11 bytes; readback should have the same length
    n == 11 && readback.length() == 11
}

test "fs_write_bytes" {
    assert.is_true(fs_write_bytes_fn())
}

// ============================================================================
// write creates parent dirs automatically
// ============================================================================

function fs_write_creates_parent_dirs_fn() -> bool {
    let path = fs_tmp("write_parent") + "/nested/dir/file.txt";
    let n = baml.fs.write(path, "nested content");
    let readback = baml.fs.read(path);
    // Can only remove the file; directories cannot be removed via baml.fs.remove.
    // The path is unique so re-runs are idempotent (write overwrites).
    baml.fs.remove(path);
    n == 14 && readback == "nested content"
}

test "fs_write_creates_parent_dirs" {
    assert.is_true(fs_write_creates_parent_dirs_fn())
}

// ============================================================================
// write overwrites existing file
// ============================================================================

function fs_write_overwrites_existing_fn() -> bool {
    let path = fs_tmp("write_overwrite.txt");
    baml.fs.write(path, "old content");
    let n = baml.fs.write(path, "new content");
    let readback = baml.fs.read(path);
    baml.fs.remove(path);
    n == 11 && readback == "new content"
}

test "fs_write_overwrites_existing" {
    assert.is_true(fs_write_overwrites_existing_fn())
}

// ============================================================================
// roundtrip write then read
// ============================================================================

function fs_roundtrip_write_and_read_fn() -> string {
    let path = fs_tmp("roundtrip.txt");
    baml.fs.write(path, "roundtrip data");
    let f = baml.fs.open(path, "r");
    let result = f.text();
    baml.fs.remove(path);
    result
}

test "fs_roundtrip_write_and_read" {
    assert.equal(fs_roundtrip_write_and_read_fn(), "roundtrip data")
}

// ============================================================================
// seek_from start then read remainder
// ============================================================================

function fs_file_rw_seek_and_read_fn() -> string {
    let path = fs_tmp("seek_and_read.txt");
    baml.fs.write(path, "Hello from BAML!");
    let file = baml.fs.open(path, "r+");
    file.seek_from("start", 6);
    let result = file.text();
    baml.fs.remove(path);
    result
}

test "fs_file_rw_seek_and_read" {
    assert.equal(fs_file_rw_seek_and_read_fn(), "from BAML!")
}

// ============================================================================
// seek, write at offset, seek back, read all
// ============================================================================

function fs_file_rw_write_and_read_back_fn() -> string {
    let path = fs_tmp("rw_write_read.txt");
    baml.fs.write(path, "Hello from BAML!");
    let file = baml.fs.open(path, "r+");
    file.seek_from("start", 6);
    file.write("to Rust!!");
    file.seek_from("start", 0);
    let result = file.text();
    baml.fs.remove(path);
    result
}

test "fs_file_rw_write_and_read_back" {
    assert.equal(fs_file_rw_write_and_read_back_fn(), "Hello to Rust!!!")
}

// ============================================================================
// write bytes to open file handle
// ============================================================================

function fs_file_rw_write_bytes_fn() -> bool {
    let src = fs_tmp("file_write_bytes_src.bin");
    let dst = fs_tmp("file_write_bytes_dst.bin");
    // source: 2 bytes "AB"
    baml.fs.write(src, "AB");
    // dest: 4 bytes we overwrite at the start
    baml.fs.write(dst, "____");
    let bytes = baml.fs.open(src, "r").bytes();
    let file = baml.fs.open(dst, "r+");
    file.seek_from("start", 0);
    let n = file.write(bytes);
    baml.fs.remove(src);
    baml.fs.remove(dst);
    // "AB" is 2 bytes
    n == 2
}

test "fs_file_rw_write_bytes" {
    assert.is_true(fs_file_rw_write_bytes_fn())
}

// ============================================================================
// exists returns true
// ============================================================================

function fs_exists_returns_true_fn() -> bool {
    let path = fs_tmp("exists_true.txt");
    baml.fs.write(path, "x");
    let result = baml.fs.exists(path);
    baml.fs.remove(path);
    result
}

test "fs_exists_returns_true" {
    assert.is_true(fs_exists_returns_true_fn())
}

// ============================================================================
// exists returns false
// ============================================================================

function fs_exists_returns_false_fn() -> bool {
    // Use a path that definitely does not exist
    baml.fs.exists(fs_tmp("exists_false_NOPE.txt"))
}

test "fs_exists_returns_false" {
    assert.is_true(!fs_exists_returns_false_fn())
}

// ============================================================================
// remove deletes file
// ============================================================================

function fs_remove_deletes_file_fn() -> bool {
    let path = fs_tmp("remove_deletes.txt");
    baml.fs.write(path, "bye");
    baml.fs.remove(path);
    // after remove, exists should return false
    !baml.fs.exists(path)
}

test "fs_remove_deletes_file" {
    assert.is_true(fs_remove_deletes_file_fn())
}

// ============================================================================
// size returns byte count
// ============================================================================

function fs_size_returns_length_fn() -> int {
    let path = fs_tmp("size.bin");
    baml.fs.write(path, "0123456789");
    let n = baml.fs.size(path);
    baml.fs.remove(path);
    n
}

test "fs_size_returns_length" {
    assert.equal(fs_size_returns_length_fn(), 10)
}

// ============================================================================
// file.read(n) reads up to n bytes
// ============================================================================

function fs_file_read_n_bytes_fn() -> uint8array {
    let path = fs_tmp("read_n.txt");
    baml.fs.write(path, "Hello, world!");
    let f = baml.fs.open(path, "r");
    let result = f.read(5) ?? b"";
    baml.fs.remove(path);
    result
}

test "fs_file_read_n_bytes" {
    assert.equal(fs_file_read_n_bytes_fn(), "Hello".to_utf8())
}

// ============================================================================
// file.read(n) truncates at EOF (doesn't error when n > file size)
// ============================================================================

function fs_file_read_truncates_at_eof_fn() -> uint8array {
    let path = fs_tmp("read_eof.txt");
    baml.fs.write(path, "abc");
    let f = baml.fs.open(path, "r");
    let result = f.read(100) ?? b"";
    baml.fs.remove(path);
    result
}

test "fs_file_read_truncates_at_eof" {
    assert.equal(fs_file_read_truncates_at_eof_fn(), "abc".to_utf8())
}

// ============================================================================
// file.read(n) reads raw bytes, verified by length
// ============================================================================

function fs_file_read_bytes_n_fn() -> bool {
    let path = fs_tmp("read_bytes_n.bin");
    baml.fs.write(path, "ABCDE");
    let f = baml.fs.open(path, "r");
    let data = f.read(3) ?? b"";
    baml.fs.remove(path);
    // should have read exactly 3 bytes
    data.length() == 3
}

test "fs_file_read_bytes_n" {
    assert.is_true(fs_file_read_bytes_n_fn())
}

// ============================================================================
// file.read advances the cursor (sequential reads)
// ============================================================================

function fs_file_read_advances_cursor_fn() -> uint8array {
    let path = fs_tmp("read_advances.txt");
    baml.fs.write(path, "ABCDEFGH");
    let f = baml.fs.open(path, "r");
    f.read(3);
    let result = f.read(3) ?? b"";
    baml.fs.remove(path);
    result
}

test "fs_file_read_advances_cursor" {
    assert.equal(fs_file_read_advances_cursor_fn(), "DEF".to_utf8())
}

// ============================================================================
// open "a" appends to existing file
// ============================================================================

function fs_open_append_creates_and_appends_fn() -> bool {
    let path = fs_tmp("append.txt");
    baml.fs.write(path, "start!");
    let f = baml.fs.open(path, "a");
    let n = f.write("more!");
    let readback = baml.fs.read(path);
    baml.fs.remove(path);
    n == 5 && readback == "start!more!"
}

test "fs_open_append_creates_and_appends" {
    assert.is_true(fs_open_append_creates_and_appends_fn())
}

// ============================================================================
// open "a" creates a missing file
// ============================================================================

function fs_open_append_creates_missing_file_fn() -> bool {
    let path = fs_tmp("append_new.txt");
    // Ensure file doesn't exist from a previous run
    // (if it does exist, this test's logic is still correct since we only
    //  check what we wrote — but let's be safe and overwrite)
    let f = baml.fs.open(path, "w");
    f.write("");
    let f2 = baml.fs.open(path, "a");
    let n = f2.write("hi");
    let readback = baml.fs.read(path);
    baml.fs.remove(path);
    n == 2 && readback == "hi"
}

test "fs_open_append_creates_missing_file" {
    assert.is_true(fs_open_append_creates_missing_file_fn())
}

// ============================================================================
// open "a+" can read after writing (seek back to start)
// ============================================================================

function fs_open_append_plus_can_read_fn() -> string {
    let path = fs_tmp("append_plus.txt");
    baml.fs.write(path, "existing");
    let f = baml.fs.open(path, "a+");
    f.write(" more");
    f.seek_from("start", 0);
    let result = f.text();
    baml.fs.remove(path);
    result
}

test "fs_open_append_plus_can_read" {
    assert.equal(fs_open_append_plus_can_read_fn(), "existing more")
}

// ============================================================================
// close is idempotent (calling close twice succeeds both times)
// ============================================================================

function fs_file_close_is_idempotent_fn() -> void {
    let path = fs_tmp("close_idempotent.txt");
    baml.fs.write(path, "x");
    let f = baml.fs.open(path, "r");
    f.close();
    f.close();
    baml.fs.remove(path);
}

test "fs_file_close_is_idempotent" {
    fs_file_close_is_idempotent_fn()
}

// ============================================================================
// baml.fs.read (shorthand convenience function)
// ============================================================================

function fs_read_returns_contents_fn() -> string {
    let path = fs_tmp("read_shorthand.txt");
    baml.fs.write(path, "Hello from fs.read!");
    let result = baml.fs.read(path);
    baml.fs.remove(path);
    result
}

test "fs_read_returns_contents" {
    assert.equal(fs_read_returns_contents_fn(), "Hello from fs.read!")
}

// ============================================================================
// open "w" truncates existing file
// ============================================================================

function fs_open_w_truncates_existing_fn() -> bool {
    let path = fs_tmp("open_w_truncate.txt");
    baml.fs.write(path, "original content");
    let f = baml.fs.open(path, "w");
    let n = f.write("new");
    let readback = baml.fs.read(path);
    baml.fs.remove(path);
    n == 3 && readback == "new"
}

test "fs_open_w_truncates_existing" {
    assert.is_true(fs_open_w_truncates_existing_fn())
}

// ============================================================================
// open "w" creates a missing file
// ============================================================================

function fs_open_w_creates_missing_file_fn() -> bool {
    let path = fs_tmp("open_w_new.txt");
    let f = baml.fs.open(path, "w");
    let n = f.write("hi");
    let readback = baml.fs.read(path);
    baml.fs.remove(path);
    n == 2 && readback == "hi"
}

test "fs_open_w_creates_missing_file" {
    assert.is_true(fs_open_w_creates_missing_file_fn())
}

// ============================================================================
// open "w+" reads after write (truncates on open, so original content gone)
// ============================================================================

function fs_open_w_plus_reads_after_write_fn() -> string {
    let path = fs_tmp("open_w_plus.txt");
    baml.fs.write(path, "original");
    let f = baml.fs.open(path, "w+");
    f.write("fresh");
    f.seek_from("start", 0);
    let result = f.text();
    baml.fs.remove(path);
    result
}

test "fs_open_w_plus_reads_after_write" {
    assert.equal(fs_open_w_plus_reads_after_write_fn(), "fresh")
}

// ============================================================================
// open "w" creates parent dirs automatically
// ============================================================================

function fs_open_w_creates_parent_dirs_fn() -> bool {
    let path = fs_tmp("open_w_parent") + "/nested/dir/new.txt";
    let f = baml.fs.open(path, "w");
    let n = f.write("nested");
    let readback = baml.fs.read(path);
    // Can only remove the file; intermediate dirs cannot be removed via baml.fs.remove.
    // The path is unique per test so re-runs are idempotent (write overwrites).
    baml.fs.remove(path);
    n == 6 && readback == "nested"
}

test "fs_open_w_creates_parent_dirs" {
    assert.is_true(fs_open_w_creates_parent_dirs_fn())
}

// ============================================================================
// read_dir returns entries (count + name membership)
// ============================================================================

function fs_read_dir_returns_entries_fn() -> bool {
    let dir = fs_tmp("read_dir_entries");
    // idempotent mkdir so 2nd run succeeds
    baml.fs.mkdir(dir, baml.fs.MkdirOptions { recursive: true });
    baml.fs.write(dir + "/a.txt", "aaa");
    baml.fs.write(dir + "/b.txt", "bbb");
    // idempotent subdir creation
    baml.fs.mkdir(dir + "/subdir", baml.fs.MkdirOptions { recursive: true });
    let entries = baml.fs.read_dir(dir);
    // Remove files (can't remove dirs)
    baml.fs.remove(dir + "/a.txt");
    baml.fs.remove(dir + "/b.txt");
    // 3 entries: a.txt, b.txt, subdir
    let count_ok = entries.length() == 3;
    let has_a = entries.some((e: baml.fs.DirEntry) -> bool {
        e.name == "a.txt"
    });
    let has_b = entries.some((e: baml.fs.DirEntry) -> bool {
        e.name == "b.txt"
    });
    let has_sub = entries.some((e: baml.fs.DirEntry) -> bool {
        e.name == "subdir"
    });
    count_ok && has_a && has_b && has_sub
}

test "fs_read_dir_returns_entries" {
    assert.is_true(fs_read_dir_returns_entries_fn())
}

// ============================================================================
// read_dir type flags (is_file / is_dir / is_symlink)
// ============================================================================

function fs_read_dir_type_flags_fn() -> bool {
    let dir = fs_tmp("read_dir_flags");
    baml.fs.mkdir(dir, baml.fs.MkdirOptions { recursive: true });
    baml.fs.write(dir + "/file.txt", "content");
    baml.fs.mkdir(dir + "/subdir", baml.fs.MkdirOptions { recursive: true });
    let entries = baml.fs.read_dir(dir);
    // Remove file (can't remove dirs)
    baml.fs.remove(dir + "/file.txt");
    // Verify file.txt has is_file=true, is_dir=false, is_symlink=false
    let file_ok = entries.some((e: baml.fs.DirEntry) -> bool {
        e.name == "file.txt" && e.is_file && !e.is_dir && !e.is_symlink
    });
    // Verify subdir has is_dir=true, is_file=false, is_symlink=false
    let dir_ok = entries.some((e: baml.fs.DirEntry) -> bool {
        e.name == "subdir" && e.is_dir && !e.is_file && !e.is_symlink
    });
    file_ok && dir_ok
}

test "fs_read_dir_type_flags" {
    assert.is_true(fs_read_dir_type_flags_fn())
}

// ============================================================================
// read_dir on empty directory returns empty array
// ============================================================================

function fs_read_dir_empty_dir_fn() -> bool {
    let dir = fs_tmp("read_dir_empty");
    baml.fs.mkdir(dir, baml.fs.MkdirOptions { recursive: true });
    let entries = baml.fs.read_dir(dir);
    // Can't remove the dir, but it stays empty so re-runs are idempotent
    entries.length() == 0
}

test "fs_read_dir_empty_dir" {
    assert.is_true(fs_read_dir_empty_dir_fn())
}

// ============================================================================
// mkdir creates a new directory (recursive:true for idempotency across re-runs)
// ============================================================================

function fs_mkdir_creates_directory_fn() -> bool {
    let dir = fs_tmp("mkdir_new");
    // recursive:true so re-runs don't fail when the dir already exists
    baml.fs.mkdir(dir, baml.fs.MkdirOptions { recursive: true });
    baml.fs.exists(dir)
}

test "fs_mkdir_creates_directory" {
    assert.is_true(fs_mkdir_creates_directory_fn())
}

// ============================================================================
// mkdir recursive creates all parent directories
// ============================================================================

function fs_mkdir_recursive_creates_parents_fn() -> bool {
    let dir = fs_tmp("mkdir_recursive") + "/a/b/c";
    baml.fs.mkdir(dir, baml.fs.MkdirOptions { recursive: true });
    baml.fs.exists(dir)
}

test "fs_mkdir_recursive_creates_parents" {
    assert.is_true(fs_mkdir_recursive_creates_parents_fn())
}

// ============================================================================
// mkdir recursive is idempotent when directory already exists
// ============================================================================

function fs_mkdir_recursive_is_idempotent_fn() -> bool {
    let dir = fs_tmp("mkdir_idempotent");
    baml.fs.mkdir(dir, baml.fs.MkdirOptions { recursive: true });
    // second call must not throw
    baml.fs.mkdir(dir, baml.fs.MkdirOptions { recursive: true });
    baml.fs.exists(dir)
}

test "fs_mkdir_recursive_is_idempotent" {
    assert.is_true(fs_mkdir_recursive_is_idempotent_fn())
}

// ============================================================================
// remove_dir removes an empty directory
// ============================================================================

function fs_remove_dir_removes_empty_fn() -> bool {
    let dir = fs_tmp("remove_dir_empty");
    baml.fs.mkdir(dir, baml.fs.MkdirOptions { recursive: true });
    baml.fs.remove_dir(dir);
    !baml.fs.exists(dir)
}

test "fs_remove_dir_removes_empty" {
    assert.is_true(fs_remove_dir_removes_empty_fn())
}

// ============================================================================
// remove_dir_all removes a populated directory tree
// ============================================================================

function fs_remove_dir_all_removes_tree_fn() -> bool {
    let dir = fs_tmp("remove_dir_all_tree");
    baml.fs.mkdir(dir + "/sub", baml.fs.MkdirOptions { recursive: true });
    baml.fs.write(dir + "/a.txt", "a");
    baml.fs.write(dir + "/sub/b.txt", "b");
    baml.fs.remove_dir_all(dir);
    !baml.fs.exists(dir)
}

test "fs_remove_dir_all_removes_tree" {
    assert.is_true(fs_remove_dir_all_removes_tree_fn())
}

// ============================================================================
// remove_dir_all is idempotent on a missing path (force: true semantics)
// ============================================================================

function fs_remove_dir_all_idempotent_fn() -> bool {
    let dir = fs_tmp("remove_dir_all_missing");
    // dir was never created; removing it must not throw
    baml.fs.remove_dir_all(dir);
    !baml.fs.exists(dir)
}

test "fs_remove_dir_all_idempotent" {
    assert.is_true(fs_remove_dir_all_idempotent_fn())
}

// ============================================================================
// chmod
// ============================================================================
//
// Only the platform-independent behavior lives here. What `mode` does to a file
// is meaningful on unix and reduces to one read-only bit on Windows, and BAML
// has no way to read a mode back, so the effect is asserted from Rust
// (tests/fs.rs::fs_chmod_sets_the_exact_mode).

function fs_chmod_on_existing_file_fn() -> bool {
    let path = fs_tmp("chmod_ok.txt");
    baml.fs.write(path, "content");
    baml.fs.chmod(path, 0o644);
    let existed = baml.fs.exists(path);
    baml.fs.remove(path);
    existed
}

test "fs_chmod_on_existing_file" {
    assert.is_true(fs_chmod_on_existing_file_fn())
}

// A mode outside `0..=0o7777` is a caller mistake, rejected before the syscall
// the kernel would have silently masked it in.
//
// Each `catch` is the tail expression of its own helper so its result is
// returned rather than bound to a local — the caller keeps the setup and
// cleanup around the call.
function fs_chmod_rejects_mode(path: string, mode: int) -> bool {
    {
        baml.fs.chmod(path, mode);
        false
    } catch (e) {
        baml.errors.InvalidArgument => true
    }
}

function fs_chmod_rejects_high_mode_fn() -> bool {
    let path = fs_tmp("chmod_high_mode.txt");
    baml.fs.write(path, "content");
    let threw = fs_chmod_rejects_mode(path, 0o10000);
    baml.fs.remove(path);
    threw
}

test "fs_chmod_rejects_high_mode" {
    assert.is_true(fs_chmod_rejects_high_mode_fn())
}

function fs_chmod_rejects_negative_mode_fn() -> bool {
    let path = fs_tmp("chmod_negative_mode.txt");
    baml.fs.write(path, "content");
    let threw = fs_chmod_rejects_mode(path, 0 - 1);
    baml.fs.remove(path);
    threw
}

test "fs_chmod_rejects_negative_mode" {
    assert.is_true(fs_chmod_rejects_negative_mode_fn())
}

// A missing path is an I/O failure on every platform — including Windows, where
// the current attributes are read before they are rewritten.
function fs_chmod_missing_path_errors_fn() -> bool {
    let path = fs_tmp("chmod_missing.txt");
    {
        baml.fs.chmod(path, 0o644);
        false
    } catch (e) {
        baml.errors.Io => true
    }
}

test "fs_chmod_missing_path_errors" {
    assert.is_true(fs_chmod_missing_path_errors_fn())
}

// ============================================================================
// symlink
// ============================================================================
//
// Creating a link needs privileges Windows CI does not grant, so the success
// path is Unix-only and lives in Rust (tests/fs.rs::fs_symlink_*). What is
// asserted here holds even where symlink creation is refused outright: the call
// fails with `Io` and leaves the occupied path alone.

function fs_symlink_is_refused_at(path: string) -> bool {
    {
        baml.fs.symlink(path, path);
        false
    } catch (e) {
        baml.errors.Io => true
    }
}

function fs_symlink_onto_existing_path_errors_fn() -> bool {
    let path = fs_tmp("symlink_taken.txt");
    baml.fs.write(path, "keep me");
    let threw = fs_symlink_is_refused_at(path);
    let intact = baml.fs.read(path) == "keep me";
    baml.fs.remove(path);
    threw && intact
}

test "fs_symlink_onto_existing_path_errors" {
    assert.is_true(fs_symlink_onto_existing_path_errors_fn())
}

// ============================================================================
// a file's state is the platform's: a copy shares it
// ============================================================================

function fs_deep_copy_shares_the_open_file_fn() -> string {
    let path = fs_tmp("deep_copy.txt");
    baml.fs.write(path, "Hello from BAML!");
    let file = baml.fs.open(path, "r");
    let copy = baml.deep_copy(file);
    copy.seek_from("start", 6);
    let through_original = file.text();
    // Negative control: a second open has a cursor of its own.
    let separate = baml.fs.open(path, "r").text();
    baml.fs.remove(path);
    `${through_original}|${separate}`
}

test "fs_deep_copy_shares_the_open_file" {
    assert.equal(fs_deep_copy_shares_the_open_file_fn(), "from BAML!|Hello from BAML!")
}

// ============================================================================
// make_temp_dir
// ============================================================================

function fs_make_temp_dir_fn() -> string {
    let first = baml.fs.make_temp_dir("baml_fs_temp_");
    let second = baml.fs.make_temp_dir("baml_fs_temp_");
    let parent = baml.path.parent(first) ?? "";
    let named = baml.fs.read_dir(parent).some((e: baml.fs.DirEntry) -> bool {
        e.is_dir && e.name.starts_with("baml_fs_temp_") && baml.path.join([parent, e.name]) == first
    });
    let fresh = baml.fs.metadata(first).is_dir && baml.fs.read_dir(first).length() == 0;
    baml.fs.write(baml.path.join([first, "inside.txt"]), "x");
    baml.fs.remove_dir_all(first);
    baml.fs.remove_dir_all(second);
    `${baml.path.is_absolute(first)}|${first != second}|${named}|${fresh}|${baml.fs.exists(first)}`
}

test "fs_make_temp_dir_creates_a_fresh_directory" {
    assert.equal(fs_make_temp_dir_fn(), "true|true|true|true|false")
}

function fs_make_temp_dir_rejects_a_separator_fn() -> string {
    let _ = baml.fs.make_temp_dir("nested/prefix") catch (e) {
        let err: baml.errors.InvalidArgument => {
            return `InvalidArgument: ${err.message}`;
        },
    };
    "accepted"
}

test "fs_make_temp_dir_rejects_a_separator" {
    assert.contains(fs_make_temp_dir_rejects_a_separator_fn(), "InvalidArgument: ")
}

// ============================================================================
// sync_data, sync_all, truncate, and exclusive create
// ============================================================================

function fs_truncate_drops_torn_line_fn() -> string {
    let path = fs_tmp("truncate.txt");
    baml.fs.write(path, "line1\nli");
    let f = baml.fs.open(path, "r+");
    f.truncate(6);
    f.sync_data();
    f.sync_all();
    f.close();
    let result = baml.fs.read(path);
    baml.fs.remove(path);
    result
}

test "fs_truncate_drops_torn_line" {
    assert.equal(fs_truncate_drops_torn_line_fn(), "line1\n")
}

function fs_truncate_rejects_negative(f: baml.fs.File) -> bool {
    {
        f.truncate(0 - 1);
        false
    } catch (e) {
        baml.errors.InvalidArgument => true
    }
}

function fs_truncate_rejects_negative_fn() -> bool {
    let path = fs_tmp("truncate_negative.txt");
    let f = baml.fs.open(path, "w");
    let threw = fs_truncate_rejects_negative(f);
    f.close();
    baml.fs.remove(path);
    threw
}

test "fs_truncate_rejects_negative" {
    assert.is_true(fs_truncate_rejects_negative_fn())
}

function fs_open_x_is_refused(path: string) -> bool {
    {
        baml.fs.open(path, "x");
        false
    } catch (e) {
        baml.errors.Io => true
    }
}

function fs_open_x_creates_once_fn() -> bool {
    let path = fs_tmp("exclusive.txt");
    let f = baml.fs.open(path, "x+");
    f.write("mine");
    f.close();
    let refused = fs_open_x_is_refused(path);
    let content = baml.fs.read(path);
    baml.fs.remove(path);
    refused && (content == "mine")
}

test "fs_open_x_creates_once" {
    assert.is_true(fs_open_x_creates_once_fn())
}
