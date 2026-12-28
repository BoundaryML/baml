//! Sets of ranges over any bound, as `regex_syntax` has them: default
//! methods that order associated types, and a list changed in place.

use std::fmt::Debug;

trait Bound: Copy + Debug + Ord {
    fn min_value() -> Self;
    fn max_value() -> Self;
    fn as_u32(self) -> u32;
    fn increment(self) -> Self;
    fn decrement(self) -> Self;
}

impl Bound for u8 {
    fn min_value() -> Self {
        u8::MIN
    }
    fn max_value() -> Self {
        u8::MAX
    }
    fn as_u32(self) -> u32 {
        u32::from(self)
    }
    fn increment(self) -> Self {
        self.checked_add(1).unwrap()
    }
    fn decrement(self) -> Self {
        self.checked_sub(1).unwrap()
    }
}

impl Bound for char {
    fn min_value() -> Self {
        '\x00'
    }
    fn max_value() -> Self {
        '\u{10FFFF}'
    }
    fn as_u32(self) -> u32 {
        u32::from(self)
    }
    fn increment(self) -> Self {
        match self {
            '\u{D7FF}' => '\u{E000}',
            c => char::from_u32(u32::from(c).checked_add(1).unwrap()).unwrap(),
        }
    }
    fn decrement(self) -> Self {
        match self {
            '\u{E000}' => '\u{D7FF}',
            c => char::from_u32(u32::from(c).checked_sub(1).unwrap()).unwrap(),
        }
    }
}

trait Interval: Copy + Debug + Default + Ord {
    type Bound: Bound;

    fn lower(&self) -> Self::Bound;
    fn upper(&self) -> Self::Bound;
    fn set_lower(&mut self, bound: Self::Bound);
    fn set_upper(&mut self, bound: Self::Bound);
    fn folded(&self, out: &mut Vec<Self>) -> Result<(), String>;

    fn create(lower: Self::Bound, upper: Self::Bound) -> Self {
        let mut int = Self::default();
        if lower <= upper {
            int.set_lower(lower);
            int.set_upper(upper);
        } else {
            int.set_lower(upper);
            int.set_upper(lower);
        }
        int
    }

    fn union(&self, other: &Self) -> Option<Self> {
        if !self.is_contiguous(other) {
            return None;
        }
        let lower = std::cmp::min(self.lower(), other.lower());
        let upper = std::cmp::max(self.upper(), other.upper());
        Some(Self::create(lower, upper))
    }

    fn intersect(&self, other: &Self) -> Option<Self> {
        let lower = std::cmp::max(self.lower(), other.lower());
        let upper = std::cmp::min(self.upper(), other.upper());
        if lower <= upper {
            Some(Self::create(lower, upper))
        } else {
            None
        }
    }

    fn difference(&self, other: &Self) -> (Option<Self>, Option<Self>) {
        if self.is_subset(other) {
            return (None, None);
        }
        if self.is_intersection_empty(other) {
            return (Some(self.clone()), None);
        }
        let add_lower = other.lower() > self.lower();
        let add_upper = other.upper() < self.upper();
        assert!(add_lower || add_upper);
        let mut ret = (None, None);
        if add_lower {
            let upper = other.lower().decrement();
            ret.0 = Some(Self::create(self.lower(), upper));
        }
        if add_upper {
            let lower = other.upper().increment();
            let range = Self::create(lower, self.upper());
            if ret.0.is_none() {
                ret.0 = Some(range);
            } else {
                ret.1 = Some(range);
            }
        }
        ret
    }

    fn is_contiguous(&self, other: &Self) -> bool {
        let lower1 = self.lower().as_u32();
        let upper1 = self.upper().as_u32();
        let lower2 = other.lower().as_u32();
        let upper2 = other.upper().as_u32();
        std::cmp::max(lower1, lower2) <= std::cmp::min(upper1, upper2).saturating_add(1)
    }

    fn is_intersection_empty(&self, other: &Self) -> bool {
        let (lower1, upper1) = (self.lower(), self.upper());
        let (lower2, upper2) = (other.lower(), other.upper());
        std::cmp::max(lower1, lower2) > std::cmp::min(upper1, upper2)
    }

    fn is_subset(&self, other: &Self) -> bool {
        let (lower1, upper1) = (self.lower(), self.upper());
        let (lower2, upper2) = (other.lower(), other.upper());
        (lower2 <= lower1 && lower1 <= upper2) && (lower2 <= upper1 && upper1 <= upper2)
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, PartialOrd, Ord)]
struct Bytes {
    start: u8,
    end: u8,
}

impl Bytes {
    fn new(start: u8, end: u8) -> Bytes {
        Bytes::create(start, end)
    }
}

impl Interval for Bytes {
    type Bound = u8;

