//! Structs around one number, which are numbers in BAML.

use std::collections::{BTreeMap, HashMap};
use std::fmt;

#[derive(Clone, Copy, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[repr(transparent)]
struct Small(u32);

impl Small {
    const ZERO: Small = Small(0);

    fn new(n: usize) -> Option<Small> {
        u32::try_from(n).ok().filter(|n| *n < 1000).map(Small)
    }

    fn one_more(&self) -> usize {
        self.0 as usize + 1
    }
}

impl fmt::Debug for Small {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.debug_tuple("Small").field(&self.0).finish()
    }
}

#[derive(Clone, Copy, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
#[repr(transparent)]
struct State(Small);

impl State {
    const DEAD: State = State(Small(0));
    const SIZE: usize = std::mem::size_of::<u32>();

    fn bump(&mut self, by: u32) {
        self.0.0 += by;
    }

    fn replace(&mut self, with: State) {
        *self = with;
    }
}

impl fmt::Debug for State {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "State({})", self.0.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Packed(u64);

impl Packed {
    fn set(self, low: u64) -> Packed {
        Packed((self.0 >> 8 << 8) | low)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct NotMax(std::num::NonZeroUsize);

impl NotMax {
    fn new(n: usize) -> Option<NotMax> {
        std::num::NonZeroUsize::new(n.wrapping_add(1)).map(NotMax)
    }

    fn get(self) -> usize {
        self.0.get().wrapping_sub(1)
    }
}

fn as_states(slice: &[u32]) -> &[State] {
    // SAFETY: a `State` is a `u32`.
    unsafe { std::slice::from_raw_parts(slice.as_ptr().cast::<State>(), slice.len()) }
}

fn as_states_mut(slice: &mut [u32]) -> &mut [State] {
    // SAFETY: a `State` is a `u32`.
    unsafe { std::slice::from_raw_parts_mut(slice.as_mut_ptr().cast::<State>(), slice.len()) }
}

impl<T> std::ops::Index<State> for [T] {
    type Output = T;

    fn index(&self, at: State) -> &T {
        &self[at.0.0 as usize]
    }
}

impl<T> std::ops::IndexMut<State> for [T] {
    fn index_mut(&mut self, at: State) -> &mut T {
        &mut self[at.0.0 as usize]
    }
}

impl<T> std::ops::Index<State> for Vec<T> {
    type Output = T;

    fn index(&self, at: State) -> &T {
        &self.as_slice()[at]
    }
}

impl<T> std::ops::IndexMut<State> for Vec<T> {
    fn index_mut(&mut self, at: State) -> &mut T {
        &mut self.as_mut_slice()[at]
    }
}

struct Table<T> {
    table: T,
}

impl<T: AsRef<[u32]>> Table<T> {
    fn states(&self) -> &[State] {
        as_states(self.table.as_ref())
    }

    fn bytes(&self) -> &[u8] {
        let words = self.table.as_ref();
        // SAFETY: each of them is so many bytes.
        unsafe { std::slice::from_raw_parts(words.as_ptr().cast::<u8>(), words.len() * State::SIZE) }
    }
}

impl<T: AsMut<[u32]>> Table<T> {
    fn states_mut(&mut self) -> &mut [State] {
        as_states_mut(self.table.as_mut())
    }
}

#[test]
fn prints_by_hand() {
    let ids = vec![State(Small(3)), State::DEAD];
    assert_eq!(format!("{ids:?}"), "[State(3), State(0)]");
    assert_eq!(format!("{:?}", Some(Small(7))), "Some(Small(7))");
    assert_eq!(format!("{:?}", Packed(9)), "Packed(9)");
}

#[test]
fn changes_in_place() {
    let mut s = State::default();
    s.bump(4);
    let before = s;
    s.bump(1);
    assert_eq!((before, s), (State(Small(4)), State(Small(5))));
    s.replace(before);
    assert_eq!(s, before);
    let mut list = [s, State::DEAD];
    list[1].bump(9);
    list[0].0 = Small::ZERO;
    assert_eq!(list, [State::DEAD, State(Small(9))]);
    for s in list.iter_mut() {
        s.bump(1);
    }
    assert_eq!(list[1].0.one_more(), 11);
}

#[test]
fn keys_and_orders() {
    let mut by_id = BTreeMap::new();
    for n in [30, 4, 200] {
        by_id.insert(Small::new(n).unwrap(), n);
    }
    assert_eq!(by_id.values().copied().collect::<Vec<_>>(), [4, 30, 200]);
    let mut seen = HashMap::new();
    seen.insert(State(Small(2)), "two");
    assert_eq!(seen.get(&State(Small(2))), Some(&"two"));
    assert!(Small(3) < Small(4) && State(Small(9)) >= State::DEAD);
    assert!(Small::new(5000).is_none());
    assert_eq!([Small(4), Small(1)].iter().max(), Some(&Small(4)));
}

#[test]
fn wraps_wide_numbers() {
    assert_eq!(Packed(0xff12).set(7), Packed(0xff07));
    let slots = [NotMax::new(3), None, NotMax::new(usize::MAX)];
    assert_eq!(slots.map(|s| s.map(NotMax::get)), [Some(3), None, None]);
}

#[test]
fn casts_slices() {
    let mut t = Table { table: vec![1u32, 2, 0x0102_0304] };
    t.states_mut()[1] = State(Small(8));
    t.states_mut()[0].bump(1);
    assert_eq!(t.table[..2], [2, 8]);
    assert_eq!(t.states()[1], State(Small(8)));
    assert_eq!(t.states().len(), 3);
    assert_eq!(t.bytes()[8..], [4, 3, 2, 1]);
}

struct Sparse {
    dense: Vec<State>,
    sparse: Box<[State]>,
    used: usize,
}

impl Sparse {
    fn insert(&mut self, id: State) -> bool {
        let at = self.sparse[id];
        if (at.0.0 as usize) < self.used && self.dense[at] == id {
            return false;
        }
        let at = State(Small(self.used as u32));
        self.dense[at] = id;
        self.sparse[id] = at;
        self.used += 1;
        true
    }
}

#[test]
fn indexes_lists() {
    let mut set =
        Sparse { dense: vec![State::DEAD; 5], sparse: vec![State::DEAD; 5].into(), used: 0 };
    let ids = [3, 1, 3].map(|n| State(Small(n)));
    assert_eq!(ids.map(|id| set.insert(id)), [true, true, false]);
    assert_eq!(set.dense[..set.used], ids[..2]);
    let mut counts = vec![1u64, 2, 3, 4];
    counts[ids[0]] += counts[ids[1]];
    counts[ids[1]] += 5;
    assert_eq!(counts, [1, 7, 3, 6]);
    let mut slots = vec![None; 3];
    if let Some(slot) = slots.get_mut(1) {
        *slot = NotMax::new(6);
    }
    if let Some(slot) = slots.get_mut(9) {
        *slot = NotMax::new(7);
    }
    let shown = |at: usize| slots.get(at).map(|s| s.is_some());
    assert_eq!([shown(0), shown(1), shown(7)], [Some(false), Some(true), None]);
    let first = (slots.iter().next()).map(|s| s.map(NotMax::get));
    assert_eq!(first.unwrap_or(Some(4)), None);
    let mut by_hand = slots.iter();
    let mut filled = vec![];
    while let Some(s) = by_hand.next() {
        filled.push(s.is_some());
    }
    assert_eq!((filled, slots.len()), (vec![false, true, false], 3));
    assert_eq!(slots.get(5).copied().unwrap_or(None), None);
    let held: Vec<_> = slots.iter().map(|s| s.map(NotMax::get)).collect();
    assert_eq!(held, [None, Some(6), None]);
    assert!(matches!(slots.get(0), Some(None)) && slots.get(3).is_none());
    assert!(slots.first().unwrap().is_none() && slots.last() == Some(&None));
}

/// Keys that order by what they share.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct Group(std::rc::Rc<std::cell::RefCell<Vec<u32>>>);

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct Bytes(std::sync::Arc<[u8]>);

#[test]
fn orders_shared_lists() {
    use std::{cell::RefCell, rc::Rc, sync::Arc};
    let group = |xs: &[u32]| Group(Rc::new(RefCell::new(xs.to_vec())));
    let mut groups = vec![group(&[2]), group(&[1, 5]), group(&[1])];
    groups.sort();
    assert_eq!(groups, [group(&[1]), group(&[1, 5]), group(&[2])]);
    groups[0].0.borrow_mut().push(9);
    assert!(groups[0] > groups[1]);
    let bytes = |xs: &[u8]| Bytes(Arc::from(xs));
    assert!(bytes(&[1, 2]) < bytes(&[1, 2, 0]));
    assert_eq!(bytes(&[3]).cmp(&bytes(&[3])), std::cmp::Ordering::Equal);
}

/// A key looked up by the bytes it holds.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Built(std::sync::Arc<[u8]>);

impl std::borrow::Borrow<[u8]> for Built {
    fn borrow(&self) -> &[u8] {
        &self.0
    }
}

#[test]
fn borrows_keys() {
    let mut ids = std::collections::HashMap::new();
    let state = |bytes: &[u8]| Built(std::sync::Arc::from(bytes));
    ids.insert(state(&[1, 2]), 7u32);
    ids.insert(state(&[]), 8);
    let built = vec![1u8, 2];
    assert_eq!(ids.get(built.as_slice()), Some(&7));
    assert_eq!(ids.get(&state(&[])), Some(&8));
    assert!(!ids.contains_key([2u8].as_slice()));
    assert_eq!(ids.remove(built.as_slice()), Some(7));
    assert_eq!(ids.len(), 1);
}

fn widened(n: u16, what: &str) -> Result<(usize, u8), String> {
    let wide = usize::try_from(n).map_err(|_| what.to_string())?;
    u32::try_from(n)
        .map_err(|_| what.to_string())
        .and_then(|n| u8::try_from(n).map_err(|e| e.to_string()))
        .map(|low| (wide, low))
}

fn unsigned(n: i64) -> Result<u32, std::num::TryFromIntError> {
    n.try_into()
}

#[test]
fn converts_what_always_fits() {
    assert_eq!(widened(200, "wide"), Ok((200, 200)));
    assert_eq!(
        widened(300, "wide"),
        Err("number too large to fit in target type".to_string())
    );
    assert_eq!(
        unsigned(-1).unwrap_err().to_string(),
        "number too small to fit in target type"
    );
    assert_ne!(unsigned(-1), unsigned(1 << 40));
}
