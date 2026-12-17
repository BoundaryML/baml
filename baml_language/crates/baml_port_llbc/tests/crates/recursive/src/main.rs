//! Functions that stay in Rust and take or return data that holds itself,
//! or shares data that can't change.

use std::io::{Cursor, Seek, SeekFrom};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq)]
enum Node {
    Leaf(i64),
    Named { name: Arc<str>, of: Box<Node> },
    Repeat(Repeat),
    List(Vec<Node>),
    Nothing,
}

#[derive(Debug, Clone, PartialEq)]
struct Repeat {
    times: usize,
    of: Box<Node>,
    last: Option<Box<Repeat>>,
}

#[derive(Debug, Clone)]
struct Style {
    separator: Arc<Option<Vec<u8>>>,
    aliases: Arc<[String]>,
    tree: Arc<Node>,
}

/// Recursive, and can't be cloned.
#[derive(Debug)]
enum Failure {
    At(i64),
    Within { path: String, cause: Box<Failure> },
    Many(Vec<Failure>),
}

fn seeks(by: i64) -> Option<u64> {
    Cursor::new(b"abcd").seek(SeekFrom::Current(by)).ok()
}

fn double(n: Node) -> Node {
    match Cursor::new(b"abcd").seek(SeekFrom::Current(1)) {
        Ok(at) => map(n, &|x| x * 2 + at as i64),
        Err(_) => Node::Nothing,
    }
}

fn map(n: Node, f: &dyn Fn(i64) -> i64) -> Node {
    match n {
        Node::Leaf(x) => Node::Leaf(f(x)),
        Node::Named { name, of } => Node::Named {
            name,
            of: Box::new(map(*of, f)),
        },
        Node::Repeat(r) => Node::Repeat(Repeat {
            times: r.times + 1,
            of: Box::new(map(*r.of, f)),
            last: r.last,
        }),
        Node::List(ns) => Node::List(ns.into_iter().map(|n| map(n, f)).collect()),
        Node::Nothing => Node::Nothing,
    }
}

fn depth(n: &Node) -> usize {
    1 + match n {
        Node::Leaf(_) | Node::Nothing => 0,
        Node::Named { of, .. } => depth(of),
        Node::Repeat(r) => depth(&r.of),
        Node::List(ns) => ns.iter().map(depth).max().unwrap_or(0),
    }
}

fn text(n: &Node) -> String {
    match n {
        Node::Leaf(x) => x.to_string(),
        Node::Named { name, of } => format!("{name}={}", text(of)),
        Node::Repeat(r) => {
            let last = r.last.as_ref().map_or(String::new(), |l| {
                format!("/{}*{}", l.times, text(&l.of))
            });
            format!("{}*{}{last}", r.times, text(&r.of))
        }
        Node::List(ns) => format!("[{}]", ns.iter().map(text).collect::<Vec<_>>().join(" ")),
        Node::Nothing => "-".to_string(),
    }
}

fn styled(s: &Style, by: i64) -> Style {
    let mut s = s.clone();
    if let Ok(at) = Cursor::new(b"abcd").seek(SeekFrom::Current(by)) {
        s.separator = Arc::new(Some(vec![b'-'; at as usize]));
        s.aliases = s.aliases.iter().map(|a| format!("{a}{at}")).collect();
    }
    s
}

fn show(s: &Style) {
    let dashes = s.separator.as_ref().as_ref().map_or(0, |s| s.len());
    println!("{dashes} {} {}", s.aliases.join(","), depth(&s.tree));
}

fn attempt(by: i64) -> Result<u64, Failure> {
    match Cursor::new(b"abcd").seek(SeekFrom::Current(by)) {
        Ok(at) => Ok(at),
        Err(_) => Err(Failure::Within {
            path: "outer".into(),
            cause: Box::new(Failure::Many(vec![Failure::At(by), Failure::At(by - 1)])),
        }),
    }
}

fn describe(f: &Failure) -> String {
    match f {
        Failure::At(n) => format!("at {n}"),
        Failure::Within { path, cause } => format!("{path}: {}", describe(cause)),
        Failure::Many(fs) => fs.iter().map(describe).collect::<Vec<_>>().join(", "),
    }
}

fn main() {
    let r = Repeat {
        times: 2,
        of: Box::new(Node::Leaf(5)),
        last: Some(Box::new(Repeat {
            times: 9,
            of: Box::new(Node::Nothing),
            last: None,
        })),
    };
    let tree = Node::List(vec![
        Node::Leaf(1),
        Node::Named {
            name: "n".into(),
            of: Box::new(Node::List(vec![])),
        },
        Node::Repeat(r),
        Node::Nothing,
    ]);
    let doubled = double(tree.clone());
    println!("{} {} {}", text(&doubled), depth(&doubled), doubled == tree);
    println!("{}", text(&double(doubled)));
    let style = Style {
        separator: Arc::new(None),
        aliases: vec!["a".to_string(), "b".to_string()].into(),
        tree: Arc::new(tree),
    };
    let s = styled(&style, 3);
    show(&s);
    show(&style);
    for by in [2, -3] {
        match attempt(by) {
            Ok(n) => println!("{n} {:?}", seeks(by)),
            Err(e) => println!("{} {:?}", describe(&e), seeks(by)),
        }
    }
}
