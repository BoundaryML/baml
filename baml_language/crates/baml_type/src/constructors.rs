use crate::{LoweringTy, RealizedTy, RecordedTy, RuntimeTy, Ty, TyTemplate};

/// The constructors and union helpers the plain `ty_family!` members spell the
/// same way. Each member lists the ones it offers.
macro_rules! family_constructors {
    ($($member:ident: [$($name:ident),* $(,)?])*) => {
        $(impl<N: Clone> $member<N> {
            $(family_constructors!(@$name);)*
        })*
    };
    (@int) => { family_constructors!(@leaf int Int); };
    (@float) => { family_constructors!(@leaf float Float); };
    (@string) => { family_constructors!(@leaf string String); };
    (@bool) => { family_constructors!(@leaf bool Bool); };
    (@null) => { family_constructors!(@leaf null Null); };
    (@uint8array) => { family_constructors!(@leaf uint8array Uint8Array); };
    (@resource) => { family_constructors!(@leaf resource Resource); };
    (@prompt_ast) => { family_constructors!(@leaf prompt_ast PromptAst); };
    (@type_type) => { family_constructors!(@leaf type_type Type); };
    (@unknown) => { family_constructors!(@leaf unknown Unknown); };
    (@never) => { family_constructors!(@leaf never Never); };
    (@error) => { family_constructors!(@leaf error Error); };
    (@infer) => { family_constructors!(@leaf infer Infer); };
    (@leaf $name:ident $variant:ident) => {
        pub fn $name() -> Self {
            Self::$variant
        }
    };
    (@list) => {
        pub fn list(inner: Self) -> Self {
            Self::List(Box::new(inner))
        }
    };
    (@map) => {
        pub fn map(key: Self, value: Self) -> Self {
            Self::Map {
                key: Box::new(key),
                value: Box::new(value),
            }
        }
    };
    (@union) => {
        pub fn union(members: impl IntoIterator<Item = Self>) -> Self {
            Self::Union(members.into_iter().collect())
        }
    };
    (@optional) => {
        pub fn optional(inner: Self) -> Self {
            match inner {
                Self::Union(members) if members.iter().any(|m| matches!(m, Self::Null)) => {
                    Self::Union(members)
                }
                Self::Union(members) => {
                    let mut members = members.into_vec();
                    members.push(Self::Null);
                    Self::Union(members.into())
                }
                Self::Null => Self::Null,
                other => Self::Union(Box::new([other, Self::Null])),
            }
        }
    };
    (@is_null) => {
        pub fn is_null(&self) -> bool {
            matches!(self, Self::Null)
        }
    };
    (@strip_null) => {
        #[must_use]
        pub fn strip_null(&self) -> Self {
            let Self::Union(members) = self else {
                return self.clone();
            };
            let mut non_null: Vec<Self> =
                members.iter().filter(|m| !m.is_null()).cloned().collect();
            match non_null.len() {
                0 => self.clone(),
                1 => non_null.remove(0),
                _ => Self::Union(non_null.into()),
            }
        }
    };
    (@flatten_union) => {
        #[must_use]
        pub fn flatten_union(self) -> Self
        where
            N: PartialEq,
        {
            match self {
                Self::Union(members) => crate::flat_union(
                    members,
                    |ty| match ty {
                        Self::Union(members) => Ok(members),
                        ty => Err(ty),
                    },
                    Self::Never,
                    Self::Union,
                ),
                ty => ty,
            }
        }
    };
}

family_constructors! {
    Ty: [
        int, float, string, bool, null, uint8array, resource, prompt_ast, type_type, unknown,
        never, error, list, union, optional, is_null, strip_null, flatten_union,
    ]
    LoweringTy: [
        int, float, string, bool, null, never, error, infer, list, union, optional, is_null,
    ]
    RuntimeTy: [
        int, string, null, uint8array, type_type, unknown, list, map, union, optional, is_null,
        strip_null, flatten_union,
    ]
    RealizedTy: [int, string, null, unknown, list, optional, is_null, flatten_union]
    RecordedTy: [int, string, unknown, list, optional]
    TyTemplate: [list, map, union, optional]
}
