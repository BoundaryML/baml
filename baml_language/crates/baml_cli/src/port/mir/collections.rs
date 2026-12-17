//! Leaves of std's collections other than `Vec`.
//!
//! A `VecDeque` is an array in order from front to back, like a `Vec`
//! (`Mapped::Array`): its methods built on `as_slices` and `get` lower from
//! their MIR, and the ones that move its ring buffer's head are leaves.
//!
//! A `BTreeMap` is an array of entries in key order (`Mapped::Sorted`),
//! searched by binary search with the keys' `Ord` through `Borrow`, as std
//! searches its nodes. Its iterators are views of the entries, and its
//! entry API holds the array and an index. `BTreeSet` is a `BTreeMap` with
//! zero-sized values, and lowers from its MIR.
//!
//! `HashMap` and `HashSet` lower from their MIR down to hashbrown's
//! `RawTable<T>`, which they hand each element's hash computed with their
//! own `BuildHasher`, and closures comparing keys. A table is its slots in
//! insertion order and an index from hash to slot positions. Removing an
//! element marks its slot dead, so positions stay valid while hashbrown
//! iterates and erases (as `retain` does); inserting compacts the slots
//! when most are dead, which Rust's borrows keep from happening under a
//! live iterator or bucket.

use super::super::body::signature;
use super::super::repr::{Mapped, panic};
use super::super::{Ctx, Result};
use super::{Build, Lx, arg, increment};
use crate::baml_codegen::{Expr as E, Item, Stmt as S, Ty as B};
use rustc_abi::{FieldIdx, VariantIdx};
use rustc_middle::ty::{self, Instance, Ty};

const KEY: &str = "key";
const VALUE: &str = "value";
const BTREE: &str = "alloc::collections::btree::map::BTreeMap";
const BTREE_ITERATORS: [&str; 5] = [
    "alloc::collections::btree::map::Iter",
    "alloc::collections::btree::map::IterMut",
    "alloc::collections::btree::map::IntoIter",
    "alloc::collections::btree::map::Range",
    "alloc::collections::btree::map::RangeMut",
];

const DEQUE: &str = "alloc::collections::vec_deque::VecDeque";

pub(super) fn leaf<'tcx>(key: &str) -> Option<Build<'tcx>> {
    deque(key).or_else(|| btree(key)).or_else(|| hash_table(key))
}

fn hash_table<'tcx>(key: &str) -> Option<Build<'tcx>> {
    if let Some(method) = key.strip_prefix("hashbrown::raw::RawTable::") {
        return Some(match method {
            "new" | "new_in" | "with_capacity" | "with_capacity_in" => |lx| lx.table_new(),
            "len" => |lx| lx.table_len(false),
            "is_empty" => |lx| lx.table_len(true),
            "capacity" | "num_buckets" => |lx| lx.table_slots(),
            "allocation_size" => |_| Ok(vec![S::Return(E::Integer(0))]),
            "clear" | "clear_no_drop" => |lx| lx.table_clear(),
            "reserve" | "shrink_to" => |lx| lx.nothing(),
            "try_reserve" => |lx| lx.table_try_reserve(),
            "insert" | "insert_no_grow" => |lx| lx.table_insert(2, false),
            "insert_at_index" => |lx| lx.table_insert(3, false),
            "insert_entry" => |lx| lx.table_insert(2, true),
            "find" => |lx| lx.table_find(Lookup::Bucket),
            "get" => |lx| lx.table_find(Lookup::Pointer(false)),
            "get_mut" => |lx| lx.table_find(Lookup::Pointer(true)),
            "find_or_find_insert_index" => |lx| lx.table_find(Lookup::BucketOrIndex),
            "remove_entry" => |lx| lx.table_find(Lookup::Remove),
            "remove" => |lx| lx.table_remove(true),
            "erase" => |lx| lx.table_remove(false),
            "iter" => |lx| lx.table_iter(),
            "drain" => |lx| lx.table_drain(),
            "bucket_index" => |lx| lx.bucket_at(),
            "bucket" | "checked_bucket" => |lx| lx.table_bucket(),
            "get_bucket" => |lx| lx.table_get_bucket(false),
            "get_bucket_mut" => |lx| lx.table_get_bucket(true),
            "is_bucket_full" => |lx| lx.table_is_full(),
            _ => return None,
        });
    }
    if let Some(method) = key.strip_prefix("hashbrown::raw::Bucket::") {
        return Some(match method {
            "as_ref" => |lx| lx.bucket_pointer(false),
            "as_mut" | "as_ptr" => |lx| lx.bucket_pointer(true),
            "read" => |lx| lx.bucket_read(),
            "write" => |lx| lx.bucket_write(),
            "drop" => |lx| lx.nothing(),
            _ => return None,
        });
    }
    if let Some(method) = key.strip_prefix("hashbrown::raw::RawIntoIter::").or_else(|| key.strip_prefix("hashbrown::raw::RawDrain::")) {
        return Some(match method {
            "iter" => |lx| lx.raw_iter_copy(),
            _ => return None,
        });
    }
    if key == "std::sys::random::hashmap_random_keys" {
        return Some(|lx| lx.random_keys());
    }
    let (owner, method) = key.strip_prefix('<')?.split_once(" as ")?;
    let (_, method) = method.split_once(">::")?;
    Some(match (owner, method) {
        ("hashbrown::raw::RawTable", "default") => |lx| lx.table_new(),
        ("hashbrown::raw::RawTable", "drop") => |lx| lx.nothing(),
        ("hashbrown::raw::RawTable", "clone") => |lx| lx.table_clone(),
        ("hashbrown::raw::RawTable", "into_iter") => |lx| lx.table_iter(),
        ("hashbrown::raw::Bucket", "clone") => |lx| lx.bucket_clone(),
        ("hashbrown::raw::RawIter" | "hashbrown::raw::RawIntoIter" | "hashbrown::raw::RawDrain", method) => match method {
            "next" => |lx| lx.raw_next(),
            "size_hint" => |lx| lx.raw_size_hint(),
            "fold" => |lx| lx.raw_fold(),
            "clone" => |lx| lx.raw_iter_copy(),
            "default" => |lx| lx.raw_iter_default(),
            "drop" => |lx| lx.nothing(),
            _ => return None,
        },
        _ => return None,
    })
}

fn btree<'tcx>(key: &str) -> Option<Build<'tcx>> {
    if let Some(method) = key.strip_prefix(BTREE).and_then(|m| m.strip_prefix("::")) {
        return Some(match method {
            "new" | "new_in" => |lx| lx.empty_array(),
            "len" => |lx| lx.vec_len(),
            "is_empty" => |lx| lx.vec_is_empty(),
            "clear" => |lx| lx.vec_clear(),
            "get" => |lx| lx.btree_get(Found::Value(false)),
            "get_mut" => |lx| lx.btree_get(Found::Value(true)),
            "get_key_value" => |lx| lx.btree_get(Found::Pair),
            "contains_key" => |lx| lx.btree_get(Found::Contains),
            "insert" => |lx| lx.btree_insert(),
            "remove" => |lx| lx.btree_remove(false),
            "remove_entry" => |lx| lx.btree_remove(true),
            "first_key_value" => |lx| lx.btree_end(false, false),
            "last_key_value" => |lx| lx.btree_end(true, false),
            "pop_first" => |lx| lx.btree_end(false, true),
            "pop_last" => |lx| lx.btree_end(true, true),
            "iter" | "iter_mut" => |lx| lx.btree_iter(),
            "range" | "range_mut" => |lx| lx.btree_range(),
            "entry" => |lx| lx.btree_entry(),
            "retain" => |lx| lx.btree_retain(),
            "append" => |lx| lx.btree_append(),
            "bulk_build_from_sorted_iter" => |lx| lx.btree_bulk_build(),
            _ => return None,
        });
    }
    if let Some(method) = key.strip_prefix("alloc::collections::btree::map::entry::VacantEntry::") {
        return Some(match method {
            "key" => |lx| lx.vacant_key(false),
            "into_key" => |lx| lx.vacant_key(true),
            "insert" => |lx| lx.vacant_insert(false),
            "insert_entry" => |lx| lx.vacant_insert(true),
            _ => return None,
        });
    }
    if let Some(method) = key.strip_prefix("alloc::collections::btree::map::entry::OccupiedEntry::") {
        return Some(match method {
            "key" => |lx| lx.occupied_key(),
            "get" => |lx| lx.occupied_value(false),
            "get_mut" | "into_mut" => |lx| lx.occupied_value(true),
            "insert" => |lx| lx.occupied_insert(),
            "remove" => |lx| lx.occupied_remove(false),
            "remove_entry" => |lx| lx.occupied_remove(true),
            _ => return None,
        });
    }
    let (owner, method) = key.strip_prefix('<')?.split_once(" as ")?;
    let (_, method) = method.split_once(">::")?;
    if owner == BTREE {
        return Some(match method {
            "default" => |lx| lx.empty_array(),
            "drop" => |lx| lx.nothing(),
            "clone" => |lx| lx.btree_clone(),
            "into_iter" => |lx| lx.btree_iter(),
            _ => return None,
        });
    }
    if BTREE_ITERATORS.contains(&owner) {
        return Some(match method {
            "next" => |lx| lx.entries_next(false),
            "next_back" => |lx| lx.entries_next(true),
            "size_hint" => |lx| lx.cursor_size_hint(),
            "len" => |lx| lx.cursor_len(),
            "drop" => |lx| lx.nothing(),
            "default" => |lx| lx.entries_default(),
            "clone" => |lx| lx.entries_clone(),
            _ => return None,
        });
    }
    None
}

