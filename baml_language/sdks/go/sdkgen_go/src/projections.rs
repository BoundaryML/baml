//! `T.Item`: an associated-type projection that a function's bound does not
//! fix (`function take_any<T extends Source>(source: T) -> T.Item`).
//!
//! Go has no associated types, but each BAML interface's view (a Go
//! interface with a type parameter per associated type) and each
//! implementor's `As` method returning it give the same thing, and Go
//! infers it:
//!
//! ```go
//! type SourceView[Item any] interface{ Get(ctx context.Context, ...) (Item, error) }
//! func (value_ TextSource) AsSource() SourceView[string]
//!
//! func TakeAny[Item any, T interface{ AsSource() SourceView[Item] }](ctx context.Context, source T, ...) (Item, error)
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
/// projections, except the projections it types; and every interface
/// table, for the views (`<Name>View`) and `As` methods of its
/// implementations. An interface method's signature keeps its `Self.X`
/// projections (the view's type parameter `X`); every other projection in
/// an interface table is `unknown`.
pub(crate) fn go_view(pool: &SymbolPool) -> SymbolPool {
    let tables: BTreeMap<&Name, &Interface> = pool
        .iter()
        .filter_map(|(name, symbol)| match symbol {
            Symbol::Interface(interface) => Some((name, interface)),
            _ => None,
        })
        .collect();
    let mut view = baml_sdkgen_types::without_projections(pool);
    for (name, symbol) in pool {
        if let Symbol::Function(function) = symbol {
            let mut kept = BTreeSet::new();
            let typed = typed_function(function, name.package(), &tables, &mut kept);
            if !kept.is_empty() && names_are_distinct(&typed, pool) {
                view.insert(name.clone(), Symbol::Function(typed));
            }
        }
    }
    for (name, interface) in tables {
        view.insert(name.clone(), Symbol::Interface(sanitized(interface)));
    }
    view
}

/// `interface` with the projections of its tables that Go does not type
/// made `unknown`.
fn sanitized(interface: &Interface) -> Interface {
    let own = |ty: &Ty| keep_self_projections(ty, interface);
    let function = |function: &Function, keep: &dyn Fn(&Ty) -> Ty| Function {
        arguments: function
            .arguments
            .iter()
            .map(|argument| baml_sdkgen_types::FunctionArgument {
                ty: keep(&argument.ty).canonicalize(),
                ..argument.clone()
            })
            .collect(),
        return_type: keep(&function.return_type).canonicalize(),
        throws: function.throws.as_ref().map(Ty::projections_unknown),
        watchers: function
            .watchers
            .iter()
            .map(|(name, ty)| (name.clone(), ty.projections_unknown()))
            .collect(),
        ..function.clone()
    };
    let unknown = |ty: &Ty| ty.projections_unknown();
    Interface {
        methods: interface
            .methods
            .iter()
            .map(|method| baml_sdkgen_types::InterfaceMethod {
                function: function(&method.function, &own),
                ..method.clone()
            })
            .collect(),
        implementations: interface
            .implementations
            .iter()
            .map(|implementation| baml_sdkgen_types::Implementation {
                methods: implementation
                    .methods
                    .iter()
                    .map(|method| baml_sdkgen_types::ImplementationMethod {
                        function: function(&method.function, &unknown),
                        ..method.clone()
                    })
                    .collect(),
                associated_types: implementation
                    .associated_types
                    .iter()
                    .map(|(member, ty)| (member.clone(), ty.projections_unknown()))
                    .collect(),
                ..implementation.clone()
            })
            .collect(),
        ..interface.clone()
    }
}

/// `ty` with `Self.X` of `interface` kept and every other projection
/// `unknown`.
fn keep_self_projections(ty: &Ty, interface: &Interface) -> Ty {
    match ty {
        Ty::AssociatedTypeProjection {
            base,
            interface: of,
            ..
        } => match base.as_ref() {
            Ty::TypeVar(param)
                if param.name() == &interface.self_param && of.name == interface.name =>
            {
                ty.clone()
            }
            _ => Ty::Unknown,
        },
        _ => ty.map_children(&mut |child| keep_self_projections(child, interface)),
    }
}

/// The interface tables of Go's view of the pool.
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

/// The `As` method an implementor of `interface` has when it implements it
/// once: `AsSource`.
pub(crate) fn as_method(interface: &Name) -> String {
    let mut out = String::from("As");
    for word in interface
        .name()
        .as_str()
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
    {
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            out.push(first.to_ascii_uppercase());
            out.push_str(chars.as_str());
        }
    }
    out
}

/// The constraint of `function`'s type parameter `param` in Go: `any`, or
/// for each interface a projection over it names, its `As` method
/// returning the interface's view with the associated types as type
/// arguments: `interface{ AsSource() SourceView[Item] }`.
pub(crate) fn constraint(
    function: &Function,
    pool: &SymbolPool,
    param: &BaseName,
    view_ident: &dyn Fn(&Name) -> String,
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
                Some(format!(
                    "{}() {}[{args}]",
                    as_method(interface),
                    view_ident(interface)
                ))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    if parts.is_empty() {
        "any".to_string()
    } else {
        format!("interface{{ {} }}", parts.join("; "))
    }
}

/// One implementation of an interface on a class of the pool: the class
/// gets an `As` method returning the interface's view, and the plain
/// methods the shared model gives it.
pub(crate) struct ClassImplementation<'a> {
    pub interface_name: &'a Name,
    pub interface: &'a Interface,
    pub implementation: &'a baml_sdkgen_types::Implementation,
    pub class_name: &'a Name,
    /// The member under the class that names the `As` method and the
    /// helpers: `as_Animal`, with the interface's arguments when the class
    /// implements the interface more than once (`as_Into_String`).
    pub as_member: BaseName,
}

/// Every implementation of an interface on a class of `pool`, in interface
/// order, then implementation order.
pub(crate) fn class_implementations(pool: &SymbolPool) -> Vec<ClassImplementation<'_>> {
    let namer = baml_sdkgen_types::UnionNamer::new(pool);
    let mut interfaces = interfaces(pool).into_iter().collect::<Vec<_>>();
    interfaces.sort_by_key(|(name, _)| *name);
    let mut out = Vec::new();
    for (interface_name, interface) in interfaces {
        for implementation in &interface.implementations {
            let Ty::Class(class_name, _) = &implementation.for_ty else {
                continue;
            };
            if !matches!(pool.get(class_name), Some(Symbol::Class(_))) {
                continue;
            }
            let repeated = interface
                .implementations
                .iter()
                .filter(|other| matches!(&other.for_ty, Ty::Class(name, _) if name == class_name))
                .count()
                > 1;
            let mut member = format!("as_{}", interface_name.name());
            if repeated {
                for argument in &implementation.interface_args {
                    member.push('_');
                    member.push_str(&namer.component(argument).pascal());
                }
            }
            out.push(ClassImplementation {
                interface_name,
                interface,
                implementation,
                class_name,
                as_member: BaseName::new(member),
            });
        }
    }
    out
}

/// The type parameters of an interface's view, in order: the interface's
/// own, then its associated types.
pub(crate) fn view_params(interface: &Interface) -> Vec<BaseName> {
    interface
        .generic_params
        .iter()
        .cloned()
        .chain(
            interface
                .associated_types
                .iter()
                .map(|assoc| assoc.name.clone()),
        )
        .collect()
}
