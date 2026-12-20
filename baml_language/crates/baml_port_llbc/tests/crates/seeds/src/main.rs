//! Values made by a trait of their type, which a generic caller names: a
//! marker that stands for the type, and an `Option`, which is no class.
use std::marker::PhantomData;

trait Source {
    fn word(&mut self) -> Option<String>;
}
trait Parse: Sized {
    fn parse<S: Source>(source: &mut S) -> Result<Self, String>;
}
trait Seed {
    type Value;
    fn make<S: Source>(self, source: &mut S) -> Result<Self::Value, String>;
}
impl<T: Parse> Seed for PhantomData<T> {
    type Value = T;
    fn make<S: Source>(self, source: &mut S) -> Result<T, String> {
        T::parse(source)
    }
}
trait Access {
    fn next_seed<K: Seed>(&mut self, seed: K) -> Result<Option<K::Value>, String>;
    fn next<T: Parse>(&mut self) -> Result<Option<T>, String> {
        self.next_seed(PhantomData)
    }
}

struct Name(String);
impl Parse for Name {
    fn parse<S: Source>(source: &mut S) -> Result<Self, String> {
        match source.word() {
            Some(word) => Ok(Name(word)),
            None => Err("no name".to_string()),
        }
    }
}
struct Count(u32);
impl Parse for Count {
    fn parse<S: Source>(source: &mut S) -> Result<Self, String> {
        let word = source.word().ok_or("no count")?;
        word.parse().map(Count).map_err(|_| format!("bad count {word}"))
    }
}
impl<T: Parse> Parse for Option<T> {
    fn parse<S: Source>(source: &mut S) -> Result<Self, String> {
        match source.word().as_deref() {
            Some("some") => T::parse(source).map(Some),
            Some("none") => Ok(None),
            _ => Err("neither some nor none".to_string()),
        }
    }
}

struct Words {
    words: Vec<String>,
    at: usize,
}
impl Source for Words {
    fn word(&mut self) -> Option<String> {
        let word = self.words.get(self.at).cloned();
        self.at += 1;
        word
    }
}
impl Access for Words {
    fn next_seed<K: Seed>(&mut self, seed: K) -> Result<Option<K::Value>, String> {
        if self.at >= self.words.len() {
            return Ok(None);
        }
        seed.make(self).map(Some)
    }
}

fn words(text: &str) -> Words {
    Words {
        words: text.split(' ').map(str::to_string).collect(),
        at: 0,
    }
}
/// Stays in Rust, and what it reads of `access` is read for its caller too.
fn count<A: Access>(access: &mut A) -> Result<u32, String> {
    match access.next::<Option<Count>>()? {
        Some(count) => Ok(count.map_or(0, |c| c.0)),
        None => Err("missing count".to_string()),
    }
}
fn entry<A: Access>(access: &mut A) -> Result<(String, u32), String> {
    let name = match access.next::<Name>()? {
        Some(name) => name,
        None => return Err("missing name".to_string()),
    };
    let count = count(access)?;
    Ok((name.0, count))
}
fn read(text: &str) -> (Result<(String, u32), String>, usize) {
    let mut words = words(text);
    let entry = entry(&mut words);
    (entry, words.at)
}

fn main() {
    for text in ["a some 3", "b none", "c", "d some x", "e maybe"] {
        println!("{text}: {:?}", read(text));
    }
}
