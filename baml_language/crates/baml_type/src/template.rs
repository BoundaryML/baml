use std::fmt;

use crate::{
    Interface, Name, RealizedFunctionParamTy, RealizedTy, RuntimeFunctionParamTy, RuntimeInterface,
    RuntimeTy, Ty, TyTemplate, TyTemplateInterface, TypeName,
    normalize::{ProjectionStep, TypeContext},
};

#[derive(Clone, Debug)]
pub struct TyTemplateOrigins<N: Clone = TypeName>(Vec<Option<TyTemplate<N>>>);

impl<N: Clone> Default for TyTemplateOrigins<N> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<N: Clone + PartialEq> TyTemplateOrigins<N> {
    pub fn root() -> Self {
        Self::default()
    }

    pub fn opaque(depth: usize) -> Self {
        Self(vec![None; depth])
    }

    pub fn through_field(&self, class_name: &N, class_arity: usize, field: &TyTemplate<N>) -> Self {
        let mut origins = self
            .0
            .iter()
            .map(|origin| {
                class_origin_args(origin.as_ref(), class_name, class_arity)
                    .map(|type_args| compose_template(field, type_args))
            })
            .collect::<Vec<_>>();
        origins.push(Some(field.clone()));
        Self(origins)
    }

    pub fn class_transform_expands(
        &self,
        ancestry_index: usize,
        class_name: &N,
        class_arity: usize,
    ) -> bool {
        self.0
            .get(ancestry_index)
            .and_then(Option::as_ref)
            .and_then(|origin| class_origin_args(Some(origin), class_name, class_arity))
            .is_some_and(|type_args| transform_has_expanding_cycle(type_args, class_arity))
    }

    pub fn list_element(&self) -> Self {
        self.project(|origin| match origin {
            TyTemplate::List(element) => Some(element.as_ref().clone()),
            _ => None,
        })
    }

    pub fn map_key(&self) -> Self {
        self.project(|origin| match origin {
            TyTemplate::Map { key, .. } => Some(key.as_ref().clone()),
            _ => None,
        })
    }

    pub fn map_value(&self) -> Self {
        self.project(|origin| match origin {
            TyTemplate::Map { value, .. } => Some(value.as_ref().clone()),
            _ => None,
        })
    }

    pub fn union_member(&self, index: usize) -> Self {
        self.project(|origin| match origin {
            TyTemplate::Union(members) => members.get(index).cloned(),
            _ => None,
        })
    }

    pub fn tuple_element(&self, index: usize) -> Self {
        self.project(|origin| match origin {
            TyTemplate::Tuple(elements) => elements.get(index).cloned(),
            _ => None,
        })
    }

    pub fn future_value(&self) -> Self {
        self.project(|origin| match origin {
            TyTemplate::Future(value, _) => Some(value.as_ref().clone()),
            _ => None,
        })
    }

    pub fn future_error(&self) -> Self {
        self.project(|origin| match origin {
            TyTemplate::Future(_, error) => Some(error.as_ref().clone()),
            _ => None,
        })
    }

    pub fn function_param(&self, index: usize) -> Self {
        self.project(|origin| match origin {
            TyTemplate::Function { params, .. } => params.get(index).map(|param| param.ty.clone()),
            _ => None,
        })
    }

    pub fn function_return(&self) -> Self {
        self.project(|origin| match origin {
            TyTemplate::Function { ret, .. } => Some(ret.as_ref().clone()),
            _ => None,
        })
    }

    pub fn function_throws(&self) -> Self {
        self.project(|origin| match origin {
            TyTemplate::Function { throws, .. } => Some(throws.as_ref().clone()),
            _ => None,
        })
    }

    fn project(&self, mut project: impl FnMut(&TyTemplate<N>) -> Option<TyTemplate<N>>) -> Self {
        Self(
            self.0
                .iter()
                .map(|origin| origin.as_ref().and_then(&mut project))
                .collect(),
        )
    }
}

fn compose_template<N: Clone>(
    template: &TyTemplate<N>,
    type_args: &[TyTemplate<N>],
) -> TyTemplate<N> {
    let mut composed = template.clone();
    walk_template(&mut composed, false, &mut |template, _| {
        if let TyTemplate::TypeArgRef(index) = template {
            if let Some(type_arg) = type_args.get(*index as usize) {
                *template = type_arg.clone();
            }
            false
        } else {
            true
        }
    });
    composed
}

