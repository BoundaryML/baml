//! Layout facts of a DECLARATION, whichever lane declares it.
//!
//! A class's field order, an enum's variant order, an interface's member
//! table and an alias's value are properties of the declaration, and the
//! bytecode bakes them (`Place::Field { field }`, enum discriminants,
//! `VirtualFieldAccess { field_index }`). Every fact is answered ONCE here,
//! keyed by the declaration's identity ([`ClassRef`], [`EnumRef`],
//! [`InterfaceRef`], [`AliasRef`]): the `Source` arm reads the item's lowered
//! data, the `External` arm reads its exported row, and no consumer can hold
//! a layout the declaration does not have.
//!
//! The lane a ROOT is served on decides which arm answers — the same law as
//! [`definition_of`]: a root served from its interface has rows, not items,
//! whatever files it happens to carry.

use baml_base::{Name, SourceFile, SourceRoot};
use baml_compiler2_ast::ImplOrigin;
use baml_compiler2_hir::{
    contributions::Definition,
    file_package::file_package,
    item_data::{self, MethodOwner},
    loc::{ClassLoc, DeclRef, FunctionLoc, ImplLoc},
    package::{is_served_from_interface, package_items},
    type_ref::{TypeRefId, TypeRefStore},
};
use baml_type::{DeclName, Interface, ParamTy, Ty};
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};

use crate::{
    extern_loc::{
        AliasRef, ClassRef, ClassRowBody, EnumRef, ImplRef, InterfaceRef,
        extern_alias_generic_params, extern_alias_row, extern_class_row, extern_enum_row,
        extern_impl_row, extern_interface_row, mounted_alias_loc, mounted_class_loc,
        mounted_enum_loc, mounted_interface_loc,
    },
    facts::definition_of,
    lower::{class_qualified_name, qualify_def, resolve_class_fields},
};

// ── Head → ref ───────────────────────────────────────────────────────────────
//
// A head names a declaration on exactly one lane: the source item its package
// declares, or the row its package exports. `None` means the head names no
// declaration of that kind this database can see — never "not yet".

/// The class `head` names, wherever it is declared.
pub fn class_ref_of<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<ClassRef<'db>> {
    match definition_of(db, head) {
        Some(Definition::Class(class)) => Some(DeclRef::Source(class)),
        _ => mounted_class_loc(db, head).map(DeclRef::External),
    }
}

/// The class a language package declares at `namespace.name`, whichever
/// lane serves the package — the class twin of
/// [`crate::callable::lang_function`]. `None` when the package is not
/// installed or declares no such class.
pub fn lang_class<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    package: baml_base::LangPackage,
    namespace: &[&str],
    name: &str,
) -> Option<ClassRef<'db>> {
    let root = baml_compiler2_hir::package::lang_roots(db).get(package)?;
    let namespace: Vec<Name> = namespace.iter().copied().map(Name::new).collect();
    let head = DeclName::in_root(root, namespace, Name::new(name));
    class_ref_of(db, &head)
}

/// The enum `head` names, wherever it is declared.
pub fn enum_ref_of<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<EnumRef<'db>> {
    match definition_of(db, head) {
        Some(Definition::Enum(enum_loc)) => Some(DeclRef::Source(enum_loc)),
        _ => mounted_enum_loc(db, head).map(DeclRef::External),
    }
}

/// The interface `head` names, wherever it is declared.
pub fn interface_ref_of<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<InterfaceRef<'db>> {
    match definition_of(db, head) {
        Some(Definition::Interface(interface)) => Some(DeclRef::Source(interface)),
        _ => mounted_interface_loc(db, head).map(DeclRef::External),
    }
}

/// The type alias `head` names, wherever it is declared.
pub fn alias_ref_of<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<AliasRef<'db>> {
    match definition_of(db, head) {
        Some(Definition::TypeAlias(alias)) => Some(DeclRef::Source(alias)),
        _ => mounted_alias_loc(db, head).map(DeclRef::External),
    }
}

// ── Ref → head ───────────────────────────────────────────────────────────────

/// The head a class declaration is spelled by.
pub fn class_head<'db>(db: &'db dyn baml_compiler2_hir::Db, class: ClassRef<'db>) -> DeclName {
    match class {
        DeclRef::Source(class) => class_qualified_name(db, class),
        DeclRef::External(class) => class.head(db).clone(),
    }
}

