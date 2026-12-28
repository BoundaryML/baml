//! Methods of a trait that write through a `&mut` BAML copies.

trait Render {
    fn render(&self, out: &mut String) -> bool;

    /// Writes nothing here, but returns the value all the same.
    fn finish(&self, _out: &mut String, _count: &mut usize) {}

    fn render_all(&self, out: &mut String, times: usize) -> Result<usize, String>
    where
        Self: Sized,
    {
        for _ in 0..times {
            if !self.render(out) {
                return Err(format!("stopped at {}", out.len()));
            }
        }
        let mut count = times;
        self.finish(out, &mut count);
        Ok(count)
    }

    fn render_with<F: FnMut(&str, &mut String)>(&self, out: &mut String, mut f: F)
    where
        Self: Sized,
    {
        let mut own = String::new();
        self.render(&mut own);
        f(&own, out);
    }
}

struct Word(&'static str);

impl Render for Word {
    fn render(&self, out: &mut String) -> bool {
        out.push_str(self.0);
        out.len() < 8
    }
}

struct Counted;

impl Render for Counted {
    fn render(&self, out: &mut String) -> bool {
        out.push('#');
        true
    }

    fn finish(&self, out: &mut String, count: &mut usize) {
        out.push('!');
        *count += 10;
    }
}

struct Pair<A, B>(A, B);

impl<A: Render, B: Render> Render for Pair<A, B> {
    fn render(&self, out: &mut String) -> bool {
        self.0.render(out) && self.1.render(out)
    }
}

struct Doc {
    text: String,
}

fn twice<R: Render>(r: &R, doc: &mut Doc) -> bool {
    r.render(&mut doc.text);
    r.render(&mut doc.text)
}

fn any(r: &dyn Render, out: &mut String) -> bool {
    r.render(out)
}

#[test]
fn methods_return_new_values() {
    let mut out = String::from(">");
    assert!(Word("ab").render(&mut out));
    assert!(any(&Counted, &mut out));
    assert_eq!(out, ">ab#");
    assert_eq!(Counted.render_all(&mut out, 2), Ok(12));
    assert_eq!(out, ">ab###!");
    assert_eq!(Word("xyz").render_all(&mut out, 5), Err("stopped at 10".to_string()));
    assert_eq!(out, ">ab###!xyz");
}

#[test]
fn generic_callers_store_them() {
    let mut doc = Doc { text: String::new() };
    assert!(twice(&Pair(Word("a"), Counted), &mut doc));
    assert_eq!(doc.text, "a#a#");
    Pair(Word("q"), Counted).render_with(&mut doc.text, |own, out| {
        out.push_str(own);
        out.push_str(own);
    });
    assert_eq!(doc.text, "a#a#q#q#");
}

/// A trait object that is itself passed to generic code.
trait Shared: Render {}

impl<R: Render> Shared for R {}

impl Render for std::sync::Arc<dyn Shared> {
    fn render(&self, out: &mut String) -> bool {
        (**self).render(out)
    }
}

struct Lines<'a, R> {
    of: &'a R,
    left: usize,
}

impl<R: Render> Iterator for Lines<'_, R> {
    type Item = String;

    fn next(&mut self) -> Option<String> {
        self.left = self.left.checked_sub(1)?;
        let mut line = String::new();
        self.of.render(&mut line);
        Some(line)
    }
}

struct SharedLines<'a>(Lines<'a, std::sync::Arc<dyn Shared>>);

impl Iterator for SharedLines<'_> {
    type Item = String;

    fn next(&mut self) -> Option<String> {
        self.0.next()
    }
}

#[test]
fn trait_objects_as_arguments() {
    let shared: std::sync::Arc<dyn Shared> = std::sync::Arc::new(Word("w"));
    let mut doc = Doc { text: String::new() };
    assert!(twice(&shared, &mut doc));
    assert_eq!(doc.text, "ww");
    let lines = SharedLines(Lines { of: &shared, left: 2 });
    assert_eq!(lines.collect::<Vec<_>>(), ["w", "w"]);
}
