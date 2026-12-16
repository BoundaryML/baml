//! The indirections a type tree is built from.
//!
//! A family member nests its children behind two kinds of indirection: one
//! child (a list's element, a function's result) and a sequence of them (a
//! union's members, a class's type arguments). Which pointer plays each role
//! is a parameter of the member, a [`RefLike`]: the tree the compiler builds
//! owns its children in boxes ([`Boxed`]), while a tree stored in a
//! collected heap points at other heap objects.
//!
//! Every member is generated as a node generic over its indirections
//! (`TyIn<N, P>`), and the name the rest of the workspace uses (`Ty<N>`) is
//! that node at [`Boxed`]. Code that builds and matches boxed trees is
//! unaffected by the parameter; code that should run over any tree is written
//! against [`ReadRef`].
//!
//! Three effects do reach boxed trees. The compiler cannot assume that a
//! family's pointers are covariant, so no member is covariant in its head: a
//! `Ty<&'static str>` is not accepted as a `Ty<&'a str>`. And a constant of a
//! member cannot be used as a pattern, which takes a derived `PartialEq`. Last,
//! a `use` cannot go through an alias: `Ty::Int` is written as ever, but a
//! variant is imported as `use baml_type::TyIn::Int`.

/// A choice of indirections for a type tree.
///
/// This only names the pointers. What can be done with them is said by the
/// traits below, and a family implements the ones it can keep: a tree stored
/// behind raw pointers names its indirections and offers nothing more, and
/// is read as a second family with the same layout (see [`SameRepr`]).
///
/// # Safety
///
/// The contract is about the referent, the value a reference refers to. It
/// leaves the format of the reference itself to the family: one word or
/// two, an address or an index, with a count or a header in front of the
/// value or none.
///
/// 1. **The referent is an ordinary value.** The referent of a
///    `Self::One<T>` is a `T`, laid out as any `T` is. The referent of a
///    `Self::Many<T>` is a `[T]`, laid out as any slice is: its elements one
///    after another, and its length counted in elements.
///
/// 2. **The reference's format does not depend on the referent's type.**
///    Whatever format the family chose, it is the same for every type with
///    the same layout: if `T` and `U` have the same size and alignment, then
///    `Self::One<T>` and `Self::One<U>` have the same size, alignment, valid
///    values and niches, and so do `Self::Many<T>` and `Self::Many<U>`. (A
///    niche is a value the type never has, which an `Option` of it can store
///    `None` as. With the same ones, an `Option` of either is laid out
///    alike.) A reference that keeps elements inline, or carries a vtable,
///    fails this.
///
/// 3. **What a reference owns does not depend on the referent's type.** A
///    reference made as a `Self::One<T>` may be dropped as a `Self::One<U>`,
///    and copied as one where the family is [`CloneRef`], for `T` and `U` of
///    the same layout. Whatever it frees or counts is then freed or counted
///    as if it had stayed a `Self::One<T>`. So too of `Self::Many`.
///
/// 4. **Safe code changes a referent only through a `&mut` to its reference,
///    and only while no other reference has the same referent.** What a `T`
///    itself lets be changed through a `&T` is not meant: the rule is about
///    putting another `T` in its place. A `Box<Cell<T>>` fails this.
///
/// # Why
///
/// The members of the type family are laid out alike, so the bytes of a
/// `RuntimeTy` are also a `Ty`. By (1) a reference to one refers to a value
/// that is also the other, and by (2) the reference is itself the same bytes
/// for both. So a whole tree of one member can be read as the other where it
/// is, which is what `as_ty` and the narrowing `TryFrom`s do. An owned tree is
/// converted the same way, and is then dropped as what it became, which (3)
/// allows.
///
/// The `RuntimeTy` is still there, and is still read as one, while it is also
/// read as a `Ty`. By (4) nobody can put in it, as a `Ty`, a child that is not
/// a `RuntimeTy`.
#[expect(unsafe_code)]
pub unsafe trait RefLike: Sized {
    /// The indirection to a single `T`.
    type One<T>;
    /// The indirection to a sequence of `T`.
    type Many<T>;
}