/// The head an enum declaration is spelled by.
pub fn enum_head<'db>(db: &'db dyn baml_compiler2_hir::Db, enum_ref: EnumRef<'db>) -> DeclName {
    match enum_ref {
        DeclRef::Source(enum_loc) => {
            let name = &item_data::enum_data(db, enum_loc).name;
            qualify_def(db, Definition::Enum(enum_loc), name)
        }
        DeclRef::External(enum_loc) => enum_loc.head(db).clone(),
    }
}

/// The head a type alias declaration is spelled by.
pub fn alias_head<'db>(db: &'db dyn baml_compiler2_hir::Db, alias: AliasRef<'db>) -> DeclName {
    match alias {
        DeclRef::Source(alias) => {
            let name = &item_data::type_alias_data(db, alias).name;
            qualify_def(db, Definition::TypeAlias(alias), name)
        }
        DeclRef::External(alias) => alias.head(db).clone(),
    }
}

/// The head an interface declaration is spelled by.
pub fn interface_head<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
) -> DeclName {
    match interface {
        DeclRef::Source(interface) => {
            let name = &item_data::interface_data(db, interface).name;
            qualify_def(db, Definition::Interface(interface), name)
        }
        DeclRef::External(interface) => interface.head(db).clone(),
    }
}

/// The interface a constraint written in `file` names.
fn written_interface_head(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    type_refs: &TypeRefStore,
    target: TypeRefId,
) -> Option<DeclName> {
    let package = file_package(db, file);
    crate::interfaces::resolve_ref_to_interface_name(
        db,
        type_refs,
        target,
        package_items(db, package.root),
        &package.namespace_path,
    )
}

// ── Enumerators ──────────────────────────────────────────────────────────────

/// The iterator one lane yields — the two lanes' iterators are different
/// types, and a walk over a declaration is one or the other, never both.
enum Lane<S, X> {
    Source(S),
    Served(X),
}

impl<T, S: Iterator<Item = T>, X: Iterator<Item = T>> Iterator for Lane<S, X> {
    type Item = T;

    fn next(&mut self) -> Option<T> {
        match self {
            Lane::Source(source) => source.next(),
            Lane::Served(served) => served.next(),
        }
    }
}

/// The head of every type `root` declares, in the root's own declaration
/// order: namespace, then item order (a served root's rows are in the order
/// its export walked, which is the same thing).
fn package_type_heads(
    db: &dyn baml_compiler2_hir::Db,
    root: SourceRoot,
) -> impl Iterator<Item = DeclName> + '_ {
    let names =
        if is_served_from_interface(db, root) {
            let interface = crate::package_interface::package_interface(db, root);
            Lane::Served(
                interface.types.iter().flat_map(|(namespace, rows)| {
                    rows.iter().map(move |(name, _)| (namespace, name))
                }),
            )
        } else {
            let items = package_items(db, root);
            Lane::Source(items.namespaces.iter().flat_map(|(namespace, items)| {
                items.types.keys().map(move |name| (namespace, name))
            }))
        };
    names.map(move |(namespace, name)| DeclName::in_root(root, namespace.clone(), name.clone()))
}

/// Every interface `root` declares, in declaration order.
pub fn package_interfaces(
    db: &dyn baml_compiler2_hir::Db,
    root: SourceRoot,
) -> impl Iterator<Item = InterfaceRef<'_>> + '_ {
    package_type_heads(db, root).filter_map(move |head| interface_ref_of(db, &head))
}

/// Every type alias `root` declares, in declaration order.
pub fn package_aliases(
    db: &dyn baml_compiler2_hir::Db,
    root: SourceRoot,
) -> impl Iterator<Item = AliasRef<'_>> + '_ {
    package_type_heads(db, root).filter_map(move |head| alias_ref_of(db, &head))
}

/// A position in a declared list, as the bytecode bakes it.
fn slot(position: usize) -> u32 {
    u32::try_from(position).expect("a declaration's member count fits u32")
}

// ── Class layout ─────────────────────────────────────────────────────────────
//
// Field ORDER is the layout: slot `i` of an instance is field `i` of the
// declaration.

/// The class's fields in slot order, borrowed from the lane that declares it.
fn declared_class_fields<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassRef<'db>,
) -> impl Iterator<Item = (&'db Name, &'db Ty)> {
    match class {
        DeclRef::Source(class) => Lane::Source(
            resolve_class_fields(db, class)
                .iter()
                .map(|(name, ty)| (name, ty)),
        ),
        DeclRef::External(class) => Lane::Served(
            extern_class_row(db, class)
                .body
                .fields()
                .iter()
                .map(|(name, ty, _attrs)| (name, ty)),
        ),
    }
}

