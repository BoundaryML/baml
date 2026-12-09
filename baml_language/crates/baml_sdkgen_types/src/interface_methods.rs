//! The methods of interface implementations, as the native library exports
//! them: each is its own function named `<Class as Interface>.method`
//! (`<Dog as Animal>.speak`, `<Num as Into<string>>.into`).
//!
//! A generator gives a class its [`MethodAccess::Plain`] methods as plain
//! methods ([`with_plain_methods`]) and every method of each implementation
//! through that interface's view (BAML's `obj.upcast<Interface>()`). How a
//! method is reached is the pool's verdict ([`crate::resolve_method_access`]),
//! never recomputed here.

use std::collections::{BTreeMap, HashSet};

use crate::{Function, MethodAccess, Name, Symbol, SymbolPool, Ty, describe_name};

/// One method of one implementation of an interface on a class.
#[derive(Clone, Debug, PartialEq)]
pub struct ExportedMethod {
    pub class: Name,
    pub interface: Name,
    /// The interface's arguments (`Into<string>`), empty for a plain one.
    pub interface_args: Vec<Ty>,
    /// The signature; for an instance method `self` is not among the
    /// arguments. No docstring and no parameter defaults yet (the pool
    /// reads them from the `.bmeta` rows).
    pub function: Function,
    pub is_instance: bool,
    /// The body is the interface's default.
    pub default: bool,
    /// The pool's verdict, except that a plain name a field of the class
    /// already has is view only (a host class cannot have both).
    pub access: MethodAccess,
    /// The library's export name.
    pub describe_name: String,
    /// The key the native plan files it under:
    /// `<class FQN>.<as Interface<args>>.<method>`.
    pub fqn: String,
}

// Its parts compare as values (no floats among them), so equality is total.
impl Eq for ExportedMethod {}

impl ExportedMethod {
    /// The interface as BAML writes it with `describe`'s names
    /// (`Into<string>`).
    pub fn interface_text(&self) -> String {
        named_text(&self.interface, &self.interface_args)
    }

    /// Each argument of the interface as BAML writes it (`["string"]` for
    /// `Into<string>`).
    pub fn interface_arg_texts(&self) -> Vec<String> {
        self.interface_args.iter().filter_map(type_text).collect()
    }
}

/// Every method of every implementation whose implementor is a class over
/// its own type parameters, in order (what the library exports), sorted by
/// class, interface and method. Implementations for any other type (`int`,
/// a narrower `Crate<int>`) are left out, as the library leaves them out;
/// so are interface arguments the export name cannot spell (a union, a
/// literal, a function).
pub fn exported_methods(pool: &SymbolPool) -> Vec<ExportedMethod> {
    let mut out = Vec::new();
    for symbol in pool.values() {
        let Symbol::Interface(interface) = symbol else {
            continue;
        };
        for implementation in &interface.implementations {
            let Ty::Class(class, args) = &implementation.for_ty else {
                continue;
            };
            let Some(Symbol::Class(class_symbol)) = pool.get(class) else {
                continue;
            };
            let own_params = args.len() == implementation.generic_params.len()
                && args.len() == class_symbol.generic_params.len()
                && args
                    .iter()
                    .zip(&implementation.generic_params)
                    .all(|(a, p)| matches!(a, Ty::TypeVar(v) if v.name() == p));
            if !own_params {
                continue;
            }
            let Some(iface_args) = implementation
                .interface_args
                .iter()
                .map(type_text)
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            let class_text = if args.is_empty() {
                describe_name(class)
            } else {
                let params: Vec<&str> = implementation
                    .generic_params
                    .iter()
                    .map(baml_base::Name::as_str)
                    .collect();
                format!("{}<{}>", describe_name(class), params.join(", "))
            };
            let iface_text = if iface_args.is_empty() {
                describe_name(&interface.name)
            } else {
                format!(
                    "{}<{}>",
                    describe_name(&interface.name),
                    iface_args.join(", ")
                )
            };
            let fields: HashSet<&str> = class_symbol
                .properties
                .iter()
                .map(|p| p.name.as_str())
                .collect();
            for method in &implementation.methods {
                let name = method.function.name.as_str();
                let access = if method.access == MethodAccess::Plain && fields.contains(name) {
                    MethodAccess::ViewOwnMethod
                } else {
                    method.access
                };
                out.push(ExportedMethod {
                    class: class.clone(),
                    interface: interface.name.clone(),
                    interface_args: implementation.interface_args.clone(),
                    function: method.function.clone(),
                    is_instance: method.is_instance,
                    default: method.default,
                    access,
                    describe_name: format!("<{class_text} as {iface_text}>.{name}"),
                    fqn: format!("{class}.<as {iface_text}>.{name}"),
                });
            }
        }
    }
    out.sort_by(|a, b| a.fqn.cmp(&b.fqn));
    out
}

/// `pool` (as a generator reads it, without interface tables) with each
/// class's [`MethodAccess::Plain`] methods among its own, so a generator
/// emits them like any method; and, by the FQN each now has
/// (`<class>.<method>`), the export it calls.
pub fn with_plain_methods(
    pool: &SymbolPool,
    exported: &[ExportedMethod],
) -> (SymbolPool, BTreeMap<String, ExportedMethod>) {
    let mut pool = pool.clone();
    let mut plain = BTreeMap::new();
    for method in exported {
        if method.access != MethodAccess::Plain {
            continue;
        }
        let Some(Symbol::Class(class)) = pool.get_mut(&method.class) else {
            continue;
        };
        let function = method.function.projections_unknown();
        if method.is_instance {
            class.instance_methods.push(function);
        } else {
            class.static_methods.push(function);
        }
        plain.insert(
            format!("{}.{}", method.class, method.function.name),
            method.clone(),
        );
    }
    (pool, plain)
}

fn named_text(name: &Name, args: &[Ty]) -> String {
    let args: Vec<String> = args.iter().filter_map(type_text).collect();
    if args.is_empty() {
        describe_name(name)
    } else {
        format!("{}<{}>", describe_name(name), args.join(", "))
    }
}

/// A type as BAML writes it with `describe`'s names, as the library spells
/// an export name; `None` for what the export name does not spell
/// unambiguously here (a union or optional, a literal, a function).
fn type_text(ty: &Ty) -> Option<String> {
    Some(match ty {
        Ty::Null => "null".into(),
        Ty::Bool => "bool".into(),
        Ty::Int => "int".into(),
        Ty::Float => "float".into(),
        Ty::String => "string".into(),
        Ty::Uint8Array => "uint8array".into(),
        Ty::Bigint => "bigint".into(),
        Ty::Unknown => "unknown".into(),
        Ty::Never => "never".into(),
        Ty::TypeVar(p) => p.name().as_str().to_string(),
        Ty::Class(name, args) => {
            let args = args.iter().map(type_text).collect::<Option<Vec<_>>>()?;
            if args.is_empty() {
                describe_name(name)
            } else {
                format!("{}<{}>", describe_name(name), args.join(", "))
            }
        }
        Ty::Enum(name) | Ty::TypeAlias(name) => describe_name(name),
        Ty::List(inner) => format!("{}[]", type_text(inner)?),
        Ty::Map { key, value } => format!("map<{}, {}>", type_text(key)?, type_text(value)?),
        _ => return None,
    })
}
