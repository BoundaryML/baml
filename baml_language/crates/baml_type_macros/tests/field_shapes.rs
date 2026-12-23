//! Every field shape the macro accepts, through everything it generates: the
//! traits, the walkers and mappers, the conversions that reinterpret (`Ty` and
//! `CoreTy`, both deep) and the ones that rebuild (`ShallowTy`), the interned
//! twin, and the wire format.

use std::hash::{Hash, Hasher};

use baml_type_macros::ty_family;
use borsh::{BorshDeserialize, BorshSerialize};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, BorshSerialize, BorshDeserialize,
)]
pub struct Head(u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Handle(u32);

ty_family! {
    pointers baml_type::refs;

    axes { core, extra, more }

    type Ty { includes: [core, extra, more], child: Self }
    type MidTy { includes: [core, extra], child: Self }
    type CoreTy { includes: [core], child: Self }
    type ShallowTy { includes: [core], child: MidTy }
    type InternTy { includes: [core], child: interned(Handle) }

    satellite Args<N: Clone = Head> {
        pub args: Box<[Ty<N>]>,
    } methods {}

    satellite Fields<N: Clone = Head> {
        pub one: Ty<N>,
        pub boxed: Box<Ty<N>>,
        pub maybe: Option<Box<Ty<N>>>,
        pub pair: (Ty<N>, Args<N>),
        pub size: Box<u32>,
    } methods {}

    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, BorshSerialize, BorshDeserialize)]
    #[borsh(use_discriminant = true)]
    pub enum Ty<N: Clone = Head> {
        // No indirection and no family type: kept as written.
        #[axis(core)]
        Plain(u32, N, Option<N>, Vec<N>, (u32, N), Option<(u32, N)>) = 0,
        // Boxes of neither a family type nor a head.
        #[axis(core)]
        HeadFree(Box<u32>, Box<[u32]>, Option<Box<u32>>, Option<Box<[u32]>>) = 1,
        // Boxes of heads.
        #[axis(core)]
        Heads(Box<N>, Box<[N]>, Option<Box<[(u32, N)]>>, Box<[Option<N>]>) = 2,
        #[axis(core)]
        Children {
            one: Box<Ty<N>>,
            many: Box<[Ty<N>]>,
            maybe: Option<Box<Ty<N>>>,
            maybe_many: Option<Box<[Ty<N>]>>,
        } = 3,
        #[axis(core)]
        Satellites(Args<N>, Box<Fields<N>>, Box<[Fields<N>]>, Option<Box<Args<N>>>) = 4,
        // A bare tuple: one convertible element, two, one alone, and nested.
        #[axis(core)]
        Tuples((u32, Args<N>), (Args<N>, N, Args<N>), (Args<N>,), (u32, (N, Args<N>))) = 5,
        #[axis(core)]
        BoxedTuples(
            Box<(u32, Ty<N>)>,
            Box<[(Ty<N>, N, Ty<N>)]>,
            Box<(Ty<N>,)>,
            Option<Box<[(u32, (Ty<N>, N))]>>,
        ) = 6,
        #[axis(extra)]
        Extra = 7,
        #[axis(more)]
        More = 8,
    }
}

const HEAD: Head = Head(9);

/// What builds the trees, for the family and for the same types derived.
macro_rules! builders {
    () => {
        fn args(child: &Ty) -> Args {
            Args {
                args: Box::new([child.clone()]),
            }
        }

        fn fields(child: &Ty) -> Fields {
            Fields {
                one: child.clone(),
                boxed: Box::new(child.clone()),
                maybe: Some(Box::new(child.clone())),
                pair: (child.clone(), args(child)),
                size: Box::new(1),
            }
        }

        /// A tree of every variant but `Extra` and `More`, with `child` at each place a type can
        /// be, and how many places that is at any depth.
        fn trees(child: &Ty) -> Vec<(Ty, usize)> {
            let boxed = || Box::new(child.clone());
            vec![
                (
                    Ty::Plain(1, HEAD, Some(HEAD), vec![HEAD], (2, HEAD), Some((3, HEAD))),
                    0,
                ),
                (
                    Ty::HeadFree(
                        Box::new(1),
                        Box::new([2, 3]),
                        Some(Box::new(4)),
                        Some(Box::new([5])),
                    ),
                    0,
                ),
                (
                    Ty::Heads(
                        Box::new(HEAD),
                        Box::new([HEAD]),
                        Some(Box::new([(1, HEAD)])),
                        Box::new([None, Some(HEAD)]),
                    ),
                    0,
                ),
                (
                    Ty::Children {
                        one: boxed(),
                        many: Box::new([child.clone(), child.clone()]),
                        maybe: Some(boxed()),
                        maybe_many: Some(Box::new([child.clone()])),
                    },
                    5,
                ),
                (
                    Ty::Children {
                        one: boxed(),
                        many: Box::new([]),
                        maybe: None,
                        maybe_many: None,
                    },
                    1,
                ),
                (
                    Ty::Satellites(
                        args(child),
                        Box::new(fields(child)),
                        Box::new([fields(child)]),
                        Some(Box::new(args(child))),
                    ),
                    12,
                ),
                (
                    Ty::Tuples(
                        (1, args(child)),
                        (args(child), HEAD, args(child)),
                        (args(child),),
                        (2, (HEAD, args(child))),
                    ),
                    5,
                ),
                (
                    Ty::BoxedTuples(
                        Box::new((1, child.clone())),
                        Box::new([(child.clone(), HEAD, child.clone())]),
                        Box::new((child.clone(),)),
                        Some(Box::new([(2, (child.clone(), HEAD))])),
                    ),
                    5,
                ),
            ]
        }

        fn plain() -> Ty {
            Ty::Plain(0, HEAD, None, vec![], (0, HEAD), None)
        }
    };
}

