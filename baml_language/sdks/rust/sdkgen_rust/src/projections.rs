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
fn collect_ifaces_in_ty(ty: &Ty, out: &mut BTreeSet<Name>) {
    match ty {
        Ty::Interface(n, args, assoc) => {
            out.insert(n.clone());
            for a in args {
                collect_ifaces_in_ty(a, out);
            }
            for (_, a) in assoc {
                collect_ifaces_in_ty(a, out);
            }
        }
        Ty::Class(_, args) => args.iter().for_each(|a| collect_ifaces_in_ty(a, out)),
        Ty::List(i) => collect_ifaces_in_ty(i, out),
        Ty::Map { key, value } => {
            collect_ifaces_in_ty(key, out);
            collect_ifaces_in_ty(value, out);
        }
        Ty::Tuple(ts) | Ty::Union(ts) => ts.iter().for_each(|t| collect_ifaces_in_ty(t, out)),
        Ty::Function {
            params,
            ret,
            throws,
            ..
        } => {
            params.iter().for_each(|p| collect_ifaces_in_ty(&p.ty, out));
            collect_ifaces_in_ty(ret, out);
            collect_ifaces_in_ty(throws, out);
        }
        Ty::Future(v, e) => {
            collect_ifaces_in_ty(v, out);
            collect_ifaces_in_ty(e, out);
        }
        _ => {}
    }
}

