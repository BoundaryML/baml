use std::collections::{HashMap, HashSet};

use crate::{
    DefaultCompilerHead, Freshness, Head, Interface, Name, NotRuntimeTy, RuntimeFunctionParamTy,
    RuntimeInterface, RuntimeTy, Ty, TypeName,
};

impl<N: Clone> RuntimeTy<N> {
    pub fn int() -> Self {
        RuntimeTy::Int
    }

    pub fn string() -> Self {
        RuntimeTy::String
    }

    pub fn null() -> Self {
        RuntimeTy::Null
    }

    pub fn uint8array() -> Self {
        RuntimeTy::Uint8Array
    }

    pub fn list(inner: RuntimeTy<N>) -> Self {
        RuntimeTy::List(Box::new(inner))
    }

    pub fn map(key: RuntimeTy<N>, value: RuntimeTy<N>) -> Self {
        RuntimeTy::Map {
            key: Box::new(key),
            value: Box::new(value),
        }
    }

    pub fn union(members: impl IntoIterator<Item = RuntimeTy<N>>) -> Self {
        RuntimeTy::Union(members.into_iter().collect())
    }

    pub fn optional(inner: RuntimeTy<N>) -> Self {
        match inner {
            RuntimeTy::Union(members) => {
                if members.iter().any(RuntimeTy::is_null) {
                    RuntimeTy::Union(members)
                } else {
                    let mut members = members.into_vec();
                    members.push(RuntimeTy::null());
                    RuntimeTy::Union(members.into())
                }
            }
            n @ RuntimeTy::Null => n,
            other => RuntimeTy::Union(Box::new([other, RuntimeTy::null()])),
        }
    }

    pub fn unknown() -> Self {
        RuntimeTy::Unknown
    }

    pub fn type_type() -> Self {
        RuntimeTy::Type
    }

    pub fn is_null(&self) -> bool {
        matches!(self, RuntimeTy::Null)
    }

    /// True if this is the unit type — a type whose only value is `null`,
    /// spelled `null` or `void`. A unit-returning function carries no
    /// information in its result, which is what a consumer that elides the
    /// result (a CLI's stdout) keys on. A type that merely *admits* the unit
    /// value (`int?`) is not unit; one that admits nothing else is, however it
    /// is spelled (`null | null`, `never | null`). Tuples are distinct values,
    /// including the empty tuple and tuples containing only `null`.
    ///
    /// Decided structurally, which is exact for a runtime type: non-recursive
    /// aliases are already expanded, and a recursive alias always reaches a
    /// list or map (E0068), so it admits an empty container and is never unit.
    pub fn is_unit(&self) -> bool {
        match self {
            RuntimeTy::Null => true,
            RuntimeTy::Union(members) => {
                members.iter().any(RuntimeTy::is_unit)
                    && members
                        .iter()
                        .all(|member| member.is_unit() || member.is_uninhabited())
            }
            RuntimeTy::Never => false,
            RuntimeTy::Int
            | RuntimeTy::Bigint
            | RuntimeTy::Float
            | RuntimeTy::String
            | RuntimeTy::Bool
            | RuntimeTy::Uint8Array
            | RuntimeTy::Literal(..)
            | RuntimeTy::Class(..)
            | RuntimeTy::Interface(..)
            | RuntimeTy::Enum(..)
            | RuntimeTy::EnumVariant(..)
            | RuntimeTy::List(..)
            | RuntimeTy::Tuple(..)
            | RuntimeTy::Map { .. }
            | RuntimeTy::Function { .. }
            | RuntimeTy::Future(..)
            | RuntimeTy::Type
            | RuntimeTy::Resource
            | RuntimeTy::PromptAst
            | RuntimeTy::TypeAlias(..)
            | RuntimeTy::TypeVar(..)
            | RuntimeTy::AssociatedTypeProjection { .. }
            | RuntimeTy::Unknown => false,
        }
    }