fn deque<'tcx>(key: &str) -> Option<Build<'tcx>> {
    let method = key.strip_prefix(DEQUE).and_then(|m| m.strip_prefix("::"));
    if let Some(method) = method {
        return Some(match method {
            "new" | "new_in" | "with_capacity" | "with_capacity_in" => |lx| lx.empty_array(),
            "len" | "capacity" => |lx| lx.vec_len(),
            "is_empty" => |lx| lx.vec_is_empty(),
            "clear" => |lx| lx.vec_clear(),
            "truncate" => |lx| lx.vec_truncate(),
            "reserve" | "reserve_exact" | "shrink_to_fit" | "shrink_to" => |lx| lx.nothing(),
            "push_back" => |lx| lx.vec_push(),
            "pop_back" => |lx| lx.vec_pop(),
            "push_front" => |lx| lx.deque_push_front(),
            "pop_front" => |lx| lx.deque_pop_front(),
            "insert" => |lx| lx.vec_insert(),
            "remove" => |lx| lx.deque_remove(),
            "swap" => |lx| lx.deque_swap(),
            "get" => |lx| lx.deque_get(false),
            "get_mut" => |lx| lx.deque_get(true),
            "as_slices" | "as_mut_slices" => |lx| lx.deque_slices(),
            "make_contiguous" => |lx| lx.vec_view(),
            "drain" => |lx| lx.vec_drain(),
            "retain" => |lx| lx.vec_retain(false),
            "retain_mut" => |lx| lx.vec_retain(true),
            "append" => |lx| lx.vec_append(),
            _ => return None,
        });
    }
    Some(match key {
        "<alloc::collections::vec_deque::VecDeque as core::default::Default>::default" => |lx| lx.empty_array(),
        "<alloc::collections::vec_deque::VecDeque as core::ops::drop::Drop>::drop" => |lx| lx.nothing(),
        "<alloc::collections::vec_deque::VecDeque as core::clone::Clone>::clone" => |lx| lx.vec_clone(),
        "<alloc::collections::vec_deque::VecDeque as core::iter::traits::collect::FromIterator>::from_iter" => {
            |lx| lx.vec_from_iter()
        }
        "<alloc::collections::vec_deque::VecDeque as core::iter::traits::collect::Extend<T>>::extend" => {
            |lx| lx.vec_extend()
        }
        // The two are one array.
        "<alloc::collections::vec_deque::VecDeque as core::convert::From<alloc::vec::Vec>>::from"
        | "<alloc::vec::Vec as core::convert::From<alloc::collections::vec_deque::VecDeque>>::from" => {
            |_| Ok(vec![S::Return(arg(0))])
        }
        "<alloc::collections::vec_deque::drain::Drain as core::ops::drop::Drop>::drop" => |lx| lx.nothing(),
        "<alloc::collections::vec_deque::drain::Drain as core::iter::traits::iterator::Iterator>::next" => {
            |lx| lx.cursor_next()
        }
        "<alloc::collections::vec_deque::drain::Drain as core::iter::traits::double_ended::DoubleEndedIterator>::next_back" => {
            |lx| lx.cursor_next_back()
        }
        "<alloc::collections::vec_deque::drain::Drain as core::iter::traits::iterator::Iterator>::size_hint" => {
            |lx| lx.cursor_size_hint()
        }
        _ => return None,
    })
}

impl<'tcx> Lx<'_, 'tcx> {
    fn deque_push_front(&mut self) -> Result<Vec<S>> {
        Ok(vec![S::Eval(arg(0).method("unshift", vec![arg(1)]))])
    }

    fn deque_pop_front(&mut self) -> Result<Vec<S>> {
        let output = self.output;
        let none = self.option(output, None)?;
        let some = self.option(output, Some(E::var("x")))?;
        Ok(vec![
            S::If(arg(0).method("length", vec![]).binary("==", E::Integer(0)), vec![S::Return(none)], None),
            S::Let("x".into(), None, arg(0).index(E::Integer(0))),
            S::Eval(arg(0).method("remove_at", vec![E::Integer(0)])),
            S::Return(some),
        ])
    }

    /// `deque.remove(i)`: the element, or `None` past the end.
    fn deque_remove(&mut self) -> Result<Vec<S>> {
        let output = self.output;
        let none = self.option(output, None)?;
        let some = self.option(output, Some(E::var("x")))?;
        Ok(vec![
            S::If(arg(1).binary(">=", arg(0).method("length", vec![])), vec![S::Return(none)], None),
            S::Let("x".into(), None, arg(0).index(arg(1))),
            S::Eval(arg(0).method("remove_at", vec![arg(1)])),
            S::Return(some),
        ])
    }

    fn deque_swap(&mut self) -> Result<Vec<S>> {
        let len = || arg(0).method("length", vec![]);
        Ok(vec![
            S::If(
                arg(1).binary(">=", len()).binary("||", arg(2).binary(">=", len())),
                vec![S::Eval(super::panic("assertion failed: i < self.len()"))],
                None,
            ),
            S::Let("x".into(), None, arg(0).index(arg(1))),
            S::Assign(arg(0).index(arg(1)), "=", arg(0).index(arg(2))),
            S::Assign(arg(0).index(arg(2)), "=", E::var("x")),
        ])
    }

    /// `deque.get(i)` and `get_mut`: a pointer to the element, or `None`
    /// past the end.
    fn deque_get(&mut self, mutable: bool) -> Result<Vec<S>> {
        let element = self.mapped_elem(self.inputs[0])?;
        let output = self.output;
        let none = self.option(output, None)?;
        let pointer = self.cx.reference(arg(0).index(arg(1)), element, mutable, !mutable)?;
        let some = self.option(output, Some(pointer))?;
        Ok(vec![
            S::If(arg(1).binary(">=", arg(0).method("length", vec![])), vec![S::Return(none)], None),
            S::Return(some),
        ])
    }

    /// `deque.as_slices()`: all of it, then nothing.
    fn deque_slices(&mut self) -> Result<Vec<S>> {
        let element = self.mapped_elem(self.inputs[0])?;
        let output = self.output;
        let all = self.cx.view(element, arg(0), E::Integer(0), arg(0).method("length", vec![]))?;
        let none = self.cx.view(element, arg(0), E::Integer(0), E::Integer(0))?;
        let fields = vec![
            (self.cx.field_name(output, None, FieldIdx::ZERO), all),
            (self.cx.field_name(output, None, FieldIdx::from_u32(1)), none),
        ];
        Ok(vec![S::Return(E::Construct(self.cx.struct_class(output)?, fields))])
    }
}

/// What a `BTreeMap` lookup returns when it finds the key.
#[derive(Clone, Copy)]
enum Found {
    /// A pointer to the value, mutable or not.
    Value(bool),
    /// Pointers to the key and the value.
    Pair,
    /// `true`.
    Contains,
}

impl<'tcx> Ctx<'tcx> {
    /// The class of a map entry: its key and value, each left out when
    /// zero-sized.
    pub fn entry_class(&mut self, k: Ty<'tcx>, v: Ty<'tcx>) -> Result<String> {
        let mut fields = Vec::new();
        if !self.is_zst(k) {
            fields.push((KEY.to_string(), self.ty(k)?));
        }
        if !self.is_zst(v) {
            fields.push((VALUE.to_string(), self.ty(v)?));
        }
        let shape: Vec<String> = fields.iter().map(|(name, t)| format!("{name}: {t}")).collect();
        let name = format!("Entry__{}", crate::encode::digest(&shape.join(", ")));
        if !self.decls.contains_key(&name) {
            self.decls.insert(name.clone(), Item::Class(name.clone(), fields));
        }
        Ok(name)
    }

    /// An array of entries.
    pub fn entries_ty(&mut self, k: Ty<'tcx>, v: Ty<'tcx>) -> Result<B> {
        Ok(B::Array(Box::new(B::Named(self.entry_class(k, v)?))))
    }

    pub fn entries_view_class(&mut self, k: Ty<'tcx>, v: Ty<'tcx>) -> Result<String> {
        let entries = self.entries_ty(k, v)?;
        Ok(self.view_class_of(entries))
    }

    pub fn entries_view(&mut self, k: Ty<'tcx>, v: Ty<'tcx>, base: E, start: E, len: E) -> Result<E> {
        let class = self.entries_view_class(k, v)?;
        Ok(E::Construct(class, vec![("base".into(), base), ("start".into(), start), ("len".into(), len)]))
    }

    /// An entry holding `key` and `value`.
    pub fn entry(&mut self, k: Ty<'tcx>, v: Ty<'tcx>, key: E, value: E) -> Result<E> {
        let mut fields = Vec::new();
        if !self.is_zst(k) {
            fields.push((KEY.to_string(), key));
        }
        if !self.is_zst(v) {
            fields.push((VALUE.to_string(), value));
        }
        Ok(E::Construct(self.entry_class(k, v)?, fields))
    }