pub(crate) fn rust_view_for(pool: &SymbolPool, native_backend: bool) -> SymbolPool {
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
    if native_backend {
        // Under Bridge3 native, every local interface and every interface
        // referenced in any type position gets a live `Dyn<Interface>` handle.
        for name in tables.keys() {
            if name.is_local() {
                used.insert((*name).clone());
            }
        }
        let mut referenced = BTreeSet::new();
        for (sym_name, symbol) in pool {
            if !sym_name.is_local() {
                continue;
            }
            match symbol {
                Symbol::Function(f) => {
                    for a in &f.arguments {
                        collect_ifaces_in_ty(&a.ty, &mut referenced);
                    }
                    collect_ifaces_in_ty(&f.return_type, &mut referenced);
                    if let Some(t) = &f.throws {
                        collect_ifaces_in_ty(t, &mut referenced);
                    }
                }
                Symbol::Class(c) => {
                    for p in &c.properties {
                        collect_ifaces_in_ty(&p.ty, &mut referenced);
                    }
                    for m in c.static_methods.iter().chain(&c.instance_methods) {
                        for a in &m.arguments {
                            collect_ifaces_in_ty(&a.ty, &mut referenced);
                        }
                        collect_ifaces_in_ty(&m.return_type, &mut referenced);
                        if let Some(t) = &m.throws {
                            collect_ifaces_in_ty(t, &mut referenced);
                        }
                    }
                }
                Symbol::TypeAlias(a) => collect_ifaces_in_ty(&a.resolves_to, &mut referenced),
                Symbol::Interface(i) => {
                    for req in &i.requires {
                        referenced.insert(req.name.clone());
                        req.args
                            .iter()
                            .for_each(|a| collect_ifaces_in_ty(a, &mut referenced));
                    }
                    for f in &i.fields {
                        collect_ifaces_in_ty(&f.ty, &mut referenced);
                    }
                }
                Symbol::Enum(_) => {}
            }
        }
        // Close transitively over `requires` for all kept interfaces.
        let mut work: Vec<Name> = used.iter().chain(&referenced).cloned().collect();
        while let Some(n) = work.pop() {
            if used.insert(n.clone())
                && let Some(iface) = tables.get(&n)
            {
                for req in &iface.requires {
                    if !used.contains(&req.name) {
                        work.push(req.name.clone());
                    }
                }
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

pub(crate) fn is_ambiguous(param: &str, member: &str) -> bool {
    AMBIGUOUS.with(|a| {
        a.borrow()
            .contains(&(param.to_string(), member.to_string()))
    })
}

/// The methods of interface implementations, as the Rust SDK offers them
/// (`review/interface-methods.md`), natively:
/// - a method BAML reaches as `obj.method()` ([`MethodAccess::Plain`]) is
///   an inherent method of the class, with the implementation's own
///   signature;
/// - every method, plain or not, is a method of the interface's trait
///   (`Animal::speak(&cyborg)`), with the interface's signature: the trait
///   impl calls a hidden inherent binding made from the interface's method
///   instantiated for the class (`__animal_speak`).
///
/// Only an implementation for a class over its own type parameters in order
/// is exported by the library.
#[derive(Default)]
pub(crate) struct InterfaceMethods {
    pub(crate) library_names: HashMap<(Name, String), String>,
    pub(crate) hidden: HashSet<(Name, String)>,
    pub(crate) traits: BTreeMap<Name, Vec<TraitImpl>>,
}

pub(crate) struct TraitImpl {
    pub(crate) class: Name,
    pub(crate) index: usize,
    pub(crate) interface_args: Vec<Ty>,
    /// (the interface method's name, its hidden binding's name)
    pub(crate) methods: Vec<(String, String)>,
}

pub(crate) fn add_interface_methods(
    view: &mut SymbolPool,
    original: &SymbolPool,
) -> InterfaceMethods {
    let mut out = InterfaceMethods::default();
    let mut tables: Vec<(&Name, &Interface)> = original
        .iter()
        .filter_map(|(name, symbol)| match symbol {
            Symbol::Interface(interface) => Some((name, interface)),
            _ => None,
        })
        .collect();
    tables.sort_by_key(|(name, _)| *name);
    for (interface_name, interface) in tables {
        for (index, implementation) in interface.implementations.iter().enumerate() {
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
            let prefix = view_prefix(interface, implementation);
            let instantiate = Instantiate {
                self_param: &interface.self_param,
                self_ty: &implementation.for_ty,
                params: &interface.generic_params,
                args: &implementation.interface_args,
                bindings: &implementation.associated_types,
            };
            let mut used_names: HashSet<String> = target
                .instance_methods
                .iter()
                .chain(&target.static_methods)
                .map(|m| m.name.to_string())
                .collect();
            let mut added = Vec::new();
            let mut trait_methods = Vec::new();
            for method in &implementation.methods {
                if has_foreign_type_var(&method.function, &params) {
                    continue;
                }
                let short = method.function.name.to_string();
                let library = format!("<{implementor} as {interface_text}>.{short}");
                let reach = match method.access {
                    MethodAccess::Plain => String::new(),
                    MethodAccess::ViewOwnMethod => format!(
                        " BAML reaches it only through the interface \
                         (`obj.upcast<{interface_text}>().{short}()`): the class's own method \
                         takes the plain name."
                    ),
                    MethodAccess::ViewAmbiguous => format!(
                        " BAML reaches it only through the interface \
                         (`obj.upcast<{interface_text}>().{short}()`): two of the class's \
                         implementations give the name."
                    ),
                };
                let doc = |extra: &str| {
                    format!(
                        "{}From its `implements {interface_text}` block (`{library}` in the \
                         library).{extra} Every argument is required here: a default BAML gives \
                         a parameter is not carried yet.",
                        method
                            .function
                            .docstring
                            .as_ref()
                            .map(|d| format!("{d}\n\n"))
                            .unwrap_or_default()
                    )
                };
                if method.access == MethodAccess::Plain && used_names.insert(short.clone()) {
                    let mut function = rename_params(&method.function, &renames);
                    function.docstring = Some(doc(""));
                    out.library_names
                        .insert((class.clone(), short.clone()), library.clone());
                    added.push((function, method.is_instance));
                }
                let Some(declared) = interface
                    .methods
                    .iter()
                    .find(|m| m.function.name == method.function.name)
                else {
                    continue;
                };
                let mut hidden_name = format!("__{prefix}_{short}");
                while !used_names.insert(hidden_name.clone()) {
                    hidden_name.push('_');
                }
                let mut function =
                    rename_params(&instantiate.function(&declared.function), &renames);
                function.name = baml_base::Name::new(&hidden_name);
                function.docstring = Some(doc(&reach));
                out.library_names
                    .insert((class.clone(), hidden_name.clone()), library);
                out.hidden.insert((class.clone(), hidden_name.clone()));
                added.push((function, method.is_instance));
                trait_methods.push((short, hidden_name));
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
            if !trait_methods.is_empty() {
                out.traits
                    .entry(interface_name.clone())
                    .or_default()
                    .push(TraitImpl {
                        class: class.clone(),
                        index,
                        interface_args: implementation
                            .interface_args
                            .iter()
                            .map(|t| rename_ty(t, &renames))
                            .collect(),
                        methods: trait_methods,
                    });
            }
        }
        if out.traits.contains_key(interface_name) && !view.contains_key(interface_name) {
            view.insert(interface_name.clone(), Symbol::Interface(interface.clone()));
        }
    }
    out
}

/// An interface's method instantiated for one implementation: `Self` the
/// implementor, the interface's type parameters its arguments, `Self.X`
/// the implementation's binding.
struct Instantiate<'a> {
    self_param: &'a baml_base::Name,
    self_ty: &'a Ty,
    params: &'a [baml_base::Name],
    args: &'a [Ty],
    bindings: &'a [(baml_base::Name, Ty)],
}

impl Instantiate<'_> {
    fn ty(&self, t: &Ty) -> Ty {
        match t {
            Ty::TypeVar(p) if p.name() == self.self_param => self.self_ty.clone(),
            Ty::TypeVar(p) => match self.params.iter().position(|q| q == p.name()) {
                Some(i) => self.args.get(i).cloned().unwrap_or(Ty::Unknown),
                None => t.clone(),
            },
            Ty::AssociatedTypeProjection { base, member, .. }
                if matches!(base.as_ref(), Ty::TypeVar(p) if p.name() == self.self_param) =>
            {
                self.bindings
                    .iter()
                    .find(|(n, _)| n == member)
                    .map_or(Ty::Unknown, |(_, ty)| ty.clone())
            }
            _ => t.map_children(&mut |c| self.ty(c)),
        }
        .canonicalize()
    }

    fn function(&self, f: &Function) -> Function {
        Function {
            arguments: f
                .arguments
                .iter()
                .map(|a| baml_sdkgen_types::FunctionArgument {
                    ty: self.ty(&a.ty),
                    ..a.clone()
                })
                .collect(),
            return_type: self.ty(&f.return_type),
            throws: f.throws.as_ref().map(|t| self.ty(t)),
            ..f.clone()
        }
    }
}

fn rename_ty(t: &Ty, renames: &HashMap<String, baml_base::Name>) -> Ty {
    match t {
        Ty::TypeVar(p) => match renames.get(p.as_str()) {
            Some(to) => Ty::TypeVar(baml_sdkgen_types::ParamTy::new(p.index(), to.clone())),
            None => t.clone(),
        },
        _ => t.map_children(&mut |c| rename_ty(c, renames)),
    }
}

fn view_prefix(
    interface: &Interface,
    implementation: &baml_sdkgen_types::Implementation,
) -> String {
    let mut text = interface.name.name().to_string();
    for arg in &implementation.interface_args {
        text.push('_');
        text.push_str(&type_text(arg));
    }
    let mut out = String::new();
    let mut last_underscore = true;
    for (i, c) in text.chars().enumerate() {
        if c.is_ascii_alphanumeric() {
            if c.is_ascii_uppercase() && i > 0 && !last_underscore {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
            last_underscore = false;
        } else if !last_underscore {
            out.push('_');
            last_underscore = true;
        }
    }
    out.trim_end_matches('_').to_string()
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
