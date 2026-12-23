//! The indirections of a type tree that is stored in a package arena.
//!
//! A type in the compiler owns its children in boxes
//! ([`Boxed`](baml_type::Boxed)). A type stored in an arena points at
//! children that the arena holds, and the arena releases them: the tree is
//! [`Stored`], and a child is a [`ThinPtr`] or an [`ArenaList`].
//!
//! Like any `ThinPtr`, a stored child says nothing about whether what it
//! points at is there, so a stored tree cannot be read. It is read as the
//! same tree at [`Viewed`], whose children can be read for as long as the
//! arena is known to be live. The two families are laid out alike
//! ([`SameRepr`]), so nothing is copied: `with_refs` on a stored node gives
//! the viewed one, and is where the promise about the arena is made.

use std::{convert::Infallible, marker::PhantomData};

use baml_type::{ReadRef, RefLike, SameRepr};

use crate::{ArenaList, ThinPtr, TypeHead};

/// A tree as an arena holds it: one child is a [`ThinPtr`], a sequence of
/// them an [`ArenaList`].
///
/// Its children cannot be read, and the tree cannot be copied. Read it as
/// [`Viewed`]; copy it out as a boxed tree by mapping the view's heads.
///
/// A [`ThinPtr`] to a child can be copied out of it. One taken from the tree
/// read as a wider member (`as_ty`) points at the same child, so writing a
/// wider type through it breaks the narrower tree: that is on whoever writes,
/// which takes `unsafe`.
pub enum Stored {}

// SAFETY: a `ThinPtr` is an address and an `ArenaList` a length and an
// address, whatever they point at. Neither owns what it points at, and to
// write through either takes `unsafe`.
#[expect(unsafe_code)]
unsafe impl RefLike for Stored {
    type One<T> = ThinPtr<T>;
    type Many<T> = ArenaList<T>;
}

/// A [`Stored`] tree while what it points at can be read: for all of `'h`
/// every child is allocated, built and not written.
pub struct Viewed<'h>(Infallible, PhantomData<&'h ()>);

/// A [`ThinPtr`] to a `T` that can be read for all of `'h`.
///
/// There is no way to make one: it is what a [`ThinPtr`] in a stored tree is
/// read as (`with_refs`).
#[repr(transparent)]
pub struct Held<'h, T>(ThinPtr<T>, Reads<'h, T>);

/// An [`ArenaList`] whose elements can be read for all of `'h`.
///
/// There is no way to make one: it is what an [`ArenaList`] in a stored tree
/// is read as (`with_refs`).
#[repr(transparent)]
pub struct HeldList<'h, T>(ArenaList<T>, Reads<'h, T>);

/// What [`Held`] and [`HeldList`] are besides a pointer: they give out a `&T`
/// for all of `'h` to whoever has one. A `&'h T` would say the same, but it
/// needs `T: 'h`, which [`RefLike::One`] cannot ask.
struct Reads<'h, T>(PhantomData<(&'h (), *const T)>);

// SAFETY: sending or sharing a `Reads` lets another thread have a `&T`, and
// no more than that, as with `&T`.
#[expect(unsafe_code)]
unsafe impl<T: Sync> Send for Reads<'_, T> {}
// SAFETY: as above.
#[expect(unsafe_code)]
unsafe impl<T: Sync> Sync for Reads<'_, T> {}

// SAFETY: as of `Stored`, of the transparent wrappers of its pointers.
#[expect(unsafe_code)]
unsafe impl<'h> RefLike for Viewed<'h> {
    type One<T> = Held<'h, T>;
    type Many<T> = HeldList<'h, T>;
}

// SAFETY: both follow the pointer they are given, and for all of `'h` what it
// points at is built and not written.
#[expect(unsafe_code)]
unsafe impl<'h> ReadRef for Viewed<'h> {
    fn one<'a, T>(one: &'a Held<'h, T>) -> &'a T {
        // SAFETY: a `Held` is only what a stored pointer is read as, by a
        // caller who said that for all of `'h` it points at a built `T` that
        // nothing writes. The borrow of the `Held` is no longer than `'h`.
        unsafe { one.0.addr().cast::<T>().as_ref() }
    }

    fn many<'a, T>(many: &'a HeldList<'h, T>) -> &'a [T] {
        // SAFETY: as above, of every element of the list.
        unsafe { many.0.as_slice_unchecked() }
    }
}

// SAFETY: `Held` and `HeldList` are transparent wrappers of the `ThinPtr`
// and the `ArenaList` they are read from. Neither of those is laid out by
// what it points at: one is an address, the other a length and an address.
#[expect(unsafe_code)]
unsafe impl SameRepr<Viewed<'_>> for Stored {}