/// A [`RefLike`] whose indirections can be copied. A node is `Clone` at a
/// family that implements this.
///
/// # Safety
///
/// The referent of the new reference is either the referent of the old one,
/// or a clone of it made by `T::clone` (of each element, for a sequence).
///
/// Narrowing a borrowed tree to an owned one (`TryFrom<&Ty>` for
/// `RuntimeTy`) checks the borrowed tree, clones it, and reads the clone as
/// the narrower type without checking it again. A clone with some other
/// child in it would be an invalid value of that type.
#[expect(unsafe_code)]
pub unsafe trait CloneRef: RefLike {
    /// Another indirection to an equal `T`. An owning family clones the
    /// `T`; a sharing family copies the pointer.
    fn clone_one<T: Clone>(one: &Self::One<T>) -> Self::One<T>;

    /// Another indirection to an equal sequence.
    fn clone_many<T: Clone>(many: &Self::Many<T>) -> Self::Many<T>;
}

/// A [`RefLike`] whose indirections can be read through.
///
/// Comparing, hashing and formatting a node read through its children, so a
/// node has those only at a family that implements this. So do the walks
/// over a tree (`visit_heads`, `visit_children`, `map_heads`).
///
/// # Safety
///
/// Reading a reference always gives its referent, the same value every time:
/// however often it is read, wherever the reference has been moved in
/// between, and whichever type of the same layout it is read as. Nothing but
/// a `&mut` to the reference can change that value, apart from what its own
/// type lets be changed through a `&`.
///
/// Narrowing a tree (`TryFrom<Ty>` for `RuntimeTy`) checks it by reading it
/// once, and from then on reads the same tree as the narrower type. A later
/// read that gave some other child would be an invalid value of that type.
#[expect(unsafe_code)]
pub unsafe trait ReadRef: RefLike {
    /// The referent of `one`.
    fn one<T>(one: &Self::One<T>) -> &T;

    /// The referent of `many`, its elements in order.
    fn many<T>(many: &Self::Many<T>) -> &[T];
}

/// Children owned in boxes: `One<T>` is `Box<T>` and `Many<T>` is `Box<[T]>`.
///
/// The family every plain member name denotes (`Ty<N>` is `TyIn<N, Boxed>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Boxed {}

// SAFETY: a `Box<T>` is an address and a `Box<[T]>` an address and a length,
// laid out alike whatever `T` is. That is how `rustc` lays them out and not
// something the language promises of the slice: the family's reinterpreting
// conversions have always rested on it, and it is said here once. Dropping
// either frees an allocation of the referent's size and alignment, which are
// the ones it was made with. A box is the one reference to its referent, and
// gives a `&mut` to it only for a `&mut` to itself.
#[expect(unsafe_code)]
unsafe impl RefLike for Boxed {
    type One<T> = Box<T>;
    type Many<T> = Box<[T]>;
}

// SAFETY: cloning a box clones what is in it.
#[expect(unsafe_code)]
unsafe impl CloneRef for Boxed {
    fn clone_one<T: Clone>(one: &Box<T>) -> Box<T> {
        one.clone()
    }

    fn clone_many<T: Clone>(many: &Box<[T]>) -> Box<[T]> {
        many.clone()
    }
}

// SAFETY: a box owns its referent and gives out only that.
#[expect(unsafe_code)]
unsafe impl ReadRef for Boxed {
    fn one<T>(one: &Box<T>) -> &T {
        one
    }

    fn many<T>(many: &Box<[T]>) -> &[T] {
        many
    }
}

/// Says that `Self` and `Q` are two readings of the same pointers: a tree at
/// one family is, byte for byte, a tree at the other.
///
/// This is what lets a tree be stored at a family whose pointers say nothing
/// about how long they are good for, and read at one that does, without
/// rebuilding it (the generated `with_refs`).
///
/// # Safety
///
/// For every `T` and every `U` with the layout of `T`, `Self::One<T>` has the
/// size, the alignment, the valid values and the niches (see [`RefLike`]) of
/// `Q::One<U>`, and what one points at is what the other points at. The same
/// holds of `Self::Many<T>` and `Q::Many<U>`.
#[expect(unsafe_code)]
pub unsafe trait SameRepr<Q: RefLike>: RefLike {}
