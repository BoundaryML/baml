//! Declaration lowering: type syntax -> [`LoweringTy`], with name
//! resolution.
//!
//! ONE syntax surface: everything lowers through span-free `TypeRef`s -
//! signatures, fields, and aliases from HIR's per-item stores, body
//! annotations from HIR's per-body stores (`body_type_refs`). This crate
//! never sees `ast::TypeExpr`.
//!
//! A use of an alias with parameters, or of an interface, is replaced by the
//! alias's body where it is written ([`crate::alias`]); any other alias stays a
//! reference by name, which consumers read through with the fact oracle; `T?` is
//! sugar for `T | null`; enum
//! variants read as literal types via the path-resolution fallback; generic
//! arity is enforced by truncate/pad-with-`Error`; `baml.future.Future<V, E>`
//! lowers to the dedicated `Future` kind. Every failure lowers to the `Error`
//! sentinel and records its diagnostic in the call's sink; a sink-less
//! lowering re-reads only what a checked world already reported on.

use std::collections::HashMap;

use baml_base::{LangPackage, LangRoots};
use baml_compiler2_hir::{
    body::{FunctionBody, function_body},
    contributions::Definition,
    file_package::file_package,
    item_data::{
        AssociatedTypeData, ElaboratedFunctionData, ElaboratedParamData, GenericParamData,
        MethodOwner, class_data, class_source_map, elaborated_function_data,
        elaborated_function_source_map, enum_data, function_data, function_source_map,
        impl_block_data, impl_enclosing_class, interface_data, interface_source_map, let_data,
        let_source_map, method_owner, type_alias_data, type_alias_source_map,
    },
    loc::{ClassLoc, DeclRef, EnumLoc, FunctionLoc, ImplLoc, InterfaceLoc, LetLoc, TypeAliasLoc},
    package::{PathHead, is_served_from_interface, lang_roots, package_items},
    type_ref::{TypeRefId, TypeRefKind, TypeRefSourceMap, TypeRefStore},
};
use baml_type::{
    DeclName, Freshness, LoweringFunctionParamTy, LoweringInterface, LoweringTy, Name, ParamTy,
    compiler_aliases::{self, AliasTarget},
    interned::{InferTy, SpelledTy, Spelling, Ty, TypeFlags, for_each_child},
    normalize::TypeContext,
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    alias::{AliasPlace, AliasStanding},
    diagnostics::{ShadowedParamOwner, TirTypeError},
    layout::{
        InterfaceAssocDecls, interface_arity, interface_assoc_decls, interface_assoc_names,
        interface_ref_of,
    },
    package_interface::{ExportedType, ResolvedValue},
};

/// Each generic parameter's declared interface bounds, as a conjunction.
type ParamBounds = FxHashMap<ParamTy, Vec<baml_type::Interface>>;

/// Declaration diagnostics with their resolved spans.
type SpannedErrors = Vec<(text_size::TextRange, TirTypeError)>;

/// The declaration a type path names, from the lane its package is served
/// from.
#[derive(Debug, Clone)]
pub(crate) enum ResolvedTypeDefinition<'db> {
    Source(Definition<'db>),
    Exported(&'db ExportedType),
}

/// One lowering diagnostic, anchored at the written type reference.
///
/// The caller resolves the id through the source map paired with the store
/// passed to the lowering call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoweringDiag {
    pub type_ref: TypeRefId,
    pub error: TirTypeError,
}

/// Whether the types one lowering call produces may contain an inference
/// hole.
///
/// Admissibility is a property of the POSITION, so the call settles it once -
/// at the hole, where the span is - instead of every consumer re-deciding it
/// afterwards and silently ([`reject_holes`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HolePolicy {
    /// The position has something to infer the hole from - a `let`
    /// annotation, or a `throws` clause backed by a body.
    Allowed,
    /// The position has nothing to infer from.
    Forbidden,
    /// An argument of a generic type alias (`Pair<_>`): the alias is replaced
    /// by its body before inference runs (`Lowering::lower_type_arguments`).
    ForbiddenInAliasArgument,
}

/// How many "did you mean" candidates an unresolved path reports: a
/// message, not a listing of the package.
const MAX_SUGGESTIONS: usize = 5;

/// Where a type reference stands. The position applies to the reference's
/// HEAD only; nested references (generic args, union members, binding
/// values) are existential.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypePosition {
    /// A value position denotes one complete interface instantiation:
    /// omitted defaulted associated types fill eagerly, and a member with
    /// neither a written pin nor a default is diagnosed (Rust's
    /// E0191-analog).
    Existential,
    /// The head of a constraint - a generic bound, an `implements`/`requires`
    /// target, a projection qualifier - pins only what it writes.
    ConstraintHead,
    /// The outer function contract supplied to the exact
    /// `reflect.Package.get_function<F>` or `find_function<F>` method. It is
    /// otherwise an existential; only an omitted OUTER `throws` differs,
    /// becoming the runtime wildcard instead of E0151 + `never` recovery.
    ExtractionContract,
    /// The whole right-hand side of a `type` alias declaration. An interface
    /// written there is not asked for every member, as at
    /// [`Self::ConstraintHead`]: the alias may be used where that is right
    /// (`implements`, a bound), and a use in a type position asks then.
    AliasRhs,
}

impl TypePosition {
    fn is_existential(self) -> bool {
        matches!(self, Self::Existential | Self::ExtractionContract)
    }
}

/// What a [`LowerCtx`] makes of a projection on a concrete type, such as
/// `(Q as I).A` for a class `Q`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConcreteProjections {
    /// The type `Q`'s `implements` block binds `A` to.
    #[default]
    Resolve,
    /// The projection itself, checked to be one. Lowering then depends on the
    /// headers of `implements` blocks and never on their bindings, which is
    /// what lets a binding mention another block's
    /// ([`crate::impl_bindings`]).
    Keep,
}

/// The environment type syntax lowers in: whose names it sees, and what the
/// enclosing declaration binds. Each lowering call runs on its own
/// `Lowering`, so nothing one call reports or permits reaches the next.
#[derive(Clone)]
pub struct LowerCtx<'db> {
    db: &'db dyn baml_compiler2_hir::Db,
    package_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    ns_context: Vec<Name>,
    /// The flattened generic frame, innermost params last (lookup searches
    /// in reverse so inner frames shadow outer ones).
    generic_params: Vec<ParamTy>,
    /// The concrete `Self` an enclosing class or impl provides; `None` for
    /// interface owners, where `Self` is the frame's universal slot 0 and is
    /// found as a parameter first.
    self_ty: Option<LoweringTy>,
    /// The impl's written interface target when this scope is an
    /// implements-block (or free-impl) method: the qualifier `Self.Member`
    /// projects through (rustc resolves `Self::Assoc` in an impl via the
    /// impl's trait ref the same way).
    self_impl_target: Option<baml_type::Interface>,
    /// The frame's param env. Projections (`T.Output`) determine their
    /// interface through these.
    bounds: ParamBounds,
    self_block: Option<crate::facts::SelfBlock<'db>>,
    concrete_projections: ConcreteProjections,
}

/// A lowering context for type syntax written in `file`, with an empty
/// generic frame.
pub fn lower_ctx_for_file(
    db: &dyn baml_compiler2_hir::Db,
    file: baml_base::SourceFile,
) -> LowerCtx<'_> {
    let info = file_package(db, file);
    let package_items = baml_compiler2_hir::package::package_items(db, info.root);
    lower_ctx_for_package(db, package_items, info.namespace_path)
}

/// A lowering context over an explicit package view - the same pair the
/// file form derives from a `SourceFile`.
pub fn lower_ctx_for_package<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    package_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    ns_context: Vec<Name>,
) -> LowerCtx<'db> {
    LowerCtx {
        db,
        package_items,
        ns_context,
        generic_params: Vec::new(),
        self_ty: None,
        self_impl_target: None,
        bounds: ParamBounds::default(),
        self_block: None,
        concrete_projections: ConcreteProjections::Resolve,
    }
}

impl<'db> LowerCtx<'db> {
    pub fn db(&self) -> &'db dyn baml_compiler2_hir::Db {
        self.db
    }

    /// The namespace path this context resolves relative names in.
    pub fn namespace_context(&self) -> &[Name] {
        &self.ns_context
    }

    /// The in-scope rigid params (function + owner generics, `Self` in
    /// interface-owned bodies) - the overlap oracle's `vars` input.
    pub fn generic_params(&self) -> &[ParamTy] {
        &self.generic_params
    }

    #[must_use]
    pub fn with_frame(mut self, frame: Vec<ParamTy>) -> Self {
        self.generic_params = frame;
        self
    }

    /// See `LowerCtx::self_impl_target`.
    #[must_use]
    pub fn with_impl_target(mut self, target: Option<baml_type::Interface>) -> Self {
        self.self_impl_target = target;
        self
    }

    /// See `LowerCtx::self_ty`.
    #[must_use]
    pub fn with_self_ty(mut self, self_ty: Option<baml_type::Ty>) -> Self {
        self.self_ty = self_ty.map(Into::into);
        self
    }

    #[must_use]
    pub fn with_bounds(mut self, bounds: ParamBounds) -> Self {
        self.bounds = bounds;
        self
    }

    /// See [`crate::facts::SelfBlock`].
    #[must_use]
    pub(crate) fn with_self_block(
        mut self,
        self_block: crate::facts::SelfBlock<'db>,
    ) -> LowerCtx<'db> {
        self.self_block = Some(self_block);
        self
    }

    /// Leave projections on concrete types in place. See
    /// [`ConcreteProjections::Keep`].
    #[must_use]
    pub(crate) fn keeping_concrete_projections(self) -> LowerCtx<'db> {
        self.with_concrete_projections(ConcreteProjections::Keep)
    }

    fn with_concrete_projections(
        mut self,
        concrete_projections: ConcreteProjections,
    ) -> LowerCtx<'db> {
        self.concrete_projections = concrete_projections;
        self
    }

    /// What the types written here are judged by.
    fn facts(&self) -> crate::facts::Facts<'db> {
        crate::facts::Facts::with_bounds(self.db, self.package_items.root, self.bounds.clone())
            .with_self_block(self.self_block.clone())
    }

    /// Bound one more rigid parameter: a body's `let type T extends I = …`
    /// binding, which enters the env where its statement runs.
    pub(crate) fn add_bounds(&mut self, param: ParamTy, bounds: Vec<baml_type::Interface>) {
        self.bounds.insert(param, bounds);
    }

    fn lowering<'a>(&'a self, overlay: &'a [ParamTy], holes: HolePolicy) -> Lowering<'a, 'db> {
        Lowering {
            env: self,
            overlay,
            holes,
            defer_hole_defaults: false,
            at: None,
            diags: None,
        }
    }

    pub fn lower_type_ref(&self, store: &TypeRefStore, id: TypeRefId) -> LoweringTy {
        self.lower_type_ref_at(store, id, TypePosition::Existential)
    }

    /// [`Self::lower_type_ref`] at an explicit [`TypePosition`].
    pub fn lower_type_ref_at(
        &self,
        store: &TypeRefStore,
        id: TypeRefId,
        position: TypePosition,
    ) -> LoweringTy {
        self.lowering(&[], HolePolicy::Allowed)
            .lower_at(store, id, position)
    }

    /// [`Self::lower_type_ref_at`] with the diagnostics it produced, anchored
    /// in `store`.
    pub fn lower_type_ref_at_with_diagnostics(
        &self,
        store: &TypeRefStore,
        id: TypeRefId,
        position: TypePosition,
    ) -> (LoweringTy, Vec<LoweringDiag>) {
        self.lower_type_ref_with_overlay_and_diagnostics(
            store,
            id,
            position,
            &[],
            HolePolicy::Allowed,
        )
    }

    /// Lower a type ref with the body-local parameters `overlay` in scope,
    /// innermost, and return its diagnostics.
    pub fn lower_type_ref_with_overlay_and_diagnostics(
        &self,
        store: &TypeRefStore,
        id: TypeRefId,
        position: TypePosition,
        overlay: &[ParamTy],
        holes: HolePolicy,
    ) -> (LoweringTy, Vec<LoweringDiag>) {
        self.lowering(overlay, holes)
            .lower_reporting(store, id, position)
    }

    /// Lower a body-position annotation through the overlay. An interface
    /// existential with a `_` in it keeps its defaulted associated types
    /// unfilled, for inference to fill in.
    pub(crate) fn lower_body_annotation_type_ref(
        &self,
        store: &TypeRefStore,
        id: TypeRefId,
        overlay: &[ParamTy],
    ) -> (LoweringTy, Vec<LoweringDiag>) {
        Lowering {
            defer_hole_defaults: true,
            ..self.lowering(overlay, HolePolicy::Allowed)
        }
        .lower_reporting(store, id, TypePosition::Existential)
    }

    /// The aliases written as members of the `throws` clause `id`, with
    /// `overlay` in scope as for a body annotation. The clause's own lowering
    /// reports what is wrong with it.
    pub(crate) fn throws_aliases(
        &self,
        store: &TypeRefStore,
        id: TypeRefId,
        overlay: &[ParamTy],
    ) -> ThrowsAliases {
        let mut aliases = ThrowsAliases::default();
        self.lowering(overlay, HolePolicy::Allowed)
            .collect_throws_aliases(store, id, &mut aliases);
        aliases
    }

    /// Whether the type path `segments`, rooted in no parameter, names an
    /// alias with parameters.
    pub(crate) fn names_generic_alias(&self, head: PathHead, segments: &[Name]) -> bool {
        match self.resolve_type(head, segments) {
            Some(ResolvedTypeDefinition::Source(Definition::TypeAlias(alias))) => {
                !type_alias_data(self.db, alias).generic_params.is_empty()
            }
            Some(ResolvedTypeDefinition::Exported(ExportedType::TypeAlias {
                generic_params,
                ..
            })) => !generic_params.is_empty(),
            Some(ResolvedTypeDefinition::Source(_) | ResolvedTypeDefinition::Exported(_))
            | None => false,
        }
    }

    /// A dotted TYPE path in value position (the `Type` prefix of
    /// `Type.from_json`), resolved exactly as a written annotation path -
    /// classes, enums, aliases, and in-scope generic params - with no
    /// written args or bindings.
    pub fn lower_type_path(&self, head: PathHead, segments: &[Name]) -> LoweringTy {
        self.lower_type_path_with_overlay(head, segments, &[])
    }

    /// [`Self::lower_type_path`] with the body-local parameters `overlay` in
    /// scope.
    pub fn lower_type_path_with_overlay(
        &self,
        head: PathHead,
        segments: &[Name],
        overlay: &[ParamTy],
    ) -> LoweringTy {
        self.lowering(overlay, HolePolicy::Allowed).lower_path(
            head,
            segments,
            Vec::new(),
            Vec::new(),
            TypePosition::Existential,
        )
    }

    /// "Did you mean" candidates for an unresolved type path: every
    /// namespace of this package that declares the item and whose path ends
    /// with the namespaces written, spelled as its fully qualified `root...`
    /// path. For a bare name that is every namespace declaring it; for
    /// `sub.Item` it is the `root.….sub.Item` the path would have to be
    /// written as.
    pub(crate) fn type_suggestions(&self, segments: &[Name]) -> Box<[Name]> {
        self.qualified_suggestions(segments, |items, item| items.types.contains_key(item))
    }

    /// [`Self::type_suggestions`] for an unresolved QUALIFIED value path
    /// (`sub.make`): the `root.….sub.make` it would have to be written as.
    /// A path whose item no namespace declares may name a member of a type
    /// instead (`sub.Kind.A`, `sub.Cls.make`): then the longest prefix that
    /// is a type path is suggested, with the members written after it. A
    /// bare name gets none — a misspelled local is the likelier mistake, and
    /// listing every namespace that declares the name would bury it.
    pub(crate) fn value_suggestions(&self, segments: &[Name]) -> Box<[Name]> {
        if segments.len() < 2 {
            return Box::new([]);
        }
        let direct =
            self.qualified_suggestions(segments, |items, item| items.values.contains_key(item));
        if !direct.is_empty() {
            return direct;
        }
        (2..segments.len())
            .rev()
            .map(|split| segments.split_at(split))
            .find_map(|(type_path, members)| {
                let types = self.type_suggestions(type_path);
                (!types.is_empty()).then(|| {
                    types
                        .iter()
                        .map(|ty| {
                            Name::new(
                                std::iter::once(ty.as_str())
                                    .chain(members.iter().map(Name::as_str))
                                    .collect::<Vec<_>>()
                                    .join("."),
                            )
                        })
                        .collect()
                })
            })
            .unwrap_or_default()
    }

    /// The fully qualified `root.…` path of every namespace of this package
    /// that `declares` the path's item and whose own path ends with the
    /// namespaces written — the first [`MAX_SUGGESTIONS`] of them. The
    /// namespace the path would have named had it been read relative to the
    /// writer's (the reading this language does not have) comes first; the
    /// rest are sorted.
    fn qualified_suggestions(
        &self,
        segments: &[Name],
        declares: impl Fn(&baml_compiler2_hir::namespace::NamespaceItems<'db>, &Name) -> bool,
    ) -> Box<[Name]> {
        let Some((item, written_ns)) = segments.split_last() else {
            return Box::new([]);
        };
        let relative: Vec<&Name> = self.ns_context.iter().chain(written_ns).collect();
        let mut candidates: Vec<(bool, &[Name])> = self
            .package_items
            .namespaces
            .iter()
            .filter(|(ns_path, ns_items)| ns_path.ends_with(written_ns) && declares(ns_items, item))
            .map(|(ns_path, _)| {
                (
                    !ns_path.iter().eq(relative.iter().copied()),
                    ns_path.as_slice(),
                )
            })
            .collect();
        candidates.sort();
        candidates.truncate(MAX_SUGGESTIONS);
        candidates
            .into_iter()
            .map(|(_, ns_path)| {
                Name::new(
                    std::iter::once("root")
                        .chain(ns_path.iter().map(Name::as_str))
                        .chain(std::iter::once(item.as_str()))
                        .collect::<Vec<_>>()
                        .join("."),
                )
            })
            .collect()
    }

    /// HIR's reading of a WRITTEN type path's first segment
    /// ([`baml_compiler2_hir::package::path_head`]), for the paths that have
    /// no recorded head: pattern classes, paths the checker spells itself.
    pub fn path_head(&self, segments: &[Name]) -> PathHead {
        baml_compiler2_hir::package::path_head(
            self.db,
            self.package_items.root,
            &self.ns_context,
            segments,
        )
    }

    /// The lexical generic parameter named `name`, innermost frame first:
    /// the names that shadow every item in a type position.
    pub(crate) fn lexical_generic(&self, name: &Name) -> Option<&ParamTy> {
        self.generic_params
            .iter()
            .rev()
            .find(|param| param.name() == name)
    }

    /// The package `segments` would have started at, had an item of this
    /// namespace not claimed its head: `Some` exactly when `head` is plain
    /// for that reason. The item is what the path reads; the package is
    /// unreachable by that name from here (`TYPE_SYSTEM.md` § Declarations,
    /// Packages, and Names) — what a diagnostic about the path should say.
    pub(crate) fn package_shadowed_by_item(
        &self,
        head: PathHead,
        segments: &[Name],
    ) -> Option<Name> {
        match (head, segments) {
            (PathHead::Plain, [first, _, ..])
                if baml_compiler2_hir::namespace::namespace_declares(
                    self.db,
                    self.package_items.root,
                    &self.ns_context,
                    first,
                ) && baml_compiler2_hir::package::path_package(
                    self.db,
                    self.package_items.root,
                    first,
                )
                .is_some() =>
            {
                Some(first.clone())
            }
            _ => None,
        }
    }

    /// HIR's reading of a type path's first segment as `origin` says it was
    /// written ([`baml_compiler2_hir::package::path_head_for`]): annotations
    /// and constructor heads carry their origin with them.
    pub fn type_path_head(&self, origin: baml_base::PathOrigin, segments: &[Name]) -> PathHead {
        baml_compiler2_hir::package::path_head_for(
            self.db,
            self.package_items.root,
            &self.ns_context,
            origin,
            segments,
        )
    }

    /// The items of a source-served package this context can read: its own
    /// (the context's table) or another's.
    fn source_items(
        &self,
        package: baml_base::SourceRoot,
    ) -> &'db baml_compiler2_hir::package::PackageItems<'db> {
        if package == self.package_items.root {
            self.package_items
        } else {
            baml_compiler2_hir::package::package_items(self.db, package)
        }
    }

    /// The type `segments` names, read from `head`, when the WHOLE path is
    /// the item's own path. There are two ways to name an item, and no third:
    /// (1) its bare name, from the namespace that declares it;
    /// (2) its fully qualified path — `root.<namespaces>.<Item>` in this
    /// package, `<edge>.<namespaces>.<Item>` in one it reaches — which is
    /// what a [`PathHead::Package`] head reads.
    ///
    /// `Cart.empty` starts at a local item and continues with a member of
    /// it, so it is not an item path and is not answered here: the caller
    /// resolves the item (`Cart`, a one-segment prefix under the same head)
    /// and reads the rest as members. A plain head is never read as a
    /// NAMESPACE relative to the current one: `sub.Item` does not reach a
    /// child namespace `sub`.
    ///
    /// A package and an own item spelled alike (`#4543`, pinned by
    /// `reflect_shadowing`): the item claims the head
    /// ([`baml_compiler2_hir::package::path_head`]), so the path arrives
    /// `Plain` and the caller reads its one-segment prefix as the bare name. A `Lang`
    /// head — a package the compiler named by identity — has no such
    /// fallback: nothing in scope is read for it.
    pub(crate) fn resolve_type(
        &self,
        head: PathHead,
        segments: &[Name],
    ) -> Option<ResolvedTypeDefinition<'db>> {
        if let PathHead::Package(package) | PathHead::Lang(package) = head
            && let Some((item, namespace)) = segments[1..].split_last()
        {
            // A served dependency answers from its interface ONLY: it has
            // no files (`definition_of`).
            if is_served_from_interface(self.db, package) {
                if let Some(exported) =
                    crate::package_interface::exported_type_row(self.db, package, namespace, item)
                {
                    return Some(ResolvedTypeDefinition::Exported(exported));
                }
            } else if let Some(def) = self.source_items(package).lookup_type(namespace, item) {
                return Some(ResolvedTypeDefinition::Source(def));
            }
        }

        if let PathHead::Package(_) | PathHead::Plain = head
            && let [item] = segments
            && let Some(def) = self.package_items.lookup_type(&self.ns_context, item)
        {
            return Some(ResolvedTypeDefinition::Source(def));
        }

        None
    }

    /// `Self::resolve_type` for the value namespace (functions, clients,
    /// lets), with ONE answer per lane: a source-served package's definition,
    /// or a served package's exported function or top-level binding by its
    /// identity.
    pub fn resolve_value(&self, head: PathHead, segments: &[Name]) -> Option<ResolvedValue<'db>> {
        if let PathHead::Package(package) | PathHead::Lang(package) = head
            && let Some((item, namespace)) = segments[1..].split_last()
        {
            let cross_package = package != self.package_items.root;
            if is_served_from_interface(self.db, package) {
                if let Some(function) =
                    crate::extern_loc::extern_function_named(self.db, package, namespace, item)
                    && (!cross_package
                        || !crate::extern_loc::extern_function_row(self.db, function)
                            .is_language_internal)
                {
                    return Some(ResolvedValue::External(function));
                }
                if let Some(binding) =
                    crate::extern_loc::mounted_let_named(self.db, package, namespace, item)
                {
                    return Some(ResolvedValue::ExternalLet(binding));
                }
            } else if let Some(def) = self.source_items(package).lookup_value(namespace, item)
                && (!cross_package || !def.is_language_internal(self.db))
            {
                return Some(ResolvedValue::Source(def));
            }
        }
        if let PathHead::Package(_) | PathHead::Plain = head
            && let [item] = segments
            && let Some(def) = self.package_items.lookup_value(&self.ns_context, item)
        {
            return Some(ResolvedValue::Source(def));
        }
        None
    }
}

