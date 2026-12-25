//! A crate whose tests are ported with it: those BAML has all of run as BAML,
//! and those that need a dev-dependency stay in Rust, where the port runs them.

use std::fs;
use std::io;
use std::path::Path;

mod sizes {
    pub fn size(n: i64) -> i64 {
        n + 2
    }

    /// Its locals are named like the function they are made by.
    pub fn sizes() -> i64 {
        let size = self::size(1);
        let next = self::size(size);
        size + next
    }
}

fn notes(dir: &Path) -> io::Result<String> {
    let deep = dir.join("a/b");
    fs::create_dir_all(&deep)?;
    fs::create_dir(dir.join("c"))?;
    fs::write(deep.join("text.txt"), "one\ntwo\n")?;
    fs::write(deep.join("bytes.bin"), [1u8, 2, 255])?;
    let text = fs::read_to_string(deep.join("text.txt"))?;
    let bytes = fs::read(deep.join("bytes.bin"))?;
    let twice = fs::create_dir(dir.join("c")).map_err(|e| e.kind());
    let not_text = fs::read_to_string(deep.join("bytes.bin")).map_err(|e| e.kind());
    fs::remove_file(deep.join("bytes.bin"))?;
    let gone = fs::read(deep.join("bytes.bin")).map_err(|e| e.kind());
    fs::remove_dir(dir.join("c"))?;
    let full = fs::remove_dir(dir.join("a")).is_err();
    fs::remove_dir_all(dir.join("a"))?;
    Ok(format!(
        "{text}{bytes:?} {twice:?} {not_text:?} {gone:?} {full} {}",
        deep.exists()
    ))
}

#[cfg(test)]
fn doubled(n: i64) -> i64 {
    n * 2
}

fn main() {
    let dir = std::env::temp_dir().join(format!("baml-port-tested-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    println!("{:?}", notes(&dir));
    fs::remove_dir_all(&dir).unwrap();
    println!("{}", sizes::sizes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_as_baml() {
        assert_eq!(sizes::sizes(), 8);
        assert_eq!(doubled(4), 8);
    }

    #[test]
    fn calls_rust() {
        assert_eq!(checks::pointed(&doubled(2)), 4);
    }

    /// One statement of it stays in Rust, in a function written in this
    /// module, and the rest runs as BAML.
    #[test]
    fn keeps_a_statement_in_rust() {
        let sizes = vec![sizes::size(1), sizes::size(2)];
        let odd = checks::odd(&mut sizes.iter().copied());
        assert_eq!(odd, 1);
        assert_eq!(doubled(odd as i64), 2);
    }

    /// A macro writes this test, and leaves a function of it where no
    /// harness is: the port calls that one, as all of it stays in Rust.
    #[marks::with(4)]
    fn made_by_a_macro(n: i64) {
        let pointer: *const i64 = &n;
        // SAFETY: the pointer is of a reference.
        assert_eq!(doubled(unsafe { *pointer }), 8);
    }

    /// A macro writes this test for a harness alone. All of it runs as BAML.
    #[marks::harness(2)]
    fn made_for_a_harness(n: i64) {
        assert_eq!(doubled(n), 4);
    }

    /// A macro writes this test for a harness alone, and all of it stays in
    /// Rust, where the port has no function to call: what it calls in its
    /// place panics, as this test does itself.
    #[marks::harness(0)]
    #[should_panic]
    fn made_for_a_harness_in_rust(n: i64) {
        let pointer: *const i64 = &n;
        // SAFETY: the pointer is of a reference.
        if unsafe { *pointer } == 0 {
            checks::fail("as asked");
        }
    }

    #[test]
    fn stays_in_rust() {
        let size = sizes::size(1);
        let pointer: *const i64 = &size;
        checks::lines_are("one\ntwo", &["one", "two"]);
        // SAFETY: the pointer is of a reference.
        assert_eq!(unsafe { *pointer }, 3);
    }

    #[test]
    #[should_panic(expected = "as asked")]
    fn panics_in_rust() {
        let pointer: *const i64 = &FAILS;
        // SAFETY: the pointer is of a reference.
        if unsafe { *pointer } == 0 {
            checks::fail("as asked");
        }
    }

    #[test]
    fn gives_a_result_in_rust() -> Result<(), String> {
        let pointer: *const i64 = &FAILS;
        // SAFETY: the pointer is of a reference.
        match unsafe { *pointer } {
            0 => Ok(()),
            n => Err(format!("{n} failed")),
        }
    }

    #[test]
    fn gives_a_result() -> Result<(), String> {
        if doubled(FAILS) > 0 {
            return Err("failed".into());
        }
        if sizes::size(0) == 2 {
            return Ok(());
        }
        Err("no size".into())
    }

    const FAILS: i64 = 0;
}