/// The class's fields in declaration (= slot) order, each typed in the
/// class's own generic frame ([`class_generic_params`]).
pub fn class_fields<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassRef<'db>,
) -> Vec<(Name, Ty)> {
    declared_class_fields(db, class)
        .map(|(name, ty)| (name.clone(), ty.clone()))
        .collect()
}

/// How many slots an instance of `class` has.
pub fn class_field_count<'db>(db: &'db dyn baml_compiler2_hir::Db, class: ClassRef<'db>) -> usize {
    declared_class_fields(db, class).count()
}

/// The slot of the field named `field`, if the class declares one.
pub fn class_field_index<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassRef<'db>,
    field: &Name,
) -> Option<u32> {
    declared_class_fields(db, class)
        .position(|(name, _)| name == field)
        .map(slot)
}

/// The declared type of the field named `field`, in the class's own generic
/// frame, if the class declares one.
pub fn class_field_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassRef<'db>,
    field: &Name,
) -> Option<Ty> {
    declared_class_fields(db, class)
        .find(|&(name, _)| name == field)
        .map(|(_, ty)| ty.clone())
}

/// The class's generic frame: the parameters its field types are written
/// over, in declaration order.
pub fn class_generic_params<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassRef<'db>,
) -> Vec<ParamTy> {
    match class {
        DeclRef::Source(class) => crate::lower::class_generic_frame(db, class),
        DeclRef::External(class) => extern_class_row(db, class).generic_params.to_vec(),
    }
}

/// How an instance of `class` crosses the host boundary: decided here once
/// for the engine, the code generators and the host-side walker. A
/// `rust class` keeps its state in Rust, where no host can read or
/// build it, so it crosses as its kind says ([`baml_type::ClassCrossing::of_kind`]):
/// most as a reference to the engine's instance.
pub fn class_crossing<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassRef<'db>,
) -> baml_type::ClassCrossing {
    let declared = baml_type::ClassCrossing::of_declaration(
        baml_compiler2_hir::package::lang_roots(db),
        &class_head(db, class),
    );
    let rust_type = match class {
        DeclRef::Source(class) => item_data::class_data(db, class).rust_type,
        DeclRef::External(class) => match extern_class_row(db, class).body {
            ClassRowBody::RustType(kind) => Some(*kind),
            ClassRowBody::Fields(_) => None,
        },
    };
    match rust_type {
        Some(kind) => {
            debug_assert_eq!(
                declared,
                baml_type::ClassCrossing::Fields,
                "a `rust class` has a boundary rule of its own"
            );
            baml_type::ClassCrossing::of_kind(kind)
        }
        None => declared,
    }
}

/// The media kind of `class` if it implements `baml.media.Media`: the kind of
/// a `baml.media` class, `Generic` for any other class. The runtime reads an
/// instance of such a class as media (prompts, JSON, recordings).
///
/// Asked of a class in source only: each package's emitted class records the
/// answer, which is what the runtime and a package that mounts it read.
pub fn class_media<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> Option<baml_type::MediaKind> {
    if let baml_type::ClassCrossing::Media(kind) = class_crossing(db, DeclRef::Source(class)) {
        return Some(kind.into());
    }
    let lang = baml_compiler2_hir::package::lang_roots(db);
    let media = DeclName::of_lang_item(lang, baml_base::lang_item!(Baml: media.Media))?;
    let media = Interface::new(media, Box::new([]), Box::new([]));
    baml_type::normalize::TypeContext::implements_interface(
        &crate::facts::Facts::judging(db, FxHashMap::default()),
        &crate::lower::class_self_ty(db, class),
        &media,
    )
    .then_some(baml_type::MediaKind::Generic)
}

/// The `baml.panics.Panic` marker interface head, if the `baml` package is installed.
pub fn panic_interface_head(db: &dyn baml_compiler2_hir::Db) -> Option<DeclName> {
    DeclName::of_lang_item(
        baml_compiler2_hir::package::lang_roots(db),
        baml_base::PANIC_INTERFACE,
    )
}

/// The `baml.Cleanup` finalizer interface head, if the `baml` package is installed.
pub fn cleanup_interface_head(db: &dyn baml_compiler2_hir::Db) -> Option<DeclName> {
    DeclName::of_lang_item(
        baml_compiler2_hir::package::lang_roots(db),
        baml_base::CLEANUP_INTERFACE,
    )
}