impl<'db> ResolvedTypeDefinition<'db> {
    fn is_enum(&self) -> bool {
        matches!(
            self,
            Self::Source(Definition::Enum(_)) | Self::Exported(ExportedType::Enum { .. })
        )
    }

    /// The literal type `Enum.Variant` when this is an enum declaring
    /// `variant`; `short` is the enum's own name as written.
    fn enum_variant(
        &self,
        db: &'db dyn baml_compiler2_hir::Db,
        short: &Name,
        variant: &Name,
    ) -> Option<LoweringTy> {
        let qtn = match self {
            Self::Source(def @ Definition::Enum(enum_loc)) => enum_data(db, *enum_loc)
                .variants
                .iter()
                .any(|declared| declared.name == *variant)
                .then(|| qualify_def(db, *def, short)),
            Self::Exported(ExportedType::Enum { qtn, variants, .. }) => {
                variants.contains(variant).then(|| qtn.clone())
            }
            _ => None,
        }?;
        Some(LoweringTy::EnumVariant(qtn, variant.clone()))
    }
}

/// One lowering call over a [`LowerCtx`]: what its position allows, and what
/// it reports.
struct Lowering<'a, 'db> {
    env: &'a LowerCtx<'db>,
    /// Body-local rigid parameters, innermost of the frame.
    overlay: &'a [ParamTy],
    holes: HolePolicy,
    /// Whether an interface existential with a `_` in it is left without its
    /// defaulted associated types, for inference to fill in once each hole is
    /// a variable: a default may mention an argument that is still a hole.
    /// Set for annotations inside a body.
    defer_hole_defaults: bool,
    /// The innermost reference currently lowering - the anchor diagnostics
    /// report at.
    at: Option<TypeRefId>,
    /// The sink; `None` for a silent call, which also skips the bound
    /// judgments only a diagnostic would read.
    diags: Option<Vec<LoweringDiag>>,
}

impl Lowering<'_, '_> {
    fn lower_reporting(
        mut self,
        store: &TypeRefStore,
        id: TypeRefId,
        position: TypePosition,
    ) -> (LoweringTy, Vec<LoweringDiag>) {
        self.diags = Some(Vec::new());
        let ty = self.lower_at(store, id, position);
        (ty, self.diags.unwrap_or_default())
    }

    fn report(&mut self, error: TirTypeError) {
        if let (Some(diags), Some(type_ref)) = (&mut self.diags, self.at) {
            diags.push(LoweringDiag { type_ref, error });
        }
    }

    fn report_type_errors(&mut self, errors: impl IntoIterator<Item = TirTypeError>) {
        for error in errors {
            self.report(error);
        }
    }

    fn report_arity(&mut self, name: &Name, got: usize, expected: usize) {
        if got != expected {
            self.report(TirTypeError::WrongNumberOfTypeArgs {
                type_name: name.clone(),
                expected,
                got,
            });
        }
    }

    /// Generic-arity recovery: a wrong count is reported, extras are
    /// truncated and missing arguments padded with `Error`.
    fn fit_arity(&mut self, name: &Name, args: &mut Vec<LoweringTy>, expected: usize) {
        self.report_arity(name, args.len(), expected);
        args.resize_with(expected, LoweringTy::error);
    }

    fn lower(&mut self, store: &TypeRefStore, id: TypeRefId) -> LoweringTy {
        self.lower_at(store, id, TypePosition::Existential)
    }

    fn lower_boxed(&mut self, store: &TypeRefStore, id: TypeRefId) -> Box<LoweringTy> {
        Box::new(self.lower(store, id))
    }

    fn lower_all<C: FromIterator<LoweringTy>>(
        &mut self,
        store: &TypeRefStore,
        ids: &[TypeRefId],
    ) -> C {
        ids.iter().map(|&id| self.lower(store, id)).collect()
    }

    fn lower_at(
        &mut self,
        store: &TypeRefStore,
        id: TypeRefId,
        position: TypePosition,
    ) -> LoweringTy {
        let enclosing = self.at.replace(id);
        let ty = self.lower_kind(store, id, position);
        self.at = enclosing;
        ty
    }

    fn lower_kind(
        &mut self,
        store: &TypeRefStore,
        id: TypeRefId,
        position: TypePosition,
    ) -> LoweringTy {
        match &store[id].kind {
            TypeRefKind::Int => LoweringTy::int(),
            TypeRefKind::Bigint => LoweringTy::Bigint,
            TypeRefKind::Float => LoweringTy::float(),
            TypeRefKind::String => LoweringTy::string(),
            TypeRefKind::Bool => LoweringTy::bool(),
            TypeRefKind::Null(_) => LoweringTy::null(),
            TypeRefKind::Never => LoweringTy::never(),
            TypeRefKind::Uint8Array => LoweringTy::Uint8Array,
            TypeRefKind::Unknown => LoweringTy::Unknown,
            TypeRefKind::Type => LoweringTy::Type,
            TypeRefKind::Optional { inner } => LoweringTy::optional(self.lower(store, *inner)),
            TypeRefKind::List { inner } => LoweringTy::list(self.lower(store, *inner)),
            TypeRefKind::Map { key, value } => LoweringTy::Map {
                key: self.lower_boxed(store, *key),
                value: self.lower_boxed(store, *value),
            },
            TypeRefKind::Union { variants } => {
                LoweringTy::union(variants.iter().map(|&variant| self.lower(store, variant)))
            }
            TypeRefKind::Tuple { elements } => LoweringTy::Tuple(self.lower_all(store, elements)),
            TypeRefKind::Literal { value } => {
                LoweringTy::Literal(value.clone(), Freshness::Regular)
            }
            TypeRefKind::Function {
                params,
                ret,
                throws,
            } => LoweringTy::Function {
                params: params
                    .iter()
                    .map(|param| LoweringFunctionParamTy {
                        name: param.name.clone(),
                        ty: self.lower(store, param.ty),
                        mode: if param.optional {
                            baml_type::FunctionParamMode::Optional
                        } else {
                            baml_type::FunctionParamMode::Required
                        },
                    })
                    .collect(),
                ret: self.lower_boxed(store, *ret),
                throws: match throws {
                    Some(throws) => self.lower_boxed(store, *throws),
                    None if position == TypePosition::ExtractionContract => {
                        Box::new(LoweringTy::Unknown)
                    }
                    // Elaboration rewrites every legal omitted throws into a
                    // synthetic effect param; a survivor here is the ILLEGAL
                    // position - it recovers as `never` (E0151).
                    None => {
                        self.report(TirTypeError::FunctionTypeMissingThrows);
                        Box::new(LoweringTy::never())
                    }
                },
            },
            TypeRefKind::Path {
                path,
                generic_args,
                associated_type_bindings,
            } => {
                let head = self.env.type_path_head(path.origin(), path);
                let args = self.lower_type_arguments(store, head, path, generic_args);
                let bindings = associated_type_bindings
                    .iter()
                    .map(|binding| (binding.name.clone(), self.lower(store, binding.ty)))
                    .collect();
                self.lower_path(head, path, args, bindings, position)
            }
            // `T.Output` / `(T as I).Output`.
            TypeRefKind::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => {
                let base = self.lower(store, *base);
                let Some(interface) = interface else {
                    return self.project(base, member);
                };
                // The qualifier names the interface to project *through* -
                // a constraint shape, not an existential value: written
                // pins participate in validating the projection, unwritten
                // members are neither demanded nor default-filled.
                let qualifier = self.lower_at(store, *interface, TypePosition::ConstraintHead);
                self.determine_projection(&base, Some(&qualifier), member)
            }
            // `_` lowers to the hole node WHERE THE POSITION CAN FILL IT
            // (inference instantiates a fresh table variable; a partial
            // `throws` clause opens to its body's effect).
            TypeRefKind::Infer => {
                let refused = match self.holes {
                    HolePolicy::Allowed => return LoweringTy::infer(),
                    HolePolicy::Forbidden => TirTypeError::CannotInferType,
                    HolePolicy::ForbiddenInAliasArgument => TirTypeError::WildcardInAliasArgument,
                };
                self.report(refused);
                LoweringTy::error()
            }
            // `Missing` is an omitted annotation and `Error` an unparsable
            // one: the parse reported both.
            TypeRefKind::Error | TypeRefKind::Missing => LoweringTy::error(),
        }
    }

    /// The written arguments of the type path `segments`.
    ///
    /// A `_` may not stand anywhere in an argument of a generic alias. An
    /// alias is replaced by its body here, and lowering runs without
    /// inference, so a `_` in a lowered type has no identity: the body would
    /// copy it. With `type Pair<T> = (T, T)`, `Pair<_>` would become `(_, _)`,
    /// two unrelated unknown types, and accept `(1, "x")`. Each written `_`
    /// must stay one unknown type.
    ///
    /// Supporting it takes an identity for each written `_`, given here:
    /// `Pair<_>` becomes `(_#1, _#1)`, and inference makes one variable for
    /// each identity. Replacement then still happens only in lowering, and no
    /// alias use has to wait for inference. It also takes a delayed check of
    /// the alias's declared bounds on that argument, once inference has solved
    /// it, because the replaced type no longer names the alias.
    ///
    /// rustc lowers the types in a body with the inference context at hand, so
    /// its `_` is already a variable when the alias is replaced. It does not
    /// enforce bounds on an alias's parameters, so it has no counterpart to
    /// the delayed check.
    fn lower_type_arguments(
        &mut self,
        store: &TypeRefStore,
        head: PathHead,
        segments: &[Name],
        args: &[TypeRefId],
    ) -> Vec<LoweringTy> {
        let outer = self.holes;
        // Where a `_` is refused already, it is for the reason the enclosing
        // position gives.
        if outer == HolePolicy::Allowed
            && !args.is_empty()
            && self.path_generic_param(head, segments).is_none()
            && self.env.names_generic_alias(head, segments)
        {
            self.holes = HolePolicy::ForbiddenInAliasArgument;
        }
        let args = self.lower_all(store, args);
        self.holes = outer;
        args
    }

