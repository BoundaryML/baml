//! A trait every implementor of another has through a blanket impl, used as a
//! trait object where the implementor is a type parameter.
use std::fmt;

trait Expected {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result;
}
impl<T: Visitor> Expected for T {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.expecting(f)
    }
}
impl Expected for &str {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self)
    }
}
impl fmt::Display for dyn Expected + '_ {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        Expected::fmt(self, f)
    }
}
fn invalid(what: &str, expected: &dyn Expected) -> String {
    format!("invalid {what}, expected {expected}")
}

trait Visitor: Sized {
    type Value;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result;
    fn visit_bool(self, v: bool) -> Result<Self::Value, String> {
        let _ = v;
        Err(invalid("bool", &self))
    }
    fn visit_int(self, v: i64) -> Result<Self::Value, String> {
        let _ = v;
        Err(invalid("int", &self))
    }
}

struct Flag;
impl Visitor for Flag {
    type Value = bool;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a flag")
    }
    fn visit_bool(self, v: bool) -> Result<bool, String> {
        Ok(v)
    }
}
struct Count {
    most: i64,
}
impl Visitor for Count {
    type Value = i64;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "a count up to {}", self.most)
    }
    fn visit_int(self, v: i64) -> Result<i64, String> {
        if v > self.most {
            return Err(invalid("count", &self));
        }
        Ok(v)
    }
}

fn number<V: Visitor>(visitor: V) -> Result<V::Value, String> {
    visitor.visit_int(7)
}
fn truth<V: Visitor>(visitor: V) -> Result<V::Value, String> {
    visitor.visit_bool(true)
}
fn refused<V: Visitor>(visitor: V) -> String {
    invalid("anything", &visitor)
}

#[test]
fn objects_of_a_parameter() {
    assert_eq!(number(Flag), Err("invalid int, expected a flag".to_string()));
    assert_eq!(truth(Flag), Ok(true));
    assert_eq!(number(Count { most: 9 }), Ok(7));
    assert_eq!(
        number(Count { most: 3 }),
        Err("invalid count, expected a count up to 3".to_string())
    );
    assert_eq!(
        truth(Count { most: 3 }),
        Err("invalid bool, expected a count up to 3".to_string())
    );
    assert_eq!(refused(Flag), "invalid anything, expected a flag");
    assert_eq!(invalid("text", &"words"), "invalid text, expected words");
}

fn main() {}
