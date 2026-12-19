#[expect(unsafe_code)]
pub unsafe trait RefLike: Sized {
    type One<T>;
    type Many<T>;
}

#[expect(unsafe_code)]
pub unsafe trait CloneRef: RefLike {
    fn clone_one<T: Clone>(one: &Self::One<T>) -> Self::One<T>;

    fn clone_many<T: Clone>(many: &Self::Many<T>) -> Self::Many<T>;
}

#[expect(unsafe_code)]
pub unsafe trait ReadRef: RefLike {
    fn one<T>(one: &Self::One<T>) -> &T;

    fn many<T>(many: &Self::Many<T>) -> &[T];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Boxed {}

#[expect(unsafe_code)]
unsafe impl RefLike for Boxed {
    type One<T> = Box<T>;
    type Many<T> = Box<[T]>;
}

#[expect(unsafe_code)]
unsafe impl CloneRef for Boxed {
    fn clone_one<T: Clone>(one: &Box<T>) -> Box<T> {
        one.clone()
    }

    fn clone_many<T: Clone>(many: &Box<[T]>) -> Box<[T]> {
        many.clone()
    }
}

#[expect(unsafe_code)]
unsafe impl ReadRef for Boxed {
    fn one<T>(one: &Box<T>) -> &T {
        one
    }

    fn many<T>(many: &Box<[T]>) -> &[T] {
        many
    }
}

#[expect(unsafe_code)]
pub unsafe trait SameRepr<Q: RefLike>: RefLike {}