    fn collect_throws_aliases(
        &mut self,
        store: &TypeRefStore,
        id: TypeRefId,
        out: &mut ThrowsAliases,
    ) {
        match &store[id].kind {
            TypeRefKind::Union { variants } => {
                for &variant in variants {
                    self.collect_throws_aliases(store, variant, out);
                }
            }
            // `E?` is `E | null`, and `null` is a member of its own.
            TypeRefKind::Optional { inner } => self.collect_throws_aliases(store, *inner, out),
            TypeRefKind::Path {
                path, generic_args, ..
            } => {
                let lowered = self.lower(store, id);
                if generic_args.is_empty() {
                    if matches!(lowered, LoweringTy::TypeAlias(..)) {
                        out.named.push(reject_holes(&lowered));
                    }
                    return;
                }
                let head = self.env.type_path_head(path.origin(), path);
                if self.path_generic_param(head, path).is_none()
                    && self.env.names_generic_alias(head, path)
                    && !lowered.contains_error()
                    && !lowered.contains_hole()
                {
                    out.uses.push(ThrowsAliasUse {
                        written: store.display(id).to_string(),
                        replaced: reject_holes(&lowered),
                    });
                }
            }
            _ => {}
        }
    }

    // -- Projections -----------------------------------------------------------

    /// `base.member` with no written qualifier. Reduction stays with the fact
    /// oracle; lowering just builds the node.
    fn project(&mut self, base: LoweringTy, member: &Name) -> LoweringTy {
        match self.scope_projection_interface(&base, member) {
            Some(interface) => LoweringTy::AssociatedTypeProjection {
                base: Box::new(base),
                interface: Box::new(interface),
                member: member.clone(),
            },
            None => self.determine_projection(&base, None, member),
        }
    }

    /// Project a dotted path's trailing `members` off `base`, one by one.
    fn project_path(&mut self, mut base: LoweringTy, members: &[Name]) -> LoweringTy {
        for member in members {
            base = self.project(base, member);
            if matches!(base, LoweringTy::Error) {
                break;
            }
        }
        base
    }

    /// `(base as qualifier).member` through the full determination: bound
    /// conjunctions, `requires` closures, impls. It judges closed shapes, so
    /// a hole in the base or the qualifier cannot name an interface.
    fn determine_projection(
        &mut self,
        base: &LoweringTy,
        qualifier: Option<&LoweringTy>,
        member: &Name,
    ) -> LoweringTy {
        let (Ok(base), Ok(qualifier)) = (
            baml_type::Ty::try_from(base),
            qualifier.map(baml_type::Ty::try_from).transpose(),
        ) else {
            self.report(TirTypeError::WildcardInProjectionSubject);
            return LoweringTy::error();
        };
        let viewer = self.env.package_items.root;
        let lowered = crate::interfaces::lower_projection(
            viewer,
            &self.env.facts(),
            base,
            qualifier.as_ref(),
            member.clone(),
            self.env.concrete_projections,
        );
        self.report_type_errors(lowered.diagnostics);
        lowered.ty.into()
    }

    /// The interface the scope itself says `base.member` projects through,
    /// without asking the impls: for a type variable, the UNIQUE bound in its
    /// conjunction whose interface declares `member`, unless another bound
    /// requires a different interface that does; for an existential,
    /// itself; for the concrete `Self` of an implements block, the block's
    /// WRITTEN interface target. `None` leaves it to
    /// [`Self::determine_projection`].
    fn scope_projection_interface(
        &self,
        base: &LoweringTy,
        member: &Name,
    ) -> Option<LoweringInterface> {
        let db = self.env.db;
        let declares = |name: &DeclName| {
            crate::interfaces::interface_declares_member(
                db,
                name,
                member,
                crate::interfaces::MemberNamespace::Type,
            )
        };
        // The pins of a bound or an impl target stay behind: they are facts
        // about the base, not part of which member this is.
        let at_arguments = |interface: &baml_type::Interface| {
            LoweringInterface::new(
                interface.name.clone(),
                interface.generics.iter().map(Into::into).collect(),
                Box::new([]),
            )
        };
        match base {
            // Without the associated types its bound states: reading one member
            // would otherwise mean reading them all.
            LoweringTy::TypeVar(param)
                if let Some(own) = &self.env.self_block
                    && own.self_param == *param
                    && declares(&own.interface.name) =>
            {
                Some(at_arguments(&own.interface))
            }
            LoweringTy::TypeVar(param) => {
                let bounds = self.env.bounds.get(param)?;
                let mut declaring = bounds.iter().filter(|bound| declares(&bound.name));
                let only = declaring.next()?;
                let contested = declaring.next().is_some()
                    || bounds
                        .iter()
                        .filter(|bound| bound.name != only.name)
                        .filter_map(|bound| interface_ref_of(db, &bound.name))
                        .flat_map(|bound| crate::layout::interface_requires_closure(db, bound))
                        .map(|required| crate::layout::interface_head(db, required))
                        .any(|required| required != only.name && declares(&required));
                (!contested).then(|| at_arguments(only))
            }
            LoweringTy::Interface(name, args, pins) => declares(name)
                .then(|| LoweringInterface::new(name.clone(), args.clone(), pins.clone())),
            // A chained step (`T.Item.Sub`): the previous member's declared
            // bound (`type Item extends J`), realized at its qualifier, is
            // what declares the next member. A hole anywhere in the chain
            // fails to determine.
            LoweringTy::AssociatedTypeProjection {
                base,
                interface,
                member: previous,
            } => {
                let interface = baml_type::Interface::try_from(interface.as_ref().clone()).ok()?;
                let base = baml_type::Ty::try_from(base.as_ref()).ok()?;
                crate::impls::realized_assoc_bound_plain(db, &interface, &base, previous)?
                    .as_interface()
                    .filter(|bound| declares(&bound.name))
                    .map(|bound| at_arguments(&bound))
            }
            _ if Some(base) == self.env.self_ty.as_ref() => self
                .env
                .self_impl_target
                .as_ref()
                .filter(|target| declares(&target.name))
                .map(at_arguments),
            _ => None,
        }
    }

    // -- Paths -----------------------------------------------------------------

    /// The generic parameter in scope that the path `segments` starts with.
    /// Nothing shadows a package the compiler named by identity.
    fn path_generic_param(&self, head: PathHead, segments: &[Name]) -> Option<&ParamTy> {
        if matches!(head, PathHead::Lang(_)) {
            return None;
        }
        self.overlay
            .iter()
            .rev()
            .find(|param| param.name() == &segments[0])
            .or_else(|| self.env.lexical_generic(&segments[0]))
    }

    /// Lowers a type path. `head` is HIR's reading of the first segment
    /// ([`PathHead`]).
    fn lower_path(
        &mut self,
        head: PathHead,
        segments: &[Name],
        args: Vec<LoweringTy>,
        bindings: Vec<(Name, LoweringTy)>,
        position: TypePosition,
    ) -> LoweringTy {
        let (short, prefix) = segments.split_last().expect("type paths are never empty");
        let members = &segments[1..];
        let applied = !args.is_empty() || !bindings.is_empty();

        // Lexical generic names shadow nominal type definitions, as in Rust: a
        // path rooted in such a name is a projection off the type variable,
        // whatever follows — never a package or namespace path with the same
        // spelling, and never a generic instantiation (a projection takes no
        // arguments; written ones are an arity error). Associated types are
        // NOT in the frame and have no bare spelling: a reference must be
        // written `Self.X`, so a bare associated-type name falls through to
        // ordinary resolution and diagnoses unresolved.
        if let Some(param) = self.path_generic_param(head, segments) {
            let param = LoweringTy::TypeVar(param.clone());
            if !members.is_empty() {
                self.report_arity(short, args.len() + bindings.len(), 0);
            } else {
                self.report_arity(short, args.len(), 0);
                self.reject_non_interface_bindings(&bindings);
            }
            return self.project_path(param, members);
        }

        if let Some(definition) = self.env.resolve_type(head, segments) {
            return self.lower_definition(&definition, short, args, bindings, position);
        }

        // `Enum.Variant` read as a literal type.
        let owner = (!prefix.is_empty() && !applied)
            .then(|| self.env.resolve_type(head, prefix))
            .flatten();
        if let Some(owner) = &owner
            && let Some(variant) = owner.enum_variant(self.env.db, &prefix[prefix.len() - 1], short)
        {
            return variant;
        }

        // `Self` under a concrete impl owner. An interface frame's `Self` is
        // a param, read above.
        if segments[0].as_str() == "Self"
            && (members.is_empty() || !applied)
            && let Some(self_ty) = &self.env.self_ty
        {
            self.report_arity(short, args.len(), 0);
            self.reject_non_interface_bindings(&bindings);
            return self.project_path(self_ty.clone(), members);
        }

        // A type-headed prefix (`ArrayIterator.Element`), after enum variants
        // had first refusal: an enum's dotted member is a variant only.
        if !prefix.is_empty()
            && !applied
            && !owner.is_some_and(|owner| owner.is_enum())
            && let Some(base) = self.probe_projection_prefix(head, prefix)
        {
            let base = reject_holes(&base);
            if let Some(interface) =
                crate::interfaces::interface_base_without_member_pin(self.env.db, &base, short)
            {
                self.report_type_errors([TirTypeError::InterfaceProjectionBase {
                    interface,
                    member: short.clone(),
                }]);
                return LoweringTy::error();
            }
            return self.determine_projection(&base.into(), None, short);
        }

        self.report(TirTypeError::UnresolvedType {
            name: join_path(segments),
            suggestions: self.env.type_suggestions(segments),
        });
        if let Some(name) = self.env.package_shadowed_by_item(head, segments) {
            self.report_type_errors([TirTypeError::ItemShadowsPackage { name }]);
        }
        LoweringTy::error()
    }

    /// A projection's PREFIX read as a type path of its own, silently: `None`
    /// for one that does not name a type, which the caller reports as the
    /// ordinary unresolved path. A prefix that is itself a projection
    /// (`IntHolder.Item` of `IntHolder.Item.Inner`) resolves recursively. It
    /// lowers as a constraint head, so an interface-named prefix reaches the
    /// caller's projection-base rejection instead of tripping the existential
    /// completeness check.
    fn probe_projection_prefix(&self, head: PathHead, prefix: &[Name]) -> Option<LoweringTy> {
        let mut probe = Lowering {
            diags: self.diags.as_ref().map(|_| Vec::new()),
            ..*self
        };
        let ty = probe.lower_path(
            head,
            prefix,
            Vec::new(),
            Vec::new(),
            TypePosition::ConstraintHead,
        );
        let clean = probe.diags.is_none_or(|diags| diags.is_empty());
        (clean && !ty.contains_error()).then_some(ty)
    }

    // -- Declarations ----------------------------------------------------------

    fn lower_definition(
        &mut self,
        definition: &ResolvedTypeDefinition<'_>,
        short: &Name,
        args: Vec<LoweringTy>,
        bindings: Vec<(Name, LoweringTy)>,
        position: TypePosition,
    ) -> LoweringTy {
        let db = self.env.db;
        match *definition {
            ResolvedTypeDefinition::Source(def) => {
                let qtn = qualify_def(db, def, short);
                match def {
                    Definition::Class(class) => {
                        let arity = class_data(db, class).generic_params.len();
                        self.lower_class_use(qtn, short, arity, args, &bindings)
                    }
                    Definition::Interface(_) => {
                        self.lower_interface_use(qtn, short, args, bindings, position)
                    }
                    Definition::Enum(_) => self.lower_enum_use(qtn, short, &args, &bindings),
                    Definition::TypeAlias(alias) => {
                        let params = type_alias_generic_frame(db, alias);
                        self.lower_type_alias_use(qtn, short, &params, args, bindings, position)
                    }
                    // Value-namespace definitions are not types.
                    Definition::Function(_) | Definition::Let(_) => LoweringTy::error(),
                }
            }
            ResolvedTypeDefinition::Exported(row) => match row {
                ExportedType::Class {
                    qtn,
                    generic_params,
                    ..
                } => {
                    self.lower_class_use(qtn.clone(), short, generic_params.len(), args, &bindings)
                }
                ExportedType::Interface { qtn, .. } => {
                    self.lower_interface_use(qtn.clone(), short, args, bindings, position)
                }
                ExportedType::Enum { qtn, .. } => {
                    self.lower_enum_use(qtn.clone(), short, &args, &bindings)
                }
                ExportedType::TypeAlias {
                    qtn,
                    generic_params,
                    ..
                } => self.lower_type_alias_use(
                    qtn.clone(),
                    short,
                    generic_params,
                    args,
                    bindings,
                    position,
                ),
            },
        }
    }

    /// A class applied to its arguments. It declares no associated types.
    fn lower_class_use(
        &mut self,
        qtn: DeclName,
        short: &Name,
        arity: usize,
        mut args: Vec<LoweringTy>,
        bindings: &[(Name, LoweringTy)],
    ) -> LoweringTy {
        self.fit_arity(short, &mut args, arity);
        self.reject_non_interface_bindings(bindings);
        class_lowering_ty(lang_roots(self.env.db), qtn, args)
    }

    /// An enum declares no parameters and no associated types.
    fn lower_enum_use(
        &mut self,
        qtn: DeclName,
        short: &Name,
        args: &[LoweringTy],
        bindings: &[(Name, LoweringTy)],
    ) -> LoweringTy {
        self.report_arity(short, args.len(), 0);
        self.reject_non_interface_bindings(bindings);
        LoweringTy::Enum(qtn)
    }

    /// An interface applied to its arguments and written associated-type pins.
    /// In existential position, defaulted members are filled and missing
    /// required ones diagnosed.
    fn lower_interface_use(
        &mut self,
        qtn: DeclName,
        short: &Name,
        mut args: Vec<LoweringTy>,
        bindings: Vec<(Name, LoweringTy)>,
        position: TypePosition,
    ) -> LoweringTy {
        let db = self.env.db;
        let Some((arity, declared)) = interface_shape(db, &qtn) else {
            // An alias of a served package, unfolded to an interface whose
            // own package no longer declares it.
            let mut pins = bindings;
            pins.sort_by(|(a, _), (b, _)| a.cmp(b));
            return LoweringTy::Interface(qtn, args.into(), pins.into());
        };
        self.fit_arity(short, &mut args, arity);
        let mut errors = Vec::new();
        let mut pins = validate_interface_pins(&qtn, &declared, bindings, &mut errors);
        let plain_args = || -> Box<[baml_type::Ty]> { args.iter().map(reject_holes).collect() };
        if self.diags.is_some() && position != TypePosition::ConstraintHead {
            let judged: Box<[(Name, baml_type::Ty)]> = pins
                .iter()
                .filter(|(_, ty)| !ty.contains_hole() && !ty.contains_error())
                .map(|(name, ty)| (name.clone(), reject_holes(ty)))
                .collect();
            if !judged.is_empty() {
                let head = baml_type::Ty::Interface(qtn.clone(), plain_args(), judged);
                errors.extend(bound_binding_violations(db, &head));
            }
        }
        // A body annotation's holes are instantiated first, so inference
        // completes the pins of an interface that has any.
        let deferred = self.defer_hole_defaults
            && args
                .iter()
                .chain(pins.iter().map(|(_, ty)| ty))
                .any(LoweringTy::contains_hole);
        if position.is_existential()
            && !deferred
            && declared
                .iter()
                .any(|name| pins.iter().all(|(pinned, _)| pinned != name))
            && let Some(meta) = interface_assoc_meta(db, &qtn)
        {
            let plain_args = plain_args();
            complete_existential_pins(
                &qtn,
                &meta.members,
                &mut pins,
                LoweringTy::error,
                |default, so_far| {
                    let self_ty = baml_type::Ty::Interface(
                        qtn.clone(),
                        plain_args.clone(),
                        so_far
                            .iter()
                            .map(|(name, ty)| (name.clone(), reject_holes(ty)))
                            .collect(),
                    );
                    crate::interfaces::realize_associated_default(
                        default,
                        &meta.params,
                        &plain_args,
                        &meta.self_param,
                        &self_ty,
                    )
                    .into()
                },
                &mut errors,
            );
        }
        pins.sort_by(|(a, _), (b, _)| a.cmp(b));
        self.report_type_errors(errors);
        LoweringTy::Interface(qtn, args.into(), pins.into())
    }