    pub fn vacant_fields(&self, k: Ty<'tcx>) -> Vec<&'static str> {
        if self.is_zst(k) { vec!["map", "at"] } else { vec!["map", "at", KEY] }
    }

    pub fn vacant_class(&mut self, k: Ty<'tcx>, v: Ty<'tcx>) -> Result<String> {
        let entries = self.entries_ty(k, v)?;
        let mut fields = vec![("map".to_string(), entries), ("at".to_string(), B::Int)];
        if !self.is_zst(k) {
            fields.push((KEY.to_string(), self.ty(k)?));
        }
        let shape: Vec<String> = fields.iter().map(|(name, t)| format!("{name}: {t}")).collect();
        let name = format!("Vacant__{}", crate::encode::digest(&shape.join(", ")));
        if !self.decls.contains_key(&name) {
            self.decls.insert(name.clone(), Item::Class(name.clone(), fields));
        }
        Ok(name)
    }

    pub fn vacant(&mut self, k: Ty<'tcx>, v: Ty<'tcx>, map: E, at: E, key: E) -> Result<E> {
        let mut fields = vec![("map".to_string(), map), ("at".to_string(), at)];
        if !self.is_zst(k) {
            fields.push((KEY.to_string(), key));
        }
        Ok(E::Construct(self.vacant_class(k, v)?, fields))
    }

    pub fn occupied_class(&mut self, k: Ty<'tcx>, v: Ty<'tcx>) -> Result<String> {
        let entries = self.entries_ty(k, v)?;
        let name = format!("Occupied__{}", crate::encode::digest(&entries.to_string()));
        if !self.decls.contains_key(&name) {
            let fields = vec![("map".to_string(), entries), ("at".to_string(), B::Int)];
            self.decls.insert(name.clone(), Item::Class(name.clone(), fields));
        }
        Ok(name)
    }

    pub fn occupied(&mut self, k: Ty<'tcx>, v: Ty<'tcx>, map: E, at: E) -> Result<E> {
        Ok(E::Construct(self.occupied_class(k, v)?, vec![("map".into(), map), ("at".into(), at)]))
    }
}

impl<'tcx> Lx<'_, 'tcx> {
    /// The key and value types of the map, map iterator or entry `t`, or a
    /// pointer to one.
    fn kv(&self, t: Ty<'tcx>) -> Result<(Ty<'tcx>, Ty<'tcx>)> {
        let t = self.cx.pointee(t).map_or(t, |(p, _)| p);
        match self.cx.mapped(t) {
            Some(Mapped::Sorted(k, v) | Mapped::Entries(k, v) | Mapped::Vacant(k, v) | Mapped::Occupied(k, v)) => {
                Ok((k, v))
            }
            _ => self.cx.error(format!("`{t}` is not a map")),
        }
    }

    fn key_of(&self, entry: E, k: Ty<'tcx>) -> E {
        if self.cx.is_zst(k) { E::Null } else { entry.field(KEY) }
    }

    fn value_of(&self, entry: E, v: Ty<'tcx>) -> E {
        if self.cx.is_zst(v) { E::Null } else { entry.field(VALUE) }
    }

