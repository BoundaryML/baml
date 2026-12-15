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
//! One effect does reach boxed trees. The compiler cannot assume that a
//! family's pointers are covariant, so no member is covariant in its head: a
//! `Ty<&'static str>` is not accepted as a `Ty<&'a str>`.

/// A choice of indirections for a type tree.
///
/// This names the pointers and says how to copy one. It does not say how to
/// read through one: a pointer stored in a heap object can be read only while
/// the heap is held, which is a property of a second family with the same
/// layout (see [`ReadRef`]).
pub trait RefLike: Sized {
    /// The indirection to a single `T`.
    type One<T>;
    /// The indirection to a sequence of `T`.
    type Many<T>;

    /// Another indirection to an equal `T`. An owning family clones the
    /// `T`; a sharing family copies the pointer.
    fn clone_one<T: Clone>(one: &Self::One<T>) -> Self::One<T>;

    /// Another indirection to an equal sequence.
    fn clone_many<T: Clone>(many: &Self::Many<T>) -> Self::Many<T>;
}

/// A [`RefLike`] whose indirections can be read through.
///
/// Comparing, hashing and formatting a node read through its children, so a
/// node has those only at a family that implements this.
pub trait ReadRef: RefLike {
    fn one<T>(one: &Self::One<T>) -> &T;
    fn many<T>(many: &Self::Many<T>) -> &[T];
}

/// Children owned in boxes: `One<T>` is `Box<T>` and `Many<T>` is `Box<[T]>`.
///
/// The family every plain member name denotes (`Ty<N>` is `TyIn<N, Boxed>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Boxed {}

impl RefLike for Boxed {
    type One<T> = Box<T>;
    type Many<T> = Box<[T]>;

    fn clone_one<T: Clone>(one: &Box<T>) -> Box<T> {
        one.clone()
    }

    fn clone_many<T: Clone>(many: &Box<[T]>) -> Box<[T]> {
        many.clone()
    }
}

impl ReadRef for Boxed {
    fn one<T>(one: &Box<T>) -> &T {
        one
    }

    fn many<T>(many: &Box<[T]>) -> &[T] {
        many
    }
}