    /// A use of the alias `qtn`, replaced by what the alias denotes where it
    /// is written.
    ///
    /// - An alias on a rejected cycle is the error type.
    /// - A recursive alias stays a reference by name, apart from one written
    ///   as a header ([`AliasStanding::RecursiveHead`]).
    /// - An alias with parameters is replaced by its body, the arguments in
    ///   place of the parameters. No argument holds a `_`
    ///   (`Self::lower_type_arguments`).
    /// - An alias without parameters stays a reference by name, which the
    ///   type algebra reads through. The exception is one that names an
    ///   interface: what an interface means depends on where it is written,
    ///   so the use is lowered as a use of that interface.
    fn lower_type_alias_use(
        &mut self,
        qtn: DeclName,
        short: &Name,
        alias_params: &[ParamTy],
        mut args: Vec<LoweringTy>,
        bindings: Vec<(Name, LoweringTy)>,
        position: TypePosition,
    ) -> LoweringTy {
        let db = self.env.db;
        self.fit_arity(short, &mut args, alias_params.len());

        let place = if position.is_existential() {
            AliasPlace::Value
        } else {
            AliasPlace::Head
        };
        match crate::alias::alias_standing(db, &qtn, place) {
            AliasStanding::Rejected => return LoweringTy::error(),
            AliasStanding::RecursiveHead if position == TypePosition::ConstraintHead => {}
            AliasStanding::Recursive | AliasStanding::RecursiveHead => {
                self.reject_non_interface_bindings(&bindings);
                return LoweringTy::TypeAlias(qtn);
            }
            AliasStanding::Acyclic => {}
        }
        let template_of = |alias: &DeclName| {
            crate::alias::alias_template(db, alias, self.env.concrete_projections)
        };
        let Some(template) = template_of(&qtn) else {
            return LoweringTy::error();
        };
        if let Some(diags) = &self.diags {
            // An argument that is itself a use of an alias was judged when it
            // was lowered: `Id<Id<Needs<Bad>>>` is one mistake.
            let mut errors =
                crate::interfaces::alias_use_bound_errors(self.env.facts(), &qtn, &args);
            errors.retain(|error| !is_reported(diags, error));
            self.report_type_errors(errors);
        }
        let arg_sizes: Vec<u64> = args.iter().map(crate::alias::node_count).collect();
        if template.instantiated_size(&arg_sizes) > crate::alias::MAX_ALIAS_EXPANSION_NODES {
            self.report(TirTypeError::TypeAliasUseTooLarge {
                alias: short.clone(),
                limit: crate::alias::MAX_ALIAS_EXPANSION_NODES,
            });
            return LoweringTy::error();
        }
        let args: Vec<baml_type::Ty> = args.iter().map(reject_holes).collect();
        let mut replaced = template.instantiate(&args);
        // A header has to be an interface, so one that is an alias of a
        // recursive alias, which the right-hand side kept by name, is read
        // through to it.
        let mut read = vec![qtn.clone()];
        while position == TypePosition::ConstraintHead
            && let baml_type::Ty::TypeAlias(next) = replaced.clone()
            && !read.contains(&next)
            && matches!(
                crate::alias::alias_standing(db, &next, AliasPlace::Head),
                AliasStanding::Acyclic | AliasStanding::RecursiveHead
            )
            && let Some(next_template) = template_of(&next)
        {
            read.push(next);
            replaced = next_template.body;
        }
        let baml_type::Ty::Interface(interface, interface_args, written) = replaced else {
            self.reject_non_interface_bindings(&bindings);
            return if alias_params.is_empty() {
                LoweringTy::TypeAlias(qtn)
            } else {
                replaced.into()
            };
        };
        if bindings.is_empty() {
            // A bare use of a parameterless alias of an interface with no
            // associated types has nothing for its position to add.
            if alias_params.is_empty()
                && position.is_existential()
                && interface_shape(db, &interface).is_none_or(|(_, assocs)| assocs.is_empty())
            {
                return LoweringTy::TypeAlias(qtn);
            }
            // An alias that is just one of its parameters (`type Id<T> = T`)
            // passes its argument through. The argument was lowered where it
            // was written, so its own position already shaped it.
            if matches!(template.body, baml_type::Ty::TypeVar(_)) {
                return baml_type::Ty::Interface(interface, interface_args, written).into();
            }
        }
        let pins = written.into_iter().map(|(name, ty)| (name, ty.into()));
        let pins = pins.chain(bindings).collect();
        let interface_args = interface_args.into_iter().map(Into::into).collect();
        let short = interface.name().clone();
        self.lower_interface_use(interface, &short, interface_args, pins, position)
    }

    fn reject_non_interface_bindings(&mut self, bindings: &[(Name, LoweringTy)]) {
        self.report_type_errors(
            bindings
                .iter()
                .map(|(name, _)| TirTypeError::UnresolvedType {
                    name: name.clone(),
                    suggestions: Box::new([]),
                }),
        );
    }
}

/// Whether lowering already reported `error`.
fn is_reported(reported: &[LoweringDiag], error: &TirTypeError) -> bool {
    reported.iter().any(|diag| diag.error == *error)
}

fn join_path<'a>(segments: impl IntoIterator<Item = &'a Name>) -> Name {
    Name::new(
        segments
            .into_iter()
            .map(Name::as_str)
            .collect::<Vec<_>>()
            .join("."),
    )
}

/// Substitutes generic parameters by FRAME INDEX: `TypeVar(p)` becomes
/// `args[p.index()]` (absent slots stay symbolic). The instantiation fold
/// for call sites and constructors; flag-short-circuited.
pub fn substitute_params(ty: &Ty, args: &[Ty]) -> Ty {
    if !ty.flags().contains(TypeFlags::HAS_TYPEVAR) {
        return ty.clone();
    }
    if let InferTy::TypeVar(param) = ty.kind()
        && let Some(replacement) = args.get(param.index() as usize)
    {
        return replacement.clone();
    }
    ty.map_children(|child| substitute_params(child, args))
}

/// [`substitute_params`] for one arm of a union `Self`. `args` binds `Self`
/// (slot 0) to the union and `arm_args` binds it to the arm. A bare `Self`
/// is the union, but an associated-type projection is taken over the arm:
/// the value's own impl binds it, and the arms of one union can bind it
/// differently.
pub(crate) fn substitute_params_through_arm(ty: &Ty, args: &[Ty], arm_args: &[Ty]) -> Ty {
    if !ty.flags().contains(TypeFlags::HAS_TYPEVAR) {
        return ty.clone();
    }
    match ty.kind() {
        InferTy::AssociatedTypeProjection { .. } => substitute_params(ty, arm_args),
        InferTy::TypeVar(_) => substitute_params(ty, args),
        _ => ty.map_children(|child| substitute_params_through_arm(child, args, arm_args)),
    }
}

/// Narrows a lowered type to one with no inference hole: every hole becomes
/// the `Error` sentinel, with the closed spine around it preserved. Its
/// rejection diagnostic is the position's own (E0147), not this fold's.
pub fn reject_holes(ty: &LoweringTy) -> baml_type::Ty {
    fn holes_as_errors(ty: &LoweringTy) -> LoweringTy {
        match ty {
            LoweringTy::Infer => LoweringTy::Error,
            other => other.map_children(&mut holes_as_errors),
        }
    }
    baml_type::Ty::try_from(ty)
        .or_else(|_| baml_type::Ty::try_from(holes_as_errors(ty)))
        .unwrap_or_else(|_| unreachable!("every hole was replaced"))
}

// -- Nominal types ------------------------------------------------------------

/// The qualified name of a definition as its own file's package and
/// namespace spell it - the one shared constructor for turning an item
/// resolution back into the type vocabulary's name.
pub fn qualify_def<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    def: Definition<'db>,
    name: &Name,
) -> DeclName {
    let info = file_package(db, def.file(db));
    DeclName::in_root(info.root, info.namespace_path, name.clone())
}

/// The qualified name a class definition contributes.
pub fn class_qualified_name<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> DeclName {
    qualify_def(db, Definition::Class(class), &class_data(db, class).name)
}

/// The qualified name an interface definition contributes.
pub fn interface_qualified_name<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceLoc<'db>,
) -> DeclName {
    qualify_def(
        db,
        Definition::Interface(interface),
        &interface_data(db, interface).name,
    )
}

/// The type a class reference denotes in the lowering vocabulary. The single
/// constructor for class types in the lowering chain, shared by annotation
/// lowering and [`class_self_ty`].
///
/// A builtin's carrier class denotes the builtin: `baml.Array<T>` IS `T[]`,
/// `class baml.media.Image` IS `image` - a value of the carrier class is the
/// primitive at runtime, so the class spelling, `self` inside the class's own
/// methods and implements blocks included, must be the structural type or an
/// in-class impl's for-target would be a nominal type no value ever inhabits.
/// The compiler alias registry decides ([`baml_type::compiler_aliases`]),
/// keyed on the installed language root and the full definition path, so a
/// user-defined `class Array<T>` stays nominal.
pub fn class_lowering_ty(lang: LangRoots, qtn: DeclName, args: Vec<LoweringTy>) -> LoweringTy {
    let carried = compiler_aliases::by_definition(lang, &qtn)
        .and_then(|alias| alias.class_carrier(args.len()));
    match (carried, args.as_slice()) {
        (Some(AliasTarget::Future), [value, error]) => {
            LoweringTy::Future(Box::new(value.clone()), Box::new(error.clone()))
        }
        (Some(AliasTarget::List), [element]) => LoweringTy::list(element.clone()),
        (Some(AliasTarget::Map), [key, value]) => LoweringTy::Map {
            key: Box::new(key.clone()),
            value: Box::new(value.clone()),
        },
        (Some(AliasTarget::Primitive(primitive)), []) => {
            baml_type::Ty::from_primitive(primitive).into()
        }
        (Some(AliasTarget::Type), []) => LoweringTy::Type,
        // Json expands through the alias resolver; intrinsics have no class;
        // media classes and `baml.Set` stay nominal classes.
        _ => LoweringTy::Class(qtn, args.into()),
    }
}

/// [`class_lowering_ty`]'s interned-vocabulary twin, for types minted inside
/// inference (instantiated class heads, pattern heads): same bridge decision,
/// handle children.
pub fn class_ty(lang: LangRoots, qtn: DeclName, args: Vec<Ty>) -> Ty {
    if let Some(ty) =
        compiler_aliases::by_definition(lang, &qtn).and_then(|alias| alias.lower_class(&args))
    {
        return ty;
    }
    Ty::intern(InferTy::Class(qtn, args.into()))
}

/// The type of `self` inside `class`: the class applied to its own generic
/// params as `TypeVar`s, through the same builtin bridging as written
/// annotations - so `self` in `baml.Array<T>` is `T[]`, and substituting
/// the receiver's args yields e.g. `int[]` with no per-class special case.
pub fn class_self_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> baml_type::Ty {
    let args = class_generic_frame(db, class)
        .into_iter()
        .map(LoweringTy::TypeVar)
        .collect();
    reject_holes(&class_lowering_ty(
        lang_roots(db),
        class_qualified_name(db, class),
        args,
    ))
}

/// The type an enum declaration denotes: its nominal type (enums take no
/// generic params) - the counterpart of [`class_self_ty`].
pub fn enum_self_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    enum_loc: EnumLoc<'db>,
) -> baml_type::Ty {
    let data = enum_data(db, enum_loc);
    baml_type::Ty::Enum(qualify_def(db, Definition::Enum(enum_loc), &data.name))
}

/// The concrete type a declaration denotes at its own generic params - the
/// self type an `implements` block for it is matched against, and so the
/// key of its impl surface (describe, hover, completion): [`class_self_ty`]
/// for a class (a builtin carrier bridges to its builtin, so `baml.String`
/// answers `string`), [`enum_self_ty`] for an enum. `None` for a
/// declaration that is no concrete type: an interface is an existential, an
/// alias a spelling of another type, the rest are values.
pub fn declaration_self_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    definition: Definition<'db>,
) -> Option<baml_type::Ty> {
    match definition {
        Definition::Class(class) => Some(class_self_ty(db, class)),
        Definition::Enum(enum_loc) => Some(enum_self_ty(db, enum_loc)),
        Definition::Interface(_)
        | Definition::TypeAlias(_)
        | Definition::Function(_)
        | Definition::Let(_) => None,
    }
}

// -- Generic frames -----------------------------------------------------------

/// The root frame a declaration's own generic parameters open.
fn declared_frame(declared: &[GenericParamData]) -> Vec<ParamTy> {
    let mut frame = Vec::new();
    extend_frame(&mut frame, declared);
    frame
}

fn extend_frame(frame: &mut Vec<ParamTy>, declared: &[GenericParamData]) {
    let names: Vec<Name> = declared.iter().map(|param| param.name.clone()).collect();
    ParamTy::extend_frame(frame, &names);
}

/// The root generic frame for a class.
pub fn class_generic_frame<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> Vec<ParamTy> {
    declared_frame(&class_data(db, class).generic_params)
}

/// The full interface frame: `[Self, params..]` - the positional discipline
/// every interface-scoped type (member signatures, fields, associated-type
/// bounds and defaults) lowers in, instantiated by
/// `interface_instantiation`'s vector of the same shape.
///
/// Associated types are NOT frame slots: each is uniquely determined by the
/// `(Self, interface, name)` triple and has no bare spelling. A reference is
/// written `Self.X`, lowers as a projection over the `Self` slot, and
/// reduces at use - a pinned reference substitutes its pin, a concrete
/// `Self` reduces through its impl, and a symbolic `Self` stays a rigid
/// projection.
pub fn interface_frame<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceLoc<'db>,
) -> Vec<ParamTy> {
    let mut frame = vec![ParamTy::new(0, Name::new("Self"))];
    extend_frame(&mut frame, &interface_data(db, interface).generic_params);
    frame
}

/// The interface's OWN declared params - `interface_frame`'s tail, without
/// the `Self` slot.
pub fn interface_declared_params<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceLoc<'db>,
) -> Vec<ParamTy> {
    interface_frame(db, interface).split_off(1)
}

/// The root generic frame for an impl block: its declared generics (an
/// in-body block carries its class's).
pub fn impl_frame<'db>(db: &'db dyn baml_compiler2_hir::Db, block: ImplLoc<'db>) -> Vec<ParamTy> {
    declared_frame(&impl_block_data(db, block).generics)
}

/// The root generic frame for a type alias (`type Foo<T extends B> = ...`).
pub fn type_alias_generic_frame<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: TypeAliasLoc<'db>,
) -> Vec<ParamTy> {
    declared_frame(&type_alias_data(db, alias).generic_params)
}

/// The generic frame a method's owner provides, which its own frame extends.
fn owner_frame<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> Vec<ParamTy> {
    match method_owner(db, function) {
        Some(MethodOwner::Class(class)) => class_generic_frame(db, class),
        Some(MethodOwner::Interface(interface)) => interface_frame(db, interface),
        Some(MethodOwner::Impl(block)) => impl_frame(db, block),
        None => Vec::new(),
    }
}

/// The flattened generic frame for a function: its owner's frame first, then
/// the function's own generics, then its synthetic effect params. Indices are
/// absolute frame positions.
pub fn function_generic_frame<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> Vec<ParamTy> {
    let mut frame = owner_frame(db, function);
    let data = elaborated_function_data(db, function);
    ParamTy::extend_frame(&mut frame, &data.user_generic_params);
    ParamTy::extend_frame(&mut frame, &data.synthetic_effect_params);
    frame
}

// -- Generic bounds -----------------------------------------------------------

/// Lower one generic parameter list's declared bounds to fixed point, in the
/// scope `frame` and any enclosing scope's bounds (`seed`) make.
pub(crate) fn lower_generic_bounds_fixpoint(
    db: &dyn baml_compiler2_hir::Db,
    file: baml_base::SourceFile,
    frame: &[ParamTy],
    params: &[ParamTy],
    declared: &[GenericParamData],
    store: &TypeRefStore,
    seed: ParamBounds,
) -> ParamBounds {
    let ctx = lower_ctx_for_file(db, file)
        .with_frame(frame.to_vec())
        .with_bounds(seed);
    generic_bounds_fixpoint(ctx, params, declared, store)
}

/// `ctx`'s bounds with those `declared` writes for `params`, which `ctx`'s
/// frame ends with.
///
/// - Pass 0 (silent) lowers every bound at `TypePosition::ConstraintHead`
///   against `ctx`'s own bounds, entering each parameter's outer interface
///   heads regardless of parameter order.
/// - Passes 1..K (bounded by `params.len() + 2`) re-lower bounds against the
///   accumulated bounds until nothing changes, resolving forward references
///   (`W extends Writer<S.Action, S.State>, S extends Session`) and multi-hop
///   chains (`D.Session.Action`).
/// - If any parameter's bounds are still changing at the iteration limit
///   (cyclic growth like `A extends Has<B.Out>, B extends Has<A.Out>`), those
///   unstable entries are dropped so the diagnostic pass reports them cleanly.
fn generic_bounds_fixpoint(
    mut ctx: LowerCtx<'_>,
    params: &[ParamTy],
    declared: &[GenericParamData],
    store: &TypeRefStore,
) -> ParamBounds {
    if params.is_empty() || declared.iter().all(|param| param.bounds.is_empty()) {
        return ctx.bounds;
    }
    let seed = ctx.bounds.clone();
    for pass in 0..params.len() + 2 {
        let mut next = seed.clone();
        let mut incomplete = false;
        for (param, declared) in params.iter().zip(declared) {
            let lowered: Vec<baml_type::Ty> = declared
                .bounds
                .iter()
                .map(|&bound| {
                    reject_holes(&ctx.lower_type_ref_at(store, bound, TypePosition::ConstraintHead))
                })
                .collect();
            let bounds: Vec<baml_type::Interface> = lowered
                .iter()
                .filter_map(baml_type::Ty::as_interface)
                .collect();
            incomplete |=
                bounds.len() < lowered.len() || lowered.iter().any(baml_type::contains_error);
            if !bounds.is_empty() {
                next.insert(param.clone(), bounds);
            }
        }
        if next == ctx.bounds || (pass == 0 && !incomplete) {
            return next;
        }
        let previous = std::mem::replace(&mut ctx.bounds, next);
        if pass == params.len() + 1 {
            ctx.bounds.retain(|param, bounds| {
                !params.contains(param) || previous.get(param) == Some(bounds)
            });
        }
    }
    ctx.bounds
}

