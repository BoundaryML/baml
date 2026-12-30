//! Layout facts of a DECLARATION, whichever lane declares it.
//!
//! A class's field order, an enum's variant order, an interface's member
//! table and an alias's value are properties of the declaration, and the
//! bytecode bakes them (`Place::Field { field }`, enum discriminants,
//! `VirtualFieldAccess { field_index }`). Before this module MIR and emit
//! each recomputed them from the two lanes — item data for source, rows for
//! a served package — into maps keyed by the WIRE spelling of the head, with
//! a third road that read a served class's link stub. Here every fact is
//! answered ONCE, keyed by the declaration's identity ([`ClassRef`],
//! [`EnumRef`], [`InterfaceRef`], [`AliasRef`]): the `Source` arm reads the
//! item's lowered data, the `External` arm reads its exported row, and no
//! consumer can hold a layout the declaration does not have.
//!
//! The lane a ROOT is served on decides which arm an enumerator mints — the
//! same law as [`crate::facts::definition_of`]: a root served from its
//! interface has rows, not items, whatever files it happens to carry.

use baml_base::{Name, SourceRoot};
use baml_compiler2_hir::{
    contributions::Definition, loc::DeclRef, package::is_served_from_interface,
};
use baml_type::{DeclName, Interface, ParamTy, Ty};

use crate::extern_loc::{
    AliasRef, ClassRef, ClassRowBody, EnumRef, ImplRef, InterfaceRef, extern_alias_loc,
    extern_alias_row, extern_class_loc, extern_class_row, extern_enum_row, extern_impl_row,
    extern_interface_loc, extern_interface_row, mounted_alias_loc, mounted_class_loc,
    mounted_enum_loc, mounted_interface_loc,
};

// ── Head → ref ───────────────────────────────────────────────────────────────
//
// A head names a declaration on exactly one lane: the source item its package
// declares, or the row its package exports. `None` means the head names no
// declaration of that kind this database can see — never "not yet".

fn source_definition<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<Definition<'db>> {
    crate::facts::definition_of(db, head)
}

/// The class `head` names, wherever it is declared.
pub fn class_ref_of<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<ClassRef<'db>> {
    match source_definition(db, head) {
        Some(Definition::Class(class)) => Some(DeclRef::Source(class)),
        Some(_) => None,
        None => mounted_class_loc(db, head).map(DeclRef::External),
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
    match source_definition(db, head) {
        Some(Definition::Enum(enum_loc)) => Some(DeclRef::Source(enum_loc)),
        Some(_) => None,
        None => mounted_enum_loc(db, head).map(DeclRef::External),
    }
}

/// The interface `head` names, wherever it is declared.
pub fn interface_ref_of<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<InterfaceRef<'db>> {
    match source_definition(db, head) {
        Some(Definition::Interface(interface)) => Some(DeclRef::Source(interface)),
        Some(_) => None,
        None => mounted_interface_loc(db, head).map(DeclRef::External),
    }
}

/// The type alias `head` names, wherever it is declared.
pub fn alias_ref_of<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<AliasRef<'db>> {
    match source_definition(db, head) {
        Some(Definition::TypeAlias(alias)) => Some(DeclRef::Source(alias)),
        Some(_) => None,
        None => mounted_alias_loc(db, head).map(DeclRef::External),
    }
}

// ── Ref → head ───────────────────────────────────────────────────────────────

/// The head a class declaration is spelled by.
pub fn class_head<'db>(db: &'db dyn baml_compiler2_hir::Db, class: ClassRef<'db>) -> DeclName {
    match class {
        DeclRef::Source(class) => crate::lower::class_qualified_name(db, class),
        DeclRef::External(class) => class.head(db).clone(),
    }
}

/// The head an enum declaration is spelled by.
pub fn enum_head<'db>(db: &'db dyn baml_compiler2_hir::Db, enum_ref: EnumRef<'db>) -> DeclName {
    match enum_ref {
        DeclRef::Source(enum_loc) => crate::lower::qualify_def(
            db,
            Definition::Enum(enum_loc),
            &baml_compiler2_hir::item_data::enum_data(db, enum_loc).name,
        ),
        DeclRef::External(enum_loc) => enum_loc.head(db).clone(),
    }
}

/// The head a type alias declaration is spelled by.
pub fn alias_head<'db>(db: &'db dyn baml_compiler2_hir::Db, alias: AliasRef<'db>) -> DeclName {
    match alias {
        DeclRef::Source(alias) => crate::lower::qualify_def(
            db,
            Definition::TypeAlias(alias),
            &baml_compiler2_hir::item_data::type_alias_data(db, alias).name,
        ),
        DeclRef::External(alias) => alias.head(db).clone(),
    }
}

/// The head an interface declaration is spelled by.
pub fn interface_head<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
) -> DeclName {
    match interface {
        DeclRef::Source(interface) => crate::lower::qualify_def(
            db,
            Definition::Interface(interface),
            &baml_compiler2_hir::item_data::interface_data(db, interface).name,
        ),
        DeclRef::External(interface) => interface.head(db).clone(),
    }
}

// ── Enumerators ──────────────────────────────────────────────────────────────
//
// Every declaration of a kind a root declares, on the lane the root is served
// on, in the root's own declaration order (source: namespace, then item
// order; a served root: its interface's row order — the order its export
// walked, which is the same thing). Lazy: both lanes walk tracked,
// `returns(ref)` data, so nothing is materialized and a caller that stops
// early pays for what it read.

