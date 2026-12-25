//! Shapes the emitter once got wrong: names BAML reserves, writes to tuple
//! fields, tests that constants or an enclosing arm decide.
use std::collections::{BTreeMap, HashMap};

struct Env {
    host: Option<String>,
}

fn joined(root: &str, env: &Env) -> String {
    match env.host.as_ref() {
        Some(host) => format!("{root}:{host}"),
        None => root.to_string(),
    }
}
fn rooted(n: u32) -> u32 {
    let root = n + 1;
    let env = root * 2;
    root + env
}

fn put(m: &mut BTreeMap<String, u32>, k: &str) {
    if k.is_empty() {
        return;
    }
    m.insert(k.to_string(), 1);
}

fn set_last(r: &mut (char, char), add: char) -> Result<(), String> {
    r.1 = add;
    if r.1 < r.0 {
        Err(format!("{}-{}", r.0, r.1))
    } else {
        Ok(())
    }
}
fn bump() -> (u32, u32) {
    let mut p = (1, 2);
    p.0 += 5;
    p.1 = p.0 * 2;
    p
}
struct Holder {
    pair: (u32, String),
}
fn field(h: &mut Holder) {
    h.pair.0 += 1;
    h.pair.1.push('x');
}

fn digits() -> String {
    let semver = option_env!("NOT_SET_AT_ALL").unwrap_or("N/A");
    match option_env!("ALSO_NOT_SET") {
        None => semver.to_string(),
        Some(hash) => format!("{semver} (rev {hash})"),
    }
}

struct Pats {
    suffix: Option<(String, bool)>,
    ext: Option<String>,
}
impl Pats {
    fn suffix(&self) -> Option<(String, bool)> {
        self.suffix.clone()
    }
    fn ext(&self) -> Option<String> {
        self.ext.clone()
    }
}
#[derive(Debug, PartialEq)]
enum Strategy {
    Ext(String),
    Suffix { suffix: String, component: bool },
    Regex,
}
fn strategy(p: &Pats) -> Strategy {
    if let Some(e) = p.ext() {
        Strategy::Ext(e)
    } else if let Some((suffix, component)) = p.suffix() {
        Strategy::Suffix { suffix, component }
    } else {
        Strategy::Regex
    }
}

fn group(
    input: Vec<(String, Vec<(usize, String)>)>,
) -> Result<HashMap<String, Vec<(usize, u32)>>, std::num::ParseIntError> {
    let mut exts = HashMap::new();
    for (ext, list) in input.into_iter() {
        exts.insert(ext.clone(), vec![]);
        for (i, text) in list {
            let n = text.parse::<u32>()?;
            exts.get_mut(&ext).unwrap().push((i, n));
        }
    }
    Ok(exts)
}

#[test]
fn names() {
    assert_eq!(
        joined(
            "r",
            &Env {
                host: Some("h".into())
            }
        ),
        "r:h"
    );
    assert_eq!(joined("r", &Env { host: None }), "r");
    assert_eq!(rooted(1), 6);
}
#[test]
fn maps() {
    let mut m = BTreeMap::new();
    put(&mut m, "");
    put(&mut m, "a");
    assert_eq!(m.len(), 1);
}
#[test]
fn tuples() {
    let mut r = ('a', 'c');
    assert_eq!(set_last(&mut r, 'f'), Ok(()));
    assert_eq!(r, ('a', 'f'));
    assert_eq!(set_last(&mut r, 'A'), Err("a-A".to_string()));
    let mut held = Some((1, 2));
    if let Some((a, _)) = &mut held {
        *a += 4;
    }
    assert_eq!(held, Some((5, 2)));
    assert_eq!(bump(), (6, 12));
    let mut h = Holder {
        pair: (1, "a".into()),
    };
    field(&mut h);
    assert_eq!(h.pair, (2, "ax".to_string()));
}
#[test]
fn constants() {
    assert_eq!(digits(), "N/A");
}
#[test]
fn strategies() {
    assert_eq!(
        strategy(&Pats {
            suffix: Some(("s".into(), true)),
            ext: None
        }),
        Strategy::Suffix {
            suffix: "s".into(),
            component: true
        }
    );
    assert_eq!(
        strategy(&Pats {
            suffix: None,
            ext: None
        }),
        Strategy::Regex
    );
}
#[test]
fn groups() {
    let g = group(vec![("a".into(), vec![(1, "5".into()), (2, "6".into())])]).unwrap();
    assert_eq!(*g.get("a").unwrap(), vec![(1, 5), (2, 6)]);
    assert!(group(vec![("a".into(), vec![(1, "z".into())])]).is_err());
}