// A view is the stored tree's own bytes: a child is 8 bytes and a sequence
// 16 in both families, whatever is pointed at, and so a node is laid out
// alike in both. `with_refs` asserts the same of each node it is used at.
const _: () = {
    type StoredTy = baml_type::RealizedTyIn<TypeHead, Stored>;
    type ViewedTy = baml_type::RealizedTyIn<TypeHead, Viewed<'static>>;
    type StoredTemplate = baml_type::TyTemplateIn<TypeHead, Stored>;
    type ViewedTemplate = baml_type::TyTemplateIn<TypeHead, Viewed<'static>>;

    assert!(size_of::<Held<'static, u8>>() == size_of::<ThinPtr<u8>>());
    assert!(align_of::<Held<'static, u8>>() == align_of::<ThinPtr<u8>>());
    assert!(size_of::<ThinPtr<u8>>() == 8);
    assert!(size_of::<HeldList<'static, u8>>() == size_of::<ArenaList<u8>>());
    assert!(align_of::<HeldList<'static, u8>>() == align_of::<ArenaList<u8>>());
    assert!(size_of::<ArenaList<u8>>() == 16);
    assert!(size_of::<Option<Held<'static, u8>>>() == size_of::<Option<ThinPtr<u8>>>());
    assert!(size_of::<Option<HeldList<'static, u8>>>() == size_of::<Option<ArenaList<u8>>>());

    assert!(size_of::<StoredTy>() == size_of::<ViewedTy>());
    assert!(align_of::<StoredTy>() == align_of::<ViewedTy>());
    assert!(size_of::<StoredTemplate>() == size_of::<ViewedTemplate>());
    assert!(align_of::<StoredTemplate>() == align_of::<ViewedTemplate>());
};

// A view crosses threads as a `&` to the tree would: one of types does, and
// one of something a thread may not share does not. The second is checked by
// ambiguity: `_` below has one answer only if `Crosses` has one impl for it.
const _: () = {
    const fn crosses<T: Send + Sync>() {}
    struct Sends;
    struct Syncs;
    trait Crosses<How> {
        const CHECKED: () = ();
    }
    impl<T> Crosses<()> for T {}
    impl<T: Send> Crosses<Sends> for T {}
    impl<T: Sync> Crosses<Syncs> for T {}

    type NotShared = std::cell::Cell<u8>;

    crosses::<baml_type::RealizedTyIn<TypeHead, Viewed<'static>>>();
    crosses::<baml_type::TyTemplateIn<TypeHead, Viewed<'static>>>();
    let () = <Held<'static, NotShared> as Crosses<_>>::CHECKED;
    let () = <HeldList<'static, NotShared> as Crosses<_>>::CHECKED;
};

// Rust tests: a stored tree is built here by hand, because what builds an
// arena is not written yet.
#[cfg(test)]
mod tests {
    use std::{
        hash::{DefaultHasher, Hash, Hasher},
        ptr::NonNull,
    };

    use baml_type::{RealizedTy, RealizedTyIn};

    use super::{Stored, Viewed};
    use crate::{ArenaList, ThinPtr};

    type StoredTy = RealizedTyIn<u32, Stored>;

    #[expect(unsafe_code)]
    fn one(node: &StoredTy) -> ThinPtr<StoredTy> {
        // SAFETY: this is where a `StoredTy` is.
        unsafe { ThinPtr::from_addr(NonNull::from(node).cast()) }
    }

    fn many(nodes: &[StoredTy]) -> ArenaList<StoredTy> {
        ArenaList::for_test(NonNull::from(nodes).cast(), nodes.len() as u64)
    }

    fn hash_of(value: &impl Hash) -> u64 {
        let mut hasher = DefaultHasher::new();
        value.hash(&mut hasher);
        hasher.finish()
    }

    /// `map<string, Class7<int | null, Enum3>[]>`, as an arena would hold
    /// it and as the compiler builds it: both read the same, the walks reach
    /// the same heads and children, and mapping the view's heads copies it
    /// out as the boxed tree.
    #[test]
    #[expect(unsafe_code)]
    fn a_stored_tree_is_read_as_the_boxed_tree() {
        let union_members = [StoredTy::Int, StoredTy::Null];
        let class_args = [StoredTy::Union(many(&union_members)), StoredTy::Enum(3)];
        let class = StoredTy::Class(7, many(&class_args));
        let list = StoredTy::List(one(&class));
        let key = StoredTy::String;
        let stored = StoredTy::Map {
            key: one(&key),
            value: one(&list),
        };

        let boxed: RealizedTy<u32> = RealizedTy::Map {
            key: Box::new(RealizedTy::String),
            value: Box::new(RealizedTy::List(Box::new(RealizedTy::Class(
                7,
                Box::new([
                    RealizedTy::Union(Box::new([RealizedTy::Int, RealizedTy::Null])),
                    RealizedTy::Enum(3),
                ]),
            )))),
        };

        // SAFETY: every node the tree points at is a local above, built and
        // not written while `viewed` is used.
        let viewed = unsafe { stored.with_refs::<Viewed<'_>>() };

        assert_eq!(format!("{viewed:?}"), format!("{boxed:?}"));
        let mut heads = Vec::new();
        viewed.visit_heads(&mut |head| heads.push(*head));
        assert_eq!(heads, [7, 3]);
        let mut children = 0;
        viewed.visit_children(&mut |_| children += 1);
        assert_eq!(children, 2);
        assert_eq!(viewed.map_heads(&mut |head| *head), boxed);

        // One member is read as another where it is, stored or viewed, and
        // a view narrows back by a walk that reads through the arena.
        let as_template = stored.as_ty_template();
        // SAFETY: as above.
        let viewed_template = unsafe { as_template.with_refs::<Viewed<'_>>() };
        assert_eq!(format!("{viewed_template:?}"), format!("{boxed:?}"));
        let narrowed = <&RealizedTyIn<u32, Viewed<'_>>>::try_from(viewed_template);
        assert!(narrowed.is_ok_and(|narrowed| narrowed == viewed));

        // Two views of one tree are equal, and hash and order alike.
        // SAFETY: as above.
        let again = unsafe { stored.with_refs::<Viewed<'_>>() };
        assert_eq!(viewed, again);
        assert_eq!(viewed.cmp(again), std::cmp::Ordering::Equal);
        assert_eq!(hash_of(viewed), hash_of(again));
    }
}
