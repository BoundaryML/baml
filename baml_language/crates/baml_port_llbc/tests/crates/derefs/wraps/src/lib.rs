//! Types that dereference to what they wrap.

use std::ops::Deref;

/// Dereferences to bytes, which have no field that its own could be taken
/// for.
pub struct Text {
    bytes: Vec<u8>,
}

impl Text {
    pub fn new(text: &str) -> Text {
        Text {
            bytes: text.as_bytes().to_vec(),
        }
    }
}

impl Deref for Text {
    type Target = Vec<u8>;

    fn deref(&self) -> &Vec<u8> {
        &self.bytes
    }
}

pub struct Pair(pub u32, pub u32);

mod hidden {
    use super::Pair;
    use std::ops::{Deref, Range};

    /// Outside this module, the `.0` of one is that of its `Pair`.
    pub struct Outer(Pair, u32);

    impl Outer {
        pub fn new(pair: Pair, last: u32) -> Outer {
            Outer(pair, last)
        }

        pub fn last(&self) -> u32 {
            self.1
        }
    }

    impl Deref for Outer {
        type Target = Pair;

        fn deref(&self) -> &Pair {
            &self.0
        }
    }

    /// Dereferences to any type, so its `.0` can be that of any.
    pub struct Holder<T>(T);

    impl<T> Holder<T> {
        pub fn new(held: T) -> Holder<T> {
            Holder(held)
        }
    }

    impl<T> Deref for Holder<T> {
        type Target = T;

        fn deref(&self) -> &T {
            &self.0
        }
    }

    /// Dereferences to a type of std that has a public `start`.
    pub struct Window {
        start: u8,
        within: Range<u32>,
    }

    impl Window {
        pub fn new(start: u8, end: u32) -> Window {
            let within = u32::from(start)..end;
            Window { start, within }
        }

        pub fn skipped(&self) -> u8 {
            self.start
        }
    }

    impl Deref for Window {
        type Target = Range<u32>;

        fn deref(&self) -> &Range<u32> {
            &self.within
        }
    }

    /// Nothing the program runs dereferences one.
    pub struct Spare(Pair);

    impl Deref for Spare {
        type Target = Pair;

        fn deref(&self) -> &Pair {
            &self.0
        }
    }
}

pub use hidden::{Holder, Outer, Spare, Window};

pub fn first(outer: &Outer) -> u32 {
    outer.0
}

pub fn held(holder: &Holder<Pair>) -> u32 {
    holder.0 + holder.1
}

pub fn begin(window: &Window) -> u32 {
    window.start + u32::from(window.skipped())
}

pub fn spare(spare: &Spare) -> u32 {
    spare.0
}

/// Reads through a pointer, so it stays in Rust, and a `Text` crosses to it.
pub fn initial(text: &Text) -> u8 {
    let first: *const u8 = &text[0];
    unsafe { *first }
}

/// Stays in Rust as well, with an `Outer` that it is given.
pub fn total(outer: &Outer) -> u32 {
    let last = outer.last();
    let last: *const u32 = &last;
    outer.0 + outer.1 + unsafe { *last }
}