fn walk_template<N: Clone>(
    template: &mut TyTemplate<N>,
    nested: bool,
    visitor: &mut impl FnMut(&mut TyTemplate<N>, bool) -> bool,
) {
    if !visitor(template, nested) {
        return;
    }
    let mut visit = |template: &mut TyTemplate<N>, nested| walk_template(template, nested, visitor);
    let mut child = |template: &mut TyTemplate<N>| visit(template, true);
    match template {
        TyTemplate::List(inner) => child(inner),
        TyTemplate::Map { key, value, .. } => {
            child(key);
            child(value);
        }
        TyTemplate::Union(members) => {
            for member in members.iter_mut() {
                visit(member, nested);
            }
        }
        TyTemplate::Tuple(members) | TyTemplate::Class(_, members) => {
            members.iter_mut().for_each(&mut child);
        }
        TyTemplate::Interface(_, args, associated_bindings) => {
            args.iter_mut().for_each(&mut child);
            associated_bindings
                .iter_mut()
                .for_each(|(_, binding)| child(binding));
        }
        TyTemplate::Function {
            params,
            ret,
            throws,
            ..
        } => {
            params.iter_mut().for_each(|param| child(&mut param.ty));
            child(ret);
            child(throws);
        }
        TyTemplate::Future(value, error) => {
            child(value);
            child(error);
        }
        TyTemplate::AssociatedTypeProjection {
            base, interface, ..
        } => {
            child(base);
            interface.generics.iter_mut().for_each(&mut child);
            interface
                .associated_types
                .iter_mut()
                .for_each(|(_, binding)| child(binding));
        }
        TyTemplate::TypeArgRef(_)
        | TyTemplate::Int
        | TyTemplate::Bigint
        | TyTemplate::Float
        | TyTemplate::String
        | TyTemplate::Bool
        | TyTemplate::Null
        | TyTemplate::Uint8Array
        | TyTemplate::Literal(..)
        | TyTemplate::Enum(..)
        | TyTemplate::EnumVariant(..)
        | TyTemplate::Type
        | TyTemplate::Resource
        | TyTemplate::PromptAst
        | TyTemplate::TypeAlias(..)
        | TyTemplate::Unknown
        | TyTemplate::Never => {}
    }
}

fn visit_template<N: Clone>(template: &TyTemplate<N>, visitor: &mut impl FnMut(&TyTemplate<N>)) {
    visitor(template);
    let mut child = |template: &TyTemplate<N>| visit_template(template, visitor);
    match template {
        TyTemplate::List(inner) => child(inner),
        TyTemplate::Map { key, value, .. } => {
            child(key);
            child(value);
        }
        TyTemplate::Union(members) | TyTemplate::Tuple(members) | TyTemplate::Class(_, members) => {
            members.iter().for_each(&mut child);
        }
        TyTemplate::Interface(_, args, associated_bindings) => {
            args.iter().for_each(&mut child);
            associated_bindings
                .iter()
                .for_each(|(_, binding)| child(binding));
        }
        TyTemplate::Function {
            params,
            ret,
            throws,
            ..
        } => {
            params.iter().for_each(|param| child(&param.ty));
            child(ret);
            child(throws);
        }
        TyTemplate::Future(value, error) => {
            child(value);
            child(error);
        }
        TyTemplate::AssociatedTypeProjection {
            base, interface, ..
        } => {
            child(base);
            interface.generics.iter().for_each(&mut child);
            interface
                .associated_types
                .iter()
                .for_each(|(_, binding)| child(binding));
        }
        TyTemplate::TypeArgRef(_)
        | TyTemplate::Int
        | TyTemplate::Bigint
        | TyTemplate::Float
        | TyTemplate::String
        | TyTemplate::Bool
        | TyTemplate::Null
        | TyTemplate::Uint8Array
        | TyTemplate::Literal(..)
        | TyTemplate::Enum(..)
        | TyTemplate::EnumVariant(..)
        | TyTemplate::Type
        | TyTemplate::Resource
        | TyTemplate::PromptAst
        | TyTemplate::TypeAlias(..)
        | TyTemplate::Unknown
        | TyTemplate::Never => {}
    }
}

fn class_origin_args<'a, N: Clone + PartialEq>(
    origin: Option<&'a TyTemplate<N>>,
    class_name: &N,
    class_arity: usize,
) -> Option<&'a [TyTemplate<N>]> {
    let Some(TyTemplate::Class(origin_name, type_args)) = origin else {
        return None;
    };
    (origin_name == class_name && type_args.len() == class_arity).then_some(type_args)
}