/// The interface `block` implements.
fn impl_block_head<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: ImplLoc<'db>,
) -> Option<DeclName> {
    let data = item_data::impl_block_data(db, block);
    written_interface_head(db, block.file(db), &data.type_refs, data.interface_target)
}

/// Find the in-body `implements <interface_head>` block declared directly inside
/// `class`, if any. Reads only `class`'s own declaration (never global impl
/// resolution), so callers cannot introduce inference or coherence cycles.
fn class_in_body_impl_for<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
    interface_head: &DeclName,
) -> Option<ImplLoc<'db>> {
    item_data::class_impls(db, class)
        .iter()
        .copied()
        .find(|&block| {
            item_data::impl_block_data(db, block).origin == ImplOrigin::InBody
                && impl_block_head(db, block).as_ref() == Some(interface_head)
        })
}

/// Whether `class` is a panic class: true iff the class's own declaration
/// carries an in-body `implements baml.panics.Panic {}` (or its `.bmeta` row
/// records `is_panic: true` for imported classes).
///
/// Checking this depends solely on the class's own declaration (never on global
/// impl resolution), so calling it during throws inference cannot introduce
/// inference or coherence cycles.
pub fn class_is_panic<'db>(db: &'db dyn baml_compiler2_hir::Db, class: ClassRef<'db>) -> bool {
    match class {
        DeclRef::External(class) => extern_class_row(db, class).is_panic,
        DeclRef::Source(class) => source_class_is_panic(db, class),
    }
}

#[salsa::tracked(returns(copy))]
fn source_class_is_panic<'db>(db: &'db dyn baml_compiler2_hir::Db, class: ClassLoc<'db>) -> bool {
    panic_interface_head(db).is_some_and(|head| class_in_body_impl_for(db, class, &head).is_some())
}

/// The `cleanup` finalizer method of `class`, if it declares an in-body
/// `implements baml.Cleanup { function cleanup(self) ... }` (BEP-042 / BEP-093).
#[salsa::tracked(returns(copy))]
pub fn class_cleanup_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> Option<FunctionLoc<'db>> {
    if item_data::class_data(db, class).rust_type.is_some() {
        return None;
    }
    let block = class_in_body_impl_for(db, class, &cleanup_interface_head(db)?)?;
    item_data::impl_block_data(db, block)
        .methods
        .iter()
        .copied()
        .find(|&method| is_named_cleanup(db, method))
}

fn is_named_cleanup<'db>(db: &'db dyn baml_compiler2_hir::Db, function: FunctionLoc<'db>) -> bool {
    item_data::function_data(db, function).name.as_str() == baml_base::CLEANUP_METHOD
}

/// Whether `function` is a class's `baml.Cleanup.cleanup` finalizer method.
pub fn is_cleanup_finalizer<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> bool {
    // The name is the cheap test: it spares every other function the owner lookup.
    if !is_named_cleanup(db, function) {
        return false;
    }
    let Some(MethodOwner::Impl(block)) = item_data::method_owner(db, function) else {
        return false;
    };
    item_data::impl_enclosing_class(db, block)
        .is_some_and(|class| class_cleanup_method(db, class) == Some(function))
}

/// Whether `interface` is `baml.Cleanup`.
pub fn interface_is_cleanup<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
) -> bool {
    cleanup_interface_head(db).is_some_and(|head| interface_head(db, interface) == head)
}

/// Whether `impl_block` implements `baml.Cleanup` (source or external `.bmeta`).
pub fn impl_is_cleanup<'db>(db: &'db dyn baml_compiler2_hir::Db, impl_block: ImplRef<'db>) -> bool {
    cleanup_interface_head(db).is_some_and(|cleanup| match impl_block {
        DeclRef::Source(block) => impl_block_head(db, block) == Some(cleanup),
        DeclRef::External(block) => extern_impl_row(db, block).interface.name == cleanup,
    })
}

/// Whether the class named `head` is a panic class.
pub fn class_head_is_panic(db: &dyn baml_compiler2_hir::Db, head: &DeclName) -> bool {
    class_ref_of(db, head).is_some_and(|class| class_is_panic(db, class))
}