/// The iterator one lane yields — the two lanes' iterators are different
/// types, and a declaration walk is one or the other, never both.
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

/// The declarations of one kind `root` declares: `source` picks the kind
/// among its items, `served` among its rows, and `mint` is the kind's mint
/// (total here — the row was just enumerated from this interface).
fn package_declarations<'db, L: 'db, E: 'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: SourceRoot,
    source: fn(Definition<'db>) -> Option<L>,
    served: fn(&crate::package_interface::ExportedType) -> bool,
    mint: fn(&'db dyn baml_compiler2_hir::Db, &DeclName) -> Option<E>,
) -> impl Iterator<Item = DeclRef<L, E>> + 'db {
    if is_served_from_interface(db, root) {
        let interface = crate::package_interface::package_interface(db, root);
        return Lane::Served(interface.types.iter().flat_map(move |(namespace, rows)| {
            rows.iter()
                .filter(move |(_, row)| served(row))
                .map(move |(name, _)| {
                    let head = DeclName::in_root(root, namespace.clone(), name.clone());
                    DeclRef::External(mint(db, &head).unwrap_or_else(|| {
                        unreachable!("the row was enumerated from this interface")
                    }))
                })
        }));
    }
    Lane::Source(
        baml_compiler2_hir::package::package_items(db, root)
            .namespaces
            .values()
            .flat_map(|namespace| namespace.types.values().copied())
            .filter_map(source)
            .map(DeclRef::Source),
    )
}

/// Every class `root` declares.
pub fn package_classes(
    db: &dyn baml_compiler2_hir::Db,
    root: SourceRoot,
) -> impl Iterator<Item = ClassRef<'_>> + '_ {
    use crate::package_interface::ExportedType;
    package_declarations(
        db,
        root,
        |def| match def {
            Definition::Class(class) => Some(class),
            _ => None,
        },
        |row| matches!(row, ExportedType::Class { .. }),
        extern_class_loc,
    )
}

/// Every interface `root` declares.
pub fn package_interfaces(
    db: &dyn baml_compiler2_hir::Db,
    root: SourceRoot,
) -> impl Iterator<Item = InterfaceRef<'_>> + '_ {
    use crate::package_interface::ExportedType;
    package_declarations(
        db,
        root,
        |def| match def {
            Definition::Interface(interface) => Some(interface),
            _ => None,
        },
        |row| matches!(row, ExportedType::Interface { .. }),
        extern_interface_loc,
    )
}

/// Every type alias `root` declares.
pub fn package_aliases(
    db: &dyn baml_compiler2_hir::Db,
    root: SourceRoot,
) -> impl Iterator<Item = AliasRef<'_>> + '_ {
    use crate::package_interface::ExportedType;
    package_declarations(
        db,
        root,
        |def| match def {
            Definition::TypeAlias(alias) => Some(alias),
            _ => None,
        },
        |row| matches!(row, ExportedType::TypeAlias { .. }),
        extern_alias_loc,
    )
}

// ── Class layout ─────────────────────────────────────────────────────────────
//
// Field ORDER is the layout: slot `i` of an instance is field `i` of the
// declaration. The `Source` arm reads `resolve_class_fields`, the one lowered
// view of the declared field list; the `External` arm reads the row, whose
// field list is the exporter's walk of the same declaration.

/// The class's fields in declaration (= slot) order, each typed in the
/// class's own generic frame ([`class_generic_params`]).
pub fn class_fields<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassRef<'db>,
) -> Vec<(Name, Ty)> {
    match class {
        DeclRef::Source(class) => crate::lower::resolve_class_fields(db, class).clone(),
        DeclRef::External(class) => extern_class_row(db, class)
            .body
            .fields()
            .iter()
            .map(|(name, ty, _attrs)| (name.clone(), ty.clone()))
            .collect(),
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
        DeclRef::Source(class) => baml_compiler2_hir::item_data::class_data(db, class).rust_type,
        DeclRef::External(class) => match extern_class_row(db, class).body {
            ClassRowBody::RustType(kind) => Some(kind),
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
    class: baml_compiler2_hir::loc::ClassLoc<'db>,
) -> Option<baml_type::MediaKind> {
    if let baml_type::ClassCrossing::Media(kind) = class_crossing(db, DeclRef::Source(class)) {
        return Some(kind.into());
    }
    let lang = baml_compiler2_hir::package::lang_roots(db);
    let media = DeclName::of_lang_item(lang, baml_base::lang_item!(Baml: media.Media))?;
    let media = Interface::new(media, Box::new([]), Box::new([]));
    baml_type::normalize::TypeContext::implements_interface(
        &crate::facts::Facts::judging(db, rustc_hash::FxHashMap::default()),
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

/// Find the in-body `implements <interface_head>` block declared directly inside
/// `class`, if any. Reads only `class`'s own declaration (never global impl
/// resolution), so callers cannot introduce inference or coherence cycles.
fn class_in_body_impl_for<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: baml_compiler2_hir::loc::ClassLoc<'db>,
    interface_head: &DeclName,
) -> Option<baml_compiler2_hir::loc::ImplLoc<'db>> {
    let file = class.file(db);
    let pkg = baml_compiler2_hir::file_package::file_package(db, file);
    let pkg_items = baml_compiler2_hir::package::package_items(db, pkg.root);
    for &impl_loc in baml_compiler2_hir::item_data::class_impls(db, class) {
        let block = baml_compiler2_hir::item_data::impl_block_data(db, impl_loc);
        if block.origin != baml_compiler2_ast::ImplOrigin::InBody {
            continue;
        }
        if baml_compiler2_hir::item_data::impl_enclosing_class(db, impl_loc) != Some(class) {
            continue;
        }
        if let Some(target) = crate::interfaces::resolve_ref_to_interface_name(
            db,
            &block.type_refs,
            block.interface_target,
            pkg_items,
            &pkg.namespace_path,
        ) && target == *interface_head
        {
            return Some(impl_loc);
        }
    }
    None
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
        DeclRef::Source(class) => *source_class_is_panic(db, class),
    }
}

#[salsa::tracked]
fn source_class_is_panic<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: baml_compiler2_hir::loc::ClassLoc<'db>,
) -> bool {
    panic_interface_head(db).is_some_and(|head| class_in_body_impl_for(db, class, &head).is_some())
}

