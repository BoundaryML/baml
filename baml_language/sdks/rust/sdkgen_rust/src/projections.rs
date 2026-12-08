//! `T.Item`: an associated-type projection that a function's bound does not
//! fix (`function take_any<T extends Source>(source: T) -> T.Item`).
//!
//! The Rust SDK types it with Rust's own associated types. Each BAML
//! interface a projection names becomes a trait with its associated types,
//! each implementation an `impl` of it (`emit::interface`). The function
//! takes `T: BamlValue + Source` and returns `T::Item`. The decoder is
//! `T::Item`'s own, the typed form of what the library describes for the
//! instance.
//!
//! The pool carries a projection wherever its base is a type parameter in
//! scope. This SDK types the projections of a free generic function over
//! its own type parameters, on an interface without type parameters of its
//! own. Every other projection (a class's field, a method's signature, a
//! thrown type, an interface with type parameters) stays `unknown`, as
//! before the pool carried them.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashSet},
};

use baml_sdkgen_types::{Function, Interface, Name, Symbol, SymbolPool, Ty};

/// The pool as this SDK reads it: every type as before projections, except
/// the projections it types; and, of the interface tables, only those a
/// typed projection names.
pub(crate) fn rust_view(pool: &SymbolPool) -> SymbolPool {
    let tables: BTreeMap<&Name, &Interface> = pool
        .iter()
        .filter_map(|(name, symbol)| match symbol {
            Symbol::Interface(interface) => Some((name, interface)),
            _ => None,
        })
        .collect();
    let mut view = baml_sdkgen_types::without_projections(pool);
    let mut used: BTreeSet<Name> = BTreeSet::new();
    for (name, symbol) in pool {
        if let Symbol::Function(function) = symbol {
            let typed = typed_function(function, &tables, &mut used);
            view.insert(name.clone(), Symbol::Function(typed));
        }
    }
    for name in used {
        if let Some(interface) = tables.get(&name) {
            view.insert(name, Symbol::Interface((*interface).clone()));
        }
    }
    view
}

/// `function` with the projections this SDK types kept, every other one
/// `unknown`; the interfaces it keeps are added to `used`.
fn typed_function(
    function: &Function,
    tables: &BTreeMap<&Name, &Interface>,
    used: &mut BTreeSet<Name>,
) -> Function {
    let params: HashSet<&str> = function
        .generic_params
        .iter()
        .map(baml_base::Name::as_str)
        .collect();
    let mut keep = |ty: &Ty| keep_typed(ty, &params, tables, used).canonicalize();
    Function {
        arguments: function
            .arguments
            .iter()
            .map(|argument| baml_sdkgen_types::FunctionArgument {
                ty: keep(&argument.ty),
                ..argument.clone()
            })
            .collect(),
        return_type: keep(&function.return_type),
        throws: function.throws.as_ref().map(Ty::projections_unknown),
        watchers: function
            .watchers
            .iter()
            .map(|(name, ty)| (name.clone(), ty.projections_unknown()))
            .collect(),
        ..function.clone()
    }
}

fn keep_typed(
    ty: &Ty,
    params: &HashSet<&str>,
    tables: &BTreeMap<&Name, &Interface>,
    used: &mut BTreeSet<Name>,
) -> Ty {
    match ty {
        Ty::AssociatedTypeProjection {
            base, interface, ..
        } => match (base.as_ref(), tables.get(&interface.name)) {
            (Ty::TypeVar(param), Some(table))
                if params.contains(param.as_str()) && table.generic_params.is_empty() =>
            {
                used.insert(interface.name.clone());
                ty.clone()
            }
            _ => Ty::Unknown,
        },
        _ => ty.map_children(&mut |child| keep_typed(child, params, tables, used)),
    }
}

/// The interfaces each type parameter of `function` must implement, for the
/// projections over it: `T` → `[Source]`.
pub(crate) fn bounds(function: &Function) -> BTreeMap<String, Vec<Name>> {
    let mut out: BTreeMap<String, Vec<Name>> = BTreeMap::new();
    let mut walk = |ty: &Ty| {
        baml_sdkgen_types::visit_type(ty, &mut |node| {
            if let Ty::AssociatedTypeProjection {
                base, interface, ..
            } = node
                && let Ty::TypeVar(param) = base.as_ref()
            {
                let entry = out.entry(param.as_str().to_string()).or_default();
                if !entry.contains(&interface.name) {
                    entry.push(interface.name.clone());
                }
            }
        });
    };
    for argument in &function.arguments {
        walk(&argument.ty);
    }
    walk(&function.return_type);
    out
}

thread_local! {
    /// While a function's signature is translated: the `(type parameter,
    /// associated type)` pairs that two of the parameter's bounds declare,
    /// which Rust spells `<T as Source>::Item` instead of `T::Item`.
    static AMBIGUOUS: RefCell<HashSet<(String, String)>> = RefCell::new(HashSet::new());
}

/// Run `f` with the ambiguous pairs of `function`'s bounds set.
pub(crate) fn with_signature<R>(
    function: &Function,
    pool: &SymbolPool,
    f: impl FnOnce() -> R,
) -> R {
    let mut ambiguous = HashSet::new();
    for (param, interfaces) in bounds(function) {
        let mut seen: HashSet<&str> = HashSet::new();
        for interface in &interfaces {
            if let Some(Symbol::Interface(table)) = pool.get(interface) {
                for assoc in &table.associated_types {
                    if !seen.insert(assoc.name.as_str()) {
                        ambiguous.insert((param.clone(), assoc.name.to_string()));
                    }
                }
            }
        }
    }
    let previous = AMBIGUOUS.with(|a| a.replace(ambiguous));
    let out = f();
    AMBIGUOUS.with(|a| *a.borrow_mut() = previous);
    out
}

/// Whether `T.member` must name its trait (`<T as Source>::Item`).
pub(crate) fn is_ambiguous(param: &str, member: &str) -> bool {
    AMBIGUOUS.with(|a| {
        a.borrow()
            .contains(&(param.to_string(), member.to_string()))
    })
}