/// The bounds a declaration's own parameters write, for a declaration that
/// opens its own root frame.
fn root_bounds(
    db: &dyn baml_compiler2_hir::Db,
    file: baml_base::SourceFile,
    declared: &[GenericParamData],
    store: &TypeRefStore,
) -> ParamBounds {
    let frame = declared_frame(declared);
    let seed = ParamBounds::default();
    lower_generic_bounds_fixpoint(db, file, &frame, &frame, declared, store, seed)
}

/// The declared interface bounds for a CLASS's own generic frame.
pub fn class_generic_bounds<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> ParamBounds {
    let data = class_data(db, class);
    root_bounds(db, class.file(db), &data.generic_params, &data.type_refs)
}

/// An impl block's declared generic bounds (`implements<T extends I> ... for
/// T`), conjunctive per param — the impl-scope param env.
pub fn impl_generic_bounds<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: ImplLoc<'db>,
) -> ParamBounds {
    let data = impl_block_data(db, block);
    root_bounds(db, block.file(db), &data.generics, &data.type_refs)
}

/// The interface scope's param env, keyed by `interface_frame`
/// identities: `Self` (slot 0) bounded by the interface itself at its own
/// params, plus each generic param's declared bound. Associated types are
/// not slots and contribute no env entries — a `Self.Member` projection
/// reduces through the resolver, and the member's declared `extends` bound
/// is consulted there (`realized_assoc_bound`). The
/// single env every interface-scoped lowering shares - member signatures
/// via `function_generic_bounds`, required-method and field lowering, and
/// associated-type bounds/defaults - so `Self.Member` projections resolve
/// their qualifying interface identically everywhere.
pub fn interface_scope_bounds<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceLoc<'db>,
) -> ParamBounds {
    let data = interface_data(db, interface);
    let frame = interface_frame(db, interface);
    let self_bound = interface_at_own_params(db, interface);
    lower_generic_bounds_fixpoint(
        db,
        interface.file(db),
        &frame,
        &frame[1..],
        &data.generic_params,
        &data.type_refs,
        ParamBounds::from_iter([(frame[0].clone(), vec![self_bound])]),
    )
}

/// The interface applied to its own parameters. It carries no pins: a
/// `Self.Member` projection stays symbolic inside the interface and reduces
/// through the resolver at use.
fn interface_at_own_params<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceLoc<'db>,
) -> baml_type::Interface {
    baml_type::Interface::new(
        interface_qualified_name(db, interface),
        interface_declared_params(db, interface)
            .into_iter()
            .map(baml_type::Ty::TypeVar)
            .collect(),
        Box::new([]),
    )
}

/// The declared interface bounds for a type alias's generic frame.
pub fn type_alias_generic_bounds<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: TypeAliasLoc<'db>,
) -> ParamBounds {
    let data = type_alias_data(db, alias);
    root_bounds(db, alias.file(db), &data.generic_params, &data.type_refs)
}

// -- Function scopes ----------------------------------------------------------

/// What a function's signature and body lower against. One query, because
/// the signature, its diagnostics, the body, every caller and MIR all read it.
#[derive(Debug, Clone, PartialEq)]
struct FunctionScope {
    frame: Vec<ParamTy>,
    bounds: ParamBounds,
    self_ty: Option<baml_type::Ty>,
    impl_target: Option<baml_type::Interface>,
}

#[salsa::tracked(returns(ref))]
fn function_scope<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> FunctionScope {
    let frame = function_generic_frame(db, function);
    let owner_frame = owner_frame(db, function);
    let (owner_bounds, self_ty, impl_target) = match method_owner(db, function) {
        Some(MethodOwner::Class(class)) => (
            class_generic_bounds(db, class),
            Some(class_self_ty(db, class)),
            None,
        ),
        Some(MethodOwner::Interface(interface)) => {
            (interface_scope_bounds(db, interface), None, None)
        }
        Some(MethodOwner::Impl(block)) => {
            let head = crate::impls::lower_impl_head(db, block);
            (
                impl_generic_bounds(db, block),
                Some(head.for_ty),
                head.interface,
            )
        }
        None => (ParamBounds::default(), None, None),
    };
    let data = function_data(db, function);
    let bounds = generic_bounds_fixpoint(
        lower_ctx_for_file(db, function.file(db))
            .with_frame(frame.clone())
            .with_bounds(owner_bounds)
            .with_self_ty(self_ty.clone())
            .with_impl_target(impl_target.clone()),
        &frame[owner_frame.len()..],
        &data.generic_params,
        &data.type_refs,
    );
    FunctionScope {
        frame,
        bounds,
        self_ty,
        impl_target,
    }
}

/// The declared interface bounds for a function's full generic frame
/// (class prefix + own params; effect params unbounded), keyed by the
/// same `ParamTy` identities `function_generic_frame` assigns.
pub fn function_generic_bounds<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> ParamBounds {
    function_scope(db, function).bounds.clone()
}

/// The concrete `Self` a method's OWNER provides - the class's self
/// type, or an impl block's for-target. `None` for interface owners and free
/// functions: an interface method's `Self` is its frame's universal
/// slot, never a concrete type.
pub fn owner_self_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> Option<baml_type::Ty> {
    function_scope(db, function).self_ty.clone()
}

/// The interface target written on the implements block (or free impl) that
/// owns a method - the qualifier `Self.Member` projects through in this
/// scope. `None` for plain methods and interface-owned bodies (there `Self`
/// is the frame's slot 0 and bounds qualify).
pub fn owner_impl_target<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> Option<baml_type::Interface> {
    function_scope(db, function).impl_target.clone()
}

/// The type an impl block is FOR — what `Self` denotes inside it: the lowered
/// for-target (an in-body block's is its class applied to the class's
/// generics). Together with [`impl_frame`] and [`impl_generic_bounds`] this
/// is the UNIFORM impl surface downstream consumers (emit's rule baking,
/// MIR's display names) see.
pub fn impl_self_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: ImplLoc<'db>,
) -> baml_type::Ty {
    let data = impl_block_data(db, block);
    reject_holes(
        &lower_ctx_for_file(db, block.file(db))
            .with_frame(impl_frame(db, block))
            .with_bounds(impl_generic_bounds(db, block))
            .lower_type_ref(&data.type_refs, data.for_target),
    )
}

// -- Signatures ---------------------------------------------------------------

/// A function's elaborated signature, lowered.
#[derive(Debug, Clone, PartialEq)]
pub struct FunctionSignature {
    pub generic_params: Vec<ParamTy>,
    pub params: Vec<SignatureParam>,
    pub ret: baml_type::Ty,
    /// The effective error type - total, whatever its provenance: the
    /// written clause when closed; the body-inferred effect when the clause
    /// is open (omitted `throws` means `throws _`, spec Functions rule 3);
    /// the error sentinel when the position poisons holes (an interface's
    /// dispatch contract). Nothing past inference cares which - consumers
    /// want the type, and the paired diagnostics carry the why.
    pub throws: baml_type::Ty,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SignatureParam {
    pub name: Name,
    pub ty: baml_type::Ty,
    pub has_default: bool,
}

/// Whether `function`'s signature is an interface's dispatch contract - the
/// positions where inference holes are forbidden and the `throws` contract
/// must be taken from the signature alone, never from a (default) body.
/// Generated language-internal declarations are exempt.
///
/// The ONE predicate shared by [`function_signature`] (which rejects open
/// contracts) and `callable_throws` (which defers to the signature instead
/// of inferring): if the two tested different conditions, a method matching
/// only one would either re-enter the fixpoint or lose its body's effect.
pub(crate) fn signature_is_interface_contract<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> bool {
    matches!(method_owner(db, function), Some(MethodOwner::Interface(_)))
        && !function_data(db, function).metadata.is_language_internal
}

/// A function's written `throws` clause, read in its signature's
/// environment.
#[derive(Debug, Clone, PartialEq)]
pub enum DeclaredThrows {
    /// No clause: `throws _`, the body's inferred effect alone.
    Omitted,
    /// A clause with a `_` member (spec Functions rule 3): the members it
    /// names, and beside them the body's inferred remainder.
    Partial { named: baml_type::Ty },
    /// A clause with no `_` member: exactly what it names.
    Closed(baml_type::Ty),
}

/// The written `throws` clause, lowered once in the signature's environment
/// (frame, bounds, `Self`, impl target): the one reading the signature, the
/// effect query, and the body's own throw-site check share. It reads no
/// body, so it stands outside their fixpoint. An interface contract's clause
/// is the signature's own, lowered under the contract's hole policy.
#[salsa::tracked(returns(ref))]
pub fn declared_throws<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> DeclaredThrows {
    let data = elaborated_function_data(db, function);
    let Some(throws) = data.throws else {
        return DeclaredThrows::Omitted;
    };
    let lowered = signature_lower_ctx(db, function).lower_type_ref(&data.type_refs, throws);
    // The hole is only meaningful as a top-level member; nested ones are
    // rejected like any signature hole.
    let is_hole = |member: &LoweringTy| matches!(member, LoweringTy::Infer);
    match &lowered {
        LoweringTy::Infer => DeclaredThrows::Partial {
            named: baml_type::Ty::Never,
        },
        LoweringTy::Union(members) if members.iter().any(is_hole) => {
            let mut named: Vec<_> = members
                .iter()
                .filter(|member| !is_hole(member))
                .map(reject_holes)
                .collect();
            let named = match named.len() {
                0 => baml_type::Ty::Never,
                1 => named.remove(0),
                _ => baml_type::Ty::Union(named.into()),
            };
            DeclaredThrows::Partial { named }
        }
        _ => DeclaredThrows::Closed(reject_holes(&lowered)),
    }
}

/// A use of an alias with parameters written as a member of a `throws`
/// clause (`throws Errors<int> | Timeout`).
///
/// A clause names an alias to share one set of errors across functions, and
/// such a member is judged as one: it is covered when anything it stands for
/// is thrown. Lowering replaces the use by the alias's body, so the grouping
/// is read from the clause as it is written.
#[derive(Debug, Clone, PartialEq)]
pub struct ThrowsAliasUse {
    /// The member as it is written.
    pub written: String,
    /// What lowering replaced it by.
    pub replaced: baml_type::Ty,
}

/// The aliases written as members of a `throws` clause.
///
/// Lowering replaces a use of an alias with parameters by the alias's body,
/// which can itself name an alias (`type Errors<T> = Base | T`). The lowered
/// clause cannot tell that `Base` from one written in the clause, and only a
/// written one is a declaration of its own.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ThrowsAliases {
    /// The uses of aliases with parameters.
    pub uses: Vec<ThrowsAliasUse>,
    /// The aliases without parameters, by name as lowering keeps them.
    pub named: Vec<baml_type::Ty>,
}

/// The [`ThrowsAliases`] of a function's written `throws` clause, read in
/// its signature's environment as [`declared_throws`] is.
#[salsa::tracked(returns(ref))]
pub fn declared_throws_aliases<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> ThrowsAliases {
    let data = elaborated_function_data(db, function);
    data.throws.map_or_else(ThrowsAliases::default, |throws| {
        signature_lower_ctx(db, function).throws_aliases(&data.type_refs, throws, &[])
    })
}

/// The context a function's signature lowers in: its frame and bounds, the
/// owner's concrete `Self` and impl target. Interface owners provide no
/// `Self` - theirs is the frame's universal slot 0, resolved as a param.
fn signature_lower_ctx<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> LowerCtx<'db> {
    let scope = function_scope(db, function);
    lower_ctx_for_file(db, function.file(db))
        .with_frame(scope.frame.clone())
        .with_bounds(scope.bounds.clone())
        .with_self_ty(scope.self_ty.clone())
        .with_impl_target(scope.impl_target.clone())
}

/// The signature firewall: a body edit that leaves the signature unchanged
/// cuts off every caller's re-inference.
#[salsa::tracked(
    returns(ref),
    cycle_initial = function_signature_cycle_initial,
    cycle_fn = function_signature_settle
)]
pub fn function_signature<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> FunctionSignature {
    lower_function_signature(db, function, || {
        crate::callable::callable_throws(db, function).0
    })
}

/// The fixpoint seed for the signature/throws/inference cycle (an
/// omitted or partial throws clause reads `callable_throws`, which
/// runs `infer_body`, which reads the signature). Only the throws type
/// depends on the body, so only it is seeded - at the throw set's
/// bottom, `never` - and the first iteration infers the body against
/// the real parameters and return type.
fn function_signature_cycle_initial<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    function: FunctionLoc<'db>,
) -> FunctionSignature {
    lower_function_signature(db, function, baml_type::Ty::never)
}

fn function_signature_settle<'db>(
    _db: &'db dyn baml_compiler2_hir::Db,
    cycle: &salsa::Cycle<'_>,
    last: &FunctionSignature,
    mut signature: FunctionSignature,
    _function: FunctionLoc<'db>,
) -> FunctionSignature {
    signature.throws = crate::callable::settle_throws(cycle, &last.throws, signature.throws);
    signature
}

/// Lowers a signature; an open `throws` clause (a `_` member, or none
/// written) fills from `body_throws`, the body's inferred effect.
fn lower_function_signature<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
    body_throws: impl FnOnce() -> baml_type::Ty,
) -> FunctionSignature {
    let data = elaborated_function_data(db, function);
    let scope = function_scope(db, function);
    let ctx = signature_lower_ctx(db, function);
    // An interface method's signature is a dispatch contract, so NO part of
    // it may be inferred - there is no body to infer from that binds any
    // implementor - and each hole in it poisons.
    let is_contract = signature_is_interface_contract(db, function);
    let holes = if is_contract {
        HolePolicy::Forbidden
    } else {
        HolePolicy::Allowed
    };
    let lower = |type_ref| reject_holes(&ctx.lowering(&[], holes).lower(&data.type_refs, type_ref));
    // An unannotated `self` receiver is the owner's concrete `Self`, or an
    // interface frame's slot 0.
    let receiver_ty = || match method_owner(db, function) {
        Some(MethodOwner::Interface(_)) => Some(baml_type::Ty::TypeVar(scope.frame[0].clone())),
        _ => scope.self_ty.clone(),
    };
    let params = data
        .params
        .iter()
        .map(|param| SignatureParam {
            name: param.name.clone(),
            ty: is_unannotated_self(data, param)
                .then(receiver_ty)
                .flatten()
                .unwrap_or_else(|| lower(param.type_ref)),
            has_default: param.has_default,
        })
        .collect();
    let ret = data.return_type.map_or_else(baml_type::Ty::error, &lower);
    // A contract's clause never reads the body, which is also what keeps an
    // interface signature out of the `callable_throws` fixpoint, whose seed
    // cannot represent its generic frame.
    let throws = if is_contract {
        data.throws.map_or_else(baml_type::Ty::error, &lower)
    } else {
        match declared_throws(db, function) {
            DeclaredThrows::Closed(declared) => declared.clone(),
            DeclaredThrows::Partial { .. } | DeclaredThrows::Omitted => body_throws(),
        }
    };
    FunctionSignature {
        generic_params: scope.frame.clone(),
        params,
        ret,
        throws,
    }
}

/// Whether `param` is the unannotated-`self` slot, which elaboration leaves
/// `Missing`: not a written reference.
fn is_unannotated_self(data: &ElaboratedFunctionData, param: &ElaboratedParamData) -> bool {
    param.name.as_str() == "self"
        && matches!(data.type_refs[param.type_ref].kind, TypeRefKind::Missing)
}