    fn is_uninhabited(&self) -> bool {
        match self {
            RuntimeTy::Never => true,
            RuntimeTy::Union(members) => members.iter().all(RuntimeTy::is_uninhabited),
            RuntimeTy::Tuple(elements) => elements.iter().any(RuntimeTy::is_uninhabited),
            RuntimeTy::Null => false,
            RuntimeTy::Int
            | RuntimeTy::Bigint
            | RuntimeTy::Float
            | RuntimeTy::String
            | RuntimeTy::Bool
            | RuntimeTy::Uint8Array
            | RuntimeTy::Literal(..)
            | RuntimeTy::Class(..)
            | RuntimeTy::Interface(..)
            | RuntimeTy::Enum(..)
            | RuntimeTy::EnumVariant(..)
            | RuntimeTy::List(..)
            | RuntimeTy::Map { .. }
            | RuntimeTy::Function { .. }
            | RuntimeTy::Future(..)
            | RuntimeTy::Type
            | RuntimeTy::Resource
            | RuntimeTy::PromptAst
            | RuntimeTy::TypeAlias(..)
            | RuntimeTy::TypeVar(..)
            | RuntimeTy::AssociatedTypeProjection { .. }
            | RuntimeTy::Unknown => false,
        }
    }

    pub fn union_members(&self) -> Vec<&RuntimeTy<N>> {
        fn splice<'t, N: Clone>(ty: &'t RuntimeTy<N>, out: &mut Vec<&'t RuntimeTy<N>>) {
            match ty {
                RuntimeTy::Union(members) => {
                    for member in members {
                        splice(member, out);
                    }
                }
                _ => out.push(ty),
            }
        }
        let mut out = Vec::new();
        splice(self, &mut out);
        out
    }

    #[must_use]
    pub fn flatten_union(self) -> Self
    where
        N: PartialEq,
    {
        match self {
            RuntimeTy::Union(members) => crate::flat_union(
                members,
                |ty| match ty {
                    RuntimeTy::Union(members) => Ok(members),
                    ty => Err(ty),
                },
                RuntimeTy::Never,
                RuntimeTy::Union,
            ),
            ty => ty,
        }
    }

    pub fn strip_null(&self) -> RuntimeTy<N> {
        match self {
            RuntimeTy::Union(members) => {
                let non_null: Box<[RuntimeTy<N>]> =
                    members.iter().filter(|m| !m.is_null()).cloned().collect();
                match non_null.len() {
                    0 => self.clone(),
                    1 => non_null
                        .into_iter()
                        .next()
                        .unwrap_or_else(|| unreachable!("len checked")),
                    _ => RuntimeTy::Union(non_null),
                }
            }
            _ => self.clone(),
        }
    }
}

impl RuntimeTy {
    pub fn class(name: &str) -> Self {
        RuntimeTy::Class(TypeName::local(name.into()), Box::new([]))
    }

    pub fn class_with_args(name: TypeName, args: Box<[RuntimeTy]>) -> Self {
        RuntimeTy::Class(name, args)
    }

    pub fn user_class(name: &str) -> Self {
        RuntimeTy::Class(TypeName::local(Name::new(name)), Box::new([]))
    }
}

impl<N: Clone + crate::HeadDisplay> std::fmt::Display for RuntimeTy<N> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self.as_ty(), f)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedAliases<N: Head = DefaultCompilerHead> {
    pub aliases: HashMap<N, Ty<N>>,
    pub recursive: HashSet<N>,
}

impl<N: Head> Default for ResolvedAliases<N> {
    fn default() -> Self {
        Self {
            aliases: HashMap::new(),
            recursive: HashSet::new(),
        }
    }
}