/// Whether the interface named `head` is `baml.panics.Panic` or transitively `requires` it.
pub fn interface_head_is_panic(db: &dyn baml_compiler2_hir::Db, head: &DeclName) -> bool {
    let (Some(panic_head), Some(interface)) =
        (panic_interface_head(db), interface_ref_of(db, head))
    else {
        return false;
    };
    interface_requires_closure(db, interface)
        .into_iter()
        .any(|required| interface_head(db, required) == panic_head)
}

// ── Panic types in a `throws` clause ─────────────────────────────────────────

/// Maximum distinct concrete panic types retained per alias.
/// Any single panic type in a `throws` clause already triggers E0097, so
/// capping per-alias panic instantiations keeps the fixed point
/// strictly polynomial even for cyclic or exponential generic-panic aliases
/// (`type A_i<T> = A_{i-1}<L<T>> | A_{i-1}<R<T>>` with `A_0<T> = Panic<T>`).
const MAX_ALIAS_PANICS: usize = 32;

/// Result of [`collect_panic_members`]: the leaf panic types discovered in a
/// `throws` type, plus whether some alias has more than [`MAX_ALIAS_PANICS`]
/// (or one too large to instantiate), so that panic types may be missing.
pub struct PanicMembers {
    pub members: Vec<Ty>,
    pub truncated: bool,
}

/// What a type is a union of, as far as panics are concerned.
#[derive(Clone, Default, PartialEq)]
struct PanicLeaves {
    /// Panic classes and interfaces, in the order they are met.
    panics: indexmap::IndexSet<Ty, FxBuildHasher>,
    /// Type variables: a panic where they are instantiated or bounded by one.
    params: FxHashSet<ParamTy>,
    /// Whether `panics` lacks some.
    truncated: bool,
}

/// An alias reachable from a `throws` type, and the leaves of its body over
/// its own parameters.
struct ReachableAlias {
    params: Vec<ParamTy>,
    body: Ty,
    leaves: PanicLeaves,
}

type ReachableAliases = indexmap::IndexMap<DeclName, ReachableAlias, FxBuildHasher>;

/// Collect the leaf panic types appearing in `ty` (expanding type aliases and
/// descending into unions). Used to diagnose panic types declared in bodyless
/// `throws` clauses.
///
/// Each reachable alias DECLARATION is summarized once, by a fixed point, and
/// its uses instantiate the summary. Expanding uses instead is exponential
/// for `type A_i<T> = A_{i-1}<L<T>> | A_{i-1}<R<T>>`, and endless for an
/// alias that recurses through a growing argument.
pub fn collect_panic_members(
    db: &dyn baml_compiler2_hir::Db,
    bounds: &FxHashMap<ParamTy, Vec<Interface>>,
    ty: &Ty,
) -> PanicMembers {
    let mut aliases = reachable_aliases(db, ty);
    // The leaves of an alias only grow, up to the cap, so this ends.
    // Dependencies come first, so without recursion the first pass is final.
    let mut changed = true;
    while changed {
        changed = false;
        for index in 0..aliases.len() {
            let alias = &aliases[index];
            let mut leaves = alias.leaves.clone();
            add_panic_leaves(db, &aliases, MAX_ALIAS_PANICS, &alias.body, &mut leaves);
            if leaves != alias.leaves {
                aliases[index].leaves = leaves;
                changed = true;
            }
        }
    }

    // What the clause itself lists is reported in full, however long.
    let mut leaves = PanicLeaves::default();
    add_panic_leaves(db, &aliases, usize::MAX, ty, &mut leaves);
    let bounded_by_panic = |param: &ParamTy| {
        bounds.get(param).is_some_and(|bounds| {
            bounds
                .iter()
                .any(|bound| interface_head_is_panic(db, &bound.name))
        })
    };
    let params = leaves.params.into_iter().filter(bounded_by_panic);
    PanicMembers {
        members: leaves
            .panics
            .into_iter()
            .chain(params.map(Ty::TypeVar))
            .collect(),
        truncated: leaves.truncated,
    }
}

/// The alias `ty` applies, with its arguments.
fn applied_alias(ty: &Ty) -> Option<(&DeclName, &[Ty])> {
    match ty {
        Ty::TypeAlias(name) => Some((name, &[])),
        Ty::GenericTypeAlias(name, args) => Some((name, args)),
        _ => None,
    }
}

