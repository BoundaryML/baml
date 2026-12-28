//! Methods of traits with type parameters of their own, bounded by functions
//! of the trait's associated types.

trait Finder {
    type Hit;
    type Error;

    fn find(&self, text: &str, from: usize) -> Result<Option<Self::Hit>, Self::Error>;

    fn end(&self, hit: &Self::Hit) -> usize;

    fn try_each<F, E>(&self, text: &str, mut found: F) -> Result<Result<(), E>, Self::Error>
    where
        F: FnMut(&Self::Hit) -> Result<bool, E>,
    {
        let mut at = 0;
        while let Some(hit) = self.find(text, at)? {
            at = self.end(&hit);
            match found(&hit) {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => return Ok(Err(e)),
            }
        }
        Ok(Ok(()))
    }
}

struct Letter(char);

impl Finder for Letter {
    type Hit = usize;
    type Error = String;

    fn find(&self, text: &str, from: usize) -> Result<Option<usize>, String> {
        if !self.0.is_alphabetic() {
            return Err(format!("{} is no letter", self.0));
        }
        Ok(text[from..].find(self.0).map(|i| from + i))
    }

    fn end(&self, hit: &usize) -> usize {
        *hit + 1
    }
}

fn count<M: Finder>(finder: &M, text: &str) -> Result<usize, M::Error> {
    let mut n = 0;
    let done: Result<(), String> = finder.try_each(text, |_| {
        n += 1;
        Ok(true)
    })?;
    done.expect("never fails");
    Ok(n)
}

#[test]
fn counts() {
    assert_eq!(count(&Letter('a'), "a banana"), Ok(4));
    assert_eq!(
        count(&Letter('1'), "a banana"),
        Err("1 is no letter".to_string())
    );
}

#[test]
fn stops() {
    let mut seen = vec![];
    let stopped = Letter('a').try_each("a banana", |hit| {
        seen.push(*hit);
        if *hit > 3 { Err(*hit) } else { Ok(true) }
    });
    assert_eq!(stopped, Ok(Err(5)));
    assert_eq!(seen, [0, 3, 5]);
}