/// The `cleanup` finalizer method of `class`, if it declares an in-body
/// `implements baml.Cleanup { function cleanup(self) ... }` (BEP-042 / BEP-093).
pub fn class_cleanup_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: baml_compiler2_hir::loc::ClassLoc<'db>,
) -> Option<baml_compiler2_hir::loc::FunctionLoc<'db>> {
    *source_class_cleanup_method(db, class)
}

#[salsa::tracked]
fn source_class_cleanup_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: baml_compiler2_hir::loc::ClassLoc<'db>,
) -> Option<baml_compiler2_hir::loc::FunctionLoc<'db>> {
    if baml_compiler2_hir::item_data::class_data(db, class)
        .rust_type
        .is_some()
    {
        return None;
    }
    let cleanup_head = cleanup_interface_head(db)?;
    let impl_loc = class_in_body_impl_for(db, class, &cleanup_head)?;
    let block = baml_compiler2_hir::item_data::impl_block_data(db, impl_loc);
    block.methods.iter().copied().find(|&method| {
        baml_compiler2_hir::item_data::function_data(db, method)
            .name
            .as_str()
            == baml_base::CLEANUP_METHOD
    })
}

/// Whether `function` is a class's `baml.Cleanup.cleanup` finalizer method.
pub fn is_cleanup_finalizer<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> bool {
    if baml_compiler2_hir::item_data::function_data(db, function)
        .name
        .as_str()
        != baml_base::CLEANUP_METHOD
    {
        return false;
    }
    let Some(baml_compiler2_hir::item_data::MethodOwner::Impl(impl_loc)) =
        baml_compiler2_hir::item_data::method_owner(db, function)
    else {
        return false;
    };
    let Some(class) = baml_compiler2_hir::item_data::impl_enclosing_class(db, impl_loc) else {
        return false;
    };
    class_cleanup_method(db, class) == Some(function)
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
    let Some(cleanup_head) = cleanup_interface_head(db) else {
        return false;
    };
    match impl_block {
        DeclRef::Source(impl_loc) => {
            let file = impl_loc.file(db);
            let pkg = baml_compiler2_hir::file_package::file_package(db, file);
            let pkg_items = baml_compiler2_hir::package::package_items(db, pkg.root);
            let block = baml_compiler2_hir::item_data::impl_block_data(db, impl_loc);
            crate::interfaces::resolve_ref_to_interface_name(
                db,
                &block.type_refs,
                block.interface_target,
                pkg_items,
                &pkg.namespace_path,
            )
            .is_some_and(|target| target == cleanup_head)
        }
        DeclRef::External(ext_impl) => extern_impl_row(db, ext_impl).interface.name == cleanup_head,
    }
}

/// Whether the class named `head` is a panic class.
pub fn class_head_is_panic(db: &dyn baml_compiler2_hir::Db, head: &DeclName) -> bool {
    class_ref_of(db, head).is_some_and(|class| class_is_panic(db, class))
}

/// Whether `interface` is `baml.panics.Panic` or transitively `requires` it.
pub fn interface_is_panic<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
) -> bool {
    let Some(panic_head) = panic_interface_head(db) else {
        return false;
    };
    interface_requires_closure(db, interface)
        .into_iter()
        .any(|req| interface_head(db, req) == panic_head)
}

/// Whether the interface named `head` is `baml.panics.Panic` or transitively `requires` it.
pub fn interface_head_is_panic(db: &dyn baml_compiler2_hir::Db, head: &DeclName) -> bool {
    interface_ref_of(db, head).is_some_and(|iface| interface_is_panic(db, iface))
}

/// Maximum distinct concrete panic types retained per alias summary.
/// Any single panic type in a `throws` clause already triggers E0097, so
/// capping per-alias panic instantiations keeps fixed-point summarization
/// strictly polynomial even for cyclic or exponential generic-panic aliases
/// (`type A_i<T> = A_{i-1}<L<T>> | A_{i-1}<R<T>>` with `A_0<T> = Panic<T>`).
const MAX_SUMMARY_PANICS: usize = 32;

/// Result of [`collect_panic_members`]: the leaf panic types discovered in a
/// `throws` type, plus whether any per-alias summary hit `MAX_SUMMARY_PANICS`
/// (or a substitution node cap) so additional panic types may have been omitted.
pub struct PanicMembers {
    pub members: Vec<Ty>,
    pub truncated: bool,
}

/// Summary of how a type alias (plain or generic) contributes to top-level
/// panic membership.
///
/// Computing one summary per reachable alias `DeclName` via monotone
/// fixed-point avoids exponential re-expansion of acyclic alias DAGs such as
/// `type A_i<T> = A_{i-1}<L<T>> | A_{i-1}<R<T>>` (where `L<T>`/`R<T>` cannot
/// affect panic membership) while also never cutting off arbitrary numbers of
/// sibling aliases or deep finite alias chains.
struct AliasPanicSummary {
    params: Vec<ParamTy>,
    body: Ty,
    own_panics: Vec<Ty>,
    forwarded: Vec<bool>,
    truncated: bool,
}