fn transform_has_expanding_cycle<N: Clone>(type_args: &[TyTemplate<N>], arity: usize) -> bool {
    fn reaches(
        edges: &[Vec<(usize, bool)>],
        current: usize,
        target: usize,
        visited: &mut [bool],
    ) -> bool {
        if current == target {
            return true;
        }
        if visited[current] {
            return false;
        }
        visited[current] = true;
        edges[current]
            .iter()
            .any(|(next, _)| reaches(edges, *next, target, visited))
    }

    let mut edges = vec![Vec::<(usize, bool)>::new(); arity];
    for (output, type_arg) in type_args.iter().enumerate().take(arity) {
        let mut dependencies = Vec::new();
        walk_template(&mut type_arg.clone(), false, &mut |template, nested| {
            if let TyTemplate::TypeArgRef(index) = template {
                dependencies.push((*index as usize, nested));
                false
            } else {
                true
            }
        });
        for (input, expanding) in dependencies {
            if input < arity {
                edges[input].push((output, expanding));
            }
        }
    }

    edges.iter().enumerate().any(|(input, outgoing)| {
        outgoing.iter().any(|(output, expanding)| {
            *expanding && reaches(&edges, *output, input, &mut vec![false; arity])
        })
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubstituteError {
    UnreducibleProjection {
        member: Name,
    },
    ProjectionNotRealized {
        member: Name,
        variant: &'static str,
    },
    ProjectionFuelExhausted {
        member: Name,
    },
    TypeArgRefOutOfRange {
        index: u32,
        frame_len: usize,
    },
}

impl fmt::Display for SubstituteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnreducibleProjection { member } => {
                write!(
                    f,
                    "associated-type projection `.{member}` could not be reduced"
                )
            }
            Self::ProjectionNotRealized { member, variant } => write!(
                f,
                "associated-type projection `.{member}` reduced to a non-realized `{variant}`"
            ),
            Self::ProjectionFuelExhausted { member } => write!(
                f,
                "associated-type projection `.{member}` did not terminate within the reduction budget"
            ),
            Self::TypeArgRefOutOfRange { index, frame_len } => write!(
                f,
                "template references frame type-arg slot {index} but the frame has {frame_len} type args"
            ),
        }
    }
}

impl std::error::Error for SubstituteError {}

impl<N: Clone> TyTemplate<N> {

    pub fn list(inner: Self) -> Self {
        TyTemplate::List(Box::new(inner))
    }

    pub fn map(key: Self, value: Self) -> Self {
        TyTemplate::Map {
            key: Box::new(key),
            value: Box::new(value),
        }
    }

    pub fn union(members: impl IntoIterator<Item = Self>) -> Self {
        TyTemplate::Union(members.into_iter().collect())
    }

    pub fn class(head: N, args: Box<[Self]>) -> Self {
        TyTemplate::Class(head, args)
    }

    pub fn interface(head: N, args: Box<[Self]>, associated_bindings: Box<[(Name, Self)]>) -> Self {
        TyTemplate::Interface(head, args, associated_bindings)
    }
}

impl std::fmt::Display for TyTemplateInterface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.to_template())
    }
}

impl<N: crate::Head> TyTemplate<N> {
    pub fn substitute<C: TypeContext<N>>(
        &self,
        type_args: &[RealizedTy<N>],
        ctx: &C,
    ) -> Result<RealizedTy<N>, SubstituteError> {
        self.substitute_with_fuel(type_args, ctx, crate::normalize::PROJECTION_REDUCTION_FUEL)
    }

