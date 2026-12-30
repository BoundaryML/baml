//! Inherent impls and regression tests for [`RealizedTy`], the deep subset of
//! [`Ty`] with no type variables at any depth.
//!
//! [`RealizedTy`] and its conversions are generated in [`crate::family`] by the
//! `ty_family!` macro; this module holds its hand-written behaviour, mirroring
//! [`crate::runtime_ty`]. The tests pin the narrowing contract — `RealizedTy`
//! deeply excludes the `typevar`-axis variants (`TypeVar`,
//! `AssociatedTypeProjection`) and rejects them by name.

use crate::RealizedTy;

// Head-agnostic: none of these mention a nominal head, so they are defined for
// every head representation rather than only the compiler's. A bare
// `RealizedTy::int()` still means `RealizedTy<TypeName>` — a type path uses the
// parameter's default — so the runtime spells its own instantiation explicitly.
impl<N: Clone> RealizedTy<N> {
    // --- Primitive constructors ---

    /// `int` with default attributes.
    pub fn int() -> Self {
        RealizedTy::Int
    }

    /// `string` with default attributes.
    pub fn string() -> Self {
        RealizedTy::String
    }

    /// `null` with default attributes.
    pub fn null() -> Self {
        RealizedTy::Null
    }

    /// `unknown` (the top type) with default attributes.
    pub fn unknown() -> Self {
        RealizedTy::Unknown
    }

    /// `never` (the bottom type) with default attributes. The error type of a
    /// future whose body statically cannot throw.
    pub fn never() -> Self {
        RealizedTy::Never
    }

    // --- Compound constructors ---

    /// `T[]` (list) with default attributes.
    pub fn list(inner: RealizedTy<N>) -> Self {
        RealizedTy::List(Box::new(inner))
    }

    /// The tuple of `elements`. A tuple of nothing is the unit type, so there
    /// is no zero-slot tuple type: a type whose arity is only known at run
    /// time is built here.
    pub fn tuple(elements: Box<[RealizedTy<N>]>) -> Self {
        if elements.is_empty() {
            RealizedTy::null()
        } else {
            RealizedTy::Tuple(elements)
        }
    }

    /// `T | null`, flattened into an existing union and idempotent, as
    /// [`crate::RuntimeTy::optional`].
    pub fn optional(inner: RealizedTy<N>) -> Self {
        match inner {
            RealizedTy::Union(members) => {
                if members.iter().any(RealizedTy::is_null) {
                    RealizedTy::Union(members)
                } else {
                    let mut members = members.into_vec();
                    members.push(RealizedTy::null());
                    RealizedTy::Union(members.into())
                }
            }
            n @ RealizedTy::Null => n,
            other => RealizedTy::Union(Box::new([other, RealizedTy::null()])),
        }
    }

    /// True if this is exactly the `null` type.
    pub fn is_null(&self) -> bool {
        matches!(self, RealizedTy::Null)
    }

    /// True if this is a union that includes `null` — i.e. an optional type.
    /// Mirrors [`crate::RuntimeTy::is_nullable_union`].
    pub fn is_nullable_union(&self) -> bool {
        matches!(self, RealizedTy::Union(members) if members.iter().any(RealizedTy::is_null))
    }

    /// This type with its union, if it is one, spelled flat and without
    /// repeated members, first occurrences in place ([`crate::flat_union`]):
    /// `(int | null) | null` is `int | null`. Mirrors
    /// [`crate::RuntimeTy::flatten_union`].
    #[must_use]
    pub fn flatten_union(self) -> Self
    where
        N: PartialEq,
    {
        match self {
            RealizedTy::Union(members) => crate::flat_union(
                members,
                |ty| match ty {
                    RealizedTy::Union(members) => Ok(members),
                    ty => Err(ty),
                },
                RealizedTy::Never,
                RealizedTy::Union,
            ),
            ty => ty,
        }
    }

    /// Remove `null` from a nullable union, collapsing the result. Mirrors
    /// [`crate::RuntimeTy::strip_null`].
    pub fn strip_null(&self) -> RealizedTy<N> {
        match self {
            RealizedTy::Union(members) => {
                let non_null: Box<[RealizedTy<N>]> =
                    members.iter().filter(|m| !m.is_null()).cloned().collect();
                match non_null.len() {
                    0 => self.clone(),
                    1 => non_null
                        .into_iter()
                        .next()
                        .unwrap_or_else(|| unreachable!("len checked")),
                    _ => RealizedTy::Union(non_null),
                }
            }
            _ => self.clone(),
        }
    }
}

impl<N: Clone + crate::HeadDisplay> std::fmt::Display for RealizedTy<N> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Zero-cost borrowed upcast; rendering lives on `Ty`.
        std::fmt::Display::fmt(self.as_ty(), f)
    }
}

impl<N: Clone> crate::RecordedTy<N> {
    /// `string`.
    pub fn string() -> Self {
        crate::RecordedTy::String
    }

    /// `int`.
    pub fn int() -> Self {
        crate::RecordedTy::Int
    }

    /// `unknown`.
    pub fn unknown() -> Self {
        crate::RecordedTy::Unknown
    }

    /// `T[]`.
    pub fn list(inner: Self) -> Self {
        crate::RecordedTy::List(Box::new(inner))
    }

    /// `T | null`, as [`RealizedTy::optional`].
    pub fn optional(inner: Self) -> Self {
        match inner {
            crate::RecordedTy::Union(members) => {
                if members.iter().any(|m| matches!(m, crate::RecordedTy::Null)) {
                    crate::RecordedTy::Union(members)
                } else {
                    let mut members = members.into_vec();
                    members.push(crate::RecordedTy::Null);
                    crate::RecordedTy::Union(members.into())
                }
            }
            n @ crate::RecordedTy::Null => n,
            other => crate::RecordedTy::Union(Box::new([other, crate::RecordedTy::Null])),
        }
    }
}

/// Renders as the media kind (`image`) for a media type, else as the
/// realized type it is. A media leaf nested in a wider type renders by its
/// structure.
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

/// As [`crate::RecordedTy`]'s rendering, for a recorded field type.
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

    /// `Ty::<TypeName>::from(RealizedTy::try_from(&ty)) == ty` for a set of deeply nested
    /// runtime types.
    fn assert_round_trips(ty: Ty<TypeName>) {
        let runtime = RealizedTy::try_from(&ty)
            .unwrap_or_else(|e| panic!("expected a runtime type, got {e}"));
        assert_eq!(Ty::<TypeName>::from(runtime), ty);
    }

    /// `flatten_union` splices nested unions, drops repeats at their first
    /// occurrence, unwraps a single member, and leaves everything below a
    /// constructor alone.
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
        // list<Class<int>>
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
        // `AssociatedTypeProjection` is a type variable (the `typevar` axis), so
        // it has no realized form — the conversion rejects it at the top level.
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