/// Collect the leaf panic types appearing in `ty` (expanding type aliases and
/// descending into unions). Used to diagnose panic types declared in bodyless
/// `throws` clauses.
pub fn collect_panic_members(
    db: &dyn baml_compiler2_hir::Db,
    bounds: &rustc_hash::FxHashMap<ParamTy, Vec<Interface>>,
    ty: &Ty,
) -> PanicMembers {
    let mut alias_order: Vec<DeclName> = Vec::new();
    let mut summaries: rustc_hash::FxHashMap<DeclName, AliasPanicSummary> =
        rustc_hash::FxHashMap::default();
    let mut discovering: rustc_hash::FxHashSet<DeclName> = rustc_hash::FxHashSet::default();

    // Phase 1: discover every alias declaration reachable from `ty` at union,
    // alias, or generic-alias argument positions in post-order (dependencies
    // before dependents).
    discover_reachable_aliases(db, ty, &mut discovering, &mut summaries, &mut alias_order);

    // Phase 2: monotone fixed-point over the finite set of reachable alias
    // summaries. For acyclic alias graphs (even exponential DAGs like A24),
    // post-order converges in a single pass.
    if !alias_order.is_empty() {
        loop {
            let mut changed = false;
            for qtn in &alias_order {
                let (params, body) = {
                    let entry = &summaries[qtn];
                    (entry.params.clone(), entry.body.clone())
                };
                let mut new_panics: Vec<Ty> = Vec::new();
                let mut new_forwarded = vec![false; params.len()];
                let mut new_truncated = false;
                eval_alias_body_panics(
                    db,
                    &body,
                    &params,
                    &summaries,
                    &mut new_panics,
                    &mut new_forwarded,
                    &mut new_truncated,
                );
                let entry = summaries
                    .get_mut(qtn)
                    .expect("discovered alias present in summary map");
                for p in new_panics {
                    if entry.own_panics.contains(&p) {
                        continue;
                    }
                    if entry.own_panics.len() >= MAX_SUMMARY_PANICS {
                        new_truncated = true;
                        break;
                    }
                    entry.own_panics.push(p);
                    changed = true;
                }
                if new_truncated && !entry.truncated {
                    entry.truncated = true;
                    changed = true;
                }
                for (dst, src) in entry.forwarded.iter_mut().zip(new_forwarded.iter()) {
                    if *src && !*dst {
                        *dst = true;
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
    }

    // Phase 3: evaluate `ty` structurally against the converged summary table
    // (strictly linear in the size of `ty`, with zero recursive alias unfolding).
    let mut out = Vec::new();
    let mut truncated = false;
    let mut seen_alias_apps: rustc_hash::FxHashSet<Ty> = rustc_hash::FxHashSet::default();
    collect_panic_members_from_summaries(
        db,
        bounds,
        ty,
        &summaries,
        &mut seen_alias_apps,
        &mut out,
        &mut truncated,
    );
    PanicMembers {
        members: out,
        truncated,
    }
}

fn discover_reachable_aliases(
    db: &dyn baml_compiler2_hir::Db,
    root_ty: &Ty,
    discovering: &mut rustc_hash::FxHashSet<DeclName>,
    summaries: &mut rustc_hash::FxHashMap<DeclName, AliasPanicSummary>,
    order: &mut Vec<DeclName>,
) {
    enum Step {
        Visit(Ty),
        Finalize {
            qtn: DeclName,
            params: Vec<ParamTy>,
            body: Ty,
        },
    }

    // Explicit iterative worklist preserves post-order (dependencies before
    // dependents) without growing the Rust call stack on deep alias chains.
    let mut stack = vec![Step::Visit(root_ty.clone())];
    while let Some(step) = stack.pop() {
        match step {
            Step::Finalize { qtn, params, body } => {
                let forwarded = vec![false; params.len()];
                summaries.insert(
                    qtn.clone(),
                    AliasPanicSummary {
                        params,
                        body,
                        own_panics: Vec::new(),
                        forwarded,
                        truncated: false,
                    },
                );
                order.push(qtn);
            }
            Step::Visit(ty) => match ty {
                Ty::TypeAlias(qtn) => {
                    if summaries.contains_key(&qtn) || !discovering.insert(qtn.clone()) {
                        continue;
                    }
                    if let Some(alias) = alias_ref_of(db, &qtn) {
                        let body = match alias {
                            DeclRef::Source(loc) => crate::lower::type_alias_value(db, loc),
                            DeclRef::External(loc) => extern_alias_row(db, loc).clone(),
                        };
                        let body_to_visit = body.clone();
                        stack.push(Step::Finalize {
                            qtn,
                            params: Vec::new(),
                            body,
                        });
                        stack.push(Step::Visit(body_to_visit));
                    }
                }
                Ty::GenericTypeAlias(qtn, args) => {
                    if !summaries.contains_key(&qtn)
                        && discovering.insert(qtn.clone())
                        && let Some((params, body)) =
                            crate::facts::uncached_generic_alias_template(db, &qtn)
                    {
                        let body_to_visit = body.clone();
                        stack.push(Step::Finalize { qtn, params, body });
                        stack.push(Step::Visit(body_to_visit));
                    }
                    for arg in args.into_iter().rev() {
                        stack.push(Step::Visit(arg));
                    }
                }
                Ty::Union(members) => {
                    for member in members.into_iter().rev() {
                        stack.push(Step::Visit(member));
                    }
                }
                _ => {}
            },
        }
    }
}

fn push_summary_panic(own_panics: &mut Vec<Ty>, truncated: &mut bool, ty: Ty) {
    if *truncated && own_panics.len() >= MAX_SUMMARY_PANICS {
        return;
    }
    if own_panics.contains(&ty) {
        return;
    }
    if own_panics.len() >= MAX_SUMMARY_PANICS {
        *truncated = true;
        return;
    }
    own_panics.push(ty);
}

fn eval_alias_body_panics(
    db: &dyn baml_compiler2_hir::Db,
    ty: &Ty,
    params: &[ParamTy],
    summaries: &rustc_hash::FxHashMap<DeclName, AliasPanicSummary>,
    own_panics: &mut Vec<Ty>,
    forwarded: &mut [bool],
    truncated: &mut bool,
) {
    match ty {
        Ty::Class(qtn, _) if class_head_is_panic(db, qtn) => {
            push_summary_panic(own_panics, truncated, ty.clone());
        }
        Ty::Interface(qtn, _, _) if interface_head_is_panic(db, qtn) => {
            push_summary_panic(own_panics, truncated, ty.clone());
        }
        Ty::TypeVar(param) => {
            if let Some(idx) = params.iter().position(|p| p == param) {
                forwarded[idx] = true;
            }
        }
        Ty::TypeAlias(qtn) => {
            if let Some(summary) = summaries.get(qtn) {
                if summary.truncated {
                    *truncated = true;
                }
                if !(*truncated && own_panics.len() >= MAX_SUMMARY_PANICS) {
                    for p in &summary.own_panics {
                        push_summary_panic(own_panics, truncated, p.clone());
                        if *truncated && own_panics.len() >= MAX_SUMMARY_PANICS {
                            break;
                        }
                    }
                }
            }
        }
        Ty::GenericTypeAlias(qtn, args) => {
            if let Some(summary) = summaries.get(qtn) {
                if summary.truncated {
                    *truncated = true;
                }
                // Once `own_panics` is full AND truncation is already known,
                // skip concrete witness substitution (still evaluating
                // forwarded arguments below).
                if !(*truncated && own_panics.len() >= MAX_SUMMARY_PANICS) {
                    for p in &summary.own_panics {
                        if *truncated && own_panics.len() >= MAX_SUMMARY_PANICS {
                            break;
                        }
                        if summary.params.is_empty() {
                            push_summary_panic(own_panics, truncated, p.clone());
                        } else if let Some(sub) = crate::facts::bounded_substitute_ty(
                            &summary.params,
                            p,
                            args,
                            crate::facts::MAX_PLAIN_TY_NODES,
                        ) {
                            push_summary_panic(own_panics, truncated, sub);
                        } else {
                            // Do not store an uninstantiated template containing
                            // the callee alias's `ParamTy`s; record truncation so
                            // callers still reject the clause cleanly.
                            *truncated = true;
                        }
                    }
                }
                for (j, arg) in args.iter().enumerate() {
                    if summary.forwarded.get(j).copied().unwrap_or(false) {
                        eval_alias_body_panics(
                            db, arg, params, summaries, own_panics, forwarded, truncated,
                        );
                    }
                }
            }
        }
        Ty::Union(members) => {
            for member in members {
                eval_alias_body_panics(
                    db, member, params, summaries, own_panics, forwarded, truncated,
                );
            }
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_panic_members_from_summaries(
    db: &dyn baml_compiler2_hir::Db,
    bounds: &rustc_hash::FxHashMap<ParamTy, Vec<Interface>>,
    ty: &Ty,
    summaries: &rustc_hash::FxHashMap<DeclName, AliasPanicSummary>,
    seen_alias_apps: &mut rustc_hash::FxHashSet<Ty>,
    out: &mut Vec<Ty>,
    truncated: &mut bool,
) {
    match ty {
        Ty::Class(qtn, _) if class_head_is_panic(db, qtn) => out.push(ty.clone()),
        Ty::Interface(qtn, _, _) if interface_head_is_panic(db, qtn) => out.push(ty.clone()),
        Ty::TypeVar(param)
            if bounds
                .get(param)
                .is_some_and(|bs| bs.iter().any(|b| interface_head_is_panic(db, &b.name))) =>
        {
            out.push(ty.clone());
        }
        Ty::TypeAlias(qtn) => {
            if !seen_alias_apps.insert(ty.clone()) {
                return;
            }
            if let Some(summary) = summaries.get(qtn) {
                if summary.truncated {
                    *truncated = true;
                }
                out.extend(summary.own_panics.iter().cloned());
            }
        }
        Ty::GenericTypeAlias(qtn, args) => {
            if !seen_alias_apps.insert(ty.clone()) {
                return;
            }
            if let Some(summary) = summaries.get(qtn) {
                if summary.truncated {
                    *truncated = true;
                }
                for p in &summary.own_panics {
                    if summary.params.is_empty() {
                        out.push(p.clone());
                    } else if let Some(sub) = crate::facts::bounded_substitute_ty(
                        &summary.params,
                        p,
                        args,
                        crate::facts::MAX_PLAIN_TY_NODES,
                    ) {
                        out.push(sub);
                    } else {
                        // Do not emit an uninstantiated template containing
                        // unbound `ParamTy`s; `truncated = true` guarantees
                        // the caller still diagnoses the clause.
                        *truncated = true;
                    }
                }
                for (j, arg) in args.iter().enumerate() {
                    if summary.forwarded.get(j).copied().unwrap_or(false) {
                        collect_panic_members_from_summaries(
                            db,
                            bounds,
                            arg,
                            summaries,
                            seen_alias_apps,
                            out,
                            truncated,
                        );
                    }
                }
            }
        }
        Ty::Union(members) => {
            for member in members {
                collect_panic_members_from_summaries(
                    db,
                    bounds,
                    member,
                    summaries,
                    seen_alias_apps,
                    out,
                    truncated,
                );
            }
        }
        _ => {}
    }
}

/// How many slots an instance of `class` has.
pub fn class_field_count<'db>(db: &'db dyn baml_compiler2_hir::Db, class: ClassRef<'db>) -> usize {
    match class {
        DeclRef::Source(class) => crate::lower::resolve_class_fields(db, class).len(),
        DeclRef::External(class) => extern_class_row(db, class).body.fields().len(),
    }
}

/// The slot of the field named `field`, if the class declares one.
pub fn class_field_index<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassRef<'db>,
    field: &Name,
) -> Option<u32> {
    let index = match class {
        DeclRef::Source(class) => crate::lower::resolve_class_fields(db, class)
            .iter()
            .position(|(name, ..)| name == field)?,
        DeclRef::External(class) => extern_class_row(db, class)
            .body
            .fields()
            .iter()
            .position(|(name, ..)| name == field)?,
    };
    Some(u32::try_from(index).expect("class field count fits u32"))
}

/// The declared type of the field named `field`, in the class's own generic
/// frame, if the class declares one.
pub fn class_field_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassRef<'db>,
    field: &Name,
) -> Option<Ty> {
    match class {
        DeclRef::Source(class) => crate::lower::resolve_class_fields(db, class)
            .iter()
            .find(|(name, ..)| name == field)
            .map(|(_, ty)| ty.clone()),
        DeclRef::External(class) => extern_class_row(db, class)
            .body
            .fields()
            .iter()
            .find(|(name, ..)| name == field)
            .map(|(_, ty, _)| ty.clone()),
    }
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

// ── Enum layout ──────────────────────────────────────────────────────────────

/// The enum's variants in declaration (= discriminant) order.
pub fn enum_variants<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    enum_ref: EnumRef<'db>,
) -> Vec<Name> {
    match enum_ref {
        DeclRef::Source(enum_loc) => baml_compiler2_hir::item_data::enum_data(db, enum_loc)
            .variants
            .iter()
            .map(|variant| variant.name.clone())
            .collect(),
        DeclRef::External(enum_loc) => extern_enum_row(db, enum_loc).variants.to_vec(),
    }
}

/// The discriminant of the variant named `variant`, if the enum declares one.
pub fn enum_variant_index<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    enum_ref: EnumRef<'db>,
    variant: &Name,
) -> Option<u32> {
    let index = match enum_ref {
        DeclRef::Source(enum_loc) => baml_compiler2_hir::item_data::enum_data(db, enum_loc)
            .variants
            .iter()
            .position(|declared| declared.name == *variant)?,
        DeclRef::External(enum_loc) => extern_enum_row(db, enum_loc)
            .variants
            .iter()
            .position(|declared| declared == variant)?,
    };
    Some(u32::try_from(index).expect("enum variant count fits u32"))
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

/// What `interface`'s own declaration (not its `requires` closure) says
/// `member` is; `None` when it declares no such member.
pub fn interface_member<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
    member: &Name,
) -> Option<InterfaceMember> {
    let field_index = |position: usize| InterfaceMember::Field {
        index: u32::try_from(position).expect("interface field count fits u32"),
    };
    match interface {
        DeclRef::Source(interface) => {
            let data = baml_compiler2_hir::item_data::interface_data(db, interface);
            if data.methods.iter().any(|&method| {
                baml_compiler2_hir::item_data::function_data(db, method).name == *member
            }) {
                return Some(InterfaceMember::Method);
            }
            data.fields
                .iter()
                .position(|field| field.name == *member)
                .map(field_index)
        }
        DeclRef::External(interface) => {
            let row = extern_interface_row(db, interface);
            if row
                .required_methods
                .iter()
                .chain(row.default_methods)
                .any(|method| method.name == *member)
            {
                return Some(InterfaceMember::Method);
            }
            row.fields
                .iter()
                .position(|(name, ..)| name == member)
                .map(field_index)
        }
    }
}

/// Whether `interface`'s own declaration has an associated type `member`.
pub fn interface_has_assoc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
    member: &Name,
) -> bool {
    match interface {
        DeclRef::Source(interface) => baml_compiler2_hir::item_data::interface_data(db, interface)
            .associated_types
            .iter()
            .any(|assoc| assoc.name == *member),
        DeclRef::External(interface) => extern_interface_row(db, interface)
            .associated_types
            .iter()
            .any(|assoc| assoc.name == *member),
    }
}

/// The associated types `interface`'s own declaration has.
pub(crate) fn interface_assoc_names<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
) -> Vec<Name> {
    match interface {
        DeclRef::Source(interface) => baml_compiler2_hir::item_data::interface_data(db, interface)
            .associated_types
            .iter()
            .map(|assoc| assoc.name.clone())
            .collect(),
        DeclRef::External(interface) => extern_interface_row(db, interface)
            .associated_types
            .iter()
            .map(|assoc| assoc.name.clone())
            .collect(),
    }
}

/// The default `interface` declares for its associated type `member`, over the
/// interface's own frame.
pub(crate) fn interface_assoc_default<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
    member: &Name,
) -> Option<Ty> {
    match interface {
        DeclRef::Source(interface) => {
            crate::interfaces::interface_associated_type_default(db, interface, member.clone())
                .map(|(ty, _declaration_site_diagnostics)| ty)
        }
        DeclRef::External(interface) => extern_interface_row(db, interface)
            .associated_types
            .iter()
            .find(|assoc| assoc.name == *member)?
            .default
            .clone(),
    }
}