/// Whether a declared throws clause is an open contract: it names `unknown`
/// directly, through a union member, or through a type alias. Open contracts
/// still participate in coverage: an escaping `unknown` must justify the open
/// bound, while uncovered concrete members remain ordinary E0097 warnings.
pub(crate) fn is_open_throws_contract(db: &dyn baml_compiler2_hir::Db, ty: &Ty) -> bool {
    fn visit(
        facts: &crate::facts::Facts<'_>,
        ty: &Ty,
        seen_aliases: &mut FxHashSet<DeclName>,
    ) -> bool {
        match ty.kind() {
            InferTy::Unknown => true,
            InferTy::Union(members) => members
                .iter()
                .any(|member| visit(facts, member, seen_aliases)),
            InferTy::TypeAlias(name) if seen_aliases.insert(name.clone()) => facts
                .alias_def(name)
                .is_some_and(|target| visit(facts, &Ty::from_plain(&target), seen_aliases)),
            _ => false,
        }
    }

    let facts = crate::facts::Facts::judging(db, FxHashMap::default());
    visit(&facts, ty, &mut FxHashSet::default())
}

// -- Item types ---------------------------------------------------------------

/// What a class's fields lower against: its frame, its bounds, and `Self` as
/// the class applied to its own parameters.
fn class_field_ctx<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> LowerCtx<'db> {
    lower_ctx_for_file(db, class.file(db))
        .with_frame(class_generic_frame(db, class))
        .with_bounds(class_generic_bounds(db, class))
        .with_self_ty(Some(class_self_ty(db, class)))
}

/// A class's fields resolved to plain types, lowered in the class's frame AND
/// its bounds, so a field typed by a projection on a class parameter
/// (`v T.Out` under `T extends HasOut`) resolves its declaring interface.
/// Field-annotation DIAGNOSTICS are `class_lowering_diagnostics`'.
#[salsa::tracked(returns(ref))]
pub fn resolve_class_fields<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> Vec<(Name, baml_type::Ty)> {
    let data = class_data(db, class);
    let ctx = class_field_ctx(db, class);
    data.fields
        .iter()
        .map(|field| {
            (
                field.name.clone(),
                reject_holes(&ctx.lower_type_ref(&data.type_refs, field.type_ref)),
            )
        })
        .collect()
}

/// `ty`, the semantic type `id` lowered to, as `id` spells it: how a written
/// type enters inference. Lowering and every query over it stay plain, so an
/// edit from `void` to `()` changes none of them.
pub fn as_written(store: &TypeRefStore, id: TypeRefId, ty: &baml_type::Ty) -> Ty {
    respell(store, id, &Ty::from_plain(ty))
}

/// `ty`, which `id` lowered to, with the spellings `id` was written with
/// ([`Spelling`]). Always the same type as `ty`.
///
/// Walks the two trees side by side. A written node whose lowered form has
/// another shape (an expanded alias, a reduced projection) has nothing to
/// attach a spelling to and keeps its canonical one.
pub fn respell(store: &TypeRefStore, id: TypeRefId, ty: &Ty) -> Ty {
    let all =
        |ids: &[TypeRefId]| -> Vec<Option<TypeRefId>> { ids.iter().copied().map(Some).collect() };
    let mut optional = false;
    // What was written for each child, in the order `for_each_child` visits
    // them. Children past the last one have nothing written.
    let written: Vec<Option<TypeRefId>> = match (&store[id].kind, ty.kind()) {
        (TypeRefKind::Null(spelling), InferTy::Null) => return Ty::null_spelled(*spelling),
        // `T?` appends `null` to `T`'s members, unless `T` had one.
        (TypeRefKind::Optional { inner }, InferTy::Union(members))
            if members.len() > 1 && matches!(members.last().map(Ty::kind), Some(InferTy::Null)) =>
        {
            optional = true;
            match &store[*inner].kind {
                // `T` had a `null` of its own: the union is all `T`'s.
                TypeRefKind::Optional { .. } => return respell(store, *inner, ty),
                TypeRefKind::Union { variants } if variants.len() == members.len() => all(variants),
                TypeRefKind::Union { variants } if variants.len() + 1 == members.len() => {
                    all(variants)
                }
                _ if members.len() == 2 => all(&[*inner]),
                // An alias of a union, whose members were written elsewhere.
                _ => Vec::new(),
            }
        }
        (TypeRefKind::List { inner }, InferTy::List(_)) => all(&[*inner]),
        // `baml.Array<T>` and `baml.Map<K, V>`.
        (
            TypeRefKind::Path {
                path, generic_args, ..
            },
            InferTy::List(_),
        ) if path.leaf() == "Array" && generic_args.len() == 1 => all(generic_args),
        (
            TypeRefKind::Path {
                path, generic_args, ..
            },
            InferTy::Map { .. },
        ) if path.leaf() == "Map" && generic_args.len() == 2 => all(generic_args),
        (TypeRefKind::Map { key, value }, InferTy::Map { .. }) => all(&[*key, *value]),
        (TypeRefKind::Union { variants: ids }, InferTy::Union(tys))
        | (TypeRefKind::Tuple { elements: ids }, InferTy::Tuple(tys))
            if ids.len() == tys.len() =>
        {
            all(ids)
        }
        // A path that is not the head's own name is an alias of it, which writes
        // the head's arguments elsewhere.
        (
            TypeRefKind::Path {
                path, generic_args, ..
            },
            InferTy::Class(name, tys),
        ) if path.leaf() == name.name() && generic_args.len() == tys.len() => all(generic_args),
        (
            TypeRefKind::Path {
                path,
                generic_args,
                associated_type_bindings,
            },
            InferTy::Interface(name, tys, pins),
        ) if path.leaf() == name.name() && generic_args.len() == tys.len() => {
            let pin = |(name, _): &(Name, Ty)| {
                associated_type_bindings
                    .iter()
                    .find(|binding| binding.name == *name)
                    .map(|binding| binding.ty)
            };
            all(generic_args)
                .into_iter()
                .chain(pins.iter().map(pin))
                .collect()
        }
        (TypeRefKind::Path { generic_args, .. }, InferTy::Future(..))
            if generic_args.len() == 2 =>
        {
            all(generic_args)
        }
        (
            TypeRefKind::Function {
                params,
                ret,
                throws,
            },
            InferTy::Function { params: tys, .. },
        ) if params.len() == tys.len() => params
            .iter()
            .map(|param| param.ty)
            .chain([*ret])
            .chain(*throws)
            .map(Some)
            .collect(),
        _ => return ty.clone(),
    };
    let mut written = written.into_iter();
    let mut children = Vec::new();
    for_each_child(ty.kind(), |child| {
        children.push(match written.next().flatten() {
            Some(id) => respell(store, id, child),
            None => child.clone(),
        });
    });
    let spelled = if children.iter().any(Ty::is_sugared) {
        let mut children = children.into_iter();
        ty.map_children(|_| children.next().expect("one per child"))
    } else {
        ty.clone()
    };
    if optional {
        spelled.spelled(Spelling::Optional)
    } else {
        spelled
    }
}

/// [`resolve_class_fields`] as the source spells them, for inference to read.
/// A query of its own: `class_data` also changes with a doc comment or a
/// method, and this result does not.
#[salsa::tracked(returns(ref))]
pub fn class_fields_as_written<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> Vec<(Name, SpelledTy)> {
    let data = baml_compiler2_hir::item_data::class_data(db, class);
    data.fields
        .iter()
        .zip(resolve_class_fields(db, class))
        .map(|(field, (name, ty))| {
            let written = as_written(&data.type_refs, field.type_ref, ty);
            (name.clone(), SpelledTy::closed(&written))
        })
        .collect()
}

/// [`let_declared_type`] as the source spells it, for inference to read.
#[salsa::tracked(returns(ref))]
pub fn let_type_as_written<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    binding: baml_compiler2_hir::loc::LetLoc<'db>,
) -> Option<SpelledTy> {
    let data = baml_compiler2_hir::item_data::let_data(db, binding);
    let ty = let_declared_type(db, binding).as_ref()?;
    let written = as_written(&data.type_refs, data.annotation?, ty);
    Some(SpelledTy::closed(&written))
}

/// The declared type of a top-level `let`: its written `: T`, or `None` for
/// an unannotated binding, whose type is its initializer's.
///
/// Lowered in the file's namespace with an empty generic frame — a global is
/// not generic — so every reader (the initializer's own check, each use site,
/// the package interface) agrees on one type without inferring the
/// initializer. That independence is what lets an annotated global break a
/// cycle through its own initializer. Holes were refused at AST lowering.
#[salsa::tracked(returns(ref))]
pub fn let_declared_type<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    binding: LetLoc<'db>,
) -> Option<baml_type::Ty> {
    let data = let_data(db, binding);
    let annotation = data.annotation?;
    let ctx = lower_ctx_for_file(db, binding.file(db));
    Some(reject_holes(
        &ctx.lower_type_ref(&data.type_refs, annotation),
    ))
}

/// What a type written in an interface's own declaration lowers against: the
/// interface's frame, whose slot 0 is `Self`, and its declared bounds.
pub(crate) fn interface_lower_ctx<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceLoc<'db>,
) -> LowerCtx<'db> {
    lower_ctx_for_file(db, interface.file(db))
        .with_frame(interface_frame(db, interface))
        .with_bounds(interface_scope_bounds(db, interface))
}

/// The declared BOUND of associated type `member` on `interface` (`type
/// member extends J`), lowered once in the interface frame: what a
/// still-rigid projection is provable against. `None` when `member` is
/// undeclared or unbounded.
#[salsa::tracked(returns(ref))]
// A salsa query key must be owned; the by-value `Name` is the contract.
#[allow(clippy::needless_pass_by_value)]
pub fn interface_assoc_bound<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceLoc<'db>,
    member: Name,
) -> Option<baml_type::Ty> {
    let data = interface_data(db, interface);
    let bound = data
        .associated_types
        .iter()
        .find(|assoc| assoc.name == member)?
        .bound?;
    Some(reject_holes(
        &interface_lower_ctx(db, interface).lower_type_ref_at(
            &data.type_refs,
            bound,
            TypePosition::ConstraintHead,
        ),
    ))
}

// -- Associated-type pins -----------------------------------------------------

/// An interface's own arity and its associated types' names, whichever lane
/// its package is served from.
fn interface_shape(db: &dyn baml_compiler2_hir::Db, qtn: &DeclName) -> Option<(usize, Vec<Name>)> {
    let interface = interface_ref_of(db, qtn)?;
    Some((
        interface_arity(db, interface),
        interface_assoc_names(db, interface),
    ))
}

/// The generic frame and associated types of the interface `qtn` names,
/// whichever lane its package is served from.
pub(crate) fn interface_assoc_meta(
    db: &dyn baml_compiler2_hir::Db,
    qtn: &DeclName,
) -> Option<InterfaceAssocDecls> {
    interface_ref_of(db, qtn).map(|interface| interface_assoc_decls(db, interface))
}

/// The written pins that name a declared associated type, each once; the
/// rest are errors.
pub(crate) fn validate_interface_pins<T>(
    interface: &DeclName,
    declared: &[Name],
    raw_pins: Vec<(Name, T)>,
    errors: &mut Vec<TirTypeError>,
) -> Vec<(Name, T)> {
    let mut checked: Vec<(Name, T)> = Vec::with_capacity(raw_pins.len());
    for (name, value) in raw_pins {
        if !declared.contains(&name) {
            errors.push(TirTypeError::UnresolvedType {
                name,
                suggestions: declared.into(),
            });
        } else if checked.iter().any(|(seen, _)| *seen == name) {
            errors.push(TirTypeError::DuplicateAssociatedTypeBinding {
                interface: interface.clone(),
                name,
            });
        } else {
            checked.push((name, value));
        }
    }
    checked
}

/// Fills every associated type `pins` leaves out from its default, in
/// declaration order, and diagnoses the ones without one.
pub(crate) fn complete_existential_pins<T>(
    interface: &DeclName,
    assocs: &[(Name, Option<baml_type::Ty>)],
    pins: &mut Vec<(Name, T)>,
    error_ty: impl Fn() -> T,
    realize_default: impl Fn(&baml_type::Ty, &[(Name, T)]) -> T,
    errors: &mut Vec<TirTypeError>,
) {
    let mut missing = Vec::new();
    for (name, default) in assocs {
        if pins.iter().any(|(pinned, _)| pinned == name) {
            continue;
        }
        if let Some(default) = default {
            let realized = realize_default(default, pins);
            pins.push((name.clone(), realized));
        } else {
            missing.push(name.clone());
        }
    }
    if !missing.is_empty() {
        pins.extend(missing.iter().map(|name| (name.clone(), error_ty())));
        errors.push(TirTypeError::MissingAssociatedTypeBindings {
            interface: interface.clone(),
            missing,
        });
    }
    pins.sort_by(|(a, _), (b, _)| a.cmp(b));
}

/// Every explicit associated binding on a generic bound (`P extends
/// Parser<Output = V>`, or inherited through an interface alias like
/// `type Pinned<T> = Iter<Item = T>; X extends Pinned<V>`) must implement that
/// member's own declared bound (`type Output extends Named`) - the same
/// implements relation the impl-side binding check enforces. Because
/// `ConstraintHead` lowering never fills associated-type defaults, every entry
/// in `pins` is an explicit pin; a value still carrying a type variable
/// resolves at instantiation and fails open.
pub(crate) fn bound_binding_violations(
    db: &dyn baml_compiler2_hir::Db,
    lowered: &baml_type::Ty,
) -> Vec<TirTypeError> {
    let Some(head) = lowered
        .as_interface()
        .filter(|head| !head.associated_types.is_empty())
    else {
        return Vec::new();
    };
    let facts = crate::facts::Facts::judging(db, FxHashMap::default());
    let mut out = Vec::new();
    for (name, value) in &head.associated_types {
        if baml_type_runtime::contains_typevar(value) || baml_type::contains_error(value) {
            continue;
        }
        let normalized = baml_type::normalize::normalize(value, &facts);
        for bound in facts.associated_type_bound(&head, name.clone()) {
            let broken = bound.generics.iter().any(baml_type::contains_error)
                || bound
                    .associated_types
                    .iter()
                    .any(|(_, ty)| baml_type::contains_error(ty));
            if !broken
                && !crate::interfaces::normalized_arg_implements_bound(&facts, &normalized, &bound)
            {
                out.push(TirTypeError::AssociatedTypeBindingViolatesBound {
                    interface: head.name.clone(),
                    name: name.clone(),
                    binding: value.clone(),
                    bound,
                });
            }
        }
    }
    out
}

// -- Declaration diagnostics --------------------------------------------------

/// The check layer's walk over one declaration's written type references:
/// each re-lowers with the sink on, and its diagnostics resolve to spans.
/// Untracked - spans never enter salsa results.
struct DeclCheck<'a, 'db> {
    ctx: &'a LowerCtx<'db>,
    store: &'a TypeRefStore,
    spans: &'a TypeRefSourceMap,
    out: &'a mut SpannedErrors,
}

impl DeclCheck<'_, '_> {
    fn report(&mut self, type_ref: TypeRefId, error: TirTypeError) {
        self.out.push((self.spans.span(type_ref), error));
    }

    /// Lowers, and judges the lowered type for generic-argument
    /// well-formedness: `Box<int>` under `class Box<T extends Named>`.
    fn lower_judged(&mut self, type_ref: TypeRefId, position: TypePosition) -> LoweringTy {
        let (lowered, diagnostics) = self
            .ctx
            .lower_type_ref_at_with_diagnostics(self.store, type_ref, position);
        let (db, bounds) = (self.ctx.db, &self.ctx.bounds);
        let errors = unreported_bound_errors(db, bounds, &lowered, &diagnostics);
        for diag in diagnostics {
            self.report(diag.type_ref, diag.error);
        }
        for error in errors {
            self.report(type_ref, error);
        }
        lowered
    }

    /// An annotation: lowered, and judged for well-formedness.
    fn annotation(&mut self, type_ref: TypeRefId) -> LoweringTy {
        self.lower_judged(type_ref, TypePosition::Existential)
    }

    fn generic_bounds(&mut self, declared: &[GenericParamData]) {
        for &bound in declared.iter().flat_map(|param| &param.bounds) {
            self.judge_constraint_head(bound);
        }
    }

    /// Judge one constraint head (`T extends B`, `type A extends B`): report
    /// unresolved names and wrong type-argument counts, then apply the shape
    /// rules a bound must satisfy. Every bound position in the language routes
    /// here, so a rule added for one cannot silently miss the others.
    fn judge_constraint_head(&mut self, bound: TypeRefId) {
        let lowered = self.lower_judged(bound, TypePosition::ConstraintHead);
        let (_, errors) = judge_lowered_constraint_head(self.ctx.db, &lowered);
        for error in errors {
            self.report(bound, error);
        }
    }
}

/// The bound errors of a lowered type that lowering it did not already report.
///
/// Lowering judges the arguments of each alias it replaces, and the alias's
/// body often hands an argument on to a head with the same bound. That is one
/// mistake, and the report at the alias is the more precise of the two.
pub(crate) fn unreported_bound_errors(
    db: &dyn baml_compiler2_hir::Db,
    scope_bounds: &ParamBounds,
    lowered: &LoweringTy,
    reported: &[LoweringDiag],
) -> Vec<TirTypeError> {
    let mut errors = crate::interfaces::type_generic_bound_errors(db, scope_bounds, lowered);
    errors.retain(|error| !is_reported(reported, error));
    errors
}