    pub fn substitute_with_fuel<C: TypeContext<N>>(
        &self,
        type_args: &[RealizedTy<N>],
        ctx: &C,
        fuel: u32,
    ) -> Result<RealizedTy<N>, SubstituteError> {
        match self {
            Self::TypeArgRef(n) => match type_args.get(*n as usize) {
                Some(arg) => Ok(arg.clone()),
                None => Err(SubstituteError::TypeArgRefOutOfRange {
                    index: *n,
                    frame_len: type_args.len(),
                }),
            },

            Self::List(inner) => Ok(RealizedTy::List(Box::new(
                inner.substitute_with_fuel(type_args, ctx, fuel)?,
            ))),
            Self::Map { key, value } => Ok(RealizedTy::Map {
                key: Box::new(key.substitute_with_fuel(type_args, ctx, fuel)?),
                value: Box::new(value.substitute_with_fuel(type_args, ctx, fuel)?),
            }),
            Self::Union(parts) => Ok(RealizedTy::Union(
                parts
                    .iter()
                    .map(|p| p.substitute_with_fuel(type_args, ctx, fuel))
                    .collect::<Result<_, _>>()?,
            )),
            Self::Tuple(parts) => Ok(RealizedTy::Tuple(
                parts
                    .iter()
                    .map(|p| p.substitute_with_fuel(type_args, ctx, fuel))
                    .collect::<Result<_, _>>()?,
            )),
            Self::Class(name, args) => Ok(RealizedTy::Class(
                name.clone(),
                args.iter()
                    .map(|a| a.substitute_with_fuel(type_args, ctx, fuel))
                    .collect::<Result<_, _>>()?,
            )),
            Self::Interface(name, args, associated_bindings) => Ok(RealizedTy::Interface(
                name.clone(),
                args.iter()
                    .map(|a| a.substitute_with_fuel(type_args, ctx, fuel))
                    .collect::<Result<_, _>>()?,
                associated_bindings
                    .iter()
                    .map(|(name, ty)| {
                        Ok((name.clone(), ty.substitute_with_fuel(type_args, ctx, fuel)?))
                    })
                    .collect::<Result<_, _>>()?,
            )),
            Self::Function {
                params,
                ret,
                throws,
            } => Ok(RealizedTy::Function {
                params: params
                    .iter()
                    .map(|p| {
                        Ok(RealizedFunctionParamTy {
                            name: p.name.clone(),
                            ty: p.ty.substitute_with_fuel(type_args, ctx, fuel)?,
                            mode: p.mode,
                        })
                    })
                    .collect::<Result<_, _>>()?,
                ret: Box::new(ret.substitute_with_fuel(type_args, ctx, fuel)?),
                throws: Box::new(throws.substitute_with_fuel(type_args, ctx, fuel)?),
            }),
            Self::Future(value, error) => Ok(RealizedTy::Future(
                Box::new(value.substitute_with_fuel(type_args, ctx, fuel)?),
                Box::new(error.substitute_with_fuel(type_args, ctx, fuel)?),
            )),
            Self::AssociatedTypeProjection {
                base,
                interface,
                member,
                ..
            } => {
                let base = base.substitute_with_fuel(type_args, ctx, fuel)?;
                let interface = interface.substitute(type_args, ctx, fuel)?;
                let Some(fuel) = fuel.checked_sub(1) else {
                    return Err(SubstituteError::ProjectionFuelExhausted {
                        member: member.clone(),
                    });
                };
                match ctx.project(base.as_ty(), &interface, member, fuel) {
                    ProjectionStep::Reduced(reduced) => {
                        RealizedTy::try_from(&reduced).map_err(|e| {
                            SubstituteError::ProjectionNotRealized {
                                member: member.clone(),
                                variant: e.variant,
                            }
                        })
                    }
                    ProjectionStep::Opaque => Err(SubstituteError::UnreducibleProjection {
                        member: member.clone(),
                    }),
                }
            }

            other => Ok(RealizedTy::try_from(other.clone())
                .unwrap_or_else(|e| unreachable!("realized-leaf template narrowing failed: {e}"))),
        }
    }
}

impl<N: Clone> TyTemplateInterface<N> {
    pub fn to_template(&self) -> TyTemplate<N> {
        TyTemplate::interface(
            self.name.clone(),
            self.generics.clone(),
            self.associated_types.clone(),
        )
    }

    pub(crate) fn substitute_symbolic(&self, type_args: &[RuntimeTy<N>]) -> RuntimeInterface<N> {
        RuntimeInterface::new(
            self.name.clone(),
            self.generics
                .iter()
                .map(|g| g.substitute_symbolic(type_args))
                .collect(),
            self.associated_types
                .iter()
                .map(|(name, ty)| (name.clone(), ty.substitute_symbolic(type_args)))
                .collect(),
        )
    }
}

impl<N: crate::Head> TyTemplateInterface<N> {
    fn substitute<C: TypeContext<N>>(
        &self,
        type_args: &[RealizedTy<N>],
        ctx: &C,
        fuel: u32,
    ) -> Result<Interface<N>, SubstituteError> {
        Ok(Interface::new(
            self.name.clone(),
            self.generics
                .iter()
                .map(|g| g.substitute_with_fuel(type_args, ctx, fuel).map(Ty::from))
                .collect::<Result<_, _>>()?,
            self.associated_types
                .iter()
                .map(|(name, ty)| {
                    Ok((
                        name.clone(),
                        Ty::from(ty.substitute_with_fuel(type_args, ctx, fuel)?),
                    ))
                })
                .collect::<Result<_, _>>()?,
        ))
    }
}

impl<N: Clone + crate::HeadDisplay> fmt::Display for TyTemplate<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.to_display_ty(), f)
    }
}