/// The bound `interface` declares for its associated type `member`, over the
/// interface's own frame.
pub(crate) fn interface_assoc_bound<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
    member: &Name,
) -> Option<Ty> {
    match interface {
        DeclRef::Source(interface) => {
            crate::lower::interface_assoc_bound(db, interface, member.clone())
                .0
                .clone()
        }
        DeclRef::External(interface) => extern_interface_row(db, interface)
            .associated_types
            .iter()
            .find(|assoc| assoc.name == *member)?
            .bound
            .as_ref()
            .map(Interface::to_ty),
    }
}

/// The method `name` of `interface`'s own declaration, required or default.
pub fn interface_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
    name: &Name,
) -> Option<crate::extern_loc::FunctionRef<'db>> {
    match interface {
        DeclRef::Source(interface) => baml_compiler2_hir::item_data::interface_data(db, interface)
            .methods
            .iter()
            .copied()
            .find(|&method| baml_compiler2_hir::item_data::function_data(db, method).name == *name)
            .map(DeclRef::Source),
        DeclRef::External(interface) => {
            crate::extern_loc::extern_interface_method(db, interface.head(db), name)
                .map(DeclRef::External)
        }
    }
}

/// The methods every implementation of `interface` must provide: the ones it
/// declares without a body.
pub fn interface_required_method_names<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
) -> Vec<Name> {
    match interface {
        DeclRef::Source(interface) => baml_compiler2_hir::item_data::interface_data(db, interface)
            .methods
            .iter()
            .filter(|&&method| {
                baml_compiler2_hir::item_data::is_required_interface_method(db, method)
            })
            .map(|&method| {
                baml_compiler2_hir::item_data::function_data(db, method)
                    .name
                    .clone()
            })
            .collect(),
        DeclRef::External(interface) => extern_interface_row(db, interface)
            .required_methods
            .iter()
            .map(|method| method.name.clone())
            .collect(),
    }
}

