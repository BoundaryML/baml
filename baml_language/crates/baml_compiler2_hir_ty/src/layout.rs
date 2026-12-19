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
        DeclRef::Source(class) => crate::lower::resolve_class_fields(db, class)
            .iter()
            .map(|(name, ty, _attrs)| (name.clone(), ty.clone()))
            .collect(),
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

/// Collect the leaf panic types appearing in `ty` (expanding type aliases and
/// descending into unions). Used to diagnose panic types declared in bodyless
/// `throws` clauses.
pub fn collect_panic_members(
    db: &dyn baml_compiler2_hir::Db,
    bounds: &rustc_hash::FxHashMap<ParamTy, Vec<Interface>>,
    ty: &Ty,
) -> Vec<Ty> {
    let mut out = Vec::new();
    let facts = crate::facts::Facts::judging(db, bounds.clone());
    let mut seen_aliases = Vec::new();
    let mut generic_alias_steps = crate::interfaces::MAX_ALIAS_STEPS;
    collect_panic_members_inner(
        db,
        bounds,
        &facts,
        ty,
        &mut seen_aliases,
        &mut generic_alias_steps,
        &mut out,
    );
    out
}

fn collect_panic_members_inner(
    db: &dyn baml_compiler2_hir::Db,
    bounds: &rustc_hash::FxHashMap<ParamTy, Vec<Interface>>,
    facts: &crate::facts::Facts<'_>,
    ty: &Ty,
    seen_aliases: &mut Vec<Ty>,
    generic_alias_steps: &mut usize,
    out: &mut Vec<Ty>,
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
            // Non-generic aliases are finite in number per program, so tracking
            // active aliases along the current expansion path guarantees
            // termination without cutting off long finite chains.
            if seen_aliases.contains(ty) {
                return;
            }
            seen_aliases.push(ty.clone());
            if let Some(alias) = alias_ref_of(db, qtn) {
                let resolved = match alias {
                    DeclRef::Source(loc) => crate::lower::type_alias_value(db, loc),
                    DeclRef::External(loc) => extern_alias_row(db, loc).clone(),
                };
                collect_panic_members_inner(
                    db,
                    bounds,
                    facts,
                    &resolved,
                    seen_aliases,
                    generic_alias_steps,
                    out,
                );
            }
            seen_aliases.pop();
        }
        Ty::GenericTypeAlias(_, _) => {
            // Unfold one generic-alias step at a time: exact cycles stop via
            // `seen_aliases` and growing cycles (already rejected by E0068) are
            // bounded by `MAX_ALIAS_STEPS`.
            if *generic_alias_steps == 0 || seen_aliases.contains(ty) {
                return;
            }
            *generic_alias_steps -= 1;
            seen_aliases.push(ty.clone());
            let unfolded = facts.unfold_alias(ty.clone(), 1);
            if &unfolded != ty {
                collect_panic_members_inner(
                    db,
                    bounds,
                    facts,
                    &unfolded,
                    seen_aliases,
                    generic_alias_steps,
                    out,
                );
            }
            seen_aliases.pop();
        }
        Ty::Union(members) => {
            for member in members {
                collect_panic_members_inner(
                    db,
                    bounds,
                    facts,
                    member,
                    seen_aliases,
                    generic_alias_steps,
                    out,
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
            .map(|(_, ty, _)| ty.clone()),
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
            let data = baml_compiler2_hir::item_data::interface_data(db, interface);
            let package = baml_compiler2_hir::file_package::file_package(db, interface.file(db));
            let items = baml_compiler2_hir::package::package_items(db, package.root);
            data.requires
                .iter()
                .filter_map(|&target| {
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
        DeclRef::External(interface) => extern_interface_row(db, interface)
            .requires
            .iter()
            .map(|required: &Interface| required.name.clone())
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
            if let Some(parent) = interface_ref_of(db, &head) {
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
            let members = baml_compiler2_hir::item_data::interface_data(db, interface)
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
        DeclRef::External(alias) => {
            crate::extern_loc::extern_alias_generic_params(db, alias).to_vec()
        }
    }
}
