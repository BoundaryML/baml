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
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
};

use baml_sdkgen_types::{Function, Interface, MethodAccess, Name, Symbol, SymbolPool, Ty};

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

/// The methods of interface implementations a host calls as plain methods
/// of the class (`reader.next()`): each implementation method whose access
/// is [`MethodAccess::Plain`] joins the class's methods in `view`, over the
/// class's own type parameters. Returns each one's name in the library
/// (`<Dog as Animal>.greet`), by (class, method). Only an implementation
/// for the class over its own type parameters in order is exported.
pub(crate) fn add_plain_interface_methods(
    view: &mut SymbolPool,
    original: &SymbolPool,
) -> HashMap<(Name, String), String> {
    let mut library_names = HashMap::new();
    let mut tables: Vec<(&Name, &Interface)> = original
        .iter()
        .filter_map(|(name, symbol)| match symbol {
            Symbol::Interface(interface) => Some((name, interface)),
            _ => None,
        })
        .collect();
    tables.sort_by_key(|(name, _)| *name);
    for (_, interface) in tables {
        for implementation in &interface.implementations {
            let Ty::Class(class, args) = &implementation.for_ty else {
                continue;
            };
            let own: Vec<&str> = args
                .iter()
                .filter_map(|a| match a {
                    Ty::TypeVar(p) => Some(p.as_str()),
                    _ => None,
                })
                .collect();
            let params: Vec<&str> = implementation
                .generic_params
                .iter()
                .map(baml_base::Name::as_str)
                .collect();
            if own.len() != args.len() || own != params {
                continue;
            }
            let Some(Symbol::Class(target)) = view.get(class) else {
                continue;
            };
            if target.generic_params.len() != params.len() {
                continue;
            }
            let renames: HashMap<String, baml_base::Name> = params
                .iter()
                .zip(&target.generic_params)
                .map(|(from, to)| ((*from).to_string(), to.clone()))
                .collect();
            let interface_text = type_text(&Ty::Interface(
                interface.name.clone(),
                implementation.interface_args.clone().into(),
                Box::new([]),
            ));
            let implementor = type_text(&implementation.for_ty);
            let mut added = Vec::new();
            for method in &implementation.methods {
                if method.access != MethodAccess::Plain {
                    continue;
                }
                // A callback's inferred throws (an effect parameter) is a
                // type parameter of the library's export but not of the
                // SDK's binding: such a method is left out for now.
                if has_foreign_type_var(&method.function, &params) {
                    continue;
                }
                let name = method.function.name.to_string();
                let mut function = rename_params(&method.function, &renames);
                let library = format!("<{implementor} as {interface_text}>.{name}");
                function.docstring = Some(format!(
                    "{}From its `implements {interface_text}` block (`{library}` in the \
                     library). Every argument is required here: a default BAML gives a \
                     parameter is not carried yet.",
                    method
                        .function
                        .docstring
                        .as_ref()
                        .map(|d| format!("{d}\n\n"))
                        .unwrap_or_default()
                ));
                library_names.insert((class.clone(), name), library);
                added.push((function, method.is_instance));
            }
            if let Some(Symbol::Class(target)) = view.get_mut(class) {
                for (function, is_instance) in added {
                    let methods = if is_instance {
                        &mut target.instance_methods
                    } else {
                        &mut target.static_methods
                    };
                    if !methods.iter().any(|m| m.name == function.name) {
                        methods.push(function);
                    }
                }
            }
        }
    }
    library_names
}

/// Whether `function`'s signature names a type variable that is neither its
/// own nor the implementation's (a callback's effect parameter).
fn has_foreign_type_var(function: &Function, impl_params: &[&str]) -> bool {
    let mut foreign = false;
    let mut visit = |t: &Ty| {
        baml_sdkgen_types::visit_type(t, &mut |node| {
            if let Ty::TypeVar(p) = node
                && !impl_params.contains(&p.as_str())
                && !function.generic_params.iter().any(|g| g == p.name())
            {
                foreign = true;
            }
        });
    };
    for argument in &function.arguments {
        visit(&argument.ty);
    }
    visit(&function.return_type);
    if let Some(throws) = &function.throws {
        visit(throws);
    }
    foreign
}

/// `function` over the class's type parameters instead of the
/// implementation's, with every projection `unknown`.
fn rename_params(function: &Function, renames: &HashMap<String, baml_base::Name>) -> Function {
    fn ty(t: &Ty, renames: &HashMap<String, baml_base::Name>) -> Ty {
        match t {
            Ty::TypeVar(p) => match renames.get(p.as_str()) {
                Some(to) => Ty::TypeVar(baml_sdkgen_types::ParamTy::new(p.index(), to.clone())),
                None => t.clone(),
            },
            _ => t.map_children(&mut |c| ty(c, renames)),
        }
    }
    let map = |t: &Ty| ty(&t.projections_unknown(), renames);
    Function {
        arguments: function
            .arguments
            .iter()
            .map(|a| baml_sdkgen_types::FunctionArgument {
                ty: map(&a.ty),
                ..a.clone()
            })
            .collect(),
        return_type: map(&function.return_type),
        throws: function.throws.as_ref().map(map),
        ..function.clone()
    }
}

/// A type as `describe` names it in an export (`<Num as Into<string>>`):
/// BAML's spelling, qualified names without the root package.
fn type_text(t: &Ty) -> String {
    let all = |ts: &[Ty], sep: &str| ts.iter().map(type_text).collect::<Vec<_>>().join(sep);
    let named = |name: &Name, args: &[Ty]| {
        let path = crate::native::library_name(name);
        if args.is_empty() {
            path
        } else {
            format!("{path}<{}>", all(args, ", "))
        }
    };
    match t {
        Ty::Null => "null".to_string(),
        Ty::Bool => "bool".to_string(),
        Ty::Int => "int".to_string(),
        Ty::Float => "float".to_string(),
        Ty::String => "string".to_string(),
        Ty::Uint8Array => "uint8array".to_string(),
        Ty::Bigint => "bigint".to_string(),
        Ty::Unknown => "unknown".to_string(),
        Ty::Never => "never".to_string(),
        Ty::Type => "type".to_string(),
        Ty::TypeVar(p) => p.as_str().to_string(),
        Ty::Class(name, args) | Ty::Interface(name, args, _) => named(name, args),
        Ty::Enum(name) | Ty::TypeAlias(name) => crate::native::library_name(name),
        Ty::List(inner) => format!("{}[]", type_text(inner)),
        Ty::Map { key, value } => format!("map<{}, {}>", type_text(key), type_text(value)),
        Ty::Union(items) => all(items, " | "),
        Ty::Tuple(items) => format!("({})", all(items, ", ")),
        _ => "_".to_string(),
    }
}
