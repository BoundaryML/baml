//! What a written type names, read from names alone.
//!
//! Lowering a type reads the declarations it mentions, and one of those may be
//! what is asking. These questions follow names through aliases and lower
//! nothing, so they can be asked while any declaration is being lowered:
//! which interface a reference names ([`named_interface`]), and what kind of
//! type an `implements` block is for ([`written_subject`]).

use baml_base::{LangRoots, Name};
use baml_compiler2_hir::{
    contributions::Definition,
    item_data::GenericParamData,
    type_ref::{TypeRefId, TypeRefKind, TypeRefStore},
};
use baml_type::{
    DeclName, PrimitiveType,
    compiler_aliases::AliasTarget,
    interned::{InferTy, Ty},
};

use crate::{
    lower::{
        LowerCtx, ResolvedTypeDefinition, builtin_structural, lower_ctx_for_file, qualify_def,
    },
    package_interface::ExportedType,
};

/// The interface a written reference names.
pub(crate) struct NamedInterface {
    pub(crate) name: DeclName,
    /// The aliases followed to reach it.
    pub(crate) through: Vec<DeclName>,
    /// The associated types bound on the way, by the reference or an alias.
    pub(crate) bound: Vec<Name>,
}

/// The interface that the reference `id` names, through any aliases, or `None`
/// when it names none.
pub(crate) fn named_interface(
    ctx: &LowerCtx<'_>,
    store: &TypeRefStore,
    id: TypeRefId,
) -> Option<NamedInterface> {
    let mut follow = Follow::default();
    let named = follow.written(ctx, &[], store, id);
    follow.interface(named)
}

/// The interface that the alias `name` is a name for.
pub(crate) fn alias_interface(
    db: &dyn baml_compiler2_hir::Db,
    name: &DeclName,
) -> Option<NamedInterface> {
    let alias = match crate::facts::definition_of(db, name) {
        Some(def) => ResolvedTypeDefinition::Source(def),
        None => {
            let row = crate::package_interface::mounted_type_row(db, name)?;
            ResolvedTypeDefinition::Exported(Box::new(row.clone()))
        }
    };
    let mut follow = Follow::default();
    let named = follow.definition(db, alias);
    follow.interface(named)
}

/// The outermost constructor of a type that can implement interfaces. A block
/// for `Foo` never applies to `int[]`, whatever their arguments are, which
/// rules out most blocks before any of them is lowered.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum SubjectHead {
    /// A class or an enum.
    Declared(DeclName),
    Primitive(PrimitiveType),
    List,
    Map,
    Tuple,
    Function,
    Future,
    Type,
    Resource,
    PromptAst,
}

impl SubjectHead {
    /// The head of `ty`, or `None` when its head does not decide which blocks
    /// apply: it can still turn out to be another type (an alias, a variable,
    /// a projection), or no block is for such a type.
    pub(crate) fn of(lang: LangRoots, ty: &Ty) -> Option<SubjectHead> {
        Some(match ty.kind() {
            InferTy::Class(name, args) => SubjectHead::of_class(lang, name.clone(), args.len()),
            InferTy::Enum(name) => SubjectHead::Declared(name.clone()),
            InferTy::Int => SubjectHead::Primitive(PrimitiveType::Int),
            InferTy::Bigint => SubjectHead::Primitive(PrimitiveType::Bigint),
            InferTy::Float => SubjectHead::Primitive(PrimitiveType::Float),
            InferTy::String => SubjectHead::Primitive(PrimitiveType::String),
            InferTy::Bool => SubjectHead::Primitive(PrimitiveType::Bool),
            InferTy::Null => SubjectHead::Primitive(PrimitiveType::Null),
            InferTy::Uint8Array => SubjectHead::Primitive(PrimitiveType::Uint8Array),
            InferTy::List(..) => SubjectHead::List,
            InferTy::Map { .. } => SubjectHead::Map,
            InferTy::Tuple(..) => SubjectHead::Tuple,
            InferTy::Function { .. } => SubjectHead::Function,
            InferTy::Future(..) => SubjectHead::Future,
            InferTy::Type => SubjectHead::Type,
            InferTy::Resource => SubjectHead::Resource,
            InferTy::PromptAst => SubjectHead::PromptAst,
            InferTy::Literal(..)
            | InferTy::EnumVariant(..)
            | InferTy::Union(..)
            | InferTy::Interface(..)
            | InferTy::TypeAlias(..)
            | InferTy::TypeVar(..)
            | InferTy::AssociatedTypeProjection { .. }
            | InferTy::InferVar { .. }
            | InferTy::Unknown
            | InferTy::Never
            | InferTy::Error => return None,
        })
    }