impl<N: Head> ResolvedAliases<N> {
    pub fn from_aliases(aliases: HashMap<N, Ty<N>>) -> Self {
        let mut recursive = HashSet::new();
        for name in aliases.keys() {
            let mut visited = HashSet::new();
            let mut stack = HashSet::new();
            if has_cycle(name, &aliases, &mut visited, &mut stack) {
                recursive.insert(name.clone());
            }
        }
        ResolvedAliases { aliases, recursive }
    }

    pub fn convert(&self, ty: &Ty<N>) -> RuntimeTy<N> {
        lower_to_runtime(ty, self).unwrap_or_else(|e| {
            unreachable!("{e}: an error-recovery type reached runtime lowering")
        })
    }
}

/// Lower a compiler-facing [`Ty`] into a runtime-safe [`RuntimeTy`], expanding
/// non-recursive type aliases inline. Every other variant —
/// including `Never`, `TypeVar`, and `AssociatedTypeProjection` — maps
/// faithfully to its same-named [`RuntimeTy`] variant: the runtime carries them
/// for reflection and dynamic dispatch, and erasing them would violate the
/// type contract.
///
/// Fails with [`NotRuntimeTy`] on the error-recovery sentinel `Error` and on an
/// unfilled `Infer` hole: those exist only during compilation, so a type-checked program can
/// never contain one. Reaching this boundary with one is a compiler bug — we
/// surface it instead of erasing it to a degraded runtime type.
pub fn lower_to_runtime<N: Head>(
    ty: &Ty<N>,
    resolved: &ResolvedAliases<N>,
) -> Result<RuntimeTy<N>, NotRuntimeTy> {
    Ok(match ty {
        Ty::Int => RuntimeTy::Int,
        Ty::Bigint => RuntimeTy::Bigint,
        Ty::Float => RuntimeTy::Float,
        Ty::String => RuntimeTy::String,
        Ty::Bool => RuntimeTy::Bool,
        Ty::Null => RuntimeTy::Null,
        Ty::Uint8Array => RuntimeTy::Uint8Array,

        Ty::Class(qtn, type_args) => RuntimeTy::Class(qtn.clone(), lower_vec(type_args, resolved)?),
        Ty::Interface(qtn, type_args, associated_bindings) => {
            let resolved_args = lower_vec(type_args, resolved)?;
            let resolved_bindings = associated_bindings
                .iter()
                .map(|(name, ty)| Ok((name.clone(), lower_to_runtime(ty, resolved)?)))
                .collect::<Result<Box<[_]>, NotRuntimeTy>>()?;
            RuntimeTy::Interface(qtn.clone(), resolved_args, resolved_bindings)
        }
        Ty::Enum(qtn) => RuntimeTy::Enum(qtn.clone()),
        Ty::TypeAlias(qtn) => {
            if resolved.recursive.contains(qtn) {
                RuntimeTy::TypeAlias(qtn.clone())
            } else if let Some(target) = resolved.aliases.get(qtn) {
                lower_to_runtime(target, resolved)?
            } else {
                // An alias the environment cannot see is a name nothing will
                // ever declare: it cannot be expanded here and, unlike a
                // recursive alias, no pooled declaration will exist for the
                // runtime to resolve it against. Carrying it opaque bakes a
                // dangling reference into the program image, so the completeness
                // precondition (own package + every dependency; see
                // `TypeContext::alias_def`) is enforced rather than assumed.
                return Err(NotRuntimeTy {
                    variant: "TypeAlias (not in the resolved-alias environment)",
                });
            }
        }

        Ty::EnumVariant(qtn, variant) => RuntimeTy::EnumVariant(qtn.clone(), variant.clone()),

        Ty::List(inner) => RuntimeTy::List(Box::new(lower_to_runtime(inner, resolved)?)),
        Ty::Map { key: k, value: v } => RuntimeTy::Map {
            key: Box::new(lower_to_runtime(k, resolved)?),
            value: Box::new(lower_to_runtime(v, resolved)?),
        },
        Ty::Union(members) => RuntimeTy::Union(lower_vec(members, resolved)?),
        Ty::Tuple(elements) => RuntimeTy::Tuple(lower_vec(elements, resolved)?),
        // Freshness is a compiler-only flag; runtime literal types are uniform,
        // so normalize to `Regular` at the boundary.
        Ty::Literal(lit, _freshness) => RuntimeTy::Literal(lit.clone(), Freshness::Regular),

        Ty::Function {
            kind,
            params,
            ret,
            lends,
            throws,
        } => RuntimeTy::Function {
            kind: *kind,
            params: params
                .iter()
                .map(|param| {
                    Ok(RuntimeFunctionParamTy {
                        name: param.name.clone(),
                        ty: lower_to_runtime(&param.ty, resolved)?,
                        mode: param.mode,
                        ownership: param.ownership,
                    })
                })
                .collect::<Result<Box<[_]>, NotRuntimeTy>>()?,
            ret: Box::new(lower_to_runtime(ret, resolved)?),
            lends: lends.clone(),
            throws: Box::new(lower_to_runtime(throws, resolved)?),
        },

        Ty::Never => RuntimeTy::Never,
        Ty::Unknown => RuntimeTy::Unknown,
        Ty::Type => RuntimeTy::Type,
        Ty::Resource => RuntimeTy::Resource,
        Ty::PromptAst => RuntimeTy::PromptAst,
        Ty::TypeVar(name) => RuntimeTy::TypeVar(name.clone()),
        Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => RuntimeTy::AssociatedTypeProjection {
            base: Box::new(lower_to_runtime(base, resolved)?),
            interface: Box::new(lower_interface_to_runtime(interface, resolved)?),
            member: member.clone(),
        },

        Ty::Future(value, error) => RuntimeTy::Future(
            Box::new(lower_to_runtime(value, resolved)?),
            Box::new(lower_to_runtime(error, resolved)?),
        ),
        Ty::Error => return Err(NotRuntimeTy { variant: "Error" }),
    })
}