impl<N: Clone> TyTemplate<N> {
    pub fn substitute_symbolic(&self, type_args: &[RuntimeTy<N>]) -> RuntimeTy<N> {
        match self {
            Self::TypeArgRef(n) => type_args
                .get(*n as usize)
                .cloned()
                .unwrap_or_else(RuntimeTy::unknown),
            Self::List(inner) => RuntimeTy::List(Box::new(inner.substitute_symbolic(type_args))),
            Self::Map { key, value } => RuntimeTy::Map {
                key: Box::new(key.substitute_symbolic(type_args)),
                value: Box::new(value.substitute_symbolic(type_args)),
            },
            Self::Union(parts) => RuntimeTy::Union(
                parts
                    .iter()
                    .map(|p| p.substitute_symbolic(type_args))
                    .collect(),
            ),
            Self::Tuple(parts) => RuntimeTy::Tuple(
                parts
                    .iter()
                    .map(|p| p.substitute_symbolic(type_args))
                    .collect(),
            ),
            Self::Class(name, args) => RuntimeTy::Class(
                name.clone(),
                args.iter()
                    .map(|a| a.substitute_symbolic(type_args))
                    .collect(),
            ),
            Self::Interface(name, args, associated_bindings) => RuntimeTy::Interface(
                name.clone(),
                args.iter()
                    .map(|a| a.substitute_symbolic(type_args))
                    .collect(),
                associated_bindings
                    .iter()
                    .map(|(name, ty)| (name.clone(), ty.substitute_symbolic(type_args)))
                    .collect(),
            ),
            Self::Function {
                params,
                ret,
                throws,
            } => RuntimeTy::Function {
                params: params
                    .iter()
                    .map(|p| RuntimeFunctionParamTy {
                        name: p.name.clone(),
                        ty: p.ty.substitute_symbolic(type_args),
                        mode: p.mode,
                    })
                    .collect(),
                ret: Box::new(ret.substitute_symbolic(type_args)),
                throws: Box::new(throws.substitute_symbolic(type_args)),
            },
            Self::Future(value, error) => RuntimeTy::Future(
                Box::new(value.substitute_symbolic(type_args)),
                Box::new(error.substitute_symbolic(type_args)),
            ),
            Self::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => RuntimeTy::AssociatedTypeProjection {
                base: Box::new(base.substitute_symbolic(type_args)),
                interface: Box::new(interface.substitute_symbolic(type_args)),
                member: member.clone(),
            },
            other => RealizedTy::<N>::try_from(other.clone())
                .unwrap_or_else(|e| unreachable!("realized-leaf template narrowing failed: {e}"))
                .into(),
        }
    }

    pub fn is_fully_concrete(&self) -> bool {
        <&RealizedTy<N>>::try_from(self).is_ok()
    }

    pub fn has_projection(&self) -> bool {
        let mut found = false;
        visit_template(self, &mut |template| {
            found |= matches!(template, TyTemplate::AssociatedTypeProjection { .. });
        });
        found
    }

    pub fn for_each_type_arg_ref(&self, f: &mut impl FnMut(u32)) {
        visit_template(self, &mut |template| {
            if let TyTemplate::TypeArgRef(index) = template {
                f(*index);
            }
        });
    }

    pub fn replace_type_arg_refs(&mut self, f: &mut impl FnMut(u32) -> TyTemplate<N>) {
        walk_template(self, false, &mut |template, _| {
            if let TyTemplate::TypeArgRef(index) = template {
                *template = f(*index);
                false
            } else {
                true
            }
        });
    }