    /// The head of the class `name` with `arity` arguments. Some classes of
    /// the standard library are the declaration of a built-in type
    /// (`baml.Array<T>` is `T[]`).
    fn of_class(lang: LangRoots, name: DeclName, arity: usize) -> SubjectHead {
        match builtin_structural(lang, &name, arity) {
            Some(AliasTarget::Primitive(primitive)) => SubjectHead::Primitive(primitive),
            Some(AliasTarget::List) => SubjectHead::List,
            Some(AliasTarget::Map) => SubjectHead::Map,
            Some(AliasTarget::Future) => SubjectHead::Future,
            Some(AliasTarget::Type) => SubjectHead::Type,
            Some(
                AliasTarget::Media(_)
                | AliasTarget::Json
                | AliasTarget::Void
                | AliasTarget::Never
                | AliasTarget::Unknown,
            )
            | None => SubjectHead::Declared(name),
        }
    }

    /// Whether a block for `block` can apply to a type with the head `goal`.
    /// An unknown head rules nothing out.
    pub(crate) fn may_apply(block: Option<&SubjectHead>, goal: Option<&SubjectHead>) -> bool {
        match (block, goal) {
            (Some(block), Some(goal)) => block == goal,
            (None, _) | (_, None) => true,
        }
    }
}

/// The head of the type `id`, written under the type parameters `generics`.
/// `None` when the names do not tell ([`SubjectHead::of`]).
pub(crate) fn written_subject(
    ctx: &LowerCtx<'_>,
    generics: &[GenericParamData],
    store: &TypeRefStore,
    id: TypeRefId,
) -> Option<SubjectHead> {
    match Follow::default().written(ctx, generics, store, id) {
        WrittenHead::Subject(head) => Some(head),
        WrittenHead::Interface(_) | WrittenHead::Param(_) | WrittenHead::Other => None,
    }
}

/// What following a written type's names ends at.
enum WrittenHead {
    Interface(DeclName),
    Subject(SubjectHead),
    /// The type parameter at this position of the declaration it is written in.
    Param(usize),
    /// Anything else, or a name that leads back to itself.
    Other,
}

#[derive(Default)]
struct Follow {
    /// The aliases whose values are being followed, each inside the last.
    inside: Vec<DeclName>,
    /// Every alias followed so far.
    through: Vec<DeclName>,
    /// Every associated type bound so far.
    bound: Vec<Name>,
}

impl Follow {
    /// The interface that following ended at, if it did at one.
    fn interface(self, end: WrittenHead) -> Option<NamedInterface> {
        match end {
            WrittenHead::Interface(name) => Some(NamedInterface {
                name,
                through: self.through,
                bound: self.bound,
            }),
            WrittenHead::Subject(_) | WrittenHead::Param(_) | WrittenHead::Other => None,
        }
    }

    /// Follows the type `id` of `store`, written under the type parameters
    /// `params`.
    fn written(
        &mut self,
        ctx: &LowerCtx<'_>,
        params: &[GenericParamData],
        store: &TypeRefStore,
        id: TypeRefId,
    ) -> WrittenHead {
        let subject = match &store[id].kind {
            TypeRefKind::Path {
                path,
                generic_args,
                associated_type_bindings,
            } => {
                if let Some(param) = params.iter().position(|param| param.name == path[0]) {
                    return match path.len() {
                        1 => WrittenHead::Param(param),
                        _ => WrittenHead::Other,
                    };
                }
                let head = ctx.type_path_head(path.origin(), path);
                let Some(resolved) = ctx.resolve_type(head, path) else {
                    return WrittenHead::Other;
                };
                self.bound.extend(
                    associated_type_bindings
                        .iter()
                        .map(|binding| binding.name.clone()),
                );
                return match self.definition(ctx.db(), resolved) {
                    // The alias is one of its own parameters, so it is the
                    // argument written for that one.
                    WrittenHead::Param(param) => match generic_args.get(param) {
                        Some(&argument) => self.written(ctx, params, store, argument),
                        None => WrittenHead::Other,
                    },
                    named => named,
                };
            }
            TypeRefKind::Int => SubjectHead::Primitive(PrimitiveType::Int),
            TypeRefKind::Bigint => SubjectHead::Primitive(PrimitiveType::Bigint),
            TypeRefKind::Float => SubjectHead::Primitive(PrimitiveType::Float),
            TypeRefKind::String => SubjectHead::Primitive(PrimitiveType::String),
            TypeRefKind::Bool => SubjectHead::Primitive(PrimitiveType::Bool),
            TypeRefKind::Null => SubjectHead::Primitive(PrimitiveType::Null),
            TypeRefKind::Uint8Array => SubjectHead::Primitive(PrimitiveType::Uint8Array),
            TypeRefKind::List { .. } => SubjectHead::List,
            TypeRefKind::Map { .. } => SubjectHead::Map,
            TypeRefKind::Tuple { .. } => SubjectHead::Tuple,
            TypeRefKind::Function { .. } => SubjectHead::Function,
            TypeRefKind::Type => SubjectHead::Type,
            TypeRefKind::AssociatedTypeProjection { .. }
            | TypeRefKind::Optional { .. }
            | TypeRefKind::Union { .. }
            | TypeRefKind::Literal { .. }
            | TypeRefKind::Unknown
            | TypeRefKind::Never
            | TypeRefKind::Infer
            | TypeRefKind::Error
            | TypeRefKind::Missing => return WrittenHead::Other,
        };
        WrittenHead::Subject(subject)
    }