    fn lower(&self) -> u8 {
        self.start
    }
    fn upper(&self) -> u8 {
        self.end
    }
    fn set_lower(&mut self, bound: u8) {
        self.start = bound;
    }
    fn set_upper(&mut self, bound: u8) {
        self.end = bound;
    }
    fn folded(&self, out: &mut Vec<Bytes>) -> Result<(), String> {
        if !Bytes::new(b'a', b'z').is_intersection_empty(self) {
            let lower = std::cmp::max(self.start, b'a');
            let upper = std::cmp::min(self.end, b'z');
            out.push(Bytes::new(lower - 32, upper - 32));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, PartialOrd, Ord)]
struct Chars {
    start: char,
    end: char,
}

impl Interval for Chars {
    type Bound = char;

    fn lower(&self) -> char {
        self.start
    }
    fn upper(&self) -> char {
        self.end
    }
    fn set_lower(&mut self, bound: char) {
        self.start = bound;
    }
    fn set_upper(&mut self, bound: char) {
        self.end = bound;
    }
    fn folded(&self, _: &mut Vec<Chars>) -> Result<(), String> {
        Err("no table".to_owned())
    }
}

#[derive(Clone, Debug)]
struct Set<I> {
    ranges: Vec<I>,
    folded: bool,
}

impl<I: Interval> Set<I> {
    fn new<T: IntoIterator<Item = I>>(intervals: T) -> Set<I> {
        let ranges: Vec<I> = intervals.into_iter().collect();
        let folded = ranges.is_empty();
        let mut set = Set { ranges, folded };
        set.canonicalize();
        set
    }

    fn push(&mut self, interval: I) {
        self.ranges.push(interval);
        self.canonicalize();
        self.folded = false;
    }

    fn fold(&mut self) -> Result<(), String> {
        if self.folded {
            return Ok(());
        }
        let len = self.ranges.len();
        for i in 0..len {
            let range = self.ranges[i];
            if let Err(err) = range.folded(&mut self.ranges) {
                self.canonicalize();
                return Err(err);
            }
        }
        self.canonicalize();
        self.folded = true;
        Ok(())
    }

    fn union(&mut self, other: &Set<I>) {
        if other.ranges.is_empty() || self.ranges == other.ranges {
            return;
        }
        self.ranges.extend(&other.ranges);
        self.canonicalize();
        self.folded = self.folded && other.folded;
    }

    fn intersect(&mut self, other: &Set<I>) {
        if self.ranges.is_empty() {
            return;
        }
        if other.ranges.is_empty() {
            self.ranges.clear();
            self.folded = true;
            return;
        }
        let drain_end = self.ranges.len();
        let mut ita = 0..drain_end;
        let mut itb = 0..other.ranges.len();
        let mut a = ita.next().unwrap();
        let mut b = itb.next().unwrap();
        loop {
            if let Some(ab) = self.ranges[a].intersect(&other.ranges[b]) {
                self.ranges.push(ab);
            }
            let (it, aorb) = if self.ranges[a].upper() < other.ranges[b].upper() {
                (&mut ita, &mut a)
            } else {
                (&mut itb, &mut b)
            };
            match it.next() {
                Some(v) => *aorb = v,
                None => break,
            }
        }
        self.ranges.drain(..drain_end);
        self.folded = self.folded && other.folded;
    }

    fn difference(&mut self, other: &Set<I>) {
        if self.ranges.is_empty() || other.ranges.is_empty() {
            return;
        }
        let drain_end = self.ranges.len();
        let (mut a, mut b) = (0, 0);
        'LOOP: while a < drain_end && b < other.ranges.len() {
            if other.ranges[b].upper() < self.ranges[a].lower() {
                b += 1;
                continue;
            }
            if self.ranges[a].upper() < other.ranges[b].lower() {
                let range = self.ranges[a];
                self.ranges.push(range);
                a += 1;
                continue;
            }
            assert!(!self.ranges[a].is_intersection_empty(&other.ranges[b]));
            let mut range = self.ranges[a];
            while b < other.ranges.len() && !range.is_intersection_empty(&other.ranges[b]) {
                let old_range = range;
                range = match range.difference(&other.ranges[b]) {
                    (None, None) => {
                        a += 1;
                        continue 'LOOP;
                    }
                    (Some(range1), None) | (None, Some(range1)) => range1,
                    (Some(range1), Some(range2)) => {
                        self.ranges.push(range1);
                        range2
                    }
                };
                if other.ranges[b].upper() > old_range.upper() {
                    break;
                }
                b += 1;
            }
            self.ranges.push(range);
            a += 1;
        }
        while a < drain_end {
            let range = self.ranges[a];
            self.ranges.push(range);
            a += 1;
        }
        self.ranges.drain(..drain_end);
        self.folded = self.folded && other.folded;
    }

