use baml_type_macros::ty_family;

use crate::{
    DefaultCompilerHead, Freshness, FunctionParamMode, Literal, MediaKind, Name, ParamTy, TypeName,
};

ty_family! {
    pointers crate::refs;

    axes { concrete, abstract, literal, never, typevar, projection, lower, infer, error, special, generic_alias, frame, media }

    type Ty                 { includes: [concrete, abstract, literal, never, typevar, projection, error, special, generic_alias],        child: Self, head: DefaultCompilerHead }
    type LoweringTy         { includes: [concrete, abstract, literal, never, typevar, projection, lower, error, special, generic_alias], child: Self, head: DefaultCompilerHead }
    type RuntimeTy          { includes: [concrete, abstract, literal, never, typevar, projection, special],               child: Self }
    type CodegenTy          { includes: [concrete, abstract, literal, never, typevar, special, media],           child: Self }
    type RealizedTy         { includes: [concrete, abstract, literal, never, special],                           child: Self }
    type RecordedTy         { includes: [concrete, abstract, literal, never, special, media],                    child: Self }
    type ConcreteTy         { includes: [concrete, never],                                                       child: RuntimeTy }
    type ConcreteRealizedTy { includes: [concrete, never],                                                       child: RealizedTy }
    type TyTemplate         { includes: [concrete, abstract, literal, never, projection, special, frame],        child: Self }
    type RecordedTemplate   { includes: [concrete, abstract, literal, never, projection, special, frame, media], child: Self }
    type InferTy            { includes: [concrete, abstract, literal, never, typevar, projection, infer, error, special, generic_alias], child: interned(crate::interned::Ty), head: DefaultCompilerHead }

    satellite FunctionParamTy<N: Clone = TypeName> {
        pub name: Option<Name>,
        pub ty: Ty<N>,
        pub mode: FunctionParamMode,
    } methods {
        pub fn required(name: Option<Name>, ty: Ty<N>) -> Self {
            Self {
                name,
                ty,
                mode: FunctionParamMode::Required,
            }
        }

        pub fn optional(name: Option<Name>, ty: Ty<N>) -> Self {
            Self {
                name,
                ty,
                mode: FunctionParamMode::Optional,
            }
        }

        pub fn is_required(&self) -> bool {
            matches!(self.mode, FunctionParamMode::Required)
        }

        pub fn is_optional(&self) -> bool {
            matches!(self.mode, FunctionParamMode::Optional)
        }
    }

    satellite Interface<N: Clone = TypeName> {
        pub name: N,
        pub generics: Box<[Ty<N>]>,
        pub associated_types: Box<[(Name, Ty<N>)]>,
    } methods {
        pub fn new(
            name: N,
            generics: Box<[Ty<N>]>,
            mut associated_types: Box<[(Name, Ty<N>)]>,
        ) -> Self {
            associated_types.sort_by(|(a, _), (b, _)| a.cmp(b));
            Self {
                name,
                generics,
                associated_types,
            }
        }

        pub fn to_ty(&self) -> Ty<N> {
            Ty::Interface(
                self.name.clone(),
                self.generics.clone(),
                self.associated_types.clone(),
            )
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, borsh::BorshSerialize, borsh::BorshDeserialize)]
    #[borsh(use_discriminant = true)]
    pub enum Ty<N: Clone = TypeName> {
        #[axis(concrete)]
        Int = 0,
        #[axis(concrete)]
        Bigint = 1,
        #[axis(concrete)]
        Float = 2,
        #[axis(concrete)]
        String = 3,
        #[axis(concrete)]
        Bool = 4,
        #[axis(concrete)]
        Null = 5,
        #[axis(concrete)]
        Uint8Array = 6,
        #[axis(media)]
        Media(MediaKind) = 7,
        #[axis(literal)]
        Literal(Literal, Freshness) = 8,
        #[axis(concrete)]
        Class(N, Box<[Ty<N>]>) = 9,
        #[axis(abstract)]
        Interface(N, Box<[Ty<N>]>, Box<[(Name, Ty<N>)]>) = 10,
        #[axis(concrete)]
        Enum(N) = 11,
        #[axis(literal)]
        EnumVariant(N, Name) = 12,
        #[axis(concrete)]
        List(Box<Ty<N>>) = 13,
        #[axis(concrete)]
        Map {
            key: Box<Ty<N>>,
            value: Box<Ty<N>>,
        } = 14,
        #[axis(abstract)]
        Union(Box<[Ty<N>]>) = 15,

        #[axis(concrete)]
        Function {
            params: Box<[FunctionParamTy<N>]>,
            ret: Box<Ty<N>>,
            throws: Box<Ty<N>>,
        } = 16,
        #[axis(concrete)]
        Future(Box<Ty<N>>, Box<Ty<N>>) = 17,
        #[axis(concrete)]
        Type = 19,
        #[axis(concrete)]
        Resource = 20,
        #[axis(concrete)]
        PromptAst = 21,

        #[axis(special)]
        TypeAlias(N) = 24,
        #[axis(typevar)]
        TypeVar(ParamTy) = 25,
        #[axis(projection)]
        AssociatedTypeProjection {
            base: Box<Ty<N>>,
            interface: Box<Interface<N>>,
            member: Name,
        } = 26,
        #[axis(abstract)]
        Unknown = 27,
        #[axis(never)]
        Never = 28,

        #[axis(error)]
        Error = 30,
        #[axis(lower)]
        Infer = 33,

        #[axis(frame)]
        TypeArgRef(u32) = 34,

        #[axis(infer)]
        InferVar {
            var: crate::interned::InferVar,
        } = 37,
        #[axis(concrete)]
        Tuple(Box<[Ty<N>]>) = 38,
        #[axis(generic_alias)]
        GenericTypeAlias(N, Box<[Ty<N>]>) = 39,
    }
}

