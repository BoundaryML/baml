use std::cmp::Ordering;
#[derive(Clone)]
struct Tag { name: String, id: usize }
impl PartialEq for Tag {
    fn eq(&self, o: &Tag) -> bool { self.name == o.name }
}
impl Eq for Tag {}
impl PartialOrd for Tag {
    fn partial_cmp(&self, o: &Tag) -> Option<Ordering> { Some(self.cmp(o)) }
}
impl Ord for Tag {
    fn cmp(&self, o: &Tag) -> Ordering { o.id.cmp(&self.id) }
}
struct Once { n: usize }
impl Clone for Once {
    fn clone(&self) -> Once { Once { n: self.n + 1 } }
}
fn t(name: &str, id: usize) -> Tag { Tag { name: String::from(name), id } }
#[test]
fn custom_eq() {
    assert!(t("a", 1) == t("a", 2));
    assert!(t("a", 1) != t("b", 1));
}
#[test]
fn custom_ord() {
    assert!(t("a", 2) < t("a", 1));
    assert_eq!(t("a", 2).cmp(&t("b", 1)), Ordering::Less);
}
#[test]
fn custom_sort() {
    let mut v = vec![t("a", 1), t("b", 3), t("c", 2)];
    v.sort();
    assert_eq!(v[0].name, "b");
}
#[test]
fn custom_clone() {
    assert_eq!(Once { n: 1 }.clone().n, 2);
}
#[test]
fn derived_clone_is_deep() {
    let a = t("a", 1);
    let mut b = a.clone();
    b.id = 9;
    assert_eq!(a.id, 1);
}
#[derive(Clone, Copy, PartialEq)]
struct P { x: usize }
#[derive(Clone)]
struct Nest { items: Vec<P>, inner: Option<Tag> }
#[test]
fn nested_clone() {
    let a = Nest { items: vec![P { x: 1 }; 2], inner: Some(t("a", 1)) };
    let mut b = a.clone();
    b.items[0].x = 7;
    b.items.push(P { x: 3 });
    if let Some(t) = &mut b.inner {
        t.id = 5;
    }
    assert_eq!(a.items[0].x + b.items[1].x, 2);
    assert_eq!(a.items.len(), 2);
    assert_eq!(a.inner.unwrap().id, 1);
}
#[test]
fn repeated() {
    let mut rows = vec![vec![0u8; 2]; 2];
    rows[0][0] = 1;
    assert_eq!(rows[1][0], 0);
    let mut grid = [[0u8; 2]; 2];
    grid[0][0] = 1;
    let copy = grid;
    grid[0][1] = 9;
    assert_eq!(grid[1][0] + copy[0][1], 0);
}
#[test]
fn arithmetic() {
    let mut s = String::from("a");
    s += "b";
    let mut d = std::time::Duration::from_secs(1);
    d += std::time::Duration::from_secs(2);
    assert_eq!(s, "ab");
    assert_eq!(d.as_secs(), 3);
}
#[test]
fn debug_quotes() {
    assert_eq!(format!("{:?} {:?}", "a\"\n\u{1b}", 5), "\"a\\\"\\n\\u{1b}\" 5");
}
#[test]
fn copy_is_a_copy() {
    let a = P { x: 1 };
    let mut b = a;
    b.x = 2;
    assert_eq!(a.x, 1);
    let v = [a, a];
    let mut c = v[0];
    c.x = 5;
    assert_eq!(v[1].x + v[0].x, 2);
}

struct Pair<T> {
    item: T,
    n: usize,
}

fn pair<T>(item: T, n: usize) -> Pair<T> {
    Pair { item, n }
}

fn names(root: &str, defaults: bool, own: &[String]) -> Vec<String> {
    let first = if defaults { vec![root.to_string()] } else { vec![] };
    let mut out = vec![];
    for name in first.iter().chain(own) {
        out.push(name.clone());
    }
    out
}