/// Every alias reachable from `ty` through unions, alias bodies and alias
/// arguments, each after the aliases its body uses (except where they
/// recurse).
fn reachable_aliases(db: &dyn baml_compiler2_hir::Db, ty: &Ty) -> ReachableAliases {
    enum Step {
        Visit(Ty),
        Finish(DeclName, Vec<ParamTy>, Ty),
    }

    let mut aliases = ReachableAliases::default();
    let mut seen: FxHashSet<DeclName> = FxHashSet::default();
    // An explicit stack: alias chains can be deeper than the Rust call stack.
    let mut stack = vec![Step::Visit(ty.clone())];
    while let Some(step) = stack.pop() {
        let ty = match step {
            Step::Visit(ty) => ty,
            Step::Finish(name, params, body) => {
                let leaves = PanicLeaves::default();
                aliases.insert(
                    name,
                    ReachableAlias {
                        params,
                        body,
                        leaves,
                    },
                );
                continue;
            }
        };
        let parts = if let Some((name, args)) = applied_alias(&ty) {
            if seen.insert(name.clone())
                && let Some((params, body)) =
                    crate::facts::uncached_generic_alias_template(db, name)
            {
                stack.push(Step::Finish(name.clone(), params, body.clone()));
                stack.push(Step::Visit(body));
            }
            args
        } else if let Ty::Union(members) = &ty {
            &members[..]
        } else {
            continue;
        };
        stack.extend(parts.iter().rev().cloned().map(Step::Visit));
    }
    aliases
}

/// Add the leaves of `ty` to `out`, which keeps at most `cap` panics, reading
/// each alias's from `aliases`.
fn add_panic_leaves(
    db: &dyn baml_compiler2_hir::Db,
    aliases: &ReachableAliases,
    cap: usize,
    ty: &Ty,
    out: &mut PanicLeaves,
) {
    fn add_panic(out: &mut PanicLeaves, cap: usize, panic: Ty) {
        if out.panics.len() < cap {
            out.panics.insert(panic);
        } else if !out.panics.contains(&panic) {
            out.truncated = true;
        }
    }

    match ty {
        Ty::Class(head, _) if class_head_is_panic(db, head) => add_panic(out, cap, ty.clone()),
        Ty::Interface(head, ..) if interface_head_is_panic(db, head) => {
            add_panic(out, cap, ty.clone());
        }
        Ty::TypeVar(param) => {
            out.params.insert(param.clone());
        }
        Ty::Union(members) => {
            for member in members {
                add_panic_leaves(db, aliases, cap, member, out);
            }
        }
        _ => {
            let Some((name, args)) = applied_alias(ty) else {
                return;
            };
            let Some(alias) = aliases.get(name) else {
                return;
            };
            out.truncated |= alias.leaves.truncated;
            for panic in &alias.leaves.panics {
                if out.truncated && out.panics.len() >= cap {
                    break;
                }
                match crate::facts::bounded_substitute_ty(
                    &alias.params,
                    panic,
                    args,
                    crate::facts::MAX_PLAIN_TY_NODES,
                ) {
                    Some(panic) => add_panic(out, cap, panic),
                    // Never the uninstantiated panic: it is written over the
                    // alias's parameters. `truncated` alone still rejects the
                    // clause.
                    None => out.truncated = true,
                }
            }
            for (param, arg) in alias.params.iter().zip(args) {
                if alias.leaves.params.contains(param) {
                    add_panic_leaves(db, aliases, cap, arg, out);
                }
            }
        }
    }
}

// ── Enum layout ──────────────────────────────────────────────────────────────

/// The enum's variants in discriminant order, borrowed from the lane that
/// declares it.
fn declared_enum_variants<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    enum_ref: EnumRef<'db>,
) -> impl Iterator<Item = &'db Name> {
    match enum_ref {
        DeclRef::Source(enum_loc) => Lane::Source(
            item_data::enum_data(db, enum_loc)
                .variants
                .iter()
                .map(|variant| &variant.name),
        ),
        DeclRef::External(enum_loc) => Lane::Served(extern_enum_row(db, enum_loc).variants.iter()),
    }
}

/// The enum's variants in declaration (= discriminant) order.
pub fn enum_variants<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    enum_ref: EnumRef<'db>,
) -> Vec<Name> {
    declared_enum_variants(db, enum_ref).cloned().collect()
}

/// The discriminant of the variant named `variant`, if the enum declares one.
pub fn enum_variant_index<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    enum_ref: EnumRef<'db>,
    variant: &Name,
) -> Option<u32> {
    declared_enum_variants(db, enum_ref)
        .position(|declared| declared == variant)
        .map(slot)
}

// ── Interface layout ─────────────────────────────────────────────────────────