builders!();

/// The boxed types of the family as they would be written by hand, with the
/// traits derived.
mod derived {
    use super::{BorshDeserialize, BorshSerialize, HEAD, Head};

    #[derive(
        Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, BorshSerialize, BorshDeserialize,
    )]
    pub struct Args {
        args: Box<[Ty]>,
    }

    #[derive(
        Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, BorshSerialize, BorshDeserialize,
    )]
    pub struct Fields {
        one: Ty,
        boxed: Box<Ty>,
        maybe: Option<Box<Ty>>,
        pair: (Ty, Args),
        size: Box<u32>,
    }

    #[derive(
        Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, BorshSerialize, BorshDeserialize,
    )]
    #[borsh(use_discriminant = true)]
    #[repr(u8)]
    pub enum Ty {
        Plain(
            u32,
            Head,
            Option<Head>,
            Vec<Head>,
            (u32, Head),
            Option<(u32, Head)>,
        ) = 0,
        HeadFree(Box<u32>, Box<[u32]>, Option<Box<u32>>, Option<Box<[u32]>>) = 1,
        Heads(
            Box<Head>,
            Box<[Head]>,
            Option<Box<[(u32, Head)]>>,
            Box<[Option<Head>]>,
        ) = 2,
        Children {
            one: Box<Ty>,
            many: Box<[Ty]>,
            maybe: Option<Box<Ty>>,
            maybe_many: Option<Box<[Ty]>>,
        } = 3,
        Satellites(Args, Box<Fields>, Box<[Fields]>, Option<Box<Args>>) = 4,
        Tuples(
            (u32, Args),
            (Args, Head, Args),
            (Args,),
            (u32, (Head, Args)),
        ) = 5,
        #[expect(clippy::type_complexity)]
        BoxedTuples(
            Box<(u32, Ty)>,
            Box<[(Ty, Head, Ty)]>,
            Box<(Ty,)>,
            Option<Box<[(u32, (Ty, Head))]>>,
        ) = 6,
        Extra = 7,
    }

    builders!();

    /// The trees of `super::samples`.
    pub fn samples() -> Vec<Ty> {
        [plain(), Ty::Extra]
            .iter()
            .flat_map(trees)
            .map(|(tree, _)| tree)
            .collect()
    }
}

/// Trees that differ in their variant, and in a child of the same variant.
fn samples() -> Vec<Ty> {
    [plain(), Ty::Extra]
        .iter()
        .flat_map(trees)
        .map(|(tree, _)| tree)
        .collect()
}

/// What a value writes to a hasher, call by call.
#[derive(Default)]
struct Written(Vec<Vec<u8>>);

impl Hasher for Written {
    fn finish(&self) -> u64 {
        0
    }

    fn write(&mut self, bytes: &[u8]) {
        self.0.push(bytes.to_vec());
    }
}

fn written(value: &impl Hash) -> Vec<Vec<u8>> {
    let mut hasher = Written::default();
    value.hash(&mut hasher);
    hasher.0
}