#[test]
fn empty_lists_have_types() {
    let empty: Pair<Vec<u8>> = pair(vec![], 1);
    assert_eq!(empty.item.len() + empty.n, 1);
    assert_eq!(pair(vec![1, 2], 0).item.len(), 2);
    let own = vec!["b".to_string()];
    assert_eq!(names("a", true, &own), ["a", "b"]);
    assert_eq!(names("a", false, &own), ["b"]);
}

/// Counts its clones' generations, so a copy made another way shows.
#[derive(Debug, PartialEq)]
struct Version {
    n: u32,
    tags: Vec<String>,
}
impl Clone for Version {
    fn clone(&self) -> Version {
        Version { n: self.n + 1, tags: self.tags.clone() }
    }
}

#[derive(Clone)]
struct Store {
    by_name: std::collections::HashMap<String, Version>,
    list: Vec<Version>,
    last: Option<Version>,
    log: std::sync::Arc<std::sync::atomic::AtomicU32>,
}

#[test]
fn clones_part_by_part() {
    let v = |n| Version { n, tags: vec!["a".to_string()] };
    let mut s = Store {
        by_name: std::collections::HashMap::new(),
        list: vec![v(0), v(1)],
        last: Some(v(2)),
        log: std::sync::Arc::new(std::sync::atomic::AtomicU32::new(5)),
    };
    s.by_name.insert("x".to_string(), v(3));
    let mut t = s.clone();
    t.list[0].tags.push("b".to_string());
    t.log.store(7, std::sync::atomic::Ordering::Relaxed);
    t.by_name.insert("y".to_string(), v(9));
    assert_eq!((t.list[0].n, t.list[1].n), (1, 2));
    assert_eq!(s.list[0], v(0));
    assert_eq!(t.last, Some(Version { n: 3, tags: vec!["a".to_string()] }));
    assert_eq!((s.by_name.len(), t.by_name.len()), (1, 2));
    assert_eq!(t.by_name["x"].n, 4);
    assert_eq!(s.log.load(std::sync::atomic::Ordering::Relaxed), 7);
}

trait Feed {
    fn feed(&mut self, n: u32) -> bool;
}
struct Total(u32);
impl Feed for Total {
    fn feed(&mut self, n: u32) -> bool {
        self.0 += n;
        self.0 < 5
    }
}
impl<'a, F: Feed> Feed for &'a mut F {
    fn feed(&mut self, n: u32) -> bool {
        (**self).feed(n)
    }
}
fn feed_all<F: Feed>(mut to: F) -> u32 {
    let mut n = 0;
    while to.feed(n) {
        n += 1;
    }
    n
}

#[test]
fn feeds_through_a_reference() {
    let mut t = Total(0);
    assert_eq!(feed_all(&mut t), 3);
    assert_eq!(t.0, 6);
    assert_eq!(feed_all(&mut &mut t), 0);
    assert_eq!(t.0, 6);
}

struct Spot {
    offset: usize,
    line: usize,
}

impl PartialEq for Spot {
    fn eq(&self, o: &Spot) -> bool {
        self.offset == o.offset
    }
}

impl Eq for Spot {}

impl PartialOrd for Spot {
    fn partial_cmp(&self, o: &Spot) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

impl Ord for Spot {
    fn cmp(&self, o: &Spot) -> Ordering {
        self.offset.cmp(&o.offset)
    }
}

#[test]
fn orders_tuples_through_their_parts() {
    let spot = |offset, line| Spot { offset, line };
    let order = |a: &(Spot, Spot), b: &(Spot, Spot)| (&a.0, &a.1).cmp(&(&b.0, &b.1));
    let pair = (spot(1, 9), spot(2, 0));
    assert_eq!(order(&pair, &(spot(1, 0), spot(2, 7))), Ordering::Equal);
    assert_eq!(order(&pair, &(spot(1, 0), spot(3, 0))), Ordering::Less);
    assert_eq!(order(&pair, &(spot(0, 0), spot(3, 0))), Ordering::Greater);
    assert!((1, spot(2, 0)) < (1, spot(3, 0)) && !((2, spot(2, 0)) <= (1, spot(3, 0))));
    assert_eq!(pair.0.line, 9);
}
