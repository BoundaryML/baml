use crate::RealizedTy;

impl<N: Clone + crate::HeadDisplay> std::fmt::Display for RealizedTy<N> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self.as_ty(), f)
    }
}

impl<N: Clone + crate::HeadDisplay + std::fmt::Debug> std::fmt::Display for crate::RecordedTy<N> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            crate::RecordedTy::Media(kind) => write!(f, "{kind}"),
            other => match RealizedTy::try_from(other.clone()) {
                Ok(realized) => realized.fmt(f),
                Err(_) => write!(f, "{other:?}"),
            },
        }
    }
}

impl<N: Clone + crate::HeadDisplay + std::fmt::Debug> std::fmt::Display
    for crate::RecordedTemplate<N>
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            crate::RecordedTemplate::Media(kind) => write!(f, "{kind}"),
            other => match crate::TyTemplate::try_from(other.clone()) {
                Ok(template) => template.fmt(f),
                Err(_) => write!(f, "{other:?}"),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{Interface, LoweringTy, Name, NotRealizedTy, RealizedTy, Ty, TypeName};

    fn qtn(name: &str) -> TypeName {
        TypeName::local(Name::new(name))
    }

    fn assert_round_trips(ty: Ty<TypeName>) {
        let runtime = RealizedTy::try_from(&ty)
            .unwrap_or_else(|e| panic!("expected a runtime type, got {e}"));
        assert_eq!(Ty::<TypeName>::from(runtime), ty);
    }

    #[test]
    fn flatten_union_keeps_first_occurrences_in_order() {
        type R = RealizedTy<TypeName>;
        let union = |members: Vec<R>| R::Union(members.into());

        assert_eq!(
            union(vec![union(vec![R::Int, R::Null]), R::Null]).flatten_union(),
            union(vec![R::Int, R::Null])
        );
        assert_eq!(
            union(vec![R::String, union(vec![R::Int, R::String]), R::Int]).flatten_union(),
            union(vec![R::String, R::Int])
        );
        assert_eq!(union(vec![R::Int, R::Int]).flatten_union(), R::Int);
        assert_eq!(union(vec![]).flatten_union(), R::Never);
        let nested = R::list(union(vec![R::Int, R::Int]));
        assert_eq!(nested.clone().flatten_union(), nested);
    }

    #[test]
    fn round_trip_nested_list_of_class() {
        let ty: Ty<TypeName> = Ty::<TypeName>::List(Box::new(Ty::<TypeName>::Class(
            qtn("Box"),
            Box::new([Ty::<TypeName>::Int {}]),
        )));
        assert_round_trips(ty);
    }

    #[test]
    fn round_trip_map() {
        let ty: Ty<TypeName> = Ty::<TypeName>::Map {
            key: Box::new(Ty::<TypeName>::String {}),
            value: Box::new(Ty::<TypeName>::List(Box::new(Ty::<TypeName>::Bool {}))),
        };
        assert_round_trips(ty);
    }

    #[test]
    fn round_trip_union() {
        let ty: Ty<TypeName> = Ty::<TypeName>::Union(Box::new([
            Ty::<TypeName>::Int {},
            Ty::<TypeName>::String {},
            Ty::<TypeName>::Null {},
        ]));
        assert_round_trips(ty);
    }

    #[test]
    fn round_trip_function() {
        let ty: Ty<TypeName> = Ty::<TypeName>::Function {
            params: Box::new([
                crate::FunctionParamTy::required(Some(Name::new("a")), Ty::<TypeName>::Int {}),
                crate::FunctionParamTy::optional(
                    Some(Name::new("b")),
                    Ty::<TypeName>::List(Box::new(Ty::<TypeName>::Float {})),
                ),
            ]),
            ret: Box::new(Ty::<TypeName>::Bool {}),
            throws: Box::new(Ty::<TypeName>::Never {}),
        };
        assert_round_trips(ty);
    }

    #[test]
    fn round_trip_interface_with_associated_bindings() {
        let ty: Ty<TypeName> = Ty::<TypeName>::Interface(
            qtn("Iterator"),
            Box::new([Ty::<TypeName>::Int {}]),
            Box::new([(Name::new("Item"), Ty::<TypeName>::String {})]),
        );
        assert_round_trips(ty);
    }

    #[test]
    fn associated_type_projection_is_not_realized() {
        let ty: Ty<TypeName> = Ty::<TypeName>::AssociatedTypeProjection {
            base: Box::new(Ty::<TypeName>::type_var("T")),
            interface: Box::new(Interface::<TypeName> {
                name: qtn("Iterator"),
                generics: Box::new([]),
                associated_types: Box::new([]),
            }),
            member: Name::new("Item"),
        };
        assert_eq!(
            RealizedTy::try_from(&ty),
            Err(NotRealizedTy {
                variant: "AssociatedTypeProjection"
            })
        );
    }

    #[test]
    fn nested_infer_in_list_blocks_conversion() {
        let ty: LoweringTy<TypeName> =
            LoweringTy::<TypeName>::List(Box::new(LoweringTy::<TypeName>::Infer {}));
        assert_eq!(
            RealizedTy::try_from(&ty),
            Err(NotRealizedTy { variant: "Infer" })
        );
    }

    #[test]
    fn nested_error_in_map_value_blocks_conversion() {
        let ty: Ty<TypeName> = Ty::<TypeName>::Map {
            key: Box::new(Ty::<TypeName>::String {}),
            value: Box::new(Ty::<TypeName>::Error {}),
        };
        assert_eq!(
            RealizedTy::try_from(&ty),
            Err(NotRealizedTy { variant: "Error" })
        );
    }

    #[test]
    fn nested_error_in_union_blocks_conversion() {
        let ty: Ty<TypeName> =
            Ty::<TypeName>::Union(Box::new([Ty::<TypeName>::Int {}, Ty::<TypeName>::Error {}]));
        assert_eq!(
            RealizedTy::try_from(&ty),
            Err(NotRealizedTy { variant: "Error" })
        );
    }

    #[test]
    fn nested_infer_in_function_ret_blocks_conversion() {
        let ty: LoweringTy<TypeName> = LoweringTy::<TypeName>::Function {
            params: Box::new([]),
            ret: Box::new(LoweringTy::<TypeName>::Infer {}),
            throws: Box::new(LoweringTy::<TypeName>::Never {}),
        };
        assert_eq!(
            RealizedTy::try_from(&ty),
            Err(NotRealizedTy { variant: "Infer" })
        );
    }
}
