//! Values made once, at their first use, and what the process can ask of its
//! environment.

use std::cell::{Cell, OnceCell};
use std::io::IsTerminal;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

static MADE: AtomicUsize = AtomicUsize::new(0);
static TABLE: OnceLock<Vec<u32>> = OnceLock::new();

fn table() -> &'static [u32] {
    TABLE.get_or_init(|| {
        MADE.fetch_add(1, Ordering::SeqCst);
        vec![1, 2, 3]
    })
}

fn host() -> &'static str {
    static HOST: OnceLock<String> = OnceLock::new();
    HOST.get_or_init(|| {
        MADE.fetch_add(10, Ordering::SeqCst);
        "me".to_string()
    })
}

fn other() -> &'static str {
    static HOST: OnceLock<String> = OnceLock::new();
    HOST.get_or_init(|| "other".to_string())
}

#[test]
fn makes_a_static_once() {
    assert!(TABLE.get().is_none());
    assert_eq!(MADE.load(Ordering::SeqCst), 0);
    assert_eq!(table().len() + table().len(), 6);
    assert_eq!(MADE.load(Ordering::SeqCst), 1);
    assert_eq!((host(), host(), other()), ("me", "me", "other"));
    assert_eq!(MADE.load(Ordering::SeqCst), 11);
    assert_eq!(TABLE.get().map(|t| t[0]), Some(1));
}

struct Lazy {
    text: String,
    length: OnceCell<usize>,
}

impl Lazy {
    fn length(&self) -> usize {
        *self.length.get_or_init(|| self.text.len())
    }
}

#[test]
fn makes_a_field_once() {
    let mut l = Lazy {
        text: "abc".to_string(),
        length: OnceCell::new(),
    };
    assert_eq!(l.length(), 3);
    l.text.push('d');
    assert_eq!((l.length(), l.text.len()), (3, 4));
}

#[test]
fn sets() {
    let c: OnceCell<i32> = OnceCell::new();
    assert_eq!((c.get(), c.set(1), c.set(2)), (None, Ok(()), Err(2)));
    assert_eq!((c.get(), *c.get_or_init(|| 3)), (Some(&1), 1));
    assert_eq!(c.into_inner(), Some(1));
    let none: OnceLock<i32> = OnceLock::new();
    assert_eq!(none.into_inner(), None);
    let no = OnceCell::new();
    assert!(!*no.get_or_init(|| false) && no.set(true).is_err());
}

#[test]
#[should_panic]
fn makes_itself() {
    let c: OnceCell<i32> = OnceCell::new();
    let deep = Cell::new(false);
    c.get_or_init(|| {
        if !deep.replace(true) {
            let _ = c.set(1);
        }
        2
    });
}

#[test]
fn environment() {
    let dir = std::env::current_dir().unwrap();
    assert!(dir.is_absolute() && dir.is_dir());
    let exe: PathBuf = std::env::current_exe().unwrap();
    assert!(exe.is_absolute() && exe.file_name().is_some());
}

#[test]
fn terminals() {
    assert_eq!(
        std::io::stdin().is_terminal(),
        std::io::stdin().lock().is_terminal()
    );
    assert_eq!(
        std::io::stdout().is_terminal(),
        std::io::stdout().lock().is_terminal()
    );
    let err = std::io::stderr();
    assert_eq!(err.is_terminal(), err.lock().is_terminal());
}

struct Env {
    home: OnceLock<Option<String>>,
    name: OnceCell<Option<u32>>,
}

#[test]
fn makes_a_nullable_value_once() {
    let env = Env { home: OnceLock::new(), name: OnceCell::new() };
    assert!(env.home.get().is_none());
    assert_eq!(env.home.get_or_init(|| None), &None);
    assert_eq!(env.home.get_or_init(|| Some("x".to_string())), &None);
    assert!(env.home.get().is_some());
    assert!(env.name.set(Some(3)).is_ok());
    assert!(env.name.set(None).is_err());
    assert_eq!(env.name.get(), Some(&Some(3)));
}

