//! Returns inside a `match` arm, and a local that only some arms set.
use std::io;
#[derive(Clone, Debug, PartialEq)]
pub struct Haystack {
    name: String,
    text: String,
}
pub struct B {
    skip_hidden: bool,
}
impl B {
    fn build_from_result(&self, result: io::Result<String>) -> Option<Haystack> {
        match result {
            Ok(line) => {
                let (name, text) = line.split_once(':')?;
                if self.skip_hidden && name.starts_with('.') {
                    return None;
                }
                Some(Haystack {
                    name: name.to_string(),
                    text: text.to_string(),
                })
            }
            Err(err) => {
                eprintln!("{err}");
                None
            }
        }
    }
}
#[test]
fn builds() {
    let b = B { skip_hidden: true };
    assert!(b.build_from_result(Ok(".a:b".to_string())).is_none());
    assert_eq!(
        b.build_from_result(Ok("a:b".to_string())).unwrap().name,
        "a"
    );
    assert!(b.build_from_result(Ok("ab".to_string())).is_none());
}
pub struct Out {
    names: Vec<String>,
}
fn pick(n: i32, out: &mut Out) -> i32 {
    let h;
    match n {
        0 => {
            h = Haystack {
                name: "zero".to_string(),
                text: String::new(),
            };
            out.names.push(h.name.clone());
        }
        1 => {
            h = Haystack {
                name: "one".to_string(),
                text: String::new(),
            };
            out.names.push(h.name.clone());
        }
        _ => {}
    }
    n + 1
}
#[test]
fn picks() {
    let mut out = Out { names: vec![] };
    assert_eq!(pick(0, &mut out) + pick(1, &mut out) + pick(2, &mut out), 6);
    assert_eq!(out.names, ["zero", "one"]);
}

struct Held(Vec<usize>);

impl Drop for Held {
    fn drop(&mut self) {
        self.0.clear();
    }
}

struct Rule {
    only_dir: bool,
    allow: bool,
    name: String,
}

/// The rule is set in the loop and read after it, as `ignore` finds the last
/// glob that matches.
fn last_match<'r>(rules: &'r [Rule], at: &[usize], is_dir: bool) -> Result<&'r str, &'r Rule> {
    let held = Held(Vec::from(at));
    for &i in held.0.iter().rev() {
        let rule = &rules[i];
        if !rule.only_dir || is_dir {
            return if rule.allow { Ok(&rule.name) } else { Err(rule) };
        }
    }
    Ok("none")
}

#[test]
fn set_in_a_loop() {
    let rule = |only_dir, allow, name: &str| Rule { only_dir, allow, name: name.into() };
    let rules = [rule(false, true, "a"), rule(true, false, "b"), rule(true, true, "c")];
    assert_eq!(last_match(&rules, &[0, 1, 2], true).ok(), Some("c"));
    assert_eq!(last_match(&rules, &[0, 1, 2], false).ok(), Some("a"));
    assert_eq!(last_match(&rules, &[0, 1], true).err().map(|r| r.name.as_str()), Some("b"));
    assert_eq!(last_match(&rules, &[1, 2], false).ok(), Some("none"));
}

fn first_allowed(rules: &[Rule]) -> Option<String> {
    let mut left = rules.iter();
    let rule;
    loop {
        let Some(next) = left.next() else {
            return None;
        };
        if next.allow {
            rule = next;
            break;
        }
    }
    Some(format!("{} {}", rule.name, rule.only_dir))
}

#[test]
fn set_before_a_break() {
    let rule = |allow: bool, name: &str| Rule { only_dir: !allow, allow, name: name.into() };
    let rules = [rule(false, "a"), rule(true, "b"), rule(true, "c")];
    assert_eq!(first_allowed(&rules).as_deref(), Some("b false"));
    assert_eq!(first_allowed(&rules[..1]), None);
}
