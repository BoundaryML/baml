//! Paths compare and split by their components, as Rust's do on Unix. The
//! digests cover every short path, and were computed by Rust.

use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};

/// Every string of up to `n` of the characters that matter to a path.
fn spellings(n: usize) -> Vec<String> {
    let mut all = vec![String::new()];
    let mut last = all.clone();
    for _ in 0..n {
        let mut longer = vec![];
        for s in &last {
            for c in ["/", ".", "a", "\u{e9}"] {
                longer.push(format!("{s}{c}"));
            }
        }
        all.extend(longer.iter().cloned());
        last = longer;
    }
    all
}

fn rest(path: &Path, base: &Path) -> String {
    match path.strip_prefix(base) {
        Ok(rest) => format!("<{}>", rest.display()),
        Err(e) => e.to_string(),
    }
}

fn digest(h: u64, text: &str) -> u64 {
    let mut h = h;
    for b in text.as_bytes() {
        h = (h * 257 + *b as u64) % 1_000_000_007;
    }
    h
}

#[test]
fn every_spelling_of_one_path() {
    let mut h = 0u64;
    for s in &spellings(5) {
        let p = Path::new(s);
        let name = match p.file_name() {
            Some(n) => n.to_str().unwrap().to_string(),
            None => "-".to_string(),
        };
        let parent = match p.parent() {
            Some(n) => n.to_str().unwrap().to_string(),
            None => "-".to_string(),
        };
        h = digest(
            h,
            &format!(
                "{s}:{name}:{parent}:{}:{}",
                p.is_absolute(),
                p.join("x/").display()
            ),
        );
    }
    assert_eq!(h, 473935584);
}

#[test]
fn every_pair_of_paths() {
    let all = spellings(3);
    let mut h = 0u64;
    for a in &all {
        for b in &all {
            let (a, b) = (Path::new(a), Path::new(b));
            let line = format!(
                "{}{}{}{}{}",
                a == b,
                a.starts_with(b),
                a.ends_with(b),
                rest(a, b),
                a.join(b).display()
            );
            h = digest(h, &line);
        }
    }
    assert_eq!(h, 848899586);
}

#[test]
fn texts() {
    let p = PathBuf::from("./src//main.rs");
    assert!(p.starts_with("./"));
    assert!(p.starts_with("./src/"));
    assert!(!p.starts_with("src"));
    assert!(!p.starts_with("./sr"));
    assert!(p == Path::new("./src/main.rs/."));
    assert!(p != Path::new("src/main.rs"));
    assert!(p.as_os_str() != OsStr::new("./src/main.rs"));
    assert_eq!(p.strip_prefix("./").unwrap(), Path::new("src/main.rs"));
    assert_eq!(
        p.as_path().strip_prefix(".").unwrap().to_str(),
        Some("src//main.rs")
    );
    assert!(OsStr::new("").is_empty() && !p.as_os_str().is_empty());
    assert_eq!(OsStr::new("\u{e9}").len(), 2);
    let mut owned: OsString = OsStr::new("a").to_os_string();
    let copy = owned.clone();
    owned = OsString::from("b");
    assert_eq!(copy, OsStr::new("a"));
    assert_eq!(owned.as_os_str(), OsStr::new("b"));
    assert_eq!(
        p.to_path_buf().into_os_string(),
        OsString::from("./src//main.rs")
    );
}

#[test]
fn files() {
    assert!(Path::new("/").is_dir() && Path::new("/").exists() && !Path::new("/").is_file());
    assert!(!Path::new("/no/such").exists() && !Path::new("").is_dir());
    assert!(std::env::var_os("BAML_PORT_NEVER_SET").is_none());
    assert!(std::env::var_os("PATH").map_or(false, |p| !p.is_empty()));
    assert!(std::thread::available_parallelism().map_or(0, |n| n.get()) > 0);
}

#[test]
fn orders() {
    let mut paths = vec![
        PathBuf::from("a-b"),
        PathBuf::from("a/b"),
        PathBuf::from("a"),
    ];
    paths.sort();
    let names: Vec<&str> = paths.iter().map(|p| p.to_str().unwrap()).collect();
    assert_eq!(names.join(" "), "a a/b a-b");
}

/// Every statement before an assertion runs, whatever the branch it is in.
#[test]
fn asserts_after_a_branch() {
    let (a, b) = (String::new(), String::from("xy"));
    assert!(a.is_empty() && !b.is_empty());
    let c = b.len();
    assert_eq!(c, 2);
}

fn kind(c: Component<'_>) -> String {
    match c {
        Component::RootDir => "root".into(),
        Component::Normal(name) => format!("{}!", name.to_string_lossy()),
        Component::CurDir | Component::ParentDir => "dots".into(),
        Component::Prefix(_) => "prefix".into(),
    }
}

fn depth(p: &Path) -> usize {
    p.components()
        .filter_map(|c| match c {
            Component::CurDir => None,
            c => Some(c),
        })
        .count()
}

/// As `ignore` goes down a path: every part but the last is a directory.
fn parents(p: &Path) -> Option<Vec<(String, bool)>> {
    let mut parts = p
        .components()
        .filter_map(|c| match c {
            Component::CurDir => None,
            c => Some(c),
        })
        .peekable();
    parts.peek()?;
    let mut dir = PathBuf::new();
    let mut out = vec![];
    while let Some(part) = parts.next() {
        match part {
            Component::Normal(_) => dir.push(part),
            _ => return None,
        }
        out.push((dir.display().to_string(), parts.peek().is_some()));
    }
    Some(out)
}

/// Takes `.` and `..` out of a path by its text alone.
fn normalized(p: &Path) -> String {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir if out.has_root() || out.file_name().is_some() => {
                out.pop();
            }
            _ => out.push(c.as_os_str()),
        }
    }
    let mut gone = PathBuf::from("/");
    assert!(!gone.pop() && gone == Path::new("/"));
    out.display().to_string()
}

fn named(c: Option<Component<'_>>) -> bool {
    matches!(c, Some(Component::Normal(_)))
}

#[test]
fn path_components() {
    let kinds = |p: &str| Path::new(p).components().map(kind).collect::<Vec<_>>().join(" ");
    assert_eq!(kinds("/a/./../b//c"), "root a! dots b! c!");
    assert_eq!(kinds("./a"), "dots a!");
    assert_eq!(kinds(""), "");
    assert_eq!(depth(Path::new("./a/b")), 2);
    assert_eq!(depth(Path::new("/a")), 2);
    assert_eq!(parents(Path::new("./a/b")), Some(vec![("a".into(), true), ("a/b".into(), false)]));
    assert_eq!(normalized(Path::new("a/./b/../../../c//d")), "../c/d");
    assert_eq!(normalized(Path::new("/../a/..")), "/");
    assert_eq!(parents(Path::new("a/../b")), None);
    assert_eq!(parents(Path::new(".")), None);
    assert!(named(Path::new("a").components().next()));
    assert!(!named(Path::new("/a").components().next()));
    assert!(!named(None));
    assert!(Path::new("/a").has_root() && !Path::new("a").has_root());
    assert!(Component::CurDir != Component::ParentDir);
    assert_eq!(Component::CurDir.as_os_str(), ".");
}