    pub fn to_display_ty(&self) -> crate::Ty<N> {
        use crate::Ty;
        match self {
            Self::TypeArgRef(n) => Ty::TypeVar(crate::ParamTy::new(*n, Name::new(format!("#{n}")))),
            Self::List(inner) => Ty::List(Box::new(inner.to_display_ty())),
            Self::Map { key, value } => Ty::Map {
                key: Box::new(key.to_display_ty()),
                value: Box::new(value.to_display_ty()),
            },
            Self::Union(parts) => Ty::Union(parts.iter().map(Self::to_display_ty).collect()),
            Self::Tuple(parts) => Ty::Tuple(parts.iter().map(Self::to_display_ty).collect()),
            Self::Class(name, args) => {
                Ty::Class(name.clone(), args.iter().map(Self::to_display_ty).collect())
            }
            Self::Interface(name, args, associated_bindings) => Ty::Interface(
                name.clone(),
                args.iter().map(Self::to_display_ty).collect(),
                associated_bindings
                    .iter()
                    .map(|(n, t)| (n.clone(), t.to_display_ty()))
                    .collect(),
            ),
            Self::Function {
                params,
                ret,
                throws,
            } => Ty::Function {
                params: params
                    .iter()
                    .map(|p| crate::FunctionParamTy {
                        name: p.name.clone(),
                        ty: p.ty.to_display_ty(),
                        mode: p.mode,
                    })
                    .collect(),
                ret: Box::new(ret.to_display_ty()),
                throws: Box::new(throws.to_display_ty()),
            },
            Self::Future(value, error) => Ty::Future(
                Box::new(value.to_display_ty()),
                Box::new(error.to_display_ty()),
            ),
            Self::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => Ty::AssociatedTypeProjection {
                base: Box::new(base.to_display_ty()),
                interface: Box::new(crate::Interface {
                    name: interface.name.clone(),
                    generics: interface.generics.iter().map(Self::to_display_ty).collect(),
                    associated_types: interface
                        .associated_types
                        .iter()
                        .map(|(n, t)| (n.clone(), t.to_display_ty()))
                        .collect(),
                }),
                member: member.clone(),
            },
            other => Ty::from(RealizedTy::try_from(other.clone()).unwrap_or_else(|e| {
                unreachable!("realized-leaf template widening for display failed: {e}")
            })),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Interface, QualifiedTypeName, RuntimeTy};

    struct NoCtx;
    impl TypeContext<TypeName> for NoCtx {
        fn well_known(&self, head: crate::normalize::WellKnownHead) -> Option<TypeName> {
            Some(<TypeName as crate::normalize::SpelledHead>::well_known(
                head,
            ))
        }

        fn alias_def(&self, _: &QualifiedTypeName) -> Option<Ty<TypeName>> {
            None
        }
        fn implements_interface(&self, _: &Ty<TypeName>, _: &Interface<TypeName>) -> bool {
            false
        }
        fn type_var_bound(&self, _: &crate::ParamTy) -> Vec<Interface<TypeName>> {
            Vec::new()
        }
        fn interface_requires(&self, _: &Interface<TypeName>, _: &Interface<TypeName>) -> bool {
            false
        }
        fn enum_variants(&self, _: &QualifiedTypeName) -> Option<Vec<Name>> {
            None
        }
        fn associated_type_bound(
            &self,
            _: &Interface<TypeName>,
            _: Name,
        ) -> Vec<Interface<TypeName>> {
            Vec::new()
        }
        fn project(
            &self,
            _: &Ty<TypeName>,
            _: &Interface<TypeName>,
            _: &Name,
            _fuel: u32,
        ) -> ProjectionStep<TypeName> {
            ProjectionStep::Opaque
        }
    }

    fn r(ty: RuntimeTy<TypeName>) -> RealizedTy<TypeName> {
        RealizedTy::try_from(ty).expect("test arg is realized")
    }

    fn sub(tmpl: &TyTemplate<TypeName>, args: &[RealizedTy<TypeName>]) -> RuntimeTy<TypeName> {
        RuntimeTy::from(
            tmpl.substitute(args, &NoCtx)
                .expect("substitution realizes"),
        )
    }

    #[test]
    fn generic_render_origins_reject_only_growing_dependency_cycles() {
        let step = TypeName::local(crate::Name::new("Step"));
        let step_field = TyTemplate::class(
            step.clone(),
            Box::new([
                TyTemplate::list(TyTemplate::TypeArgRef(1)),
                TyTemplate::from(RealizedTy::int()),
            ]),
        );
        let step_origins = TyTemplateOrigins::root().through_field(&step, 2, &step_field);
        assert!(!step_origins.class_transform_expands(0, &step, 2));

        let chain = TypeName::local(crate::Name::new("Chain"));
        let chain_field = TyTemplate::class(
            chain.clone(),
            Box::new([TyTemplate::class(
                chain.clone(),
                Box::new([TyTemplate::TypeArgRef(0)]),
            )]),
        );
        let chain_origins = TyTemplateOrigins::root().through_field(&chain, 1, &chain_field);
        assert!(chain_origins.class_transform_expands(0, &chain, 1));

        let interface = TypeName::local(crate::Name::new("Wrapped"));
        let interface_field = TyTemplate::class(
            chain.clone(),
            Box::new([TyTemplate::interface(
                interface,
                Box::new([TyTemplate::TypeArgRef(0)]),
                Box::new([]),
            )]),
        );
        let interface_origins =
            TyTemplateOrigins::root().through_field(&chain, 1, &interface_field);
        assert!(interface_origins.class_transform_expands(0, &chain, 1));
    }

    #[test]
    fn generic_render_origins_let_union_only_recursion_close() {
        let null = || TyTemplate::from(RealizedTy::<TypeName>::null());
        let int = || TyTemplate::from(RealizedTy::<TypeName>::int());
        let class = TypeName::local(crate::Name::new("Opt"));
        let expands = |arg: TyTemplate<TypeName>| {
            let field = TyTemplate::class(class.clone(), Box::new([arg]));
            TyTemplateOrigins::root()
                .through_field(&class, 1, &field)
                .class_transform_expands(0, &class, 1)
        };

        assert!(!expands(TyTemplate::union([
            TyTemplate::TypeArgRef(0),
            null()
        ])));
        assert!(!expands(TyTemplate::union([
            TyTemplate::union([TyTemplate::TypeArgRef(0), int()]),
            TyTemplate::from(RealizedTy::<TypeName>::string()),
        ])));
        assert!(expands(TyTemplate::union([
            TyTemplate::TypeArgRef(0),
            TyTemplate::list(TyTemplate::TypeArgRef(0)),
        ])));
        assert!(expands(TyTemplate::list(TyTemplate::union([
            TyTemplate::TypeArgRef(0),
            null(),
        ]))));
    }

    #[test]
    fn both_template_traversals_reach_the_same_children() {
        let name = TypeName::local(crate::Name::new("Holder"));
        let iface = TyTemplateInterface {
            name: TypeName::local(crate::Name::new("Shown")),
            generics: Box::new([TyTemplate::TypeArgRef(0)]),
            associated_types: Box::new([(crate::Name::new("Item"), TyTemplate::TypeArgRef(1))]),
        };
        let every_shape = TyTemplate::class(
            name.clone(),
            Box::new([
                TyTemplate::List(Box::new(TyTemplate::TypeArgRef(2))),
                TyTemplate::Map {
                    key: Box::new(TyTemplate::TypeArgRef(3)),
                    value: Box::new(TyTemplate::TypeArgRef(4)),
                },
                TyTemplate::Union(Box::new([
                    TyTemplate::TypeArgRef(5),
                    TyTemplate::TypeArgRef(6),
                ])),
                TyTemplate::interface(
                    TypeName::local(crate::Name::new("Shown")),
                    Box::new([TyTemplate::TypeArgRef(7)]),
                    Box::new([(crate::Name::new("Item"), TyTemplate::TypeArgRef(8))]),
                ),
                TyTemplate::Function {
                    params: Box::new([crate::TyTemplateFunctionParamTy {
                        name: Some(crate::Name::new("a")),
                        ty: TyTemplate::TypeArgRef(9),
                        mode: crate::FunctionParamMode::Required,
                    }]),
                    ret: Box::new(TyTemplate::TypeArgRef(10)),
                    throws: Box::new(TyTemplate::TypeArgRef(11)),
                },
                TyTemplate::Future(
                    Box::new(TyTemplate::TypeArgRef(12)),
                    Box::new(TyTemplate::TypeArgRef(13)),
                ),
                TyTemplate::AssociatedTypeProjection {
                    base: Box::new(TyTemplate::TypeArgRef(14)),
                    interface: Box::new(iface),
                    member: crate::Name::new("Item"),
                },
            ]),
        );

        let mut visited = 0usize;
        visit_template(&every_shape, &mut |_| visited += 1);
        let mut walked = 0usize;
        walk_template(&mut every_shape.clone(), false, &mut |_, _| {
            walked += 1;
            true
        });
        assert_eq!(
            visited, walked,
            "the two traversals disagree about a template's children"
        );

        let mut slots = Vec::new();
        every_shape.for_each_type_arg_ref(&mut |slot| slots.push(slot));
        slots.sort_unstable();
        assert_eq!(slots, (0..=14).collect::<Vec<u32>>());
    }

    #[test]
    fn concrete_template_substitutes_to_itself() {
        let tmpl = TyTemplate::from(RealizedTy::int());
        assert_eq!(sub(&tmpl, &[]), RuntimeTy::int());
        assert!(tmpl.is_fully_concrete());
    }

    #[test]
    fn type_arg_ref_substitutes_correctly() {
        let tmpl = TyTemplate::TypeArgRef(0);
        assert_eq!(sub(&tmpl, &[r(RuntimeTy::string())]), RuntimeTy::string());
        assert!(!tmpl.is_fully_concrete());
    }

    #[test]
    fn array_of_type_arg_ref() {
        let tmpl = TyTemplate::list(TyTemplate::TypeArgRef(0));
        assert_eq!(
            sub(&tmpl, &[r(RuntimeTy::int())]),
            RuntimeTy::list(RuntimeTy::int())
        );
        assert!(!tmpl.is_fully_concrete());
    }

    #[test]
    fn optional_of_type_arg_ref() {
        let tmpl = TyTemplate::union([
            TyTemplate::TypeArgRef(0),
            TyTemplate::from(RealizedTy::null()),
        ]);
        assert_eq!(
            sub(&tmpl, &[r(RuntimeTy::string())]),
            RuntimeTy::optional(RuntimeTy::string())
        );
        assert!(!tmpl.is_fully_concrete());
    }

    #[test]
    fn out_of_range_type_arg_ref_is_an_error() {
        let tmpl = TyTemplate::TypeArgRef(0);
        assert_eq!(
            tmpl.substitute(&[], &NoCtx),
            Err(SubstituteError::TypeArgRefOutOfRange {
                index: 0,
                frame_len: 0
            })
        );
    }

    fn cyclic_projection(member: crate::Name) -> TyTemplate<TypeName> {
        TyTemplate::AssociatedTypeProjection {
            base: Box::new(TyTemplate::TypeArgRef(0)),
            interface: Box::new(TyTemplateInterface {
                name: TypeName::local(crate::Name::new("Cyclic")),
                generics: Box::new([]),
                associated_types: Box::new([]),
            }),
            member,
        }
    }

    struct CyclicCtx;
    impl TypeContext<TypeName> for CyclicCtx {
        fn well_known(&self, head: crate::normalize::WellKnownHead) -> Option<TypeName> {
            Some(<TypeName as crate::normalize::SpelledHead>::well_known(
                head,
            ))
        }

        fn alias_def(&self, _: &QualifiedTypeName) -> Option<Ty<TypeName>> {
            None
        }
        fn implements_interface(&self, _: &Ty<TypeName>, _: &Interface<TypeName>) -> bool {
            false
        }
        fn type_var_bound(&self, _: &crate::ParamTy) -> Vec<Interface<TypeName>> {
            Vec::new()
        }
        fn interface_requires(&self, _: &Interface<TypeName>, _: &Interface<TypeName>) -> bool {
            false
        }
        fn enum_variants(&self, _: &QualifiedTypeName) -> Option<Vec<Name>> {
            None
        }
        fn associated_type_bound(
            &self,
            _: &Interface<TypeName>,
            _: Name,
        ) -> Vec<Interface<TypeName>> {
            Vec::new()
        }
        fn project(
            &self,
            _: &Ty<TypeName>,
            _: &Interface<TypeName>,
            member: &Name,
            fuel: u32,
        ) -> ProjectionStep<TypeName> {
            match cyclic_projection(member.clone()).substitute_with_fuel(
                &[RealizedTy::unknown()],
                self,
                fuel,
            ) {
                Ok(reduced) => ProjectionStep::Reduced(reduced.into()),
                Err(_) => ProjectionStep::Opaque,
            }
        }
    }

    #[test]
    fn projection_fuel_guard_fires_at_zero() {
        let proj = cyclic_projection(crate::Name::new("Item"));
        assert_eq!(
            proj.substitute_with_fuel(&[RealizedTy::unknown()], &CyclicCtx, 0),
            Err(SubstituteError::ProjectionFuelExhausted {
                member: crate::Name::new("Item"),
            })
        );
    }

    #[test]
    fn cyclic_projection_terminates_instead_of_overflowing() {
        let proj = cyclic_projection(crate::Name::new("Item"));
        assert!(
            proj.substitute_with_fuel(&[RealizedTy::unknown()], &CyclicCtx, 16)
                .is_err()
        );
    }

    #[test]
    fn concrete_array_is_fully_concrete() {
        let tmpl: TyTemplate<TypeName> = TyTemplate::list(TyTemplate::from(RealizedTy::int()));
        assert!(tmpl.is_fully_concrete());
    }

    #[test]
    fn union_of_concrete_is_fully_concrete() {
        let tmpl: TyTemplate<TypeName> = TyTemplate::union([
            TyTemplate::from(RealizedTy::int()),
            TyTemplate::from(RealizedTy::string()),
        ]);
        assert!(tmpl.is_fully_concrete());
        assert_eq!(
            sub(&tmpl, &[]),
            RuntimeTy::union([RuntimeTy::int(), RuntimeTy::string()])
        );
    }

    #[test]
    fn union_containing_type_arg_ref_not_concrete() {
        let tmpl: TyTemplate<TypeName> = TyTemplate::union([
            TyTemplate::from(RealizedTy::int()),
            TyTemplate::TypeArgRef(0),
        ]);
        assert!(!tmpl.is_fully_concrete());
    }

    #[test]
    fn class_with_type_arg_ref_substitution() {
        let tmpl = TyTemplate::class(
            TypeName::local(crate::Name::new("Container")),
            Box::new([TyTemplate::TypeArgRef(0)]),
        );
        let user = RuntimeTy::user_class("User");
        assert_eq!(
            sub(&tmpl, &[r(user.clone())]),
            RuntimeTy::class_with_args(
                TypeName::local(crate::Name::new("Container")),
                Box::new([user])
            )
        );
        assert!(!tmpl.is_fully_concrete());
    }

    #[test]
    fn class_no_args_is_fully_concrete() {
        let tmpl = TyTemplate::class(TypeName::local(crate::Name::new("User")), Box::new([]));
        assert!(tmpl.is_fully_concrete());
        assert_eq!(
            sub(&tmpl, &[]),
            RuntimeTy::Class(TypeName::local(crate::Name::new("User")), Box::new([]))
        );
    }
}