/// Whether only a class body may implement `interface` (`//baml:in_class_only`).
pub fn interface_in_class_only<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
) -> bool {
    match interface {
        DeclRef::Source(interface) => {
            baml_compiler2_hir::item_data::interface_data(db, interface).in_class_only
        }
        DeclRef::External(interface) => extern_interface_row(db, interface).in_class_only,
    }
}

/// Every method name `interface`'s own declaration carries, required and
/// default alike.
pub fn interface_method_names<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
) -> Vec<Name> {
    match interface {
        DeclRef::Source(interface) => baml_compiler2_hir::item_data::interface_data(db, interface)
            .methods
            .iter()
            .map(|&method| {
                baml_compiler2_hir::item_data::function_data(db, method)
                    .name
                    .clone()
            })
            .collect(),
        DeclRef::External(interface) => {
            let row = extern_interface_row(db, interface);
            row.required_methods
                .iter()
                .chain(row.default_methods)
                .map(|method| method.name.clone())
                .collect()
        }
    }
}

/// How many generic parameters `interface` declares (`Self` is not one).
pub(crate) fn interface_arity<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
) -> usize {
    match interface {
        DeclRef::Source(interface) => baml_compiler2_hir::item_data::interface_data(db, interface)
            .generic_params
            .len(),
        DeclRef::External(interface) => extern_interface_row(db, interface).generic_params.len(),
    }
}