/// What an interface's OWN declaration says a member is.
///
/// Methods are checked before fields: a declaration carrying both names is
/// rejected upstream, and preferring the dispatchable reading keeps a
/// malformed interface from silently losing dispatch. The field index is the
/// position in the interface's own declared field list — the index space
/// every implementation's field links and every `VirtualFieldAccess` are
/// baked against, the same one `method_resolution::member_on_interface`
/// records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterfaceMember {
    Method,
    Field { index: u32 },
}

/// The names of the methods `interface`'s own declaration carries, required
/// and default alike.
fn declared_method_names<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
) -> impl Iterator<Item = &'db Name> {
    match interface {
        DeclRef::Source(interface) => Lane::Source(
            item_data::interface_data(db, interface)
                .methods
                .iter()
                .map(|&method| &item_data::function_data(db, method).name),
        ),
        DeclRef::External(interface) => {
            let row = extern_interface_row(db, interface);
            Lane::Served(
                row.required_methods
                    .iter()
                    .chain(row.default_methods)
                    .map(|method| &method.name),
            )
        }
    }
}

/// The names of the interface's own fields in declaration order. Names only:
/// a source interface answers from its item data, so a caller does not
/// depend on the fields' types ([`interface_field_ty`] lowers them).
fn declared_field_names<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
) -> impl Iterator<Item = &'db Name> {
    match interface {
        DeclRef::Source(interface) => Lane::Source(
            item_data::interface_data(db, interface)
                .fields
                .iter()
                .map(|field| &field.name),
        ),
        DeclRef::External(interface) => Lane::Served(
            extern_interface_row(db, interface)
                .fields
                .iter()
                .map(|(name, ..)| name),
        ),
    }
}

/// What `interface`'s own declaration (not its `requires` closure) says
/// `member` is; `None` when it declares no such member.
pub fn interface_member<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
    member: &Name,
) -> Option<InterfaceMember> {
    if declared_method_names(db, interface).any(|name| name == member) {
        return Some(InterfaceMember::Method);
    }
    declared_field_names(db, interface)
        .position(|name| name == member)
        .map(|position| InterfaceMember::Field {
            index: slot(position),
        })
}

/// Every method name `interface`'s own declaration carries, required and
/// default alike.
pub fn interface_method_names<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
) -> Vec<Name> {
    declared_method_names(db, interface).cloned().collect()
}

/// The interfaces `interface` DIRECTLY requires, by head. A source
/// declaration's targets are lowered as constraint heads; an exported row
/// carries its transitive closure, of which the direct targets are a
/// subset — the closure walk below is what makes the two agree.
fn interface_requires_heads<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
) -> Vec<DeclName> {
    match interface {
        DeclRef::Source(interface) => {
            let data = item_data::interface_data(db, interface);
            data.requires
                .iter()
                .filter_map(|&target| {
                    written_interface_head(db, interface.file(db), &data.type_refs, target)
                })
                .collect()
        }
        DeclRef::External(interface) => extern_interface_row(db, interface)
            .requires
            .iter()
            .map(|required| required.name.clone())
            .collect(),
    }
}

/// The transitive `requires` closure of `interface`, the root first, in BFS
/// order, crossing lanes (a source interface may require a served one and
/// a served row may require an interface this database declares). A
/// required interface no lane declares is skipped — its absence is reported
/// where the declaration is checked, not here. Cycles are skipped silently
/// (E0118 reports them).
pub fn interface_requires_closure<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
) -> Vec<InterfaceRef<'db>> {
    let mut closure = vec![interface];
    let mut expanded = 0;
    while let Some(&current) = closure.get(expanded) {
        expanded += 1;
        for head in interface_requires_heads(db, current) {
            if let Some(parent) = interface_ref_of(db, &head)
                && !closure.contains(&parent)
            {
                closure.push(parent);
            }
        }
    }
    closure
}

/// The interface's declared fields, by name, in declaration order — the
/// index space every implementation's `field_links` and every
/// `VirtualFieldAccess` are baked against (the order [`interface_member`]
/// indexes).
pub fn interface_field_names<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
) -> Vec<Name> {
    declared_field_names(db, interface).cloned().collect()
}

/// The declared type of the interface's field `index` (in
/// [`interface_field_names`] order), over the interface's own frame.
pub fn interface_field_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
    index: usize,
) -> Option<Ty> {
    match interface {
        DeclRef::Source(interface) => crate::interfaces::resolve_interface_fields(db, interface)
            .fields
            .get(index)
            .map(|(_, ty)| ty.clone()),
        DeclRef::External(interface) => extern_interface_row(db, interface)
            .fields
            .get(index)
            .map(|(_, ty, ..)| ty.clone()),
    }
}

