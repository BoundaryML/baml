//! `T.Item`: an associated-type projection that a function's bound does not
//! fix (`function take_any<T extends Source>(source: T) -> T.Item`).
//!
//! Go has no associated types, but an interface with a type parameter and
//! one marker method per implementor gives the same thing, and Go infers
//! it:
//!
//! ```go
//! type Source[Item any] interface{ BAMLSourceItem() Item }
//! func (TextSource) BAMLSourceItem() (zero string) { return }
//!
//! func TakeAny[Item any, T Source[Item]](ctx context.Context, source T, ...) (Item, error)
//! ```
//!
//! `T.Item` is the Go type parameter `Item` (the associated type's name),
//! one per associated type of each interface a projection names. The
//! generator types the projections of a free generic function over its own
//! type parameters, on an interface without type parameters of its own,
//! as the Rust SDK does. Every other projection stays `unknown`, as before
//! the pool carried them, and so does every projection of a function where
//! two of these Go type parameters would share a name (or one would share
//! a type parameter's name).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use baml_base::Name as BaseName;
use baml_sdkgen_types::{Function, Interface, Name, Symbol, SymbolPool, Ty};

/// The pool as the Go generator reads it: every type as before
/// projections, except the projections it types; and, of the interface
/// tables, only those a typed projection names. An interface in `excluded`
/// is never typed (its name belongs to an interface token).
pub(crate) fn go_view(pool: &SymbolPool, excluded: &BTreeSet<Name>) -> SymbolPool {
    let tables: BTreeMap<&Name, &Interface> = pool
        .iter()
        .filter_map(|(name, symbol)| match symbol {
            Symbol::Interface(interface) if !excluded.contains(name) => Some((name, interface)),
            _ => None,
        })
        .collect();
    let mut view = baml_sdkgen_types::without_projections(pool);
    let mut used: BTreeSet<Name> = BTreeSet::new();
    for (name, symbol) in pool {
        if let Symbol::Function(function) = symbol {
            let mut kept = BTreeSet::new();
            let typed = typed_function(function, name.package(), &tables, &mut kept);
            if kept.is_empty() {
                continue;
            }
            if names_are_distinct(&typed, pool) {
                used.extend(kept);
                view.insert(name.clone(), Symbol::Function(typed));
            }
        }
    }
    for name in used {
        if let Some(interface) = tables.get(&name) {
            view.insert(name, Symbol::Interface((*interface).clone()));
        }
    }
    view
}

/// The interfaces a typed projection of `pool` names (the view's tables).
pub(crate) fn interfaces(pool: &SymbolPool) -> BTreeMap<&Name, &Interface> {
    pool.iter()
        .filter_map(|(name, symbol)| match symbol {
            Symbol::Interface(interface) => Some((name, interface)),
            _ => None,
        })
        .collect()
}

/// `function` with the projections Go types kept, every other one
/// `unknown`; the interfaces it keeps are added to `used`.
fn typed_function(
    function: &Function,
    package: &BaseName,
    tables: &BTreeMap<&Name, &Interface>,
    used: &mut BTreeSet<Name>,
) -> Function {
    let params: HashSet<&str> = function
        .generic_params
        .iter()
        .map(BaseName::as_str)
        .collect();
    let mut keep = |ty: &Ty| keep_typed(ty, &params, package, tables, used).canonicalize();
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
    package: &BaseName,
    tables: &BTreeMap<&Name, &Interface>,
    used: &mut BTreeSet<Name>,
) -> Ty {
    match ty {
        // The interface must be in the function's package: the Go
        // interface is declared there.
        Ty::AssociatedTypeProjection {
            base, interface, ..
        } => match (base.as_ref(), tables.get(&interface.name)) {
            (Ty::TypeVar(param), Some(table))
                if params.contains(param.name().as_str())
                    && table.generic_params.is_empty()
                    && interface.name.package() == package =>
            {
                used.insert(interface.name.clone());
                ty.clone()
            }
            _ => Ty::Unknown,
        },
        _ => ty.map_children(&mut |child| keep_typed(child, params, package, tables, used)),
    }
}

