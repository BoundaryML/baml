use std::{convert::Infallible, marker::PhantomData};

use baml_type::{ReadRef, RefLike, SameRepr};

use crate::{ArenaList, ThinPtr, TypeHead};

pub enum Stored {}

#[expect(unsafe_code)]
unsafe impl RefLike for Stored {
    type One<T> = ThinPtr<T>;
    type Many<T> = ArenaList<T>;
}

pub struct Viewed<'h>(Infallible, PhantomData<&'h ()>);

#[repr(transparent)]
pub struct Held<'h, T>(ThinPtr<T>, Reads<'h, T>);

#[repr(transparent)]
pub struct HeldList<'h, T>(ArenaList<T>, Reads<'h, T>);

struct Reads<'h, T>(PhantomData<(&'h (), *const T)>);

#[expect(unsafe_code)]
unsafe impl<T: Sync> Send for Reads<'_, T> {}
#[expect(unsafe_code)]
unsafe impl<T: Sync> Sync for Reads<'_, T> {}

#[expect(unsafe_code)]
unsafe impl<'h> RefLike for Viewed<'h> {
    type One<T> = Held<'h, T>;
    type Many<T> = HeldList<'h, T>;
}

#[expect(unsafe_code)]
unsafe impl<'h> ReadRef for Viewed<'h> {
    fn one<'a, T>(one: &'a Held<'h, T>) -> &'a T {
        unsafe { one.0.addr().cast::<T>().as_ref() }
    }

    fn many<'a, T>(many: &'a HeldList<'h, T>) -> &'a [T] {
        unsafe { many.0.as_slice_unchecked() }
    }
}

#[expect(unsafe_code)]
unsafe impl SameRepr<Viewed<'_>> for Stored {}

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

        let viewed = unsafe { stored.with_refs::<Viewed<'_>>() };

        assert_eq!(format!("{viewed:?}"), format!("{boxed:?}"));
        let mut heads = Vec::new();
        viewed.visit_heads(&mut |head| heads.push(*head));
        assert_eq!(heads, [7, 3]);
        let mut children = 0;
        viewed.visit_children(&mut |_| children += 1);
        assert_eq!(children, 2);
        assert_eq!(viewed.map_heads(&mut |head| *head), boxed);

        let as_template = stored.as_ty_template();
        let viewed_template = unsafe { as_template.with_refs::<Viewed<'_>>() };
        assert_eq!(format!("{viewed_template:?}"), format!("{boxed:?}"));
        let narrowed = <&RealizedTyIn<u32, Viewed<'_>>>::try_from(viewed_template);
        assert!(narrowed.is_ok_and(|narrowed| narrowed == viewed));

        let again = unsafe { stored.with_refs::<Viewed<'_>>() };
        assert_eq!(viewed, again);
        assert_eq!(viewed.cmp(again), std::cmp::Ordering::Equal);
        assert_eq!(hash_of(viewed), hash_of(again));
    }
}