/// An interface's generic frame and its declared associated-type members —
/// what an implementation needs to bake every declared member, pinned by
/// the block or completed from the default at the implementor.
#[derive(Debug, Clone)]
pub struct InterfaceAssocDecls {
    /// The `Self` slot of the interface's frame.
    pub self_param: ParamTy,
    /// The interface's own declared generic parameters — the frame after
    /// `Self` (associated types are not slots).
    pub params: Vec<ParamTy>,
    /// Every declared associated-type member in declaration order, with its
    /// default (lowered once, with symbolic `Self`) where one is declared.
    pub members: Vec<(Name, Option<Ty>)>,
}

/// `interface`'s frame and associated-type members, whichever lane declares
/// it.
pub fn interface_assoc_decls<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
) -> InterfaceAssocDecls {
    match interface {
        DeclRef::Source(interface) => {
            let frame = crate::lower::interface_frame(db, interface);
            let self_param = frame
                .first()
                .unwrap_or_else(|| unreachable!("an interface frame starts with `Self`"))
                .clone();
            let members = item_data::interface_data(db, interface)
                .associated_types
                .iter()
                .map(|assoc| {
                    let default = crate::interfaces::interface_associated_type_default(
                        db,
                        interface,
                        assoc.name.clone(),
                    )
                    .map(|(ty, _declaration_site_diagnostics)| ty);
                    (assoc.name.clone(), default)
                })
                .collect();
            InterfaceAssocDecls {
                self_param,
                params: crate::lower::interface_declared_params(db, interface),
                members,
            }
        }
        DeclRef::External(interface) => {
            let row = extern_interface_row(db, interface);
            InterfaceAssocDecls {
                self_param: row.self_param.clone(),
                params: row.generic_params.to_vec(),
                members: row
                    .associated_types
                    .iter()
                    .map(|assoc| (assoc.name.clone(), assoc.default.clone()))
                    .collect(),
            }
        }
    }
}

// ── Alias value ──────────────────────────────────────────────────────────────

/// The type `alias` stands for, resolved one level (an alias body may name
/// other aliases; the alias ENVIRONMENT — `interfaces::package_resolved_aliases`
/// — closes over them).
pub fn alias_value<'db>(db: &'db dyn baml_compiler2_hir::Db, alias: AliasRef<'db>) -> Ty {
    match alias {
        DeclRef::Source(alias) => crate::lower::type_alias_value(db, alias),
        DeclRef::External(alias) => extern_alias_row(db, alias).clone(),
    }
}

/// The generic parameters declared on `alias`, empty for non-generic aliases.
pub fn alias_generic_params<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: AliasRef<'db>,
) -> Vec<ParamTy> {
    match alias {
        DeclRef::Source(alias) => crate::lower::type_alias_generic_frame(db, alias),
        DeclRef::External(alias) => extern_alias_generic_params(db, alias).to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The panic members of the alias `Root` that `src` declares.
    fn panics_of_root(src: &str) -> PanicMembers {
        let (db, root) = crate::test_heads::make_test_db(src);
        let head = DeclName::in_root(root, Vec::new(), Name::new("Root"));
        let alias = alias_ref_of(&db, &head).expect("expected Root alias");
        collect_panic_members(&db, &FxHashMap::default(), &alias_value(&db, alias))
    }

    #[test]
    fn collect_panic_members_terminates_on_branching_growing_cycle() {
        let panics = panics_of_root(
            "\
type Tree<T> = Tree<T[]> | Tree<T?>
type Root = Tree<int>
",
        );
        assert!(panics.members.is_empty());
        assert!(!panics.truncated);
    }

    #[test]
    fn collect_panic_members_is_polynomial_on_exponential_acyclic_generic_dag() {
        use std::fmt::Write as _;

        let mut src = String::from(
            "class L<T> {}\n\
             class R<T> {}\n\
             type A0<T> = int\n",
        );
        for i in 1..=24 {
            let _ = writeln!(src, "type A{i}<T> = A{}<L<T>> | A{}<R<T>>", i - 1, i - 1);
        }
        src.push_str("type Root = A24<int>\n");

        let panics = panics_of_root(&src);
        assert!(panics.members.is_empty());
        assert!(!panics.truncated);
    }
}