    /// Follows the name of a declaration. [`WrittenHead::Param`] is then a
    /// parameter of that declaration.
    fn definition<'db>(
        &mut self,
        db: &'db dyn baml_compiler2_hir::Db,
        resolved: ResolvedTypeDefinition<'db>,
    ) -> WrittenHead {
        let lang = baml_compiler2_hir::package::lang_roots(db);
        match resolved {
            ResolvedTypeDefinition::Source(def) => match def {
                Definition::Class(class) => {
                    let data = baml_compiler2_hir::item_data::class_data(db, class);
                    let name = qualify_def(db, def, &data.name);
                    WrittenHead::Subject(SubjectHead::of_class(
                        lang,
                        name,
                        data.generic_params.len(),
                    ))
                }
                Definition::Enum(of) => {
                    let data = baml_compiler2_hir::item_data::enum_data(db, of);
                    WrittenHead::Subject(SubjectHead::Declared(qualify_def(db, def, &data.name)))
                }
                Definition::Interface(interface) => {
                    let data = baml_compiler2_hir::item_data::interface_data(db, interface);
                    WrittenHead::Interface(qualify_def(db, def, &data.name))
                }
                Definition::TypeAlias(alias) => {
                    let data = baml_compiler2_hir::item_data::type_alias_data(db, alias);
                    let name = qualify_def(db, def, &data.name);
                    let Some(value) = data.value else {
                        return WrittenHead::Other;
                    };
                    if self.inside.contains(&name) {
                        return WrittenHead::Other;
                    }
                    self.through.push(name.clone());
                    self.inside.push(name);
                    let ctx = lower_ctx_for_file(db, alias.file(db));
                    let named = self.written(&ctx, &data.generic_params, &data.type_refs, value);
                    self.inside.pop();
                    named
                }
                Definition::Function(_) | Definition::Let(_) => WrittenHead::Other,
            },
            ResolvedTypeDefinition::Exported(exported) => match *exported {
                ExportedType::Class {
                    qtn,
                    generic_params,
                    ..
                } => WrittenHead::Subject(SubjectHead::of_class(lang, qtn, generic_params.len())),
                ExportedType::Enum { qtn, .. } => WrittenHead::Subject(SubjectHead::Declared(qtn)),
                ExportedType::Interface { qtn, .. } => WrittenHead::Interface(qtn),
                // The aliases in an exported value are already replaced.
                ExportedType::TypeAlias {
                    generic_params,
                    resolved,
                    ..
                } => match resolved {
                    baml_type::Ty::Interface(name, _, pins) => {
                        self.bound.extend(pins.iter().map(|(name, _)| name.clone()));
                        WrittenHead::Interface(name)
                    }
                    baml_type::Ty::TypeVar(param) => generic_params
                        .iter()
                        .position(|declared| *declared == param)
                        .map_or(WrittenHead::Other, WrittenHead::Param),
                    other => SubjectHead::of(lang, &Ty::from_plain(&other))
                        .map_or(WrittenHead::Other, WrittenHead::Subject),
                },
            },
        }
    }
}
