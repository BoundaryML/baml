//! `baml.fs` and `baml.glob`. Every call runs in an empty directory of its own.

use crate::{Program, json, prints, throws};

pub(crate) const PROGRAM: Program = Program {
    source: r#"
function write_read(path: string, text: string) -> string {
    baml.fs.write(path, text);
    baml.fs.read(path)
}
function read(path: string) -> string { baml.fs.read(path) }

function open_parent() -> string { let f = baml.fs.open("n/a", "w"); f.close(); "ok" }
function atomic_parent() -> string { baml.fs.write_atomic("n/a", b"x"); "ok" }
function atomic_folder_name() -> string { baml.fs.write("f", "x"); baml.fs.write_atomic("f/", b"y"); "ok" }
function csv_parent() -> string { let w = baml.csv.create("n/o.csv"); w.close(); "ok" }
function atomic_keeps_mode() -> bool {
    baml.fs.write("f", "x");
    baml.fs.chmod("f", 0o755);
    baml.fs.write_atomic("f", b"y");
    baml.fs.metadata("f").is_executable
}
function remove(path: string) -> string { baml.fs.remove(path); "ok" }
function remove_all(path: string) -> string { baml.fs.remove_dir_all(path); "ok" }
function remove_all_link() -> bool {
    baml.fs.mkdir("d", baml.fs.MkdirOptions { recursive: false });
    baml.fs.symlink("d", "l");
    baml.fs.remove_dir_all("l");
    baml.fs.exists("l")
}
function exists_under_file() -> bool { baml.fs.write("f", "x"); baml.fs.exists("f/x") }
function glob_absolute() -> int { baml.fs.write("f", "1"); baml.glob.new(baml.sys.current_dir() + "/*").scan(".").length() }
function append_seek() -> string {
    baml.fs.write("f", "hello");
    let f = baml.fs.open("f", "a+");
    f.seek_from("start", 0);
    f.write("!");
    let p = f.seek_from("current", 0);
    f.close();
    p.to_string() + baml.fs.read("f")
}
function scan(files: string[], pattern: string) -> string {
    for (let file in files) {
        baml.fs.write(file, "");
    }
    baml.glob.new(pattern).scan(".").join(" ")
}
function hole() -> int { let f = baml.fs.open("f", "w"); f.seek_from("start", 10); f.write("x"); f.close(); baml.fs.size("f") }
"#,
    rows: &[
        json!(
            "write_read",
            r#"{"path":"a.txt","text":"hi"}"#,
            prints("hi")
        ),
        json!(
            "write_read",
            r#"{"path":"no/such/a.txt","text":"hi"}"#,
            prints("hi")
        ),
        json!("read", r#"{"path":"a.txt"}"#, throws("a.txt")),
        // Every function that creates a file creates its folders.
        json!("open_parent", r#"{}"#, prints("ok")),
        json!("atomic_parent", r#"{}"#, prints("ok")),
        json!("atomic_folder_name", r#"{}"#, throws("'f/' names a folder, not a file")),
        json!("csv_parent", r#"{}"#, prints("ok")),
        json!("atomic_keeps_mode", r#"{}"#, prints("true"))
            .on_unix(),
        json!(
            "remove",
            r#"{"path":"nope"}"#,
            throws("Failed to remove 'nope'")
        ),
        json!("remove_all", r#"{"path":"nope"}"#, prints("ok")),
        json!("remove_all_link", r#"{}"#, prints("false"))
            .on_unix(),
        json!("exists_under_file", r#"{}"#, throws("Failed to check"))
            .on_unix(),
        json!("glob_absolute", r#"{}"#, prints("1"))
            .on_unix(),
        json!(
            "scan",
            r#"{"files":["b/2","a","b/1"],"pattern":"**"}"#,
            prints("a b/1 b/2")
        ),
        json!("append_seek", r#"{}"#, prints("6hello!")),
        json!("hole", r#"{}"#, prints("11")),
    ],
};