#[derive(Debug, Clone)]
struct Failed(String);

struct Builder {
    dir: OnceLock<Result<PathBuf, Failed>>,
    also: Option<PathBuf>,
}

impl Builder {
    fn also(&mut self, dir: impl Into<PathBuf>) {
        self.also = Some(dir.into());
    }

    /// As `ignore`'s `WalkBuilder::current_dir`.
    fn current_dir(&mut self, dir: impl Into<PathBuf>) -> &mut Builder {
        let dir = dir.into();
        self.also(dir.clone());
        if let Err(dir) = self.dir.set(Ok(dir)) {
            *self.dir.get_mut().unwrap() = dir;
        }
        self
    }

    fn text(&self) -> String {
        let dir = match self.dir.get() {
            Some(Ok(dir)) => dir.display().to_string(),
            Some(Err(e)) => e.0.clone(),
            None => "none".into(),
        };
        format!("{dir} {:?}", self.also.is_some())
    }
}

struct Held {
    n: Option<u8>,
    name: Option<String>,
}

#[test]
fn set_again() {
    let mut b = Builder { dir: OnceLock::new(), also: None };
    assert_eq!(b.text(), "none false");
    assert_eq!(b.current_dir("a").text(), "a true");
    let path = PathBuf::from("b");
    assert_eq!(b.current_dir(&path).text(), "b true");
    assert_eq!(b.current_dir(path).text(), "b true");
    let mut failed = Builder { dir: OnceLock::new(), also: None };
    assert!(failed.dir.set(Err(Failed("no".into()))).is_ok());
    assert_eq!(failed.text(), "no false");
    assert_eq!(failed.current_dir(String::from("c")).text(), "c true");
    let mut n: OnceCell<u32> = OnceCell::new();
    assert!(n.get_mut().is_none());
    n.set(3).unwrap();
    if let Some(n) = n.get_mut() {
        *n += 4;
    }
    assert_eq!(n.get(), Some(&7));
    let mut pair = (Some(1), Some("a".to_string()));
    *pair.0.as_mut().unwrap() += 4;
    *pair.1.as_mut().unwrap() = "b".into();
    pair.1.as_mut().expect("some").push('c');
    assert_eq!(pair, (Some(5), Some("bc".to_string())));
    let mut held = Held { n: Some(2), name: None };
    *held.n.as_mut().unwrap() *= 3;
    held.name.get_or_insert_with(String::new).push('x');
    assert_eq!((held.n, held.name.as_deref()), (Some(6), Some("x")));
}

#[derive(Clone)]
struct Path<'a> {
    bytes: std::borrow::Cow<'a, [u8]>,
    link: OnceCell<Option<Vec<u32>>>,
    seen: OnceCell<Vec<u32>>,
    deep: Option<Option<Vec<u32>>>,
}

#[test]
fn clones_what_was_set() {
    let mut a = Path {
        bytes: std::borrow::Cow::Owned(vec![1, 2]),
        link: OnceCell::new(),
        seen: OnceCell::new(),
        deep: Some(Some(vec![1])),
    };
    let early = a.clone();
    a.link.set(None).unwrap();
    a.seen.set(vec![1]).unwrap();
    let mut late = a.clone();
    late.seen.get_mut().unwrap().push(2);
    if let Some(Some(deep)) = late.deep.as_mut() {
        deep.push(5);
    }
    assert!(early.link.get().is_none() && early.seen.get().is_none());
    assert!(late.link.get() == Some(&None) && late.link.set(Some(vec![3])).is_err());
    assert_eq!((a.seen.get().unwrap().len(), late.seen.get().unwrap().len()), (1, 2));
    assert_eq!((a.deep, late.deep), (Some(Some(vec![1])), Some(Some(vec![1, 5]))));
    assert!(early.link.set(Some(vec![4])).is_ok());
    assert_eq!(early.clone().link.into_inner(), Some(Some(vec![4])));
    assert_eq!(early.bytes.len(), 2);
}
