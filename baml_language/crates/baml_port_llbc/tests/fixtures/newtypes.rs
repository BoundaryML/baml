//! A newtype over an unsized slice, and `AsRef` bounds that aren't text.

use std::ops::{Deref, DerefMut};
struct Bytes {
    bytes: [u8],
}
impl Bytes {
    fn of<B: ?Sized + AsRef<[u8]>>(b: &B) -> &Bytes {
        Bytes::from_slice(b.as_ref())
    }
    fn from_slice(s: &[u8]) -> &Bytes {
        unsafe { &*(s as *const [u8] as *const Bytes) }
    }
    fn from_slice_mut(s: &mut [u8]) -> &mut Bytes {
        unsafe { &mut *(s as *mut [u8] as *mut Bytes) }
    }
    fn raw(&self) -> &[u8] {
        unsafe { &*(self as *const Bytes as *const [u8]) }
    }
}
impl Deref for Bytes {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.bytes
    }
}
impl DerefMut for Bytes {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
    }
}
#[test]
fn newtypes() {
    let mut v = vec![1u8, 2, 3];
    assert_eq!(Bytes::from_slice(&v).len(), 3);
    Bytes::from_slice_mut(&mut v)[1] = 7;
    assert_eq!(v, [1, 7, 3]);
    assert_eq!(Bytes::of(&v).raw(), [1, 7, 3]);
    assert_eq!(Bytes::of("ab").raw(), b"ab");
    assert_eq!(Bytes::of(&[4u8, 5]).first(), Some(&4));
}

struct Name {
    text: String,
    raw: Vec<u8>,
}

impl AsRef<[u8]> for Name {
    fn as_ref(&self) -> &[u8] {
        &self.raw
    }
}

impl AsRef<str> for Name {
    fn as_ref(&self) -> &str {
        &self.text
    }
}

fn total<B: AsRef<[u8]>>(parts: &[B]) -> usize {
    parts.iter().map(|p| p.as_ref().len()).sum()
}

#[test]
fn as_ref_of_a_type_parameter() {
    let name = Name {
        text: "n".to_string(),
        raw: vec![1, 2, 3],
    };
    assert_eq!(Bytes::of(&name).raw(), [1, 2, 3]);
    let text: &str = name.as_ref();
    assert_eq!(text, "n");
    assert_eq!(total(&[name]), 3);
    assert_eq!(total(&["ab", "c"]), 3);
    assert_eq!(total(&[vec![1u8], vec![]]), 1);
    assert_eq!(total(&[String::from("\u{e9}")]), 2);
}
