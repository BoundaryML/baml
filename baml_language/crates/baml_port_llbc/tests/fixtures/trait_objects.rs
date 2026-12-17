//! Trait objects in a static table.
use std::fmt::Debug;

pub trait Flag: Debug + Send + Sync + 'static {
    fn name_long(&self) -> &'static str;
    fn name_short(&self) -> Option<u8> {
        None
    }
    fn update(&self, v: bool, args: &mut Args) -> Result<(), String>;
}

#[derive(Debug, Default)]
pub struct Args {
    pub hidden: bool,
    pub names: Vec<String>,
}

#[derive(Debug)]
struct Hidden;
impl Flag for Hidden {
    fn name_long(&self) -> &'static str {
        "hidden"
    }
    fn name_short(&self) -> Option<u8> {
        Some(b'.')
    }
    fn update(&self, v: bool, args: &mut Args) -> Result<(), String> {
        args.hidden = v;
        Ok(())
    }
}

#[derive(Debug)]
struct Name;
impl Flag for Name {
    fn name_long(&self) -> &'static str {
        "name"
    }
    fn update(&self, v: bool, args: &mut Args) -> Result<(), String> {
        if !v {
            return Err(format!("--{} needs a value", self.name_long()));
        }
        args.names.push("x".to_string());
        Ok(())
    }
}

/// `update` slices a string, which must not count as throwing.
#[derive(Debug)]
struct Unnegate;
impl Flag for Unnegate {
    fn name_long(&self) -> &'static str {
        "!name"
    }
    fn update(&self, _v: bool, args: &mut Args) -> Result<(), String> {
        let name = self.name_long();
        if name.starts_with('!') {
            let unnegated: String = name[1..].to_string();
            args.names.push(unnegated);
        }
        Ok(())
    }
}

pub static FLAGS: &[&dyn Flag] = &[&Hidden, &Name, &Unnegate];

pub fn lookup(name: &str) -> Option<&'static dyn Flag> {
    FLAGS.iter().copied().find(|f| f.name_long() == name)
}

pub fn describe(flag: &'static dyn Flag) -> String {
    let mut out = String::new();
    if let Some(byte) = flag.name_short() {
        out.push_str(&format!("-{}, ", char::from(byte)));
    }
    out.push_str(&format!("--{}", flag.name_long()));
    out
}

#[test]
fn objects() {
    let all: Vec<String> = FLAGS.iter().map(|f| describe(*f)).collect();
    assert_eq!(all, vec!["-., --hidden", "--name", "--!name"]);
    let mut args = Args::default();
    lookup("hidden").unwrap().update(true, &mut args).unwrap();
    lookup("name").unwrap().update(true, &mut args).unwrap();
    assert!(args.hidden);
    assert_eq!(args.names.len(), 1);
    assert_eq!(
        lookup("name").unwrap().update(false, &mut args),
        Err("--name needs a value".to_string())
    );
    lookup("!name").unwrap().update(true, &mut args).unwrap();
    assert_eq!(args.names, vec!["x", "name"]);
    assert!(lookup("nope").is_none());
}

/// A trait whose methods, generic themselves, give and take trait objects that
/// fix an associated type.
pub trait Pages {
    fn titles(&self) -> Box<dyn Iterator<Item = String> + '_>;

    fn pick<T, U>(&self, from: T, choose: Box<dyn Fn(T, usize) -> U>) -> U {
        choose(from, self.titles().count())
    }
}

pub struct Book(Vec<String>);

impl Pages for Book {
    fn titles(&self) -> Box<dyn Iterator<Item = String> + '_> {
        Box::new(self.0.iter().map(|t| t.to_uppercase()))
    }
}

#[test]
fn associated_types() {
    let book = Book(vec!["a".to_string(), "b".to_string()]);
    assert_eq!(book.titles().collect::<Vec<_>>(), ["A", "B"]);
    let picked = book.pick(40, Box::new(|n: i32, count| format!("{n}/{count}")));
    assert_eq!(picked, "40/2");
}