    fn imm_ref(&self, t: Ty<'tcx>) -> Ty<'tcx> {
        Ty::new_imm_ref(self.cx.tcx, self.cx.tcx.lifetimes.re_erased, t)
    }

    fn mut_ref(&self, t: Ty<'tcx>) -> Ty<'tcx> {
        Ty::new_mut_ref(self.cx.tcx, self.cx.tcx.lifetimes.re_erased, t)
    }

    /// `<q as Ord>::cmp`.
    fn ord_cmp(&self, q: Ty<'tcx>) -> Result<Instance<'tcx>> {
        let ord = self.cx.tcx.get_diagnostic_item(rustc_span::Symbol::intern("Ord")).ok_or("no `Ord`")?;
        let cmp = self.trait_method(ord, "cmp")?;
        Ok(self.resolve(cmp, &[q]))
    }

    /// `query.cmp(key.borrow())` for `query: &Q` and the place `key` of a
    /// `K`, and the `Ordering` type.
    fn compare(&mut self, query: E, q: Ty<'tcx>, key: E, k: Ty<'tcx>) -> Result<(E, Ty<'tcx>)> {
        let cmp = self.ord_cmp(q)?;
        let ordering = signature(self.cx, cmp)?.1;
        let key_ref = self.cx.reference(key, k, false, true)?;
        // `Borrow<T> for T` returns its argument.
        let borrowed = if self.cx.same_repr(k, q) && k == q {
            key_ref
        } else {
            let borrow = self.cx.tcx.get_diagnostic_item(rustc_span::Symbol::intern("Borrow")).ok_or("no `Borrow`")?;
            let borrow = self.trait_method(borrow, "borrow")?;
            let borrow = self.resolve(borrow, &[k, q]);
            self.call(borrow, vec![(key_ref, self.imm_ref(k))])?
        };
        let c = self.call(cmp, vec![(query, self.imm_ref(q)), (borrowed, self.imm_ref(q))])?;
        Ok((c, ordering))
    }

    /// Whether `ordering` value `c` is the variant `name`.
    fn ordering_is(&mut self, c: E, ordering: Ty<'tcx>, name: &str) -> Result<E> {
        let discriminant = self.cx.discriminant_helper(ordering)?;
        let variant = self.variant(ordering, name)?;
        Ok(E::var(discriminant).call(vec![c]).binary("==", self.cx.discriminant_value(ordering, variant)))
    }

    /// Statements binding a fresh variable, returned, to the first index of
    /// sorted `entries` whose key is at least `query` (`strict`: above it).
    fn partition(&mut self, entries: &E, query: E, q: Ty<'tcx>, k: Ty<'tcx>, strict: bool) -> Result<(Vec<S>, String)> {
        let (lo, hi, mid, c) = (self.fresh("lo"), self.fresh("hi"), self.fresh("mid"), self.fresh("c"));
        let key = self.key_of(entries.clone().index(E::var(&mid)), k);
        let (compared, ordering) = self.compare(query, q, key, k)?;
        let left = if strict {
            self.ordering_is(E::var(&c), ordering, "Less")?
        } else {
            E::Not(Box::new(self.ordering_is(E::var(&c), ordering, "Greater")?))
        };
        let out = vec![
            S::Let(lo.clone(), Some(B::Int), E::Integer(0)),
            S::Let(hi.clone(), Some(B::Int), entries.clone().method("length", vec![])),
            S::While(
                E::var(&lo).binary("<", E::var(&hi)),
                vec![
                    S::Let(mid.clone(), Some(B::Int), E::var(&lo).binary("+", E::var(&hi)).binary(">>", E::Integer(1))),
                    S::Let(c, None, compared),
                    S::If(
                        left,
                        vec![S::Assign(E::var(&hi), "=", E::var(&mid))],
                        Some(vec![S::Assign(E::var(&lo), "=", E::var(&mid).binary("+", E::Integer(1)))]),
                    ),
                ],
            ),
        ];
        Ok((out, lo))
    }

    /// Statements binding `at` to where `query` is or goes in `entries`,
    /// and `found` to whether it is there.
    fn search(&mut self, entries: &E, query: E, q: Ty<'tcx>, k: Ty<'tcx>) -> Result<Vec<S>> {
        let (mut out, at) = self.partition(entries, query.clone(), q, k, false)?;
        let key = self.key_of(entries.clone().index(E::var("at")), k);
        let (c, ordering) = self.compare(query, q, key, k)?;
        let equal = self.ordering_is(c, ordering, "Equal")?;
        out.extend([
            S::Let("at".into(), Some(B::Int), E::var(at)),
            S::Let("found".into(), Some(B::Bool), E::Bool(false)),
            S::If(
                E::var("at").binary("<", entries.clone().method("length", vec![])),
                vec![S::Assign(E::var("found"), "=", equal)],
                None,
            ),
        ]);
        Ok(out)
    }

    /// The tuple `t` of the key and value of `entry`: each a pointer to the
    /// field when `t`'s element is a pointer, else the field.
    fn pair(&mut self, t: Ty<'tcx>, entry: E, k: Ty<'tcx>, v: Ty<'tcx>) -> Result<E> {
        let ty::Tuple(items) = t.kind() else {
            return self.cx.error(format!("`{t}` is not a pair"));
        };
        let mut fields = Vec::new();
        for (i, (item, element)) in items.iter().zip([k, v]).enumerate() {
            if self.cx.is_zst(item) {
                continue;
            }
            let place = if i == 0 { self.key_of(entry.clone(), k) } else { self.value_of(entry.clone(), v) };
            let value = self.item(place, item, element)?;
            fields.push((self.cx.field_name(t, None, FieldIdx::from_usize(i)), value));
        }
        Ok(E::Construct(self.cx.struct_class(t)?, fields))
    }

    /// `map.get(q)`, `get_mut`, `get_key_value` and `contains_key`.
    fn btree_get(&mut self, found: Found) -> Result<Vec<S>> {
        let (k, v) = self.kv(self.inputs[0])?;
        let q = self.type_arg(3);
        let entries = self.referent(0)?;
        let mut out = vec![S::Let("m".into(), None, entries)];
        out.extend(self.search(&E::var("m"), arg(1), q, k)?);
        let output = self.output;
        let entry = E::var("m").index(E::var("at"));
        let (hit, miss) = match found {
            Found::Contains => (E::Bool(true), E::Bool(false)),
            Found::Value(mutable) => {
                let value = self.value_of(entry, v);
                let pointer = self.cx.reference(value, v, mutable, !mutable)?;
                (self.option(output, Some(pointer))?, self.option(output, None)?)
            }
            Found::Pair => {
                let pair_ty = self.option_payload(output);
                let pair = self.pair(pair_ty, entry, k, v)?;
                (self.option(output, Some(pair))?, self.option(output, None)?)
            }
        };
        out.push(S::If(E::var("found"), vec![S::Return(hit)], None));
        out.push(S::Return(miss));
        Ok(out)
    }

    /// `map.insert(key, value)`: the old value of an equal key, which keeps
    /// its old key, as std's does.
    fn btree_insert(&mut self) -> Result<Vec<S>> {
        let (k, v) = self.kv(self.inputs[0])?;
        let mut out = vec![S::Let("m".into(), None, arg(0))];
        let query = self.cx.reference(arg(1), k, false, true)?;
        out.extend(self.search(&E::var("m"), query, k, k)?);
        let output = self.output;
        let entry = E::var("m").index(E::var("at"));
        let old = self.option(output, Some(self.value_of(E::var("e"), v)))?;
        let mut replace = vec![S::Let("e".into(), None, entry)];
        if !self.cx.is_zst(v) {
            replace.push(S::Let("old".into(), None, E::var("e").field(VALUE)));
            replace.push(S::Assign(E::var("e").field(VALUE), "=", arg(2)));
            replace.push(S::Return(self.option(output, Some(E::var("old")))?));
        } else {
            replace.push(S::Return(old));
        }
        out.push(S::If(E::var("found"), replace, None));
        let fresh = self.cx.entry(k, v, arg(1), arg(2))?;
        out.push(S::Eval(E::var("m").method("insert", vec![fresh, E::var("at")])));
        out.push(S::Return(self.option(output, None)?));
        Ok(out)
    }

    /// `map.remove(q)` and `remove_entry`.
    fn btree_remove(&mut self, entry: bool) -> Result<Vec<S>> {
        let (k, v) = self.kv(self.inputs[0])?;
        let q = self.type_arg(3);
        let mut out = vec![S::Let("m".into(), None, arg(0))];
        out.extend(self.search(&E::var("m"), arg(1), q, k)?);
        let output = self.output;
        let removed = if entry {
            let pair_ty = self.option_payload(output);
            self.pair(pair_ty, E::var("e"), k, v)?
        } else {
            self.value_of(E::var("e"), v)
        };
        let some = self.option(output, Some(removed))?;
        out.push(S::If(
            E::var("found"),
            vec![
                S::Let("e".into(), None, E::var("m").index(E::var("at"))),
                S::Eval(E::var("m").method("remove_at", vec![E::var("at")])),
                S::Return(some),
            ],
            None,
        ));
        out.push(S::Return(self.option(output, None)?));
        Ok(out)
    }

    /// `first_key_value`, `last_key_value`, `pop_first` and `pop_last`.
    fn btree_end(&mut self, last: bool, pop: bool) -> Result<Vec<S>> {
        let (k, v) = self.kv(self.inputs[0])?;
        let entries = self.referent(0)?;
        let output = self.output;
        let pair_ty = self.option_payload(output);
        let pair = self.pair(pair_ty, E::var("e"), k, v)?;
        let some = self.option(output, Some(pair))?;
        let none = self.option(output, None)?;
        let len = E::var("m").method("length", vec![]);
        let at = if last { len.clone().binary("-", E::Integer(1)) } else { E::Integer(0) };
        let mut out = vec![
            S::Let("m".into(), None, entries),
            S::If(len.binary("==", E::Integer(0)), vec![S::Return(none)], None),
            S::Let("i".into(), Some(B::Int), at),
            S::Let("e".into(), None, E::var("m").index(E::var("i"))),
        ];
        if pop {
            out.push(S::Eval(E::var("m").method("remove_at", vec![E::var("i")])));
        }
        out.push(S::Return(some));
        Ok(out)
    }

    /// `map.iter()`, `iter_mut` and `into_iter`: a view of all the entries.
    fn btree_iter(&mut self) -> Result<Vec<S>> {
        let (k, v) = self.kv(self.inputs[0])?;
        let entries = if self.cx.pointee(self.inputs[0]).is_some() { self.referent(0)? } else { arg(0) };
        let len = entries.clone().method("length", vec![]);
        Ok(vec![S::Return(self.cx.entries_view(k, v, entries, E::Integer(0), len)?)])
    }

    /// `map.range(bounds)` and `range_mut`: a view of the entries in the
    /// bounds, which panic as std's do when they cross.
    fn btree_range(&mut self) -> Result<Vec<S>> {
        let tcx = self.cx.tcx;
        let (k, v) = self.kv(self.inputs[0])?;
        let (t, r) = (self.type_arg(3), self.type_arg(4));
        let range_bounds = tcx
            .all_traits_including_private()
            .find(|&id| self.cx.path_key(id) == "core::ops::range::RangeBounds")
            .ok_or("no `RangeBounds`")?;
        let start_bound = self.trait_method(range_bounds, "start_bound")?;
        let start_bound = self.resolve(start_bound, &[r, t]);
        let end_bound = self.trait_method(range_bounds, "end_bound")?;
        let end_bound = self.resolve(end_bound, &[r, t]);
        let bound = signature(self.cx, start_bound)?.1;
        let entries = self.referent(0)?;
        let range = self.cx.reference(arg(1), r, false, true)?;
        let mut out = vec![
            S::Let("m".into(), None, entries),
            S::Let("s".into(), None, self.call(start_bound, vec![(range.clone(), self.imm_ref(r))])?),
            S::Let("x".into(), None, self.call(end_bound, vec![(range, self.imm_ref(r))])?),
        ];
        let discriminant = self.cx.discriminant_helper(bound)?;
        let included = self.variant(bound, "Included")?;
        let excluded = self.variant(bound, "Excluded")?;
        let (included_value, excluded_value) =
            (self.cx.discriminant_value(bound, included), self.cx.discriminant_value(bound, excluded));
        let is = |var: &str, variant: VariantIdx| {
            let value = if variant == included { included_value.clone() } else { excluded_value.clone() };
            E::var(discriminant.clone()).call(vec![E::var(var)]).binary("==", value)
        };
        let payload = |lx: &mut Self, var: &str, variant: VariantIdx| -> Result<E> {
            let narrow = lx.cx.narrow_helper(bound, variant)?;
            Ok(E::var(narrow).call(vec![E::var(var)]).field(lx.cx.field_name(bound, Some(variant), FieldIdx::ZERO)))
        };
        // The bounds' keys, when both are bounded, in order.
        let bounded = |var: &str| is(var, included).binary("||", is(var, excluded));
        let (s_in, x_in) = (payload(self, "s", included)?, payload(self, "x", included)?);
        let (s_ex, x_ex) = (payload(self, "s", excluded)?, payload(self, "x", excluded)?);
        let cmp = self.ord_cmp(t)?;
        let ordering = signature(self.cx, cmp)?.1;
        let order = self.call(cmp, vec![(E::var("sk"), self.imm_ref(t)), (E::var("xk"), self.imm_ref(t))])?;
        let greater = self.ordering_is(E::var("o"), ordering, "Greater")?;
        let equal = self.ordering_is(E::var("o"), ordering, "Equal")?;
        out.push(S::If(
            bounded("s").binary("&&", bounded("x")),
            vec![
                S::Let("sk".into(), None, is("s", included).select(s_in.clone(), s_ex.clone())),
                S::Let("xk".into(), None, is("x", included).select(x_in.clone(), x_ex.clone())),
                S::Let("o".into(), None, order),
                S::If(greater, vec![S::Eval(panic("range start is greater than range end in BTreeMap"))], None),
                S::If(
                    is("s", excluded).binary("&&", is("x", excluded)).binary("&&", equal),
                    vec![S::Eval(panic("range start and end are equal and excluded in BTreeMap"))],
                    None,
                ),
            ],
            None,
        ));
        let m = E::var("m");
        let (lo_in, lo_in_at) = self.partition(&m, s_in, t, k, false)?;
        let (lo_ex, lo_ex_at) = self.partition(&m, s_ex, t, k, true)?;
        let (hi_in, hi_in_at) = self.partition(&m, x_in, t, k, true)?;
        let (hi_ex, hi_ex_at) = self.partition(&m, x_ex, t, k, false)?;
        let set = |var: &str, mut stmts: Vec<S>, at: String| {
            stmts.push(S::Assign(E::var(var), "=", E::var(at)));
            stmts
        };
        out.extend([
            S::Let("lo".into(), Some(B::Int), E::Integer(0)),
            S::If(is("s", included), set("lo", lo_in, lo_in_at), None),
            S::If(is("s", excluded), set("lo", lo_ex, lo_ex_at), None),
            S::Let("hi".into(), Some(B::Int), m.clone().method("length", vec![])),
            S::If(is("x", included), set("hi", hi_in, hi_in_at), None),
            S::If(is("x", excluded), set("hi", hi_ex, hi_ex_at), None),
            S::If(E::var("hi").binary("<", E::var("lo")), vec![S::Assign(E::var("hi"), "=", E::var("lo"))], None),
        ]);
        let view = self.cx.entries_view(k, v, m, E::var("lo"), E::var("hi").binary("-", E::var("lo")))?;
        out.push(S::Return(view));
        Ok(out)
    }

    /// `map.entry(key)`: the entry of an equal key, or where `key` goes.
    fn btree_entry(&mut self) -> Result<Vec<S>> {
        let (k, v) = self.kv(self.inputs[0])?;
        let mut out = vec![S::Let("m".into(), None, arg(0))];
        let query = self.cx.reference(arg(1), k, false, true)?;
        out.extend(self.search(&E::var("m"), query, k, k)?);
        let output = self.output;
        let occupied = self.cx.occupied(k, v, E::var("m"), E::var("at"))?;
        let vacant = self.cx.vacant(k, v, E::var("m"), E::var("at"), arg(1))?;
        let wrap = |lx: &mut Self, name: &str, payload: E| -> Result<E> {
            let variant = lx.variant(output, name)?;
            let field = lx.cx.field_name(output, Some(variant), FieldIdx::ZERO);
            Ok(E::Construct(lx.cx.variant_class(output, variant)?, vec![(field, payload)]))
        };
        let occupied = wrap(self, "Occupied", occupied)?;
        let vacant = wrap(self, "Vacant", vacant)?;
        out.push(S::If(E::var("found"), vec![S::Return(occupied)], None));
        out.push(S::Return(vacant));
        Ok(out)
    }

    /// `map.retain(f)`: keeps, in order, the entries for which `f` holds.
    fn btree_retain(&mut self) -> Result<Vec<S>> {
        let (k, v) = self.kv(self.inputs[0])?;
        let (f, f_ty) = self.closure_arg(1)?;
        let entry = E::var("e");
        let key = self.cx.reference(self.key_of(entry.clone(), k), k, false, true)?;
        let value = self.cx.reference(self.value_of(entry, v), v, true, false)?;
        let keep = self.call_mut(f, f_ty, vec![(key, self.imm_ref(k)), (value, self.mut_ref(v))])?;
        Ok(vec![
            S::Let("i".into(), Some(B::Int), E::Integer(0)),
            S::While(
                E::var("i").binary("<", arg(0).method("length", vec![])),
                vec![
                    S::Let("e".into(), None, arg(0).index(E::var("i"))),
                    S::If(keep, vec![increment("i")], Some(vec![S::Eval(arg(0).method("remove_at", vec![E::var("i")]))])),
                ],
            ),
        ])
    }

    /// `map.append(other)`: moves every entry of `other` in, replacing the
    /// entry of an equal key, and empties `other`.
    fn btree_append(&mut self) -> Result<Vec<S>> {
        let (k, _) = self.kv(self.inputs[0])?;
        let query = self.cx.reference(self.key_of(E::var("e"), k), k, false, true)?;
        let mut step = vec![S::Let("e".into(), None, arg(1).index(E::var("j")))];
        step.extend(self.search(&arg(0), query, k, k)?);
        step.push(S::If(
            E::var("found"),
            vec![S::Assign(arg(0).index(E::var("at")), "=", E::var("e"))],
            Some(vec![S::Eval(arg(0).method("insert", vec![E::var("e"), E::var("at")]))]),
        ));
        step.push(increment("j"));
        Ok(vec![
            S::Let("j".into(), Some(B::Int), E::Integer(0)),
            S::While(E::var("j").binary("<", arg(1).method("length", vec![])), step),
            S::Eval(arg(1).method("clear", vec![])),
        ])
    }

    /// `BTreeMap::bulk_build_from_sorted_iter(pairs, alloc)`: the pairs, in
    /// order, the last of each run of equal keys kept, as std's
    /// `DedupSortedIter` keeps it.
    fn btree_bulk_build(&mut self) -> Result<Vec<S>> {
        let (k, v) = self.kv(self.output)?;
        let entries = self.cx.entries_ty(k, v)?;
        let mut out = vec![S::Let("r".into(), Some(entries), E::Array(vec![]))];
        let iterable = self.inputs[0];
        out.extend(self.for_each(arg(0), iterable, |lx, item, item_ty| {
            let key = item.clone().field(lx.cx.field_name(item_ty, None, FieldIdx::ZERO));
            let value = if lx.cx.is_zst(v) {
                E::Null
            } else {
                item.field(lx.cx.field_name(item_ty, None, FieldIdx::from_u32(1)))
            };
            let entry = lx.cx.entry(k, v, key.clone(), value)?;
            let last = E::var("r").index(E::var("r").method("length", vec![]).binary("-", E::Integer(1)));
            let cmp = lx.ord_cmp(k)?;
            let ordering = signature(lx.cx, cmp)?.1;
            let key_ref = lx.cx.reference(key, k, false, true)?;
            let last_key = lx.key_of(last.clone(), k);
            let last_ref = lx.cx.reference(last_key, k, false, true)?;
            let c = lx.call(cmp, vec![(key_ref, lx.imm_ref(k)), (last_ref, lx.imm_ref(k))])?;
            let equal = lx.ordering_is(c, ordering, "Equal")?;
            Ok(vec![
                S::Let("n".into(), None, entry),
                S::Let("dup".into(), Some(B::Bool), E::Bool(false)),
                S::If(
                    E::var("r").method("length", vec![]).binary(">", E::Integer(0)),
                    vec![S::Assign(E::var("dup"), "=", equal)],
                    None,
                ),
                S::If(
                    E::var("dup"),
                    vec![S::Assign(last, "=", E::var("n"))],
                    Some(vec![S::Eval(E::var("r").method("push", vec![E::var("n")]))]),
                ),
            ])
        })?);
        out.push(S::Return(E::var("r")));
        Ok(out)
    }

    fn btree_clone(&mut self) -> Result<Vec<S>> {
        let (k, v) = self.kv(self.inputs[0])?;
        let entries = self.cx.entries_ty(k, v)?;
        let m = self.referent(0)?;
        let key = self.key_of(E::var("e"), k);
        let key = if self.cx.is_zst(k) { E::Null } else { self.clone_of(key, k)? };
        let value = self.value_of(E::var("e"), v);
        let value = if self.cx.is_zst(v) { E::Null } else { self.clone_of(value, v)? };
        let entry = self.cx.entry(k, v, key, value)?;
        Ok(vec![
            S::Let("r".into(), Some(entries), E::Array(vec![])),
            S::For("e".into(), m, vec![S::Eval(E::var("r").method("push", vec![entry]))]),
            S::Return(E::var("r")),
        ])
    }

    /// `next` and `next_back` of a map iterator: the pair of the entry at
    /// its front or back.
    fn entries_next(&mut self, back: bool) -> Result<Vec<S>> {
        let (k, v) = self.kv(self.inputs[0])?;
        let output = self.output;
        let none = self.option(output, None)?;
        let pair_ty = self.option_payload(output);
        let pair = self.pair(pair_ty, E::var("b").index(E::var("i")), k, v)?;
        let some = self.option(output, Some(E::var("x")))?;
        let at = if back {
            arg(0).field("start").binary("+", arg(0).field("len")).binary("-", E::Integer(1))
        } else {
            arg(0).field("start")
        };
        let mut out = vec![
            S::If(arg(0).field("len").binary("==", E::Integer(0)), vec![S::Return(none)], None),
            S::Let("b".into(), None, arg(0).field("base")),
            S::Let("i".into(), Some(B::Int), at),
            S::Let("x".into(), None, pair),
        ];
        if !back {
            out.push(S::Assign(arg(0).field("start"), "+=", E::Integer(1)));
        }
        out.push(S::Assign(arg(0).field("len"), "-=", E::Integer(1)));
        out.push(S::Return(some));
        Ok(out)
    }

    fn entries_default(&mut self) -> Result<Vec<S>> {
        let (k, v) = self.kv(self.output)?;
        Ok(vec![S::Return(self.cx.entries_view(k, v, E::Array(vec![]), E::Integer(0), E::Integer(0))?)])
    }

    fn entries_clone(&mut self) -> Result<Vec<S>> {
        let (k, v) = self.kv(self.output)?;
        let it = self.referent(0)?;
        let view = self.cx.entries_view(k, v, it.clone().field("base"), it.clone().field("start"), it.field("len"))?;
        Ok(vec![S::Return(view)])
    }

    /// `vacant.key()` and `into_key`.
    fn vacant_key(&mut self, owned: bool) -> Result<Vec<S>> {
        let (k, _) = self.kv(self.inputs[0])?;
        if owned {
            return Ok(vec![S::Return(self.key_of(arg(0), k))]);
        }
        let entry = self.referent(0)?;
        let key = self.key_of(entry, k);
        Ok(vec![S::Return(self.cx.reference(key, k, false, true)?)])
    }

    /// `vacant.insert(value)`, a pointer to the value, and `insert_entry`,
    /// the entry.
    fn vacant_insert(&mut self, entry: bool) -> Result<Vec<S>> {
        let (k, v) = self.kv(self.inputs[0])?;
        let fresh = self.cx.entry(k, v, self.key_of(arg(0), k), arg(1))?;
        let result = if entry {
            self.cx.occupied(k, v, E::var("m"), E::var("at"))?
        } else {
            let value = self.value_of(E::var("m").index(E::var("at")), v);
            self.cx.reference(value, v, true, false)?
        };
        Ok(vec![
            S::Let("m".into(), None, arg(0).field("map")),
            S::Let("at".into(), Some(B::Int), arg(0).field("at")),
            S::Eval(E::var("m").method("insert", vec![fresh, E::var("at")])),
            S::Return(result),
        ])
    }

    fn occupied_key(&mut self) -> Result<Vec<S>> {
        let (k, _) = self.kv(self.inputs[0])?;
        let entry = self.referent(0)?;
        let key = self.key_of(entry.clone().field("map").index(entry.field("at")), k);
        Ok(vec![S::Return(self.cx.reference(key, k, false, true)?)])
    }

    /// `occupied.get()`, `get_mut` and `into_mut`.
    fn occupied_value(&mut self, mutable: bool) -> Result<Vec<S>> {
        let (_, v) = self.kv(self.inputs[0])?;
        let entry = if self.cx.pointee(self.inputs[0]).is_some() { self.referent(0)? } else { arg(0) };
        let value = self.value_of(E::var("m").index(E::var("at")), v);
        Ok(vec![
            S::Let("m".into(), None, entry.clone().field("map")),
            S::Let("at".into(), Some(B::Int), entry.field("at")),
            S::Return(self.cx.reference(value, v, mutable, !mutable)?),
        ])
    }

    /// `occupied.insert(value)`: the old value.
    fn occupied_insert(&mut self) -> Result<Vec<S>> {
        let (_, v) = self.kv(self.inputs[0])?;
        let entry = self.referent(0)?;
        let mut out = vec![S::Let("e".into(), None, entry.clone().field("map").index(entry.field("at")))];
        if self.cx.is_zst(v) {
            return Ok(out);
        }
        out.extend([
            S::Let("old".into(), None, E::var("e").field(VALUE)),
            S::Assign(E::var("e").field(VALUE), "=", arg(1)),
            S::Return(E::var("old")),
        ]);
        Ok(out)
    }

    /// `occupied.remove()`, the value, and `remove_entry`, the pair.
    fn occupied_remove(&mut self, entry: bool) -> Result<Vec<S>> {
        let (k, v) = self.kv(self.inputs[0])?;
        let output = self.output;
        let removed = if entry { self.pair(output, E::var("e"), k, v)? } else { self.value_of(E::var("e"), v) };
        Ok(vec![
            S::Let("e".into(), None, arg(0).field("map").index(arg(0).field("at"))),
            S::Eval(arg(0).field("map").method("remove_at", vec![arg(0).field("at")])),
            S::Return(removed),
        ])
    }
}

/// What a hash table lookup returns.
#[derive(Clone, Copy)]
enum Lookup {
    /// `Option<Bucket<T>>`.
    Bucket,
    /// `Option<&T>` or `Option<&mut T>`.
    Pointer(bool),
    /// `Result<Bucket<T>, usize>`: a bucket, or where to insert, which here
    /// is always at the end.
    BucketOrIndex,
    /// `Option<T>`, removing it.
    Remove,
}

impl<'tcx> Ctx<'tcx> {
    pub fn slot_class(&mut self, t: Ty<'tcx>) -> Result<String> {
        let mut fields = vec![("hash".to_string(), B::Int), ("live".to_string(), B::Bool)];
        if !self.is_zst(t) {
            fields.push((VALUE.to_string(), self.ty(t)?));
        }
        let shape: Vec<String> = fields.iter().map(|(name, t)| format!("{name}: {t}")).collect();
        let name = format!("Slot__{}", crate::encode::digest(&shape.join(", ")));
        if !self.decls.contains_key(&name) {
            self.decls.insert(name.clone(), Item::Class(name.clone(), fields));
        }
        Ok(name)
    }

    fn named_class(&mut self, prefix: &str, t: Ty<'tcx>, fields: impl FnOnce(&mut Self) -> Result<Vec<(String, B)>>) -> Result<String> {
        let slot = self.slot_class(t)?;
        let name = format!("{prefix}__{}", slot.trim_start_matches("Slot__"));
        if !self.decls.contains_key(&name) {
            self.decls.insert(name.clone(), Item::Comment(String::new()));
            let fields = fields(self)?;
            self.decls.insert(name.clone(), Item::Class(name.clone(), fields));
        }
        Ok(name)
    }

    pub fn table_class(&mut self, t: Ty<'tcx>) -> Result<String> {
        let slot = self.slot_class(t)?;
        self.named_class("Table", t, |_| {
            Ok(vec![
                ("slots".into(), B::Array(Box::new(B::Named(slot)))),
                ("index".into(), B::Map(Box::new(B::Int), Box::new(B::Array(Box::new(B::Int))))),
                ("items".into(), B::Int),
            ])
        })
    }

    pub fn bucket_class(&mut self, t: Ty<'tcx>) -> Result<String> {
        let table = self.table_class(t)?;
        self.named_class("Bucket", t, |_| Ok(vec![("table".into(), B::Named(table)), ("at".into(), B::Int)]))
    }

    pub fn raw_iter_class(&mut self, t: Ty<'tcx>) -> Result<String> {
        let table = self.table_class(t)?;
        self.named_class("RawIter", t, |_| {
            Ok(vec![("table".into(), B::Named(table)), ("pos".into(), B::Int), ("left".into(), B::Int)])
        })
    }

    pub fn table(&mut self, t: Ty<'tcx>, slots: E, index: E, items: E) -> Result<E> {
        let class = self.table_class(t)?;
        Ok(E::Construct(class, vec![("slots".into(), slots), ("index".into(), index), ("items".into(), items)]))
    }

    pub fn empty_table(&mut self, t: Ty<'tcx>) -> Result<E> {
        self.table(t, E::Array(vec![]), E::Map(vec![]), E::Integer(0))
    }

    pub fn bucket(&mut self, t: Ty<'tcx>, table: E, at: E) -> Result<E> {
        let class = self.bucket_class(t)?;
        Ok(E::Construct(class, vec![("table".into(), table), ("at".into(), at)]))
    }

    pub fn raw_iter(&mut self, t: Ty<'tcx>, table: E, pos: E, left: E) -> Result<E> {
        let class = self.raw_iter_class(t)?;
        Ok(E::Construct(class, vec![("table".into(), table), ("pos".into(), pos), ("left".into(), left)]))
    }

    /// A function adding `slot` to `table`, and returning its position,
    /// after dropping the dead slots when they are most of them.
    fn table_push(&mut self, t: Ty<'tcx>) -> Result<String> {
        let table = self.table_class(t)?;
        let slot = self.slot_class(t)?;
        let name = format!("table_push__{}", slot.trim_start_matches("Slot__"));
        if self.decls.contains_key(&name) {
            return Ok(name);
        }
        let tb = || E::var("t");
        let slots = || tb().field("slots");
        let index = || tb().field("index");
        let add = |at: E, hash: E| {
            vec![
                S::If(
                    E::Not(Box::new(index().method("has", vec![hash.clone()]))),
                    vec![S::Eval(index().method("set", vec![hash.clone(), E::Array(vec![])]))],
                    None,
                ),
                S::Eval(index().index(hash).method("push", vec![at])),
            ]
        };
        let mut rebuild = vec![
            S::Let("live".into(), Some(B::Array(Box::new(B::Named(slot.clone())))), E::Array(vec![])),
            S::For(
                "s".into(),
                slots(),
                vec![S::If(E::var("s").field("live"), vec![S::Eval(E::var("live").method("push", vec![E::var("s")]))], None)],
            ),
            S::Assign(slots(), "=", E::var("live")),
            S::Assign(index(), "=", E::Map(vec![])),
            S::Let("i".into(), Some(B::Int), E::Integer(0)),
        ];
        let mut step = add(E::var("i"), slots().index(E::var("i")).field("hash"));
        step.push(increment("i"));
        rebuild.push(S::While(E::var("i").binary("<", slots().method("length", vec![])), step));
        let mut body = vec![S::If(
            slots().method("length", vec![]).binary(">=", tb().field("items").binary("*", E::Integer(2)).binary("+", E::Integer(16))),
            rebuild,
            None,
        )];
        body.push(S::Eval(slots().method("push", vec![E::var("slot")])));
        body.push(S::Let("at".into(), Some(B::Int), slots().method("length", vec![]).binary("-", E::Integer(1))));
        body.extend(add(E::var("at"), E::var("slot").field("hash")));
        body.push(S::Assign(tb().field("items"), "+=", E::Integer(1)));
        body.push(S::Return(E::var("at")));
        self.decls.insert(
            name.clone(),
            Item::Function(crate::baml_codegen::Function {
                name: name.clone(),
                params: vec![("t".into(), B::Named(table)), ("slot".into(), B::Named(slot))],
                result: B::Int,
                body: crate::baml_codegen::Body::Block(body),
            }),
        );
        Ok(name)
    }

    /// A function marking the slot at `at` of `table` dead.
    fn table_erase(&mut self, t: Ty<'tcx>) -> Result<String> {
        let table = self.table_class(t)?;
        let slot = self.slot_class(t)?;
        let name = format!("table_erase__{}", slot.trim_start_matches("Slot__"));
        if self.decls.contains_key(&name) {
            return Ok(name);
        }
        let index = || E::var("t").field("index");
        let hash = || E::var("s").field("hash");
        let body = vec![
            S::Let("s".into(), None, E::var("t").field("slots").index(E::var("at"))),
            S::Assign(E::var("s").field("live"), "=", E::Bool(false)),
            S::Assign(E::var("t").field("items"), "-=", E::Integer(1)),
            S::Let("l".into(), None, index().index(hash())),
            S::Let("k".into(), None, E::var("l").method("index_of", vec![E::var("at")])),
            S::If(E::var("k").binary("!=", E::Null), vec![S::Eval(E::var("l").method("remove_at", vec![E::var("k")]))], None),
            S::If(
                E::var("l").method("length", vec![]).binary("==", E::Integer(0)),
                vec![S::Eval(index().method("delete", vec![hash()]))],
                None,
            ),
        ];
        self.decls.insert(
            name.clone(),
            Item::Function(crate::baml_codegen::Function {
                name: name.clone(),
                params: vec![("t".into(), B::Named(table)), ("at".into(), B::Int)],
                result: B::Void,
                body: crate::baml_codegen::Body::Block(body),
            }),
        );
        Ok(name)
    }
}

impl<'tcx> Lx<'_, 'tcx> {
    /// The element type of the table, bucket or raw iterator `t`, or of a
    /// pointer to one.
    fn table_elem(&self, t: Ty<'tcx>) -> Result<Ty<'tcx>> {
        let t = self.cx.pointee(t).map_or(t, |(p, _)| p);
        match self.cx.mapped(t) {
            Some(Mapped::Table(e) | Mapped::Bucket(e) | Mapped::RawIter(e)) => Ok(e),
            _ => self.cx.error(format!("`{t}` is not a hash table")),
        }
    }

    /// Argument 0, a table or a pointer to one.
    fn table_arg(&mut self) -> Result<E> {
        if self.cx.pointee(self.inputs[0]).is_some() { self.referent(0) } else { Ok(arg(0)) }
    }

    fn slot_value(&self, slot: E, t: Ty<'tcx>) -> E {
        if self.cx.is_zst(t) { E::Null } else { slot.field(VALUE) }
    }

    fn table_new(&mut self) -> Result<Vec<S>> {
        let t = self.table_elem(self.output)?;
        Ok(vec![S::Return(self.cx.empty_table(t)?)])
    }

    fn table_len(&mut self, is_empty: bool) -> Result<Vec<S>> {
        let items = self.table_arg()?.field("items");
        Ok(vec![S::Return(if is_empty { items.binary("==", E::Integer(0)) } else { items })])
    }

    fn table_slots(&mut self) -> Result<Vec<S>> {
        Ok(vec![S::Return(self.table_arg()?.field("slots").method("length", vec![]))])
    }

    fn table_clear(&mut self) -> Result<Vec<S>> {
        let table = self.table_arg()?;
        Ok(vec![
            S::Assign(table.clone().field("slots"), "=", E::Array(vec![])),
            S::Assign(table.clone().field("index"), "=", E::Map(vec![])),
            S::Assign(table.field("items"), "=", E::Integer(0)),
        ])
    }

    fn table_try_reserve(&mut self) -> Result<Vec<S>> {
        let output = self.output;
        let ok = self.unit_variant(output, "Ok")?;
        Ok(vec![S::Return(ok)])
    }

    /// `table.insert(hash, value, ..)` and its kin, with the value at
    /// argument `value`: the bucket, or with `pointer` a pointer to the
    /// value.
    fn table_insert(&mut self, value: usize, pointer: bool) -> Result<Vec<S>> {
        let t = self.table_elem(self.inputs[0])?;
        let push = self.cx.table_push(t)?;
        let slot_class = self.cx.slot_class(t)?;
        let mut fields = vec![("hash".to_string(), arg(1)), ("live".to_string(), E::Bool(true))];
        if !self.cx.is_zst(t) {
            fields.push((VALUE.to_string(), arg(value)));
        }
        let table = self.table_arg()?;
        let result = if pointer {
            let place = self.slot_value(E::var("tb").field("slots").index(E::var("at")), t);
            self.cx.reference(place, t, true, false)?
        } else {
            self.cx.bucket(t, E::var("tb"), E::var("at"))?
        };
        Ok(vec![
            S::Let("tb".into(), None, table),
            S::Let("at".into(), Some(B::Int), E::var(push).call(vec![E::var("tb"), E::Construct(slot_class, fields)])),
            S::Return(result),
        ])
    }

    /// `table.find(hash, eq)` and its kin: looks through the slots of
    /// `hash` for the first value `eq` holds of.
    fn table_find(&mut self, lookup: Lookup) -> Result<Vec<S>> {
        let tcx = self.cx.tcx;
        let t = self.table_elem(self.inputs[0])?;
        let table = self.table_arg()?;
        let (f, f_ty) = self.closure_arg(2)?;
        let slot = E::var("tb").field("slots").index(E::var("at"));
        let value = self.slot_value(slot.clone(), t);
        let value_ref = self.cx.reference(value.clone(), t, false, true)?;
        let holds = self.call_mut(f, f_ty, vec![(value_ref, Ty::new_imm_ref(tcx, tcx.lifetimes.re_erased, t))])?;
        let output = self.output;
        let bucket = self.cx.bucket(t, E::var("tb"), E::var("at"))?;
        let (hit, miss) = match lookup {
            Lookup::Bucket => (self.option(output, Some(bucket))?, self.option(output, None)?),
            Lookup::Pointer(mutable) => {
                let pointer = self.cx.reference(value, t, mutable, !mutable)?;
                (self.option(output, Some(pointer))?, self.option(output, None)?)
            }
            Lookup::BucketOrIndex => {
                let ok = self.variant(output, "Ok")?;
                let err = self.variant(output, "Err")?;
                let ok_field = self.cx.field_name(output, Some(ok), FieldIdx::ZERO);
                let err_field = self.cx.field_name(output, Some(err), FieldIdx::ZERO);
                (
                    E::Construct(self.cx.variant_class(output, ok)?, vec![(ok_field, bucket)]),
                    E::Construct(self.cx.variant_class(output, err)?, vec![(err_field, E::Integer(0))]),
                )
            }
            Lookup::Remove => (self.option(output, Some(E::var("v")))?, self.option(output, None)?),
        };
        let mut found = Vec::new();
        if let Lookup::Remove = lookup {
            let erase = self.cx.table_erase(t)?;
            found.push(S::Let("v".into(), None, value_for_move(self, slot, t)));
            found.push(S::Eval(E::var(erase).call(vec![E::var("tb"), E::var("at")])));
        }
        found.push(S::Return(hit));
        Ok(vec![
            S::Let("tb".into(), None, table),
            S::If(E::Not(Box::new(E::var("tb").field("index").method("has", vec![arg(1)]))), vec![S::Return(miss.clone())], None),
            S::Let("l".into(), None, E::var("tb").field("index").index(arg(1))),
            S::Let("j".into(), Some(B::Int), E::Integer(0)),
            S::While(
                E::var("j").binary("<", E::var("l").method("length", vec![])),
                vec![
                    S::Let("at".into(), Some(B::Int), E::var("l").index(E::var("j"))),
                    S::If(holds, found, None),
                    increment("j"),
                ],
            ),
            S::Return(miss),
        ])
    }

    /// `table.remove(bucket)`, the value and the slot, and `erase(bucket)`.
    fn table_remove(&mut self, returns: bool) -> Result<Vec<S>> {
        let t = self.table_elem(self.inputs[0])?;
        let erase = self.cx.table_erase(t)?;
        let table = self.table_arg()?;
        let mut out = vec![
            S::Let("tb".into(), None, table),
            S::Let("at".into(), Some(B::Int), arg(1).field("at")),
        ];
        if returns {
            let output = self.output;
            let slot = E::var("tb").field("slots").index(E::var("at"));
            let value = value_for_move(self, slot, t);
            let mut fields = Vec::new();
            if !self.cx.is_zst(t) {
                fields.push((self.cx.field_name(output, None, FieldIdx::ZERO), E::var("v")));
            }
            fields.push((self.cx.field_name(output, None, FieldIdx::from_u32(1)), E::var("at")));
            out.push(S::Let("v".into(), None, value));
            out.push(S::Eval(E::var(erase).call(vec![E::var("tb"), E::var("at")])));
            out.push(S::Return(E::Construct(self.cx.struct_class(output)?, fields)));
        } else {
            out.push(S::Eval(E::var(erase).call(vec![E::var("tb"), E::var("at")])));
        }
        Ok(out)
    }

    /// `table.iter()` and `into_iter`: every live slot.
    fn table_iter(&mut self) -> Result<Vec<S>> {
        let t = self.table_elem(self.inputs[0])?;
        let table = self.table_arg()?;
        let iter = self.cx.raw_iter(t, E::var("tb"), E::Integer(0), E::var("tb").field("items"))?;
        Ok(vec![S::Let("tb".into(), None, table), S::Return(iter)])
    }

    /// `table.drain()`: the elements, with the table emptied now rather
    /// than when the drain drops, which the table's borrow cannot tell.
    fn table_drain(&mut self) -> Result<Vec<S>> {
        let t = self.table_elem(self.inputs[0])?;
        let table = self.table_arg()?;
        let taken = self.cx.table(t, E::var("tb").field("slots"), E::var("tb").field("index"), E::var("tb").field("items"))?;
        let iter = self.cx.raw_iter(t, E::var("taken"), E::Integer(0), E::var("taken").field("items"))?;
        let mut out = vec![S::Let("tb".into(), None, table), S::Let("taken".into(), None, taken)];
        out.extend([
            S::Assign(E::var("tb").field("slots"), "=", E::Array(vec![])),
            S::Assign(E::var("tb").field("index"), "=", E::Map(vec![])),
            S::Assign(E::var("tb").field("items"), "=", E::Integer(0)),
            S::Return(iter),
        ]);
        Ok(out)
    }

    fn bucket_at(&mut self) -> Result<Vec<S>> {
        Ok(vec![S::Return(arg(1).field("at"))])
    }

    fn table_bucket(&mut self) -> Result<Vec<S>> {
        let t = self.table_elem(self.inputs[0])?;
        let table = self.table_arg()?;
        let bucket = self.cx.bucket(t, table, arg(1))?;
        let output = self.output;
        if self.cx.mapped(output).is_some() {
            return Ok(vec![S::Return(bucket)]);
        }
        // `checked_bucket`: `None` past the slots or at a dead one.
        let live = E::var("tb").field("slots").index(arg(1)).field("live");
        let hit = self.cx.bucket(t, E::var("tb"), arg(1))?;
        let some = self.option(output, Some(hit))?;
        let none = self.option(output, None)?;
        Ok(vec![
            S::Let("tb".into(), None, self.table_arg()?),
            S::If(
                arg(1).binary("<", E::var("tb").field("slots").method("length", vec![])),
                vec![S::If(live, vec![S::Return(some)], None)],
                None,
            ),
            S::Return(none),
        ])
    }

    fn table_get_bucket(&mut self, mutable: bool) -> Result<Vec<S>> {
        let t = self.table_elem(self.inputs[0])?;
        let table = self.table_arg()?;
        let slot = E::var("tb").field("slots").index(arg(1));
        let value = self.slot_value(slot.clone(), t);
        let pointer = self.cx.reference(value, t, mutable, !mutable)?;
        let output = self.output;
        let some = self.option(output, Some(pointer))?;
        let none = self.option(output, None)?;
        Ok(vec![
            S::Let("tb".into(), None, table),
            S::If(
                arg(1).binary("<", E::var("tb").field("slots").method("length", vec![])),
                vec![S::If(slot.field("live"), vec![S::Return(some)], None)],
                None,
            ),
            S::Return(none),
        ])
    }

    fn table_is_full(&mut self) -> Result<Vec<S>> {
        let table = self.table_arg()?;
        Ok(vec![S::Return(table.field("slots").index(arg(1)).field("live"))])
    }

    /// A table of clones of the live values, compacted.
    fn table_clone(&mut self) -> Result<Vec<S>> {
        let t = self.table_elem(self.inputs[0])?;
        let push = self.cx.table_push(t)?;
        let slot_class = self.cx.slot_class(t)?;
        let table = self.table_arg()?;
        let mut fields = vec![("hash".to_string(), E::var("s").field("hash")), ("live".to_string(), E::Bool(true))];
        if !self.cx.is_zst(t) {
            fields.push((VALUE.to_string(), self.clone_of(E::var("s").field(VALUE), t)?));
        }
        Ok(vec![
            S::Let("r".into(), None, self.cx.empty_table(t)?),
            S::For(
                "s".into(),
                table.field("slots"),
                vec![S::If(
                    E::var("s").field("live"),
                    vec![S::Eval(E::var(push).call(vec![E::var("r"), E::Construct(slot_class, fields)]))],
                    None,
                )],
            ),
            S::Return(E::var("r")),
        ])
    }

    fn bucket_slot(&mut self) -> Result<S> {
        let bucket = if self.cx.pointee(self.inputs[0]).is_some() { self.referent(0)? } else { arg(0) };
        Ok(S::Let("s".into(), None, bucket.clone().field("table").field("slots").index(bucket.field("at"))))
    }

    /// `bucket.as_ref()`, `as_mut` and `as_ptr`: a pointer to the value.
    fn bucket_pointer(&mut self, mutable: bool) -> Result<Vec<S>> {
        let t = self.table_elem(self.inputs[0])?;
        let value = self.slot_value(E::var("s"), t);
        Ok(vec![self.bucket_slot()?, S::Return(self.cx.reference(value, t, mutable, !mutable)?)])
    }

    fn bucket_read(&mut self) -> Result<Vec<S>> {
        let t = self.table_elem(self.inputs[0])?;
        Ok(vec![self.bucket_slot()?, S::Return(self.slot_value(E::var("s"), t))])
    }

    fn bucket_write(&mut self) -> Result<Vec<S>> {
        let t = self.table_elem(self.inputs[0])?;
        let mut out = vec![self.bucket_slot()?];
        if !self.cx.is_zst(t) {
            out.push(S::Assign(E::var("s").field(VALUE), "=", arg(1)));
        }
        Ok(out)
    }

    fn bucket_clone(&mut self) -> Result<Vec<S>> {
        let t = self.table_elem(self.inputs[0])?;
        let bucket = self.referent(0)?;
        Ok(vec![S::Return(self.cx.bucket(t, bucket.clone().field("table"), bucket.field("at"))?)])
    }

    /// `next` of a raw iterator: the next live slot's bucket, or for
    /// `RawIntoIter` and `RawDrain` its value.
    fn raw_next(&mut self) -> Result<Vec<S>> {
        let t = self.table_elem(self.inputs[0])?;
        let output = self.output;
        let payload = self.option_payload(output);
        let slots = || arg(0).field("table").field("slots");
        let item = if self.cx.mapped(payload).is_some() {
            self.cx.bucket(t, arg(0).field("table"), E::var("at"))?
        } else {
            value_for_move(self, slots().index(E::var("at")), t)
        };
        let some = self.option(output, Some(item))?;
        let none = self.option(output, None)?;
        let pos = || arg(0).field("pos");
        Ok(vec![
            S::While(
                pos().binary("<", slots().method("length", vec![])).binary("&&", E::Not(Box::new(slots().index(pos()).field("live")))),
                vec![S::Assign(pos(), "+=", E::Integer(1))],
            ),
            S::If(pos().binary(">=", slots().method("length", vec![])), vec![S::Return(none)], None),
            S::Let("at".into(), Some(B::Int), pos()),
            S::Assign(pos(), "+=", E::Integer(1)),
            S::Assign(arg(0).field("left"), "-=", E::Integer(1)),
            S::Return(some),
        ])
    }

    fn raw_size_hint(&mut self) -> Result<Vec<S>> {
        let output = self.output;
        let class = self.cx.struct_class(output)?;
        let ty::Tuple(items) = output.kind() else {
            return self.cx.error("size_hint returns a tuple");
        };
        let left = self.referent(0)?.field("left");
        let upper = self.option(items[1], Some(left.clone()))?;
        Ok(vec![S::Return(E::Construct(class, vec![("f0".into(), left), ("f1".into(), upper)]))])
    }

    /// `iter.fold(init, f)`, through `next`.
    fn raw_fold(&mut self) -> Result<Vec<S>> {
        let tcx = self.cx.tcx;
        let iter_ty = self.inputs[0];
        let acc_ty = self.inputs[1];
        let next = self.lang(tcx.lang_items().next_fn(), "next")?;
        let next = self.resolve(next, &[iter_ty]);
        let option_ty = signature(self.cx, next)?.1;
        let item_ty = self.option_payload(option_ty);
        let iter_ref = self.cx.reference(arg(0), iter_ty, true, false)?;
        let step = self.call(next, vec![(iter_ref, self.mut_ref(iter_ty))])?;
        let discriminant = self.cx.discriminant_helper(option_ty)?;
        let none = self.variant(option_ty, "None")?;
        let some = self.variant(option_ty, "Some")?;
        let narrow = self.cx.narrow_helper(option_ty, some)?;
        let item = E::var(narrow).call(vec![E::var("n")]).field(self.cx.field_name(option_ty, Some(some), FieldIdx::ZERO));
        let (f, f_ty) = self.closure_arg(2)?;
        let folded = self.call_mut(f, f_ty, vec![(E::var("acc"), acc_ty), (item, item_ty)])?;
        let none_value = self.cx.discriminant_value(option_ty, none);
        Ok(vec![
            S::Let("acc".into(), None, arg(1)),
            S::While(
                E::Bool(true),
                vec![
                    S::Let("n".into(), None, step),
                    S::If(E::var(discriminant).call(vec![E::var("n")]).binary("==", none_value), vec![S::Break], None),
                    S::Assign(E::var("acc"), "=", folded),
                ],
            ),
            S::Return(E::var("acc")),
        ])
    }

    fn raw_iter_copy(&mut self) -> Result<Vec<S>> {
        let t = self.table_elem(self.inputs[0])?;
        let it = self.referent(0)?;
        let copy = self.cx.raw_iter(t, it.clone().field("table"), it.clone().field("pos"), it.field("left"))?;
        Ok(vec![S::Return(copy)])
    }

    fn raw_iter_default(&mut self) -> Result<Vec<S>> {
        let t = self.table_elem(self.output)?;
        let table = self.cx.empty_table(t)?;
        Ok(vec![S::Return(self.cx.raw_iter(t, table, E::Integer(0), E::Integer(0))?)])
    }

    /// `hashmap_random_keys()`: two random words from BAML's system
    /// randomness, where std reads the OS's.
    fn random_keys(&mut self) -> Result<Vec<S>> {
        let output = self.output;
        let random = || {
            E::var("baml").field("random").field("SystemRandom").method("get", vec![]).method("random_int", vec![])
        };
        let fields = vec![
            (self.cx.field_name(output, None, FieldIdx::ZERO), random()),
            (self.cx.field_name(output, None, FieldIdx::from_u32(1)), random()),
        ];
        Ok(vec![S::Return(E::Construct(self.cx.struct_class(output)?, fields))])
    }
}

/// The value in `slot`, moved out of the table.
fn value_for_move<'tcx>(lx: &Lx<'_, 'tcx>, slot: E, t: Ty<'tcx>) -> E {
    lx.slot_value(slot, t)
}