/// Whether the Go type parameters `function` needs for its projections
/// (every associated type of each bound) are distinct from each other and
/// from its own type parameters.
fn names_are_distinct(function: &Function, pool: &SymbolPool) -> bool {
    let mut seen: HashSet<&str> = function
        .generic_params
        .iter()
        .map(BaseName::as_str)
        .collect();
    for (_, interfaces) in bounds(function) {
        for interface in interfaces {
            let Some(Symbol::Interface(table)) = pool.get(&interface) else {
                return false;
            };
            for assoc in &table.associated_types {
                if !seen.insert(assoc.name.as_str()) {
                    return false;
                }
            }
        }
    }
    true
}

/// The interfaces each type parameter of `function` must implement, for the
/// projections over it, in the order the signature names them: `T` →
/// `[Source]`.
pub(crate) fn bounds(function: &Function) -> Vec<(BaseName, Vec<Name>)> {
    let mut out: Vec<(BaseName, Vec<Name>)> = Vec::new();
    let mut walk = |ty: &Ty| {
        baml_sdkgen_types::visit_type(ty, &mut |node| {
            if let Ty::AssociatedTypeProjection {
                base, interface, ..
            } = node
                && let Ty::TypeVar(param) = base.as_ref()
            {
                let at = match out.iter().position(|(name, _)| name == param.name()) {
                    Some(at) => at,
                    None => {
                        out.push((param.name().clone(), Vec::new()));
                        out.len() - 1
                    }
                };
                if !out[at].1.contains(&interface.name) {
                    out[at].1.push(interface.name.clone());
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

/// The Go type parameters `function`'s projections add, in order: each
/// bound interface's associated types, in declaration order.
pub(crate) fn projection_params(function: &Function, pool: &SymbolPool) -> Vec<BaseName> {
    let mut out = Vec::new();
    for (_, interfaces) in bounds(function) {
        for interface in interfaces {
            if let Some(Symbol::Interface(table)) = pool.get(&interface) {
                out.extend(
                    table
                        .associated_types
                        .iter()
                        .map(|assoc| assoc.name.clone()),
                );
            }
        }
    }
    out
}

/// The marker method of an interface's associated type: `BAMLSourceItem`.
/// BAML methods never start with `BAML`, so it cannot meet one.
pub(crate) fn marker_method(interface_ident: &str, member: &BaseName) -> String {
    let mut chars = member.as_str().chars();
    let first = chars.next().map(|c| c.to_ascii_uppercase());
    format!(
        "BAML{interface_ident}{}{}",
        first.map(String::from).unwrap_or_default(),
        chars.as_str()
    )
}

/// The constraint of `function`'s type parameter `param` in Go: `any`, or
/// the Go interface of each interface a projection over it names, with the
/// interface's associated types as its type arguments (`Source[Item]`).
pub(crate) fn constraint(
    function: &Function,
    pool: &SymbolPool,
    param: &BaseName,
    interface_ident: &dyn Fn(&Name) -> String,
    param_ident: &dyn Fn(&BaseName) -> String,
) -> String {
    let Some((_, interfaces)) = bounds(function).into_iter().find(|(name, _)| name == param) else {
        return "any".to_string();
    };
    let parts = interfaces
        .iter()
        .filter_map(|interface| match pool.get(interface) {
            Some(Symbol::Interface(table)) => {
                let args = table
                    .associated_types
                    .iter()
                    .map(|assoc| param_ident(&assoc.name))
                    .collect::<Vec<_>>()
                    .join(", ");
                Some(format!("{}[{args}]", interface_ident(interface)))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    match parts.as_slice() {
        [] => "any".to_string(),
        [one] => one.clone(),
        many => format!("interface{{ {} }}", many.join("; ")),
    }
}
