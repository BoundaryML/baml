//! Orders of `Option`s, where `None` comes first.
use std::time::{Duration, SystemTime};

pub struct Stamp {
    pub length: u64,
    pub modified: Option<SystemTime>,
    pub rank: Option<u32>,
    pub name: Option<String>,
}

pub fn no_earlier(a: &Stamp, b: &Stamp) -> bool {
    a.modified >= b.modified
}

pub fn ranks(a: &Stamp, b: &Stamp) -> (bool, bool, bool, bool) {
    (a.rank < b.rank, a.rank <= b.rank, a.rank > b.rank, a.rank >= b.rank)
}

pub fn first_name<'a>(a: &'a Stamp, b: &'a Stamp) -> &'a Option<String> {
    if a.name <= b.name { &a.name } else { &b.name }
}

pub fn order(a: Option<u32>, b: Option<u32>) -> std::cmp::Ordering {
    a.cmp(&b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp(at: Option<u64>, rank: Option<u32>, name: Option<&str>) -> Stamp {
        Stamp {
            length: 0,
            modified: at.map(|s| SystemTime::UNIX_EPOCH + Duration::from_secs(s)),
            rank,
            name: name.map(str::to_string),
        }
    }

    #[test]
    fn none_is_least() {
        let none = stamp(None, None, None);
        let one = stamp(Some(1), Some(1), Some("a"));
        let two = stamp(Some(2), Some(2), Some("b"));
        assert!(no_earlier(&none, &none));
        assert!(!no_earlier(&none, &one));
        assert!(no_earlier(&one, &none));
        assert!(no_earlier(&two, &one));
        assert!(!no_earlier(&one, &two));
        assert!(no_earlier(&one, &one));
        assert_eq!(ranks(&none, &one), (true, true, false, false));
        assert_eq!(ranks(&one, &none), (false, false, true, true));
        assert_eq!(ranks(&none, &none), (false, true, false, true));
        assert_eq!(ranks(&one, &two), (true, true, false, false));
        assert_eq!(ranks(&two, &two), (false, true, false, true));
        assert_eq!(first_name(&none, &one), &None);
        assert_eq!(first_name(&two, &one), &Some("a".to_string()));
        assert_eq!(order(None, Some(0)), std::cmp::Ordering::Less);
        assert_eq!(order(Some(3), Some(0)), std::cmp::Ordering::Greater);
        assert_eq!(order(None, None), std::cmp::Ordering::Equal);
    }
}