/// The traits are written out by the macro, and do what the derives do.
#[test]
fn traits_do_what_the_derives_do() {
    let (ours, derived) = (samples(), derived::samples());
    assert_eq!(ours.len(), derived.len());
    for (a, x) in ours.iter().zip(&derived) {
        assert_eq!(format!("{a:?}"), format!("{x:?}"));
        assert_eq!(format!("{a:#?}"), format!("{x:#?}"));
        assert_eq!(written(a), written(x));
        let bytes = borsh::to_vec(a).unwrap();
        assert_eq!(bytes, borsh::to_vec(x).unwrap());
        assert_eq!(Ty::try_from_slice(&bytes).unwrap(), *a);
        assert_eq!(a.clone(), *a);
        for (b, y) in ours.iter().zip(&derived) {
            assert_eq!(a == b, x == y);
            assert_eq!(a.cmp(b), x.cmp(y));
            assert_eq!(a.partial_cmp(b), x.partial_cmp(y));
        }
    }
    for bad in [&[][..], &[7, 7], &[9], &[3, 7]] {
        assert_eq!(
            Ty::<Head>::try_from_slice(bad).unwrap_err().to_string(),
            derived::Ty::try_from_slice(bad).unwrap_err().to_string(),
        );
    }
}

#[test]
fn walks_reach_every_child_and_head() {
    for (tree, children) in trees(&Ty::Extra) {
        let mut seen = 0;
        tree.visit_children(&mut |child| {
            assert_eq!(*child, Ty::Extra);
            seen += 1;
        });
        assert_eq!(seen, children, "{tree:?}");
        // Mapping goes to the same places: every `Extra` is replaced.
        let mapped = tree.map_children(&mut |_| plain());
        assert!(CoreTy::try_from(&mapped).is_ok(), "{mapped:?}");

        let mut heads = 0;
        tree.visit_heads(&mut |head| {
            assert_eq!(*head, HEAD);
            heads += 1;
        });
        let mut mapped_heads = 0;
        let renamed = tree.map_heads(&mut |head| {
            mapped_heads += 1;
            u64::from(head.0)
        });
        assert_eq!(mapped_heads, heads);
        assert_eq!(renamed.map_heads(&mut |_| HEAD), tree);
    }
}

#[test]
fn every_conversion_keeps_the_tree() {
    for (tree, _) in trees(&plain()) {
        let core = CoreTy::try_from(&tree).unwrap();
        assert_eq!(CoreTy::try_from(tree.clone()).unwrap(), core);
        assert_eq!(<&CoreTy>::try_from(&tree).unwrap(), &core);
        assert_eq!(core.as_ty(), &tree);
        assert_eq!(Ty::from(&core), tree);
        assert_eq!(Ty::from(core.clone()), tree);

        let shallow = ShallowTy::try_from(&tree).unwrap();
        assert_eq!(ShallowTy::try_from(tree.clone()).unwrap(), shallow);
        assert_eq!(ShallowTy::from(&core), shallow);
        assert_eq!(ShallowTy::from(core.clone()), shallow);
        assert_eq!(CoreTy::try_from(&shallow).unwrap(), core);
        assert_eq!(CoreTy::try_from(shallow.clone()).unwrap(), core);
        assert_eq!(Ty::from(&shallow), tree);
        assert_eq!(Ty::from(shallow), tree);
    }
}

/// `Extra` is refused wherever a type can be, also when only the last place
/// of a tree holds it.
#[test]
fn narrowing_finds_a_wider_child_anywhere() {
    for (tree, children) in trees(&plain()) {
        for wide in 0..children {
            let mut at = 0;
            let tree = tree.map_children(&mut |child| {
                at += 1;
                if at == wide + 1 {
                    Ty::Extra
                } else {
                    child.clone()
                }
            });
            assert!(CoreTy::try_from(&tree).is_err(), "{tree:?}");
            assert!(<&CoreTy>::try_from(&tree).is_err());
            // A shallow member holds the wide child, so this one rebuilds.
            let shallow = ShallowTy::try_from(&tree).unwrap();
            assert!(CoreTy::try_from(&shallow).is_err());
            assert!(CoreTy::try_from(shallow).is_err());
            assert!(CoreTy::try_from(tree).is_err());
        }
    }
}

#[test]
fn satellites_convert_like_the_tree() {
    let wide = fields(&plain());
    let core = CoreFields::try_from(&wide).unwrap();
    assert_eq!(CoreFields::try_from(wide.clone()).unwrap(), core);
    assert_eq!(Fields::from(&core), wide);
    assert_eq!(Fields::from(core), wide);
    assert!(CoreFields::try_from(&fields(&Ty::Extra)).is_err());
    assert!(CoreFields::try_from(fields(&Ty::Extra)).is_err());
}

/// The interned twin of each shape: a child is a handle, boxed or not.
#[test]
fn interned_shapes() {
    let args = || InternArgs {
        args: Box::new([Handle(1)]),
    };
    let tuples = InternTy::Tuples(
        (1, args()),
        (args(), HEAD, args()),
        (args(),),
        (2, (HEAD, args())),
    );
    assert_eq!(tuples.clone(), tuples);
}