#[cfg(test)]
mod tests {
    use borsh::BorshDeserialize;

    use crate::{
        CodegenTy, ConcreteRealizedTy, ConcreteTy, FunctionParamTy, LoweringTy, MediaKind, Name,
        NotRealizedTy, NotRuntimeTy, NotTy, RealizedTy, RuntimeTy, Ty, TyTemplate, TypeName,
    };

    fn qtn(s: &str) -> TypeName {
        TypeName::local(Name::new(s))
    }

    fn deep_concrete() -> Ty<TypeName> {
        Ty::Map {
            key: Box::new(Ty::String),
            value: Box::new(Ty::Function {
                params: Box::new([
                    FunctionParamTy::required(Some(Name::new("x")), Ty::Int),
                    FunctionParamTy::optional(Some(Name::new("y")), Ty::List(Box::new(Ty::Bool))),
                ]),
                ret: Box::new(Ty::Interface(
                    qtn("Iterator"),
                    Box::new([Ty::Union(Box::new([Ty::Int, Ty::Null]))]),
                    Box::new([(Name::new("Item"), Ty::String)]),
                )),
                throws: Box::new(Ty::Never),
            }),
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
    struct Branded<'p>(u32, std::marker::PhantomData<&'p u8>);

    fn brand<'p>(_epoch: &'p u8, id: u32) -> Branded<'p> {
        Branded(id, std::marker::PhantomData)
    }

    #[test]
    fn conversions_hold_at_a_head_carrying_a_lifetime() {
        let epoch = 0u8;
        let t: Ty<Branded<'_>> = Ty::Map {
            key: Box::new(Ty::Class(brand(&epoch, 7), Box::new([Ty::Int]))),
            value: Box::new(Ty::List(Box::new(Ty::Enum(brand(&epoch, 9))))),
        };

        let rt = RuntimeTy::<Branded<'_>>::try_from(&t).unwrap();
        let rz = RealizedTy::<Branded<'_>>::try_from(&t).unwrap();
        assert_eq!(Ty::from(&rt), t);
        assert_eq!(Ty::from(rt.clone()), t);
        assert_eq!(rt.as_ty(), &t);
        assert_eq!(rz.as_runtime_ty(), &rt);
        assert_eq!(<&RealizedTy<Branded<'_>>>::try_from(&t), Ok(&rz));

        let ct = ConcreteTy::<Branded<'_>>::try_from(&rt).unwrap();
        assert_eq!(RuntimeTy::from(&ct), rt);
        assert_eq!(Ty::from(&ct), t);
    }

    type Interned = Ty<u32>;

    #[test]
    fn conversions_hold_at_a_non_default_head() {
        let t: Interned = Ty::Map {
            key: Box::new(Ty::Class(7, Box::new([Ty::Int]))),
            value: Box::new(Ty::Function {
                params: Box::new([FunctionParamTy::required(Some(Name::new("x")), Ty::Enum(9))]),
                ret: Box::new(Ty::Interface(
                    11,
                    Box::new([Ty::Bool]),
                    Box::new([(Name::new("Item"), Ty::String)]),
                )),
                throws: Box::new(Ty::Never),
            }),
        };

        let rt = RuntimeTy::<u32>::try_from(&t).unwrap();
        let rz = RealizedTy::<u32>::try_from(&t).unwrap();
        assert_eq!(Ty::from(&rt), t);
        assert_eq!(Ty::from(rt.clone()), t);
        assert_eq!(rt.as_ty(), &t);
        assert_eq!(rz.as_runtime_ty(), &rt);
        assert_eq!(<&RealizedTy<u32>>::try_from(&t), Ok(&rz));

        let ct = ConcreteTy::<u32>::try_from(&rt).unwrap();
        assert_eq!(RuntimeTy::from(&ct), rt);
        assert_eq!(Ty::from(&ct), t);

        let bad: Interned = Ty::List(Box::new(Ty::Error));
        assert_eq!(
            RuntimeTy::<u32>::try_from(&bad),
            Err(NotRuntimeTy { variant: "Error" })
        );

        assert_eq!(
            Ty::<u32>::try_from_slice(&borsh::to_vec(&t).unwrap()).unwrap(),
            t
        );
    }

    #[test]
    fn visit_heads_reaches_every_head() {
        let t: Interned = Ty::Map {
            key: Box::new(Ty::Class(1, Box::new([Ty::Enum(2)]))),
            value: Box::new(Ty::Function {
                params: Box::new([FunctionParamTy::required(
                    Some(Name::new("x")),
                    Ty::EnumVariant(3, Name::new("V")),
                )]),
                ret: Box::new(Ty::Interface(
                    4,
                    Box::new([Ty::TypeAlias(5)]),
                    Box::new([(Name::new("Item"), Ty::Class(6, Box::new([])))]),
                )),
                throws: Box::new(Ty::Never),
            }),
        };

        let mut seen = Vec::new();
        t.visit_heads(&mut |head| seen.push(*head));
        assert_eq!(seen, vec![1, 2, 3, 4, 5, 6]);

        let mut forwarded = t.clone();
        forwarded.visit_heads_mut(&mut |head| *head += 100);
        let mut seen_after = Vec::new();
        forwarded.visit_heads(&mut |head| seen_after.push(*head));
        assert_eq!(seen_after, vec![101, 102, 103, 104, 105, 106]);

        let leaf: Interned = Ty::List(Box::new(Ty::Int));
        let mut none = Vec::new();
        leaf.visit_heads(&mut |head| none.push(*head));
        assert!(none.is_empty());
    }

    #[test]
    fn map_heads_rebuilds_at_a_new_head() {
        let t: Interned = Ty::AssociatedTypeProjection {
            base: Box::new(Ty::Function {
                params: Box::new([FunctionParamTy::required(
                    Some(Name::new("x")),
                    Ty::Class(1, Box::new([Ty::Enum(2)])),
                )]),
                ret: Box::new(Ty::Null),
                throws: Box::new(Ty::Never),
            }),
            interface: Box::new(crate::Interface::new(
                3,
                Box::new([Ty::TypeAlias(4)]),
                Box::new([(Name::new("Item"), Ty::EnumVariant(5, Name::new("V")))]),
            )),
            member: Name::new("Out"),
        };

        let renamed: Ty<String> = t.map_heads(&mut |head| format!("h{head}"));
        let mut seen = Vec::new();
        renamed.visit_heads(&mut |head| seen.push(head.clone()));
        assert_eq!(seen, ["h1", "h2", "h3", "h4", "h5"]);

        let back: Interned = renamed.map_heads(&mut |head| head[1..].parse().unwrap());
        assert_eq!(back, t);

        let rejected: Result<Ty<String>, u32> = t.try_map_heads(&mut |head| match head {
            3 => Err(*head),
            _ => Ok(format!("h{head}")),
        });
        assert_eq!(rejected, Err(3));
    }

    #[test]
    fn child_walkers_reach_every_nested_type() {
        let t: Interned = Ty::AssociatedTypeProjection {
            base: Box::new(Ty::Function {
                params: Box::new([FunctionParamTy::required(
                    Some(Name::new("x")),
                    Ty::Class(1, Box::new([Ty::Enum(2)])),
                )]),
                ret: Box::new(Ty::Null),
                throws: Box::new(Ty::Never),
            }),
            interface: Box::new(crate::Interface::new(
                3,
                Box::new([Ty::TypeAlias(4)]),
                Box::new([(Name::new("Item"), Ty::EnumVariant(5, Name::new("V")))]),
            )),
            member: Name::new("Out"),
        };

        let mut direct = Vec::new();
        t.visit_children(&mut |child| direct.push(child.clone()));
        assert_eq!(direct.len(), 3);
        assert!(matches!(direct[0], Ty::Function { .. }));
        assert_eq!(direct[1], Ty::TypeAlias(4));
        assert_eq!(direct[2], Ty::EnumVariant(5, Name::new("V")));

        assert_eq!(t.map_children(&mut Clone::clone), t);

        fn never_to_unknown(ty: &Interned) -> Interned {
            match ty {
                Ty::Never => Ty::Unknown,
                other => other.map_children(&mut never_to_unknown),
            }
        }
        let rewritten = never_to_unknown(&t);
        let Ty::AssociatedTypeProjection { base, .. } = &rewritten else {
            panic!("shape changed");
        };
        let Ty::Function { params, throws, .. } = &**base else {
            panic!("shape changed");
        };
        assert_eq!(**throws, Ty::Unknown);
        assert_eq!(params[0].name, Some(Name::new("x")));

        let mut none = Vec::new();
        Ty::<u32>::Literal(crate::Literal::Int(1), crate::Freshness::Regular)
            .visit_children(&mut |child| none.push(child.clone()));
        assert!(none.is_empty());
    }

    fn with_typevar() -> Ty<TypeName> {
        Ty::List(Box::new(Ty::type_var("T")))
    }

    #[test]
    fn conversion_matrix_round_trips() {
        let t = deep_concrete();
        let rt = RuntimeTy::try_from(&t).unwrap();
        let cg = CodegenTy::from(&RealizedTy::try_from(&t).unwrap());
        let rz = RealizedTy::try_from(&t).unwrap();
        let ct = ConcreteTy::try_from(&rt).unwrap();
        let crz = ConcreteRealizedTy::try_from(&rz).unwrap();

        assert_eq!(Ty::from(&rt), t);
        assert_eq!(Ty::from(rt.clone()), t);
        assert_eq!(RealizedTy::try_from(&cg).unwrap(), rz);
        assert_eq!(Ty::from(&rz), t);
        assert_eq!(RuntimeTy::from(&rz), rt);
        assert_eq!(RuntimeTy::from(rz.clone()), rt);

        assert_eq!(RuntimeTy::from(&ct), rt);
        assert_eq!(RuntimeTy::from(ct.clone()), rt);
        assert_eq!(Ty::from(&ct), t);

        assert_eq!(RealizedTy::from(&crz), rz);
        assert_eq!(ConcreteTy::from(&crz), ct);
        assert_eq!(ConcreteTy::from(crz.clone()), ct);
        assert_eq!(RuntimeTy::from(&crz), rt);
        assert_eq!(Ty::from(&crz), t);

        assert_eq!(ConcreteTy::try_from(&t).unwrap(), ct);
        assert_eq!(ConcreteRealizedTy::try_from(&rt).unwrap(), crz);
        assert_eq!(ConcreteRealizedTy::try_from(&ct).unwrap(), crz);
        assert_eq!(ConcreteRealizedTy::try_from(&t).unwrap(), crz);
    }

    #[test]
    fn finalized_ty_rejects_holes() {
        let t = deep_concrete();
        let lt = LoweringTy::from(&t);
        assert_eq!(t.as_lowering_ty(), &lt);
        assert_eq!(Ty::try_from(&lt).unwrap(), t);

        let open: LoweringTy<TypeName> = LoweringTy::List(Box::new(LoweringTy::Infer));
        assert_eq!(Ty::try_from(&open), Err(NotTy { variant: "Infer" }));
        let errored: LoweringTy<TypeName> = LoweringTy::List(Box::new(LoweringTy::Error));
        assert!(Ty::try_from(&errored).is_ok());
    }

    #[test]
    fn realized_rejects_type_variables() {
        let t = with_typevar();
        assert!(RuntimeTy::try_from(&t).is_ok());
        assert_eq!(
            RealizedTy::try_from(&t),
            Err(NotRealizedTy { variant: "TypeVar" })
        );
    }

    #[test]
    fn codegen_media_reads_as_what_it_names() {
        let codegen = CodegenTy::List(Box::new(CodegenTy::Media(MediaKind::Image)));
        assert_eq!(codegen.to_string(), "image[]");
        assert_eq!(
            RuntimeTy::from(&codegen),
            RuntimeTy::List(Box::new(RuntimeTy::Class(
                TypeName::from_dotted_path("baml.media.Image"),
                Box::new([])
            )))
        );
        assert_eq!(
            RuntimeTy::from(&CodegenTy::Media(MediaKind::Generic)),
            RuntimeTy::Interface(
                TypeName::from_dotted_path(MediaKind::INTERFACE_NAME),
                Box::new([]),
                Box::new([])
            )
        );
    }

    #[test]
    fn borsh_round_trips() {
        let t = deep_concrete();
        let rt = RuntimeTy::try_from(&t).unwrap();
        let cg = CodegenTy::from(&RealizedTy::try_from(&t).unwrap());
        let rz = RealizedTy::try_from(&t).unwrap();
        let ct = ConcreteTy::try_from(&rt).unwrap();
        let crz = ConcreteRealizedTy::try_from(&rz).unwrap();

        assert_eq!(Ty::try_from_slice(&borsh::to_vec(&t).unwrap()).unwrap(), t);
        assert_eq!(
            RuntimeTy::try_from_slice(&borsh::to_vec(&rt).unwrap()).unwrap(),
            rt
        );
        assert_eq!(
            CodegenTy::try_from_slice(&borsh::to_vec(&cg).unwrap()).unwrap(),
            cg
        );
        assert_eq!(
            RealizedTy::try_from_slice(&borsh::to_vec(&rz).unwrap()).unwrap(),
            rz
        );
        assert_eq!(
            ConcreteTy::try_from_slice(&borsh::to_vec(&ct).unwrap()).unwrap(),
            ct
        );
        assert_eq!(
            ConcreteRealizedTy::try_from_slice(&borsh::to_vec(&crz).unwrap()).unwrap(),
            crz
        );
    }

    fn tag<T: borsh::BorshSerialize>(value: T) -> u8 {
        borsh::to_vec(&value).unwrap()[0]
    }

    #[test]
    fn borsh_uses_explicit_discriminants() {
        assert_eq!(tag::<Ty<TypeName>>(Ty::Int), 0);
        assert_eq!(
            tag::<CodegenTy<TypeName>>(CodegenTy::Media(MediaKind::Image)),
            7
        );
        let media = borsh::to_vec(&CodegenTy::<TypeName>::Media(MediaKind::Image)).unwrap();
        assert!(RuntimeTy::<TypeName>::try_from_slice(&media).is_err());
        assert_eq!(tag::<Ty<TypeName>>(Ty::List(Box::new(Ty::Bool))), 13);
        assert_eq!(tag::<Ty<TypeName>>(Ty::Type), 19);
        assert_eq!(tag::<LoweringTy<TypeName>>(LoweringTy::Infer), 33);
        assert_eq!(
            tag::<RuntimeTy<TypeName>>(RuntimeTy::TypeAlias(qtn("Alias"))),
            24
        );
        assert_eq!(tag::<RealizedTy<TypeName>>(RealizedTy::Unknown), 27);
        assert_eq!(
            tag::<TyTemplate<TypeName>>(TyTemplate::TypeAlias(qtn("Alias"))),
            24
        );
        assert_eq!(tag::<TyTemplate<TypeName>>(TyTemplate::TypeArgRef(0)), 34);
        assert_eq!(tag::<ConcreteTy<TypeName>>(ConcreteTy::Never), 28);
    }

    #[test]
    fn borsh_writes_these_bytes() {
        let tree: RuntimeTy<u32> = RuntimeTy::Function {
            params: Box::new([crate::RuntimeFunctionParamTy::optional(
                Some(Name::new("x")),
                RuntimeTy::List(Box::new(RuntimeTy::Int)),
            )]),
            ret: Box::new(RuntimeTy::Interface(
                7,
                Box::new([RuntimeTy::Enum(8)]),
                Box::new([(Name::new("Item"), RuntimeTy::String)]),
            )),
            throws: Box::new(RuntimeTy::Never),
        };
        assert_eq!(
            borsh::to_vec(&tree).unwrap(),
            [
                16,
                1, 0, 0, 0,
                1, 1, 0, 0, 0, b'x',
                13, 0,
                1,
                10, 7, 0, 0, 0,
                1, 0, 0, 0, 11, 8, 0, 0, 0,
                1, 0, 0, 0,
                4, 0, 0, 0, b'I', b't', b'e', b'm', 3,
                28,
            ]
        );
    }

    fn in_memory_tag<T>(v: &T) -> u8 {
        unsafe { *(v as *const T as *const u8) }
    }

    #[test]
    fn in_memory_discriminants_are_consistent_across_members() {
        assert_eq!(in_memory_tag::<Ty<TypeName>>(&Ty::Unknown), 27);
        assert_eq!(
            in_memory_tag::<RuntimeTy<TypeName>>(&RuntimeTy::Unknown),
            27
        );
        assert_eq!(
            in_memory_tag::<CodegenTy<TypeName>>(&CodegenTy::Unknown),
            27
        );
        assert_eq!(
            in_memory_tag::<RealizedTy<TypeName>>(&RealizedTy::Unknown),
            27
        );
        assert_eq!(in_memory_tag::<Ty<TypeName>>(&Ty::Never), 28);
        assert_eq!(in_memory_tag::<CodegenTy<TypeName>>(&CodegenTy::Never), 28);
        assert_eq!(
            in_memory_tag::<RealizedTy<TypeName>>(&RealizedTy::Never),
            28
        );
        assert_eq!(in_memory_tag::<Ty<TypeName>>(&Ty::Int), 0);
        assert_eq!(in_memory_tag::<CodegenTy<TypeName>>(&CodegenTy::Int), 0);
        assert_eq!(in_memory_tag::<ConcreteTy<TypeName>>(&ConcreteTy::Int), 0);
        assert_eq!(
            in_memory_tag::<ConcreteRealizedTy<TypeName>>(&ConcreteRealizedTy::Int),
            0
        );
        assert_eq!(
            in_memory_tag::<TyTemplate<TypeName>>(&TyTemplate::TypeArgRef(0)),
            34
        );
    }

    #[test]
    fn borrowed_upcast_matches_owned_widening() {
        let t = deep_concrete();
        let rt = RuntimeTy::try_from(&t).unwrap();
        let cg = CodegenTy::from(&RealizedTy::try_from(&t).unwrap());
        let rz = RealizedTy::try_from(&t).unwrap();

        assert_eq!(rt.as_ty(), &t);
        assert_eq!(rz.as_ty(), &t);
        assert_eq!(rz.as_codegen_ty(), &cg);
        assert_eq!(rz.as_runtime_ty(), &rt);

        assert_eq!(rt.as_ty(), &Ty::from(rt.clone()));
        assert_eq!(rz.as_runtime_ty(), &RuntimeTy::from(rz.clone()));
    }

    #[test]
    fn downcast_validates_then_reinterprets() {
        let t = deep_concrete();
        let rt = RuntimeTy::try_from(&t).unwrap();
        let cg = CodegenTy::from(&RealizedTy::try_from(&t).unwrap());
        let rz = RealizedTy::try_from(&t).unwrap();

        assert_eq!(<&RuntimeTy<TypeName>>::try_from(&t), Ok(&rt));
        assert_eq!(<&RealizedTy<TypeName>>::try_from(&cg), Ok(&rz));
        assert_eq!(<&RealizedTy<TypeName>>::try_from(&t), Ok(&rz));
        assert_eq!(<&RealizedTy<TypeName>>::try_from(&rt), Ok(&rz));

        assert_eq!(RuntimeTy::try_from(t.clone()).unwrap(), rt);
        assert_eq!(RealizedTy::try_from(t.clone()).unwrap(), rz);
        assert_eq!(RealizedTy::try_from(rt.clone()).unwrap(), rz);
    }

    #[test]
    fn downcast_rejects_unrepresentable_at_depth() {
        let tv = with_typevar();
        let tv_rt = <&RuntimeTy<TypeName>>::try_from(&tv).unwrap();
        assert_eq!(
            <&RealizedTy<TypeName>>::try_from(&tv),
            Err(NotRealizedTy { variant: "TypeVar" })
        );
        assert_eq!(
            <&RealizedTy<TypeName>>::try_from(tv_rt),
            Err(NotRealizedTy { variant: "TypeVar" })
        );

        let bad = Ty::Map {
            key: Box::new(Ty::String),
            value: Box::new(Ty::List(Box::new(Ty::Error))),
        };
        assert_eq!(
            <&RuntimeTy<TypeName>>::try_from(&bad),
            Err(NotRuntimeTy { variant: "Error" })
        );
        assert_eq!(
            <&RealizedTy<TypeName>>::try_from(&bad),
            Err(NotRealizedTy { variant: "Error" })
        );
        assert_eq!(
            RuntimeTy::try_from(bad),
            Err(NotRuntimeTy { variant: "Error" })
        );
    }

    enum Shared {}

    #[expect(unsafe_code)]
    unsafe impl crate::RefLike for Shared {
        type One<T> = std::rc::Rc<T>;
        type Many<T> = std::rc::Rc<[T]>;
    }

    #[expect(unsafe_code)]
    unsafe impl crate::CloneRef for Shared {
        fn clone_one<T: Clone>(one: &std::rc::Rc<T>) -> std::rc::Rc<T> {
            std::rc::Rc::clone(one)
        }

        fn clone_many<T: Clone>(many: &std::rc::Rc<[T]>) -> std::rc::Rc<[T]> {
            std::rc::Rc::clone(many)
        }
    }

    #[expect(unsafe_code)]
    unsafe impl crate::ReadRef for Shared {
        fn one<T>(one: &std::rc::Rc<T>) -> &T {
            one
        }

        fn many<T>(many: &std::rc::Rc<[T]>) -> &[T] {
            many
        }
    }

    type SharedTy = crate::TyIn<TypeName, Shared>;
    type SharedParam = crate::FunctionParamTyIn<TypeName, Shared>;

    fn deep_shared() -> SharedTy {
        use std::rc::Rc;

        use crate::FunctionParamMode;

        SharedTy::Map {
            key: Rc::new(SharedTy::String),
            value: Rc::new(SharedTy::Function {
                params: Rc::new([
                    SharedParam {
                        name: Some(Name::new("x")),
                        ty: SharedTy::Int,
                        mode: FunctionParamMode::Required,
                    },
                    SharedParam {
                        name: Some(Name::new("y")),
                        ty: SharedTy::List(Rc::new(SharedTy::Bool)),
                        mode: FunctionParamMode::Optional,
                    },
                ]),
                ret: Rc::new(SharedTy::Interface(
                    qtn("Iterator"),
                    Rc::new([SharedTy::Union(Rc::new([SharedTy::Int, SharedTy::Null]))]),
                    Rc::new([(Name::new("Item"), SharedTy::String)]),
                )),
                throws: Rc::new(SharedTy::Never),
            }),
        }
    }

    #[test]
    fn a_node_over_another_family_reads_as_the_boxed_tree() {
        use std::hash::{BuildHasher, RandomState};

        let boxed = deep_concrete();
        let shared = deep_shared();

        assert_eq!(format!("{shared:?}"), format!("{boxed:?}"));
        let hasher = RandomState::new();
        assert_eq!(hasher.hash_one(&shared), hasher.hash_one(&boxed));

        let copy = shared.clone();
        assert_eq!(copy, shared);
        let (SharedTy::Map { value: a, .. }, SharedTy::Map { value: b, .. }) = (&shared, &copy)
        else {
            unreachable!("both are the map built above")
        };
        assert!(std::rc::Rc::ptr_eq(a, b));

        let mut shared_heads = Vec::new();
        shared.visit_heads(&mut |head| shared_heads.push(head.clone()));
        let mut boxed_heads = Vec::new();
        boxed.visit_heads(&mut |head| boxed_heads.push(head.clone()));
        assert_eq!(shared_heads, boxed_heads);
        let mut shared_children = Vec::new();
        shared.visit_children(&mut |child| shared_children.push(format!("{child:?}")));
        let mut boxed_children = Vec::new();
        boxed.visit_children(&mut |child| boxed_children.push(format!("{child:?}")));
        assert_eq!(shared_children, boxed_children);

        assert_eq!(shared.map_heads(&mut TypeName::clone), boxed);

        let realized = <&crate::RealizedTyIn<TypeName, Shared>>::try_from(&shared)
            .unwrap_or_else(|not| unreachable!("the tree is realized: {not}"));
        assert_eq!(realized.as_ty(), &shared);
        let with_error: SharedTy = SharedTy::List(std::rc::Rc::new(SharedTy::Error));
        assert_eq!(
            <&crate::RealizedTyIn<TypeName, Shared>>::try_from(&with_error),
            Err(NotRealizedTy { variant: "Error" })
        );

        let shared_list: SharedTy = SharedTy::List(std::rc::Rc::new(SharedTy::Int));
        let boxed_list: Ty<TypeName> = Ty::List(Box::new(Ty::Int));
        assert_eq!(shared_list.cmp(&shared), boxed_list.cmp(&boxed));
        assert_eq!(shared.cmp(&shared_list), boxed.cmp(&boxed_list));
        assert_eq!(
            shared_list.partial_cmp(&shared),
            boxed_list.partial_cmp(&boxed)
        );
        let longer: SharedTy = SharedTy::List(std::rc::Rc::new(SharedTy::List(std::rc::Rc::new(
            SharedTy::Int,
        ))));
        assert!(shared_list < longer);
        assert_ne!(shared_list, longer);
    }
}