    fn symmetric_difference(&mut self, other: &Set<I>) {
        let mut intersection = self.clone();
        intersection.intersect(other);
        self.union(other);
        self.difference(&intersection);
    }

    fn negate(&mut self) {
        if self.ranges.is_empty() {
            let (min, max) = (I::Bound::min_value(), I::Bound::max_value());
            self.ranges.push(I::create(min, max));
            self.folded = true;
            return;
        }
        let drain_end = self.ranges.len();
        if self.ranges[0].lower() > I::Bound::min_value() {
            let upper = self.ranges[0].lower().decrement();
            self.ranges.push(I::create(I::Bound::min_value(), upper));
        }
        for i in 1..drain_end {
            let lower = self.ranges[i - 1].upper().increment();
            let upper = self.ranges[i].lower().decrement();
            self.ranges.push(I::create(lower, upper));
        }
        if self.ranges[drain_end - 1].upper() < I::Bound::max_value() {
            let lower = self.ranges[drain_end - 1].upper().increment();
            self.ranges.push(I::create(lower, I::Bound::max_value()));
        }
        self.ranges.drain(..drain_end);
    }

    fn canonicalize(&mut self) {
        if self.is_canonical() {
            return;
        }
        self.ranges.sort();
        assert!(!self.ranges.is_empty());
        let mut last = 0;
        for next_index in 1..self.ranges.len() {
            let (before, after) = self.ranges.split_at_mut(next_index);
            let canonical = &mut before[last];
            let next = &after[0];
            if let Some(union) = canonical.union(next) {
                *canonical = union;
            } else {
                last += 1;
                if last != next_index {
                    before[last] = *next;
                }
            }
        }
        self.ranges.truncate(last + 1);
    }

    fn is_canonical(&self) -> bool {
        for pair in self.ranges.windows(2) {
            if pair[0] >= pair[1] {
                return false;
            }
            if pair[0].is_contiguous(&pair[1]) {
                return false;
            }
        }
        true
    }
}

fn bytes(ranges: &[(u8, u8)]) -> Set<Bytes> {
    Set::new(ranges.iter().map(|&(a, b)| Bytes::new(a, b)))
}

fn shown(set: &Set<Bytes>) -> Vec<(u8, u8)> {
    set.ranges.iter().map(|r| (r.start, r.end)).collect()
}

fn bytes_are_joined() {
    let mut set = bytes(&[(9, 7), (1, 2), (3, 4), (20, 30), (8, 12)]);
    assert_eq!(shown(&set), [(1, 4), (7, 12), (20, 30)]);
    set.push(Bytes::new(13, 19));
    assert_eq!(shown(&set), [(1, 4), (7, 30)]);
}

fn bytes_as_sets() {
    let a = bytes(&[(1, 10), (20, 30), (40, 50)]);
    let b = bytes(&[(5, 22), (45, 60)]);
    let mut both = a.clone();
    both.union(&b);
    assert_eq!(shown(&both), [(1, 30), (40, 60)]);
    let mut common = a.clone();
    common.intersect(&b);
    assert_eq!(shown(&common), [(5, 10), (20, 22), (45, 50)]);
    let mut rest = a.clone();
    rest.difference(&b);
    assert_eq!(shown(&rest), [(1, 4), (23, 30), (40, 44)]);
    let mut either = a.clone();
    either.symmetric_difference(&b);
    assert_eq!(shown(&either), [(1, 4), (11, 19), (23, 30), (40, 44), (51, 60)]);
    let mut not = a.clone();
    not.negate();
    assert_eq!(shown(&not), [(0, 0), (11, 19), (31, 39), (51, 255)]);
    assert_eq!(shown(&a), [(1, 10), (20, 30), (40, 50)]);
}

fn bytes_fold() {
    let mut set = bytes(&[(b'b', b'd'), (b'0', b'9')]);
    set.fold().unwrap();
    assert_eq!(shown(&set), [(b'0', b'9'), (b'B', b'D'), (b'b', b'd')]);
    assert!(set.folded);
}

fn chars_skip_surrogates() {
    let range = |start, end| Chars { start, end };
    let mut set = Set::new(vec![range('\u{D000}', '\u{D7FF}'), range('a', 'z')]);
    set.negate();
    let want = [
        range('\0', '`'),
        range('{', '\u{CFFF}'),
        range('\u{E000}', '\u{10FFFF}'),
    ];
    assert_eq!(set.ranges, want);
    assert_eq!(set.fold(), Err("no table".to_owned()));
}

pub fn check() {
    bytes_are_joined();
    bytes_as_sets();
    bytes_fold();
    chars_skip_surrogates();
    println!("{:?}", bytes(&[(3, 1), (2, 6)]));
}