fn lower_vec<N: Head>(
    tys: &[Ty<N>],
    resolved: &ResolvedAliases<N>,
) -> Result<Box<[RuntimeTy<N>]>, NotRuntimeTy> {
    tys.iter().map(|t| lower_to_runtime(t, resolved)).collect()
}

fn lower_interface_to_runtime<N: Head>(
    interface: &Interface<N>,
    resolved: &ResolvedAliases<N>,
) -> Result<RuntimeInterface<N>, NotRuntimeTy> {
    Ok(RuntimeInterface {
        name: interface.name.clone(),
        generics: lower_vec(&interface.generics, resolved)?,
        associated_types: interface
            .associated_types
            .iter()
            .map(|(name, ty)| Ok((name.clone(), lower_to_runtime(ty, resolved)?)))
            .collect::<Result<Box<[_]>, NotRuntimeTy>>()?,
    })
}

fn has_cycle<N: Head>(
    name: &N,
    aliases: &HashMap<N, Ty<N>>,
    visited: &mut HashSet<N>,
    stack: &mut HashSet<N>,
) -> bool {
    if stack.contains(name) {
        return true;
    }
    if visited.contains(name) {
        return false;
    }
    visited.insert(name.clone());
    stack.insert(name.clone());
    let result = aliases
        .get(name)
        .is_some_and(|ty| ty_has_cycle(ty, aliases, visited, stack));
    stack.remove(name);
    result
}

