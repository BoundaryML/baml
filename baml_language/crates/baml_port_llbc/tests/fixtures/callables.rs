use std::cell::Cell;
use std::sync::Arc;

type Create<T> = Box<dyn Fn() -> T + Send + Sync>;

struct Pool<T> {
    create: Create<T>,
    made: Cell<usize>,
}

impl<T> Pool<T> {
    fn new(create: Create<T>) -> Pool<T> {
        Pool {
            create,
            made: Cell::new(0),
        }
    }

    fn get(&self) -> T {
        self.made.set(self.made.get() + 1);
        (self.create)()
    }
}

fn apply(f: &dyn Fn(usize) -> usize, x: usize) -> usize {
    f(x)
}

fn run(n: usize) -> usize {
    let base = n * 2;
    let pool = Pool::new(Box::new(move || base + 1));
    let triple: Arc<dyn Fn(usize) -> usize> = Arc::new(|x| x * 3);
    let offset = |x| x + n;
    pool.get() + pool.get() + apply(&offset, 10) + triple(4) + pool.made.get()
}

#[test]
fn calls_closures_through_trait_objects() {
    assert_eq!(run(5), 11 + 11 + 15 + 12 + 2);
    assert_eq!(run(0), 1 + 1 + 10 + 12 + 2);
}

fn twice(xs: &[usize], f: impl Fn(&usize) -> usize) -> Vec<usize> {
    xs.iter().map(|x| f(&f(x))).collect()
}

fn each<F: FnMut(usize)>(n: usize, mut f: F) {
    for i in 0..n {
        f(i);
    }
}

fn choose<F, G>(first: bool, f: F, g: G) -> Option<usize>
where
    F: FnOnce() -> Option<usize>,
    G: FnOnce() -> Option<usize>,
{
    if first { f() } else { g() }
}

struct Keyed<F> {
    key: F,
    seen: usize,
}

impl<F: Fn(usize) -> usize> Keyed<F> {
    fn new(key: F) -> Keyed<F> {
        Keyed { key, seen: 0 }
    }

    fn key(&mut self, x: usize) -> usize {
        self.seen += 1;
        (self.key)(x)
    }
}

#[test]
fn calls_closures_through_type_parameters() {
    let base = 1;
    assert_eq!(twice(&[1, 2], |x| x * 10 + base), vec![111, 211]);
    let mut sum = 0;
    each(4, |i| sum += i);
    assert_eq!(sum, 6);
    assert_eq!(choose(true, || Some(1), || None), Some(1));
    assert_eq!(choose(false, || Some(1), || None), None);
}

#[test]
fn calls_a_closure_held_by_a_generic_struct() {
    let mut keyed = Keyed::new(|x| x + 5);
    assert_eq!(keyed.key(1) + keyed.key(2), 13);
    assert_eq!(keyed.seen, 2);
}

trait Sink {
    type Error;

    fn matched(&mut self, line: u64) -> Result<bool, Self::Error>;
}

struct Lines<F>(F)
where
    F: FnMut(u64) -> Result<bool, String>;

impl<F> Sink for Lines<F>
where
    F: FnMut(u64) -> Result<bool, String>,
{
    type Error = String;

    fn matched(&mut self, line: u64) -> Result<bool, String> {
        (self.0)(line)
    }
}

fn feed<S: Sink>(mut sink: S, n: u64) -> Result<u64, S::Error> {
    for line in 0..n {
        if !sink.matched(line)? {
            return Ok(line);
        }
    }
    Ok(n)
}

#[test]
fn implements_for_a_holder_of_a_closure() {
    let mut seen = 0;
    let stopped = feed(
        Lines(|line| {
            seen += line;
            Ok(line < 3)
        }),
        9,
    );
    assert_eq!(stopped, Ok(3));
    assert_eq!(seen, 6);
    let failed = feed(Lines(|_| Err("no".to_string())), 9);
    assert_eq!(failed, Err("no".to_string()));
}

/// A closure that writes to what its caller lends it.
fn render(mut doc: &str, mut replacement: impl FnMut(&str, &mut String)) -> String {
    let mut out = String::new();
    while let Some(at) = doc.find('{') {
        out.push_str(&doc[..at]);
        let Some(end) = doc[at..].find('}').map(|i| at + i) else {
            unreachable!("no closing brace");
        };
        replacement(&doc[at + 1..end], &mut out);
        doc = &doc[end + 1..];
    }
    out.push_str(doc);
    out
}

fn step(by: &dyn Fn(u32, &mut u32) -> bool, total: &mut u32) -> u32 {
    let mut n = 0;
    while by(n, total) {
        n += 1;
    }
    n
}

#[test]
fn closures_write_through_references() {
    let mut seen = vec![];
    let text = render("a {x} and {yy}.", |name, out| {
        seen.push(name.to_string());
        if name.len() > 1 {
            out.push('<');
            out.push_str(name);
            out.push('>');
            return;
        }
        out.push_str("one");
    });
    assert_eq!(text, "a one and <yy>.");
    assert_eq!(seen, ["x", "yy"]);
    let mut total = 1;
    let steps = step(
        &|n, total| {
            *total += n;
            *total < 10
        },
        &mut total,
    );
    assert_eq!((steps, total), (4, 11));
}

#[test]
fn closures_read_through_references() {
    let mut names = vec!["a".to_string(), "bcd".to_string()];
    let sizes: Vec<usize> = names.iter_mut().map(|n| n.len()).collect();
    assert_eq!(sizes, [1, 3]);
    names.retain_mut(|n| n.len() > 1);
    assert_eq!(names, ["bcd"]);
}

trait Failure: Sized {
    fn message<T: std::fmt::Display>(message: T) -> Self;
    fn len(&self) -> usize;
}

struct Failed(String);

impl Failure for Failed {
    fn message<T: std::fmt::Display>(message: T) -> Failed {
        Failed(format!("failed: {message}"))
    }

    fn len(&self) -> usize {
        self.0.len()
    }
}

fn half<F: Failure>(n: u32) -> Result<u32, F> {
    if n % 2 == 0 { Ok(n / 2) } else { Err("odd") }.map_err(F::message)
}

fn lengths<F: Failure>(items: &[F]) -> Vec<usize> {
    items.iter().map(F::len).collect()
}

#[test]
fn trait_methods_as_values() {
    assert_eq!(half::<Failed>(6).ok(), Some(3));
    let failed = half::<Failed>(5).err().unwrap();
    assert_eq!(failed.0, "failed: odd");
    assert_eq!(lengths(&[failed, Failed("x".into())]), [11, 1]);
}