/// The interface each written `requires` target of `interface` names, by
/// position. Names alone, so it never asks what a target's arguments mean.
#[salsa::tracked(returns(ref))]
fn source_required_heads<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
) -> Vec<Option<DeclName>> {
    let data = baml_compiler2_hir::item_data::interface_data(db, interface);
    let package = baml_compiler2_hir::file_package::file_package(db, interface.file(db));
    let items = baml_compiler2_hir::package::package_items(db, package.root);
    data.requires
        .iter()
        .map(|&target| {
            crate::interfaces::resolve_ref_to_interface_name(
                db,
                &data.type_refs,
                target,
                items,
                &package.namespace_path,
            )
        })
        .collect()
}

/// The written `requires` target at `position`, over the interface's frame.
///
/// One query per target, because a target's arguments may be found through
/// another one: `requires P, Q<Self.Item>` reads `Item` off `P`. Reaching the
/// target itself on the way starts from its name with unknown arguments:
/// `requires B<Self.X>` is fine when `B` in turn requires the interface that
/// declares `X`, which its argument has no part in. A target whose arguments do
/// depend on themselves (`requires Q<Self.Item>` where `Q` declares `Item`)
/// names no type and is `None`.
#[salsa::tracked(
    returns(ref),
    cycle_initial = source_required_unknown,
    cycle_fn = source_required_settle
)]
fn source_required<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
    position: usize,
) -> Option<Interface> {
    let data = baml_compiler2_hir::item_data::interface_data(db, interface);
    let ctx = crate::lower::lower_ctx_for_file(db, interface.file(db))
        .with_frame(crate::lower::interface_frame(db, interface))
        .with_bounds(crate::lower::interface_scope_bounds(db, interface));
    crate::lower::reject_holes(&ctx.lower_type_ref_at(
        &data.type_refs,
        data.requires[position],
        crate::lower::TypePosition::ConstraintHead,
    ))
    .as_interface()
}