fn ty_has_cycle<N: Head>(
    ty: &Ty<N>,
    aliases: &HashMap<N, Ty<N>>,
    visited: &mut HashSet<N>,
    stack: &mut HashSet<N>,
) -> bool {
    match ty {
        Ty::TypeAlias(qn) if aliases.contains_key(qn) => has_cycle(qn, aliases, visited, stack),
        Ty::List(inner) => ty_has_cycle(inner, aliases, visited, stack),
        Ty::Map { key, value, .. } => {
            ty_has_cycle(key, aliases, visited, stack)
                || ty_has_cycle(value, aliases, visited, stack)
        }
        Ty::Union(types) | Ty::Tuple(types) => types
            .iter()
            .any(|t| ty_has_cycle(t, aliases, visited, stack)),
        Ty::Future(value, error) => {
            ty_has_cycle(value, aliases, visited, stack)
                || ty_has_cycle(error, aliases, visited, stack)
        }
        Ty::Class(_, type_args) => type_args
            .iter()
            .any(|t| ty_has_cycle(t, aliases, visited, stack)),
        Ty::Interface(_, type_args, associated_bindings) => {
            type_args
                .iter()
                .any(|t| ty_has_cycle(t, aliases, visited, stack))
                || associated_bindings
                    .iter()
                    .any(|(_, ty)| ty_has_cycle(ty, aliases, visited, stack))
        }
        Ty::AssociatedTypeProjection {
            base, interface, ..
        } => {
            ty_has_cycle(base, aliases, visited, stack)
                || interface
                    .tys()
                    .any(|t| ty_has_cycle(t, aliases, visited, stack))
        }
        Ty::Function {
            params,
            ret,
            throws,
            ..
        } => {
            params
                .iter()
                .any(|param| ty_has_cycle(&param.ty, aliases, visited, stack))
                || ty_has_cycle(ret, aliases, visited, stack)
                || ty_has_cycle(throws, aliases, visited, stack)
        }
        Ty::TypeAlias(_)
        | Ty::Int
        | Ty::Bigint
        | Ty::Float
        | Ty::String
        | Ty::Bool
        | Ty::Null
        | Ty::Uint8Array
        | Ty::Literal(..)
        | Ty::Enum(..)
        | Ty::EnumVariant(..)
        | Ty::Type
        | Ty::Resource
        | Ty::PromptAst
        | Ty::TypeVar(..)
        | Ty::Unknown
        | Ty::Never
        | Ty::Error => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LoweringTy;

    #[test]
    fn is_unit_admits_exactly_the_unit_value() {
        let unit: [RuntimeTy; 3] = [
            RuntimeTy::Null,
            RuntimeTy::Union(Box::new([RuntimeTy::Null, RuntimeTy::Null])),
            RuntimeTy::Union(Box::new([RuntimeTy::Never, RuntimeTy::Null])),
        ];
        for ty in unit {
            assert!(ty.is_unit(), "{ty:?}");
        }
        let not_unit: [RuntimeTy; 8] = [
            RuntimeTy::Never,
            RuntimeTy::Union(Box::new([RuntimeTy::Int, RuntimeTy::Null])),
            RuntimeTy::Union(Box::new([RuntimeTy::Never, RuntimeTy::Never])),
            RuntimeTy::Unknown,
            RuntimeTy::Tuple(Box::new([])),
            RuntimeTy::Tuple(Box::new([RuntimeTy::Null])),
            RuntimeTy::Tuple(Box::new([RuntimeTy::Null, RuntimeTy::Null])),
            RuntimeTy::Union(Box::new([
                RuntimeTy::Null,
                RuntimeTy::Tuple(Box::new([RuntimeTy::Null])),
            ])),
        ];
        for ty in not_unit {
            assert!(!ty.is_unit(), "{ty:?}");
        }
    }

    #[test]
    fn head_free_constructors_build_at_any_head() {
        let at_default = RuntimeTy::optional(RuntimeTy::list(RuntimeTy::int()));
        let _: RuntimeTy<TypeName> = at_default.clone();

        let interned: RuntimeTy<u32> =
            RuntimeTy::optional(RuntimeTy::list(RuntimeTy::<u32>::int()));
        assert_eq!(interned.strip_null(), RuntimeTy::list(RuntimeTy::int()));

        assert_eq!(
            RuntimeTy::class_with_args(TypeName::local(Name::new("P")), Box::new([])),
            RuntimeTy::class("P"),
        );
    }

    fn qtn(name: &str) -> TypeName {
        TypeName::local(Name::new(name))
    }

    fn assert_round_trips(ty: Ty<TypeName>) {
        let runtime =
            RuntimeTy::try_from(&ty).unwrap_or_else(|e| panic!("expected a runtime type, got {e}"));
        assert_eq!(Ty::from(runtime), ty);
    }

    #[test]
    fn round_trip_nested_list_of_class() {
        let ty: Ty<TypeName> = Ty::List(Box::new(Ty::Class(qtn("Box"), Box::new([Ty::Int]))));
        assert_round_trips(ty);
    }

    #[test]
    fn round_trip_map() {
        let ty: Ty<TypeName> = Ty::Map {
            key: Box::new(Ty::String),
            value: Box::new(Ty::List(Box::new(Ty::Bool))),
        };
        assert_round_trips(ty);
    }

    #[test]
    fn round_trip_union() {
        let ty: Ty<TypeName> = Ty::Union(Box::new([Ty::Int, Ty::String, Ty::Null]));
        assert_round_trips(ty);
    }

    #[test]
    fn round_trip_function() {
        let ty: Ty<TypeName> = Ty::Function {
            kind: crate::ClosureKind::Shared,
            params: Box::new([
                crate::FunctionParamTy::required(Some(Name::new("a")), Ty::Int),
                crate::FunctionParamTy::optional(
                    Some(Name::new("b")),
                    Ty::List(Box::new(Ty::Float)),
                ),
            ]),
            ret: Box::new(Ty::Bool),
            lends: None,
            throws: Box::new(Ty::Never),
        };
        assert_round_trips(ty);
    }

    #[test]
    fn round_trip_interface_with_associated_bindings() {
        let ty: Ty<TypeName> = Ty::Interface(
            qtn("Iterator"),
            Box::new([Ty::Int]),
            Box::new([(Name::new("Item"), Ty::String)]),
        );
        assert_round_trips(ty);
    }

    #[test]
    fn round_trip_associated_type_projection() {
        let ty: Ty<TypeName> = Ty::AssociatedTypeProjection {
            base: Box::new(Ty::type_var("T")),
            interface: Box::new(Interface::<TypeName> {
                name: qtn("Iterator"),
                generics: Box::new([]),
                associated_types: Box::new([]),
            }),
            member: Name::new("Item"),
        };
        assert_round_trips(ty);
    }

    #[test]
    fn nested_infer_in_list_blocks_conversion() {
        let ty: LoweringTy<TypeName> = LoweringTy::List(Box::new(LoweringTy::Infer));
        assert_eq!(
            RuntimeTy::try_from(&ty),
            Err(NotRuntimeTy { variant: "Infer" })
        );
    }

    #[test]
    fn nested_error_in_map_value_blocks_conversion() {
        let ty: Ty<TypeName> = Ty::Map {
            key: Box::new(Ty::String),
            value: Box::new(Ty::Error),
        };
        assert_eq!(
            RuntimeTy::try_from(&ty),
            Err(NotRuntimeTy { variant: "Error" })
        );
    }

    #[test]
    fn nested_error_in_union_blocks_conversion() {
        let ty: Ty<TypeName> = Ty::Union(Box::new([Ty::Int, Ty::Error]));
        assert_eq!(
            RuntimeTy::try_from(&ty),
            Err(NotRuntimeTy { variant: "Error" })
        );
    }

    #[test]
    fn nested_infer_in_function_ret_blocks_conversion() {
        let ty: LoweringTy<TypeName> = LoweringTy::Function {
            kind: crate::ClosureKind::Shared,
            params: Box::new([]),
            ret: Box::new(LoweringTy::Infer),
            lends: None,
            throws: Box::new(LoweringTy::Never),
        };
        assert_eq!(
            RuntimeTy::try_from(&ty),
            Err(NotRuntimeTy { variant: "Infer" })
        );
    }
}
