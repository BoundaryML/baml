use baml_type_macros::ty_family;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Name(&'static str);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TestName(&'static str);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Handle(u32);

ty_family! {
    pointers baml_type::refs;

    axes { core, wide, hole, var }

    type Ty       { includes: [core, wide, hole], child: Self }
    type WideTy   { includes: [core, wide],       child: Self }
    type InternTy { includes: [core, wide, var],  child: interned(Handle) }

    satellite Param<N: Clone = TestName> {
        pub name: Option<Name>,
        pub ty: Ty<N>,
    } methods {
        pub fn of(name: Option<Name>, ty: Ty<N>) -> Self {
            Self { name, ty }
        }
    }

    satellite Ref<N: Clone = TestName> {
        pub head: N,
        pub args: Box<[Ty<N>]>,
        pub bindings: Box<[(Name, Ty<N>)]>,
    } methods {
        pub fn to_ty(&self) -> Ty<N> {
            Ty::Ref(self.head.clone())
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub enum Ty<N: Clone = TestName> {
        #[axis(core)]
        Leaf = 0,
        #[axis(core)]
        Named(N) = 1,
        #[axis(core)]
        List(Box<Ty<N>>) = 2,
        #[axis(core)]
        Many(Box<[Ty<N>]>) = 3,
        #[axis(core)]
        Fun {
            params: Box<[Param<N>]>,
            ret: Box<Ty<N>>,
        } = 4,
        #[axis(core)]
        Opt {
            inner: Option<Box<Ty<N>>>,
        } = 5,
        #[axis(wide)]
        Proj {
            base: Box<Ty<N>>,
            iface: Box<Ref<N>>,
            member: Name,
        } = 6,
        #[axis(wide)]
        Pairs(Box<[(Name, Ty<N>)]>) = 7,
        #[axis(hole)]
        Hole = 8,
        #[axis(var)]
        Var {
            var: u32,
        } = 9,
        #[axis(var)]
        Marker(u32) = 10,
        #[axis(core)]
        Ref(N) = 11
    }
}

#[test]
fn interned_shapes_construct() {
    let named = InternTy::Named(TestName("Point"));
    let list = InternTy::List(Handle(1));
    let many = InternTy::Many(Box::new([Handle(1), Handle(2)]));
    let fun = InternTy::Fun {
        params: Box::new([InternParam {
            name: Some(Name("x")),
            ty: Handle(3),
        }]),
        ret: Handle(4),
    };
    let opt = InternTy::Opt {
        inner: Some(Handle(5)),
    };
    let proj = InternTy::Proj {
        base: Handle(6),
        iface: InternRef {
            head: TestName("Iterator"),
            args: Box::new([Handle(7)]),
            bindings: Box::new([(Name("Item"), Handle(8))]),
        },
        member: Name("Item"),
    };
    let pairs = InternTy::Pairs(Box::new([(Name("k"), Handle(9))]));
    let var = InternTy::Var { var: 0 };

    for ty in [named, list, many, fun, opt, proj, pairs, var] {
        assert_eq!(ty.clone(), ty);
    }
}

#[test]
fn interned_axis_membership() {
    let v = InternTy::Var { var: 7 };
    let seen = match v {
        InternTy::Leaf => "leaf",
        InternTy::Named(..) => "named",
        InternTy::List(..) => "list",
        InternTy::Many(..) => "many",
        InternTy::Fun { .. } => "fun",
        InternTy::Opt { .. } => "opt",
        InternTy::Proj { .. } => "proj",
        InternTy::Pairs(..) => "pairs",
        InternTy::Var { .. } => "var",
        InternTy::Marker(..) => "marker",
        InternTy::Ref(..) => "ref",
    };
    assert_eq!(seen, "var");
}

#[test]
fn interned_ord_parity() {
    let leaf = InternTy::Leaf;
    let var = InternTy::Var { var: 0 };
    let marker = InternTy::Marker(0);
    assert!(leaf < var);
    assert!(var < marker);
    let p_leaf = Ty::Leaf;
    let p_named = Ty::Named(TestName("n"));
    assert!(p_leaf < p_named);
    let i_named = InternTy::Named(TestName("n"));
    assert!(leaf < i_named);
}

#[test]
fn methods_variant_satellite_collision() {
    let wide_ref = WideRef {
        head: TestName("It"),
        args: Box::new([]),
        bindings: Box::new([]),
    };
    assert!(matches!(wide_ref.to_ty(), WideTy::Ref(TestName("It"))));
    let _intern_ref = InternTy::Ref(TestName("It"));
}

#[test]
fn plain_matrix_unaffected() {
    let wide: WideTy = WideTy::Proj {
        base: Box::new(WideTy::Leaf),
        iface: Box::new(WideRef {
            head: TestName("Iterator"),
            args: Box::new([WideTy::Leaf]),
            bindings: Box::new([]),
        }),
        member: Name("Item"),
    };
    let as_ty: &Ty = wide.as_ty();
    assert!(matches!(as_ty, Ty::Proj { .. }));
    let widened: Ty = Ty::from(wide.clone());
    let narrowed = WideTy::try_from(widened).expect("no `hole` variant nested");
    assert_eq!(narrowed, wide);

    let holey: Ty = Ty::List(Box::new(Ty::Hole));
    assert_eq!(WideTy::try_from(holey), Err(NotWideTy { variant: "Hole" }));
}