fn source_required_unknown<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    interface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
    position: usize,
) -> Option<Interface> {
    let head = source_required_heads(db, interface)[position].as_ref()?;
    let arity = interface_arity(db, interface_ref_of(db, head)?);
    Some(Interface::new(
        head.clone(),
        vec![Ty::Error; arity].into(),
        Box::new([]),
    ))
}

fn source_required_settle<'db>(
    _db: &'db dyn baml_compiler2_hir::Db,
    _cycle: &salsa::Cycle<'_>,
    _last: &Option<Interface>,
    required: Option<Interface>,
    _interface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
    _position: usize,
) -> Option<Interface> {
    required.filter(|required| !baml_type::contains_error(&required.to_ty()))
}

/// The interfaces `interface` directly requires whose head `wanted` accepts,
/// over the interface's own frame. The other targets are not lowered.
///
/// An exported row lists its whole closure rather than its direct targets.
pub(crate) fn interface_required<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
    wanted: &dyn Fn(&DeclName) -> bool,
) -> Vec<&'db Interface> {
    match interface {
        DeclRef::Source(interface) => source_required_heads(db, interface)
            .iter()
            .enumerate()
            .filter(|(_, head)| head.as_ref().is_some_and(wanted))
            .filter_map(|(position, _)| source_required(db, interface, position).as_ref())
            .collect(),
        DeclRef::External(interface) => extern_interface_row(db, interface)
            .requires
            .iter()
            .filter(|required| wanted(&required.name))
            .collect(),
    }
}

fn interface_requires_heads<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
) -> Vec<&'db DeclName> {
    match interface {
        DeclRef::Source(interface) => source_required_heads(db, interface)
            .iter()
            .flatten()
            .collect(),
        DeclRef::External(interface) => extern_interface_row(db, interface)
            .requires
            .iter()
            .map(|required| &required.name)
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
    let mut out = Vec::new();
    let mut queue = std::collections::VecDeque::from([interface]);
    while let Some(current) = queue.pop_front() {
        if out.contains(&current) {
            continue;
        }
        out.push(current);
        for head in interface_requires_heads(db, current) {
            if let Some(parent) = interface_ref_of(db, head) {
                queue.push_back(parent);
            }
        }
    }
    out
}

/// The interface's declared fields, by name, in declaration order — the
/// index space every implementation's `field_links` and every
/// `VirtualFieldAccess` are baked against (the order [`interface_member`]
/// indexes).
pub fn interface_field_names<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceRef<'db>,
) -> Vec<Name> {
    match interface {
        DeclRef::Source(interface) => baml_compiler2_hir::item_data::interface_data(db, interface)
            .fields
            .iter()
            .map(|field| field.name.clone())
            .collect(),
        DeclRef::External(interface) => extern_interface_row(db, interface)
            .fields
            .iter()
            .map(|(name, ..)| name.clone())
            .collect(),
    }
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
    let members = interface_assoc_names(db, interface)
        .into_iter()
        .map(|member| {
            let default = interface_assoc_default(db, interface, &member);
            (member, default)
        })
        .collect();
    let (self_param, params) = match interface {
        DeclRef::Source(interface) => {
            let mut frame = crate::lower::interface_frame(db, interface).into_iter();
            let self_param = frame
                .next()
                .unwrap_or_else(|| unreachable!("an interface frame starts with `Self`"));
            (self_param, frame.collect())
        }
        DeclRef::External(interface) => {
            let row = extern_interface_row(db, interface);
            (row.self_param.clone(), row.generic_params.to_vec())
        }
    };
    InterfaceAssocDecls {
        self_param,
        params,
        members,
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
        DeclRef::External(alias) => {
            crate::extern_loc::extern_alias_generic_params(db, alias).to_vec()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collect_panic_members_terminates_on_branching_growing_cycle() {
        let src = "\
type Tree<T> = Tree<T[]> | Tree<T?>
type Root = Tree<int>
";
        let (db, root) = crate::test_heads::make_test_db(src);
        let items = baml_compiler2_hir::package::package_items(&db, root);
        let ns = items.namespaces.get(&vec![]).unwrap();
        let def = ns.types.get(&baml_base::Name::new("Root")).unwrap();
        let baml_compiler2_hir::contributions::Definition::TypeAlias(loc) = def else {
            panic!("expected Root alias");
        };
        let ty = crate::lower::type_alias_value(&db, *loc);
        let panics = collect_panic_members(&db, &rustc_hash::FxHashMap::default(), &ty);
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

        let (db, root) = crate::test_heads::make_test_db(&src);
        let items = baml_compiler2_hir::package::package_items(&db, root);
        let ns = items.namespaces.get(&vec![]).unwrap();
        let def = ns.types.get(&baml_base::Name::new("Root")).unwrap();
        let baml_compiler2_hir::contributions::Definition::TypeAlias(loc) = def else {
            panic!("expected Root alias");
        };
        let ty = crate::lower::type_alias_value(&db, *loc);
        let panics = collect_panic_members(&db, &rustc_hash::FxHashMap::default(), &ty);
        assert!(panics.members.is_empty());
        assert!(!panics.truncated);
    }
}