/// The rules a LOWERED constraint head must satisfy: it is an interface, not
/// the reflection-only `reflect.AnyFunction`, and every associated type it
/// pins meets the bound the interface declares on that member.
///
/// Returns the interface the head constrains by (`None` when it is not usable
/// as a bound) and the violations. A head with a violating pin still
/// constrains, so the mistake is reported once, at the bound.
///
/// Declared bounds and the bounds of a body's `let type T extends I = …` both
/// judge here.
pub(crate) fn judge_lowered_constraint_head(
    db: &dyn baml_compiler2_hir::Db,
    lowered: &LoweringTy,
) -> (Option<baml_type::Interface>, Vec<TirTypeError>) {
    let plain = reject_holes(lowered);
    match plain.as_interface() {
        Some(bound)
            if bound.name.is_lang_root_type(
                lang_roots(db),
                LangPackage::Reflect,
                "AnyFunction",
            ) =>
        {
            let error = TirTypeError::BuiltinInterfaceNotABound {
                interface: bound.name,
            };
            (None, vec![error])
        }
        Some(bound) => (Some(bound), bound_binding_violations(db, &plain)),
        // The lowering already reported why the head is an error; a shape
        // complaint on top would name the same mistake twice.
        None if lowered.contains_error() => (None, Vec::new()),
        None => (
            None,
            vec![TirTypeError::GenericBoundNotInterface { bound: plain }],
        ),
    }
}

/// The check layer's SIGNATURE diagnostic walk.
pub fn signature_lowering_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> SpannedErrors {
    let ctx = signature_lower_ctx(db, function);
    let written = function_data(db, function);
    let written_map = function_source_map(db, function);
    // Params/ret/throws lower from the ELABORATED store: their ids index
    // the elaborated source map, not the written one (the two stores number
    // independently).
    let data = elaborated_function_data(db, function);
    let mut out = Vec::new();
    let mut check = DeclCheck {
        ctx: &ctx,
        store: &data.type_refs,
        spans: &elaborated_function_source_map(db, function).type_refs,
        out: &mut out,
    };
    for (index, param) in data.params.iter().enumerate() {
        if !is_unannotated_self(data, param) {
            check.annotation(param.type_ref);
        } else if method_owner(db, function).is_none() {
            // Only a method has a receiver type for the slot to take.
            // Elaboration keeps the written parameters one for one.
            check.out.push((
                written_map.param_spans[index],
                TirTypeError::SelfParamOutsideMethod,
            ));
        }
    }
    if let Some(ret) = data.return_type {
        check.annotation(ret);
    }
    if let Some(throws) = data.throws {
        let lowered = check.annotation(throws);
        if let Some(extra_types) = panics_in_bodyless_throws(db, function, &ctx.bounds, &lowered) {
            check.report(
                throws,
                TirTypeError::ExtraneousThrowsDeclaration { extra_types },
            );
        }
    }
    // Bounds lower from the WRITTEN store.
    DeclCheck {
        ctx: &ctx,
        store: &written.type_refs,
        spans: &written_map.type_refs,
        out: &mut out,
    }
    .generic_bounds(&written.generic_params);
    out.extend(
        method_generic_shadowing(db, function, &written.generic_params)
            .into_iter()
            .map(|error| (written_map.name_span, error)),
    );
    out
}

/// The panic types a `throws` clause names, spelled, when nothing else will
/// reject them. Panics are orthogonal to `throws` contracts: a regular body
/// triggers E0097 via `judge_throws_contract_coverage`, which leaves bodyless
/// declarations (interface required methods, `rust function`, `builtin
/// function`) and interface default methods, whose `throws` contract governs
/// overriding implementors.
fn panics_in_bodyless_throws<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
    bounds: &ParamBounds,
    throws: &LoweringTy,
) -> Option<Vec<String>> {
    let body_is_judged = matches!(function_body(db, function).as_ref(), FunctionBody::Expr(_))
        && !matches!(method_owner(db, function), Some(MethodOwner::Interface(_)))
        && function_data(db, function).trust_me_bro.is_none();
    if body_is_judged {
        return None;
    }
    let panics = crate::layout::collect_panic_members(db, bounds, &reject_holes(throws));
    if panics.members.is_empty() && !panics.truncated {
        return None;
    }
    let viewpoint = crate::render::Viewpoint::for_file(db, function.file(db));
    let mut spelled: Vec<String> = panics
        .members
        .iter()
        .map(|ty| crate::render::Spell::spell(ty, &viewpoint))
        .collect();
    spelled.sort();
    spelled.dedup();
    if panics.truncated {
        spelled.push("... (additional panic types may be omitted)".to_string());
    }
    Some(spelled)
}

/// A method's own generic parameter may not reuse the name of a generic
/// parameter of its owner - the enclosing class, interface, or `implements`
/// block. Shadowing would make one spelling name two frame slots, so it is
/// rejected (as rustc's E0403 does) rather than resolved. An associated type
/// is not a frame slot and has no bare spelling (it is always `Self.X`), so
/// an own generic sharing its name shadows nothing.
fn method_generic_shadowing<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
    own: &[GenericParamData],
) -> Vec<TirTypeError> {
    let class_owner = |class| (&class_data(db, class).name, ShadowedParamOwner::Class);
    let (owner_params, owner) = match method_owner(db, function) {
        None => return Vec::new(),
        Some(MethodOwner::Class(class)) => (
            &class_data(db, class).generic_params,
            Some(class_owner(class)),
        ),
        Some(MethodOwner::Interface(interface)) => {
            let data = interface_data(db, interface);
            (
                &data.generic_params,
                Some((&data.name, ShadowedParamOwner::Interface)),
            )
        }
        // An in-class `implements` block's frame IS the class's, so the
        // shadowed parameter is the class's own and is named as such;
        // a free block's frame is the block's.
        Some(MethodOwner::Impl(block)) => (
            &impl_block_data(db, block).generics,
            impl_enclosing_class(db, block).map(class_owner),
        ),
    };
    own.iter()
        .map(|param| param.name.clone())
        .filter(|name| owner_params.iter().any(|outer| outer.name == *name))
        .map(|param_name| match owner {
            Some((type_name, owner)) => TirTypeError::TypeParamShadowed {
                param_name,
                type_name: type_name.clone(),
                owner,
            },
            None => TirTypeError::TypeParamShadowedImplParam { param_name },
        })
        .collect()
}

/// The check layer's CLASS-declaration diagnostic walk.
pub fn class_lowering_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> SpannedErrors {
    let data = class_data(db, class);
    let ctx = class_field_ctx(db, class);
    let mut out = Vec::new();
    let mut check = DeclCheck {
        ctx: &ctx,
        store: &data.type_refs,
        spans: &class_source_map(db, class).type_refs,
        out: &mut out,
    };
    for field in &data.fields {
        check.annotation(field.type_ref);
    }
    // The header's own bounds stand outside the class: no `Self`.
    let header = ctx.clone().with_self_ty(None);
    DeclCheck {
        ctx: &header,
        ..check
    }
    .generic_bounds(&data.generic_params);
    out
}

/// The check layer's walk over a global's annotation.
pub fn let_lowering_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    binding: LetLoc<'db>,
) -> SpannedErrors {
    let data = let_data(db, binding);
    let mut out = Vec::new();
    if let Some(annotation) = data.annotation {
        DeclCheck {
            ctx: &lower_ctx_for_file(db, binding.file(db)),
            store: &data.type_refs,
            spans: &let_source_map(db, binding).type_refs,
            out: &mut out,
        }
        .annotation(annotation);
    }
    out
}

/// The check layer's INTERFACE-declaration diagnostic walk.
pub fn interface_lowering_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceLoc<'db>,
) -> SpannedErrors {
    let data = interface_data(db, interface);
    let source_map = interface_source_map(db, interface);
    let ctx = interface_lower_ctx(db, interface);
    let mut out = Vec::new();
    let mut check = DeclCheck {
        ctx: &ctx,
        store: &data.type_refs,
        spans: &source_map.type_refs,
        out: &mut out,
    };
    for field in &data.fields {
        check.annotation(field.type_ref);
    }
    for &method in &data.methods {
        if !baml_compiler2_hir::item_data::is_required_interface_method(db, method) {
            continue;
        }
        let span = function_source_map(db, method).name_span;
        let errors = crate::interfaces::type_generic_bound_errors(
            db,
            &function_generic_bounds(db, method),
            crate::callable::callable_ty(db, DeclRef::Source(method)).as_lowering_ty(),
        );
        check
            .out
            .extend(errors.into_iter().map(|error| (span, error)));
    }
    check.generic_bounds(&data.generic_params);
    for bound in data.associated_types.iter().filter_map(|assoc| assoc.bound) {
        check.judge_constraint_head(bound);
    }
    for assoc in &data.associated_types {
        check_associated_default(&mut check, interface, assoc);
    }
    // Every interface method - required or default - must declare its
    // `throws` clause explicitly AND COMPLETELY: the signature is a dispatch
    // contract, so no part of it is ever inferred (`TYPE_SYSTEM.md` rule 1).
    // A PARTIAL clause (`throws T | _`) declares one but defers the rest to
    // the default body, which binds no implementor - so it is open for this
    // purpose, exactly as an omitted clause is. E0170.
    for &method in &data.methods {
        for span in open_contract_throws(db, method) {
            check.out.push((
                span,
                TirTypeError::InterfaceMethodMissingThrows {
                    interface: interface_qualified_name(db, interface),
                    method: function_data(db, method).name.clone(),
                },
            ));
        }
    }
    // A transitive `requires` graph cycling back to this interface (E0118),
    // reported with the full witnessing name chain.
    if let Some(chain) = crate::interfaces::interface_requires_cycle(db, interface) {
        check.out.push((
            source_map.name_span,
            TirTypeError::InterfaceRequiresCycle { chain },
        ));
    }
    let cyclic = crate::interfaces::cyclic_self_references(db, interface);
    for (index, &target) in data.requires.iter().enumerate() {
        if let TypeRefKind::Path {
            associated_type_bindings,
            ..
        } = &data.type_refs[target].kind
        {
            for binding in associated_type_bindings {
                if cyclic.requires.contains(&(index, binding.name.clone())) {
                    check.report(
                        binding.ty,
                        TirTypeError::CyclicAssociatedTypeBinding {
                            name: binding.name.clone(),
                        },
                    );
                }
            }
        }
        let lowered = check.lower_judged(target, TypePosition::ConstraintHead);
        if matches!(lowered, LoweringTy::Interface(..)) {
            for error in bound_binding_violations(db, &reject_holes(&lowered)) {
                check.report(target, error);
            }
        } else if !lowered.contains_error() {
            check.report(
                target,
                TirTypeError::InterfaceRequiresNonInterface {
                    interface: interface_qualified_name(db, interface),
                    target: reject_holes(&lowered),
                },
            );
        }
    }
    out
}

/// Where an interface method leaves part of its `throws` contract open: its
/// name when it writes no clause, else each `_` in the one it writes.
fn open_contract_throws<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    method: FunctionLoc<'db>,
) -> Vec<text_size::TextRange> {
    if !signature_is_interface_contract(db, method) {
        return Vec::new();
    }
    let data = elaborated_function_data(db, method);
    let Some(throws) = data.throws else {
        return vec![function_source_map(db, method).name_span];
    };
    let (_, diagnostics) = signature_lower_ctx(db, method)
        .lowering(&[], HolePolicy::Forbidden)
        .lower_reporting(&data.type_refs, throws, TypePosition::Existential);
    let spans = &elaborated_function_source_map(db, method).type_refs;
    diagnostics
        .iter()
        .filter(|diag| matches!(diag.error, TirTypeError::CannotInferType))
        .map(|diag| spans.span(diag.type_ref))
        .collect()
}

/// An associated type's DEFAULT is a written type reference like any other.
///
/// It must also implement the member's declared bound (`type Item extends J =
/// V` requires `V` to implement `J`) - the decl-side analogue of the impl-side
/// binding check, judged in the interface's own param env (a default naming a
/// bounded declared param satisfies the bound through that param's carried
/// conjunction). A self-referential default keeps `Self` symbolic and fails
/// open through the projection's carried bound.
fn check_associated_default<'db>(
    check: &mut DeclCheck<'_, 'db>,
    interface: InterfaceLoc<'db>,
    assoc: &AssociatedTypeData,
) {
    let db = check.ctx.db;
    let Some(default_ref) = assoc.default else {
        return;
    };
    if crate::interfaces::cyclic_self_references(db, interface)
        .defaults
        .contains(&assoc.name)
    {
        check.report(
            default_ref,
            TirTypeError::CyclicAssociatedTypeBinding {
                name: assoc.name.clone(),
            },
        );
        return;
    }
    let default = reject_holes(&check.annotation(default_ref));
    if assoc.bound.is_none() {
        return;
    }
    let root = interface.file(db).source_root(db);
    let facts = crate::facts::Facts::with_bounds(db, root, check.ctx.bounds.clone());
    let normalized = baml_type::normalize::normalize(&default, &facts);
    let head = interface_at_own_params(db, interface);
    for bound in facts.associated_type_bound(&head, assoc.name.clone()) {
        if !crate::interfaces::normalized_arg_implements_bound(&facts, &normalized, &bound) {
            check.report(
                default_ref,
                TirTypeError::AssociatedTypeDefaultViolatesBound {
                    interface: head.name.clone(),
                    name: assoc.name.clone(),
                    default: default.clone(),
                    bound,
                },
            );
        }
    }
}

/// The check layer's TYPE-ALIAS diagnostic walk: generic bounds, duplicate /
/// unused generic params, the right-hand side, and alias cycles (E0068).
pub fn type_alias_lowering_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: TypeAliasLoc<'db>,
) -> SpannedErrors {
    let data = type_alias_data(db, alias);
    let source_map = type_alias_source_map(db, alias);
    let frame = type_alias_generic_frame(db, alias);
    let head = crate::layout::alias_head(db, DeclRef::Source(alias));
    let ctx = lower_ctx_for_file(db, alias.file(db))
        .with_frame(frame.clone())
        .with_bounds(type_alias_generic_bounds(db, alias));
    let mut out = Vec::new();
    for (idx, param) in data.generic_params.iter().enumerate() {
        if data.generic_params[..idx]
            .iter()
            .any(|prev| prev.name == param.name)
        {
            out.push((
                source_map.name_span,
                TirTypeError::DuplicateGenericParam {
                    name: param.name.clone(),
                },
            ));
        }
    }
    let mut check = DeclCheck {
        ctx: &ctx,
        store: &data.type_refs,
        spans: &source_map.type_refs,
        out: &mut out,
    };
    check.generic_bounds(&data.generic_params);
    if let Some(value) = data.value {
        let lowered = check.lower_judged(value, type_alias_value_position(db, alias));
        // Every declared type parameter must appear in the RHS (a phantom
        // parameter would silently vanish on substitution).
        if !lowered.contains_error() {
            for param in &frame {
                if !lowered
                    .any_node(&mut |node| matches!(node, LoweringTy::TypeVar(p) if p == param))
                {
                    out.push((
                        source_map.name_span,
                        TirTypeError::UnusedTypeAliasGenericParam {
                            alias: data.name.clone(),
                            param: param.name().clone(),
                        },
                    ));
                }
            }
        }
    }
    if package_invalid_aliases(db, head.root())
        .binary_search(&head)
        .is_ok()
    {
        out.push((
            source_map.name_span,
            TirTypeError::AliasCycle {
                name: data.name.clone(),
            },
        ));
    }
    out
}

// -- Declaration cycles -------------------------------------------------------

/// The aliases `root` declares that take no parameters, each with the type a
/// reference to it stands for.
pub(crate) fn own_alias_values(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
) -> HashMap<DeclName, baml_type::Ty> {
    crate::layout::package_aliases(db, root)
        .filter(|&alias| crate::layout::alias_generic_params(db, alias).is_empty())
        .map(|alias| {
            (
                crate::layout::alias_head(db, alias),
                crate::layout::alias_value(db, alias),
            )
        })
        .collect()
}

/// The aliases of `root` that name no type, sorted: those on a cycle through
/// an alias with parameters ([`crate::alias::package_alias_cycles`]), and those
/// that expand to themselves without passing through a constructor.
#[salsa::tracked(returns(ref))]
pub fn package_invalid_aliases(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
) -> Vec<DeclName> {
    let mut invalid: Vec<DeclName> =
        baml_type::decl_cycles::find_invalid_alias_cycles(&own_alias_values(db, root))
            .into_iter()
            .chain(
                crate::alias::package_alias_cycles(db, root)
                    .rejected()
                    .cloned(),
            )
            .collect();
    invalid.sort();
    invalid.dedup();
    invalid
}

