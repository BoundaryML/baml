//! What a written type names, read from names alone.
//!
//! Lowering a type reads the declarations it mentions, and one of those may be
//! what is asking. These questions follow names through aliases and lower
//! nothing, so they can be asked while any declaration is being lowered:
//! which interface a reference names ([`named_interface`]).

use baml_base::Name;
use baml_compiler2_hir::{
    contributions::Definition,
    item_data::GenericParamData,
    type_ref::{TypeRefId, TypeRefKind, TypeRefStore},
};
use baml_type::DeclName;

use crate::{
    lower::{LowerCtx, ResolvedTypeDefinition, lower_ctx_for_file, qualify_def},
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

/// What following a written type's names ends at.
enum WrittenHead {
    Interface(DeclName),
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
            WrittenHead::Param(_) | WrittenHead::Other => None,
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
        match &store[id].kind {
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
                match self.definition(ctx.db(), resolved) {
                    // The alias is one of its own parameters, so it is the
                    // argument written for that one.
                    WrittenHead::Param(param) => match generic_args.get(param) {
                        Some(&argument) => self.written(ctx, params, store, argument),
                        None => WrittenHead::Other,
                    },
                    named => named,
                }
            }
            TypeRefKind::Int
            | TypeRefKind::Bigint
            | TypeRefKind::Float
            | TypeRefKind::String
            | TypeRefKind::Bool
            | TypeRefKind::Null
            | TypeRefKind::Uint8Array
            | TypeRefKind::List { .. }
            | TypeRefKind::Map { .. }
            | TypeRefKind::Tuple { .. }
            | TypeRefKind::Function { .. }
            | TypeRefKind::Type
            | TypeRefKind::AssociatedTypeProjection { .. }
            | TypeRefKind::Optional { .. }
            | TypeRefKind::Union { .. }
            | TypeRefKind::Literal { .. }
            | TypeRefKind::Unknown
            | TypeRefKind::Never
            | TypeRefKind::Infer
            | TypeRefKind::Error
            | TypeRefKind::Missing => WrittenHead::Other,
        }
    }

    /// Follows the name of a declaration. [`WrittenHead::Param`] is then a
    /// parameter of that declaration.
    fn definition<'db>(
        &mut self,
        db: &'db dyn baml_compiler2_hir::Db,
        resolved: ResolvedTypeDefinition<'db>,
    ) -> WrittenHead {
        match resolved {
            ResolvedTypeDefinition::Source(def) => match def {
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
                Definition::Class(_)
                | Definition::Enum(_)
                | Definition::Function(_)
                | Definition::Let(_) => WrittenHead::Other,
            },
            ResolvedTypeDefinition::Exported(exported) => match *exported {
                ExportedType::Class { .. } | ExportedType::Enum { .. } => WrittenHead::Other,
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
                    _ => WrittenHead::Other,
                },
            },
        }
    }
}
