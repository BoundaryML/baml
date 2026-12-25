//! Values made by a trait of their type, which a generic caller names
//! through a marker that stands for the type.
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
struct Maybe;
impl Seed for Maybe {
    type Value = Option<String>;
    fn make<S: Source>(self, source: &mut S) -> Result<Option<String>, String> {
        Ok(source.word().filter(|word| word != "-"))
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
fn entry<A: Access>(access: &mut A) -> Result<(String, u32), String> {
    let name = match access.next::<Name>()? {
        Some(name) => name,
        None => return Err("missing name".to_string()),
    };
    let count = match access.next::<Count>()? {
        Some(count) => count,
        None => return Err("missing count".to_string()),
    };
    Ok((name.0, count.0))
}
fn maybe(text: &str) -> Result<Option<Option<String>>, String> {
    words(text).next_seed(Maybe)
}
fn read(text: &str) -> Result<(String, u32), String> {
    entry(&mut words(text))
}

#[test]
fn seeds_make_values() {
    assert_eq!(read("a 3"), Ok(("a".to_string(), 3)));
    assert_eq!(read("c"), Err("missing count".to_string()));
    assert_eq!(read("d x"), Err("bad count x".to_string()));
    assert_eq!(maybe("-"), Ok(Some(None)));
    assert_eq!(maybe("e"), Ok(Some(Some("e".to_string()))));
}

fn main() {}