/// The cycles of `root`'s classes through required fields alone, which no
/// value could inhabit. Nothing reports them to a user yet.
#[salsa::tracked(returns(ref))]
pub fn package_class_cycles(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
) -> Vec<Vec<DeclName>> {
    let mut fields = HashMap::new();
    for items in package_items(db, root).namespaces.values() {
        for (name, def) in &items.types {
            if let Definition::Class(class) = def {
                let resolved = resolve_class_fields(db, *class).clone();
                fields.insert(qualify_def(db, *def, name), resolved);
            }
        }
    }
    baml_type::decl_cycles::find_invalid_class_cycles(&fields, &own_alias_values(db, root))
        .into_iter()
        .map(|cycle| cycle.members)
        .collect()
}

// -- Aliases ------------------------------------------------------------------

/// What the alias `name` is written as, with projections on concrete types
/// left in place ([`ConcreteProjections::Keep`]), for following a binding
/// through an alias. An alias of another package was resolved when that
/// package was compiled.
pub(crate) fn alias_value_with_projections(
    db: &dyn baml_compiler2_hir::Db,
    name: &DeclName,
) -> Option<baml_type::Ty> {
    match crate::facts::definition_of(db, name) {
        Some(Definition::TypeAlias(alias)) => {
            Some(type_alias_body(db, alias, ConcreteProjections::Keep).clone())
        }
        _ => crate::facts::uncached_alias_def(db, name),
    }
}

/// A type alias's right-hand side as it is written, lowered in its own
/// generic frame and bounds: what replaces a use of the alias
/// ([`crate::alias::AliasTemplate`]). Every use of an acyclic alias inside it
/// is already replaced (`LowerCtx::lower_type_alias_use`), so reading it
/// never reads this alias again: the aliases on a cycle are found first, from
/// names alone ([`crate::alias::package_alias_cycles`]). An alias on a
/// rejected cycle is the error type.
///
/// The top-level head lowers at `TypePosition::AliasRhs`, so an alias of an
/// interface (`type Iter = dep.Iterator`) keeps its written pins without
/// being asked for every member at the declaration. Nested positions lower
/// at [`TypePosition::Existential`].
pub(crate) fn type_alias_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: TypeAliasLoc<'db>,
    concrete_projections: ConcreteProjections,
) -> &'db baml_type::Ty {
    match concrete_projections {
        ConcreteProjections::Resolve => type_alias_body_resolved(db, alias),
        ConcreteProjections::Keep => type_alias_body_with_projections(db, alias),
    }
}

#[salsa::tracked(returns(ref))]
fn type_alias_body_resolved<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: TypeAliasLoc<'db>,
) -> baml_type::Ty {
    lower_type_alias_rhs(
        db,
        alias,
        ConcreteProjections::Resolve,
        TypePosition::AliasRhs,
    )
}

#[salsa::tracked(returns(ref))]
fn type_alias_body_with_projections<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: TypeAliasLoc<'db>,
) -> baml_type::Ty {
    lower_type_alias_rhs(db, alias, ConcreteProjections::Keep, TypePosition::AliasRhs)
}

/// Where the right-hand side of `alias` is lowered to get the type that a
/// reference to the alias by name stands for.
///
/// A use of a recursive alias as a type stays a reference by name, so nothing
/// lowers it where it is written. Its right-hand side is then lowered as a
/// type: an interface there gets the defaults of its associated types, and
/// has to bind the rest. Any other alias is replaced where it is used, and
/// the use decides.
fn type_alias_value_position<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: TypeAliasLoc<'db>,
) -> TypePosition {
    let head = crate::layout::alias_head(db, DeclRef::Source(alias));
    match crate::alias::alias_standing(db, &head, AliasPlace::Value) {
        AliasStanding::Recursive => TypePosition::Existential,
        AliasStanding::Acyclic | AliasStanding::RecursiveHead | AliasStanding::Rejected => {
            TypePosition::AliasRhs
        }
    }
}

#[salsa::tracked(returns(ref))]
fn type_alias_value_as_type<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: TypeAliasLoc<'db>,
) -> baml_type::Ty {
    lower_type_alias_rhs(
        db,
        alias,
        ConcreteProjections::Resolve,
        TypePosition::Existential,
    )
}

fn lower_type_alias_rhs<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: TypeAliasLoc<'db>,
    concrete_projections: ConcreteProjections,
    position: TypePosition,
) -> baml_type::Ty {
    let head = crate::layout::alias_head(db, DeclRef::Source(alias));
    if crate::alias::alias_standing(db, &head, AliasPlace::Head) == AliasStanding::Rejected {
        return baml_type::Ty::error();
    }
    let data = type_alias_data(db, alias);
    let ctx = lower_ctx_for_file(db, alias.file(db))
        .with_frame(type_alias_generic_frame(db, alias))
        .with_bounds(type_alias_generic_bounds(db, alias))
        .with_concrete_projections(concrete_projections);
    data.value.map_or_else(baml_type::Ty::error, |value| {
        reject_holes(&ctx.lower_type_ref_at(&data.type_refs, value, position))
    })
}

/// The type a reference to `alias` by name stands for: what the type algebra
/// reads through the name. This is the right-hand side as it is written
/// (`type_alias_body`), apart from a recursive alias, whose right-hand side
/// is lowered as a type (`type_alias_value_position`).
pub fn type_alias_value<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: TypeAliasLoc<'db>,
) -> baml_type::Ty {
    match type_alias_value_position(db, alias) {
        TypePosition::Existential => type_alias_value_as_type(db, alias).clone(),
        _ => type_alias_body_resolved(db, alias).clone(),
    }
}

#[cfg(test)]
pub(crate) fn test_find_function<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    fn_name: &str,
) -> FunctionLoc<'db> {
    baml_compiler2_hir::package::package_items(db, root)
        .namespaces
        .values()
        .flat_map(|ns| ns.values.iter())
        .find_map(|(name, def)| match def {
            Definition::Function(f) if name.as_str() == fn_name => Some(*f),
            _ => None,
        })
        .unwrap_or_else(|| panic!("function `{fn_name}` not found"))
}

#[cfg(test)]
mod compiler_alias_tests {
    use super::*;
    use crate::test_heads;

    #[test]
    fn compiler_aliases_do_not_create_nominal_media_classes() {
        let lang = test_heads::lang();
        for primitive in baml_type::PrimitiveType::ALL {
            let alias = compiler_aliases::by_target(AliasTarget::Primitive(primitive));
            let name = alias.definition.unwrap().decl_name(lang).unwrap();
            let expected = baml_type::Ty::from_primitive(primitive);
            assert_eq!(
                class_ty(lang, name.clone(), vec![]),
                Ty::from_plain(&expected)
            );
            assert_eq!(
                class_lowering_ty(lang, name, vec![]),
                LoweringTy::from(&expected)
            );
        }
    }

    #[test]
    fn compiler_aliases_preserve_user_defined_names() {
        let lang = test_heads::lang();
        for path in [
            "user.String",
            "user.Image",
            "user.Array",
            "baml.other.Image",
        ] {
            let wire = baml_type::TypeName::from_dotted_path(path);
            let name = test_heads::new(
                wire.package().clone(),
                wire.namespace().clone(),
                wire.name().clone(),
            );
            assert!(
                matches!(class_ty(lang, name.clone(), vec![]).kind(), InferTy::Class(actual, _) if actual == &name)
            );
            assert!(
                matches!(class_lowering_ty(lang, name.clone(), vec![]), LoweringTy::Class(actual, _) if actual == name)
            );
        }
    }

    #[test]
    fn compiler_aliases_stay_nominal_without_the_language_root() {
        // A carrier spelled in a package that is not the installed `baml`
        // root is an ordinary class: identity is the root, not the name.
        let name = compiler_aliases::by_target(AliasTarget::Media(baml_type::MediaKind::Image))
            .definition
            .unwrap()
            .decl_name(test_heads::lang())
            .unwrap();
        assert!(matches!(
            class_ty(LangRoots::default(), name.clone(), vec![]).kind(),
            InferTy::Class(actual, _) if actual == &name
        ));
    }

    /// Inference mints a class type only through [`class_ty`], so a builtin's
    /// carrier class (`baml.Float`) always becomes the builtin (`float`). A
    /// textual check, so it sees the two spellings a construction takes, an
    /// interned class head and a match arm producing one; a match arm that
    /// rebuilds a class it was given keeps that class's head and is listed.
    #[test]
    fn class_types_are_minted_only_through_class_ty() {
        // (file, constructions), sorted: `class_ty` itself.
        const ALLOWED: &[(&str, usize)] = &[("lower.rs", 1)];
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        let mut pending = vec![src.clone()];
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path);
                    continue;
                }
                if path.extension().is_none_or(|ext| ext != "rs") || path.ends_with("test_heads.rs")
                {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                // Test modules sit at the end of a file and build fixtures.
                let code = text.split("#[cfg(test)]").next().unwrap_or_default();
                let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
                let count = ["intern(InferTy::Class(", "=>InferTy::Class("]
                    .iter()
                    .map(|spelling| code.matches(spelling).count())
                    .sum::<usize>();
                if count > 0 {
                    let file = path.strip_prefix(&src).unwrap().display().to_string();
                    found.push((file, count));
                }
            }
        }
        found.sort();
        let allowed: Vec<(String, usize)> = ALLOWED
            .iter()
            .map(|(file, count)| ((*file).to_string(), *count))
            .collect();
        assert_eq!(
            found, allowed,
            "a class type is minted outside `class_ty`; build it with `class_ty` so the \
             compiler alias table decides whether it is a builtin"
        );
    }

    #[test]
    fn an_alias_applied_to_itself_is_a_bound_on_the_interface_it_stands_for() {
        let source = "\
interface Marker {}
type Id<T> = T
type ApplyTwice<T> = Id<Id<T>>
function f<X extends ApplyTwice<Marker>>(x: X) -> X { x }
";
        let (db, root) = crate::test_heads::make_test_db(source);
        let func = test_find_function(&db, root, "f");
        let diags = signature_lowering_diagnostics(&db, func);
        assert!(diags.is_empty(), "expected clean unfolding, got {diags:?}");
        let bounds = function_generic_bounds(&db, func);
        let x_bounds: Vec<&baml_type::Interface> = bounds.values().flatten().collect();
        assert_eq!(x_bounds.len(), 1);
        assert_eq!(x_bounds[0].name.name().as_str(), "Marker");
    }

    #[test]
    fn an_alias_applied_to_itself_is_invalid() {
        let (db, root) = crate::test_heads::make_test_db("type Id<T> = T\ntype Bad = Id<Bad>\n");
        let cycles = package_invalid_aliases(&db, root);
        assert!(
            cycles.iter().any(|n| n.name().as_str() == "Bad"),
            "expected `Bad = Id<Bad>` to be flagged as cyclic, got {cycles:?}"
        );
    }

    #[test]
    fn signature_associated_type_pins_check_member_bounds() {
        let source = "\
interface Marker {}
interface Iter { type Item extends Marker }
type P<T> = Iter<Item = T>
class Good {}
implement Marker for Good {}
function direct_bad(x: Iter<Item = int>) -> int { 1 }
function alias_bad(x: P<int>) -> int { 1 }
function alias_ok(x: P<Good>) -> int { 1 }
function generic_ok<T>(x: P<T>) -> int { 1 }
";
        let (db, root) = crate::test_heads::make_test_db(source);
        let has_pin_bound_err = |fn_name: &str| {
            let func = test_find_function(&db, root, fn_name);
            let diags = signature_lowering_diagnostics(&db, func);
            (
                diags.iter().any(|(_, e)| {
                    matches!(
                        e,
                        crate::diagnostics::TirTypeError::AssociatedTypeBindingViolatesBound { .. }
                    )
                }),
                diags,
            )
        };

        let (found, diags) = has_pin_bound_err("direct_bad");
        assert!(
            found,
            "direct_bad: expected AssociatedTypeBindingViolatesBound, got {diags:?}"
        );
        let (found, diags) = has_pin_bound_err("alias_bad");
        assert!(
            found,
            "alias_bad: expected AssociatedTypeBindingViolatesBound, got {diags:?}"
        );
        let (_, ok_diags) = has_pin_bound_err("alias_ok");
        assert!(
            ok_diags.is_empty(),
            "alias_ok: expected no errors, got {ok_diags:?}"
        );
        let (_, gen_diags) = has_pin_bound_err("generic_ok");
        assert!(
            gen_diags.is_empty(),
            "generic_ok: expected no errors, got {gen_diags:?}"
        );
    }

    #[test]
    fn package_cycles_resolve_mounted_alias_templates() {
        use salsa::Setter as _;

        // Build and export the `app` package interface.
        let app_bytes = {
            let mut export_db = test_heads::TestDb::default();
            let app_root = baml_base::SourceRoot::new(
                &export_db,
                baml_base::SourceRootKind::Workspace,
                Some(Name::new("app")),
                Vec::new(),
                None,
                Vec::new(),
            );
            let app_file = baml_base::SourceFile::new(
                &export_db,
                "type Id<T> = T\ntype Wrap<T> = T[]\n".to_string(),
                baml_base::SourcePath::new("lib.baml").unwrap(),
                baml_base::FileId::new(0),
                app_root,
            );
            app_root.set_files(&mut export_db).to(vec![app_file]);
            export_db.roots = Some(baml_base::SourceRootTable::new(&export_db, vec![app_root]));
            crate::package_interface::export_interface(&export_db, app_root)
                .encode_artifact()
                .expect("encode app interface")
        };

        // Mount `app` as a source-less dependency of `user`.
        let mut db = test_heads::TestDb::default();
        let mounted_app = baml_base::SourceRoot::new(
            &db,
            baml_base::SourceRootKind::Dependency,
            Some(Name::new("app")),
            Vec::new(),
            Some(app_bytes),
            Vec::new(),
        );
        let user_root = baml_base::SourceRoot::new(
            &db,
            baml_base::SourceRootKind::Workspace,
            None,
            Vec::new(),
            None,
            vec![baml_base::Dependency {
                name: Name::new("app"),
                root: mounted_app,
            }],
        );
        let user_file = baml_base::SourceFile::new(
            &db,
            "\
type Bad = app.Id<Bad>
class Node { next: app.Id<Node> }
type Ok = app.Wrap<Ok>
"
            .to_string(),
            baml_base::SourcePath::new("main.baml").unwrap(),
            baml_base::FileId::new(1),
            user_root,
        );
        user_root.set_files(&mut db).to(vec![user_file]);
        db.roots = Some(baml_base::SourceRootTable::new(
            &db,
            vec![mounted_app, user_root],
        ));

        let cycles = package_invalid_aliases(&db, user_root);
        assert!(
            cycles.iter().any(|n| n.name().as_str() == "Bad"),
            "expected `Bad = app.Id<Bad>` to be flagged as cyclic, got {cycles:?}"
        );
        assert!(
            !cycles.iter().any(|n| n.name().as_str() == "Ok"),
            "expected `Ok = app.Wrap<Ok>` to remain valid, got {cycles:?}"
        );
        let cycles = package_class_cycles(&db, user_root);
        assert!(
            cycles
                .iter()
                .any(|members| members.iter().any(|n| n.name().as_str() == "Node")),
            "expected `class Node {{ next: app.Id<Node> }}` to be flagged as cyclic, got {cycles:?}"
        );
    }
}

#[cfg(test)]
mod reject_holes_tests {
    use baml_type::{FunctionParamTy, Interface, Ty as PlainTy};

    use super::*;

    /// `$leaf` in every position of a type, beside a type that is kept. The
    /// union repeats it: members stay as written.
    macro_rules! everywhere {
        ($ty:ident, $param:ident, $interface:ident, $leaf:expr) => {{
            let head = || crate::test_heads::local(Name::new("Head"));
            let some = || Box::new([$leaf, $ty::Int]);
            let one = || Box::new($leaf);
            let pin = || Box::new([(Name::new("Item"), $leaf)]);
            $ty::Union(Box::new([
                $leaf,
                $leaf,
                $ty::Tuple(some()),
                $ty::Class(head(), some()),
                $ty::Interface(head(), some(), pin()),
                $ty::List(one()),
                $ty::Map {
                    key: one(),
                    value: one(),
                },
                $ty::Future(one(), one()),
                $ty::Function {
                    params: Box::new([$param::optional(Some(Name::new("x")), $leaf)]),
                    ret: one(),
                    throws: one(),
                },
                $ty::AssociatedTypeProjection {
                    base: one(),
                    interface: Box::new($interface::new(head(), some(), pin())),
                    member: Name::new("Out"),
                },
            ]))
        }};
    }

    #[test]
    fn every_hole_becomes_an_error_and_the_rest_is_kept() {
        assert_eq!(
            reject_holes(&everywhere!(
                LoweringTy,
                LoweringFunctionParamTy,
                LoweringInterface,
                LoweringTy::Infer
            )),
            everywhere!(PlainTy, FunctionParamTy, Interface, PlainTy::Error)
        );
    }
}
