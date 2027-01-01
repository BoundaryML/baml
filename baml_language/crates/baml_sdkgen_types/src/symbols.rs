pub type SymbolPool = std::collections::HashMap<super::Name, Symbol>;

#[derive(Clone, Debug, PartialEq)]
pub enum Symbol {
    Function(Function),
    Class(Class),
    Enum(Enum),
    TypeAlias(TypeAlias),
    Interface(Interface),
}

/// Source or deterministic row-order origin of a symbol.
///
/// IDE/AST-backed pools populate `source_file_path` and `span_start` from the
/// defining `.baml` file; `.bmeta`-backed pools (`baml_sdkpool`) omit checkout
/// file paths and byte offsets for reproducibility and instead use `""` with
/// deterministic row ordinals as the secondary sort key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    pub source_file_path: String,
    pub span_start: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Function {
    pub name: baml_base::Name,
    pub explicit_name: Option<String>,
    pub generic_params: Vec<baml_base::Name>,
    pub docstring: Option<String>,
    pub arguments: Vec<FunctionArgument>,
    pub return_type: super::Ty,

    pub throws: Option<super::Ty>,

    pub watchers: Vec<(baml_base::Name, super::Ty)>,

    pub origin: Origin,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InterfaceRequirement {
    pub name: super::Name,
    pub args: Vec<super::Ty>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Interface {
    pub name: super::Name,
    pub generic_params: Vec<baml_base::Name>,
    pub associated_types: Vec<AssociatedType>,
    pub self_param: baml_base::Name,
    pub requires: Vec<InterfaceRequirement>,
    pub fields: Vec<ClassProperty>,
    pub methods: Vec<InterfaceMethod>,
    pub implementations: Vec<Implementation>,
    pub origin: Origin,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AssociatedType {
    pub name: baml_base::Name,
    pub bound: Option<super::InterfaceBound>,
    pub default: Option<super::Ty>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Implementation {
    pub for_ty: super::Ty,
    pub generic_params: Vec<baml_base::Name>,
    pub interface_args: Vec<super::Ty>,
    pub associated_types: Vec<(baml_base::Name, super::Ty)>,
    pub methods: Vec<ImplementationMethod>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct InterfaceMethod {
    pub function: Function,
    pub is_instance: bool,
    pub default: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImplementationMethod {
    pub function: Function,
    pub is_instance: bool,
    pub default: bool,
    pub access: MethodAccess,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MethodAccess {
    Plain,
    ViewOwnMethod,
    ViewAmbiguous,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FunctionArgument {
    pub name: baml_base::Name,
    pub docstring: Option<String>,
    pub ty: super::Ty,
    pub default: Option<FunctionArgumentDefault>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FunctionArgumentDefault {
    Null,
    Literal(DefaultLiteral),
    Expression { source: Option<String> },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum DefaultLiteral {
    Scalar(baml_base::Literal),
    EmptyList,
    EmptyMap,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Class {
    pub name: super::Name,
    pub explicit_name: Option<String>,
    pub generic_params: Vec<baml_base::Name>,
    pub docstring: Option<String>,
    pub properties: Vec<ClassProperty>,
    pub crossing: baml_type::ClassCrossing,
    /// Whether host SDKs may construct instances of this class directly
    /// (`false` when any field is hidden or the class is opaque/rust-backed).
    pub constructible: bool,
    pub json_omit_nulls: bool,
    pub static_methods: Vec<Function>,
    pub instance_methods: Vec<Function>,
    pub origin: Origin,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClassProperty {
    pub name: baml_base::Name,
    pub explicit_name: Option<String>,
    pub docstring: Option<String>,
    pub ty: super::Ty,
    pub json_rename: Option<String>,
    pub json_flatten: bool,
    pub json_fallback: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Enum {
    pub name: super::Name,
    pub explicit_name: Option<String>,
    pub docstring: Option<String>,
    pub variants: Vec<EnumVariant>,
    pub origin: Origin,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EnumVariant {
    pub name: baml_base::Name,
    pub explicit_name: Option<String>,
    pub docstring: Option<String>,
    pub value: String,
    pub json_rename: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TypeAlias {
    pub name: super::Name,
    pub resolves_to: super::Ty,
    pub recursive: bool,
    pub origin: Origin,
}

/// Decide, in one place, how a host reaches each implementation's method
/// ([`ImplementationMethod::access`]), by BAML's rule for `obj.method()` on
/// a class (`baml_compiler2_hir_ty`, `lookup_member`):
///
/// 1. A name two or more of the class's implementations give (different
///    interfaces, or one interface at different arguments: `Into<string>`
///    and `Into<int>`) is ambiguous, even when the class has its own method
///    of that name: view only.
/// 2. Otherwise the class's own method takes the plain name: the
///    implementation's is view only.
/// 3. Otherwise the one implementation's method is plain.
///
/// An implementation for a narrower pattern (`Crate<int>` beside
/// `Crate<T>`) counts for the class: BAML rejects the name on that
/// instantiation, so the host makes it view only for the class rather than
/// pick where BAML would refuse.
pub fn resolve_method_access(pool: &mut SymbolPool) {
    use std::collections::{HashMap, HashSet, VecDeque};

    fn subst_type_vars(ty: &super::Ty, bindings: &HashMap<&str, super::Ty>) -> super::Ty {
        match ty {
            super::Ty::TypeVar(p) => bindings
                .get(p.as_str())
                .cloned()
                .unwrap_or_else(|| ty.clone()),
            _ => ty.map_children(&mut |child| subst_type_vars(child, bindings)),
        }
    }

    fn expand_aliases(
        ty: &super::Ty,
        aliases: &HashMap<super::Name, super::Ty>,
        visiting: &mut HashSet<super::Name>,
    ) -> super::Ty {
        match ty {
            super::Ty::TypeAlias(name) => {
                if let Some(target) = aliases.get(name)
                    && visiting.insert(name.clone())
                {
                    let expanded = expand_aliases(target, aliases, visiting);
                    visiting.remove(name);
                    expanded
                } else {
                    ty.clone()
                }
            }
            _ => ty.map_children(&mut |child| expand_aliases(child, aliases, visiting)),
        }
    }

    fn normalize_arg(ty: &super::Ty, aliases: &HashMap<super::Name, super::Ty>) -> super::Ty {
        expand_aliases(ty, aliases, &mut HashSet::new()).canonicalize()
    }

    fn giver_key(name: &super::Name, args: &[super::Ty]) -> String {
        format!("{name}<{args:?}>")
    }

    // Non-recursive type aliases so `requires Parent<P>` (with `type P = int`)
    // produces the same provider key as `implements Parent<int>` without
    // mutating the emitted symbol's alias spellings.
    let alias_targets: HashMap<super::Name, super::Ty> = pool
        .values()
        .filter_map(|symbol| match symbol {
            Symbol::TypeAlias(ta) if !ta.recursive => {
                Some((ta.name.clone(), ta.resolves_to.clone()))
            }
            _ => None,
        })
        .collect();

    let iface_defs: HashMap<
        super::Name,
        (
            baml_base::Name,
            Vec<baml_base::Name>,
            Vec<InterfaceRequirement>,
        ),
    > = pool
        .values()
        .filter_map(|symbol| match symbol {
            Symbol::Interface(interface) => Some((
                interface.name.clone(),
                (
                    interface.self_param.clone(),
                    interface.generic_params.clone(),
                    interface.requires.clone(),
                ),
            )),
            _ => None,
        })
        .collect();

    let transitive_required = |iface_name: &super::Name,
                               for_ty: &super::Ty,
                               iface_args: &[super::Ty]|
     -> HashSet<String> {
        let mut out = HashSet::new();
        let mut queue = VecDeque::new();
        queue.push_back((iface_name.clone(), iface_args.to_vec()));
        while let Some((cur_name, cur_args)) = queue.pop_front() {
            let Some((self_param, generic_params, reqs)) = iface_defs.get(&cur_name) else {
                continue;
            };
            let mut bindings: HashMap<&str, super::Ty> = HashMap::new();
            bindings.insert(self_param.as_str(), for_ty.clone());
            for (param, arg) in generic_params.iter().zip(&cur_args) {
                bindings.insert(param.as_str(), arg.clone());
            }
            for req in reqs {
                let inst_args: Vec<super::Ty> = req
                    .args
                    .iter()
                    .map(|a| normalize_arg(&subst_type_vars(a, &bindings), &alias_targets))
                    .collect();
                let key = giver_key(&req.name, &inst_args);
                if out.insert(key) {
                    queue.push_back((req.name.clone(), inst_args));
                }
            }
        }
        out
    };

    let mut givers: HashMap<super::Name, HashMap<String, HashMap<String, HashSet<String>>>> =
        HashMap::new();
    for symbol in pool.values() {
        let Symbol::Interface(interface) = symbol else {
            continue;
        };
        for implementation in &interface.implementations {
            let super::Ty::Class(class, _) = &implementation.for_ty else {
                continue;
            };
            let norm_args: Vec<super::Ty> = implementation
                .interface_args
                .iter()
                .map(|a| normalize_arg(a, &alias_targets))
                .collect();
            let key = giver_key(&interface.name, &norm_args);
            let reqs = transitive_required(&interface.name, &implementation.for_ty, &norm_args);
            let names = givers.entry(class.clone()).or_default();
            for method in &interface.methods {
                names
                    .entry(method.function.name.to_string())
                    .or_default()
                    .entry(key.clone())
                    .or_default()
                    .extend(reqs.iter().cloned());
            }
        }
    }
    // Root-wins shadowing (matching compiler `method_resolution.rs` /
    // `head_satisfies`): drop a giver instantiation only when another giver of
    // the same `(class, method)` transitively requires that exact instantiation
    // (interface name + substituted arguments).
    for names in givers.values_mut() {
        for providers in names.values_mut() {
            if providers.len() > 1 {
                let snapshot: Vec<(String, HashSet<String>)> = providers
                    .iter()
                    .map(|(k, reqs)| (k.clone(), reqs.clone()))
                    .collect();
                providers.retain(|target, _| {
                    !snapshot
                        .iter()
                        .any(|(other, reqs)| other != target && reqs.contains(target))
                });
            }
        }
    }
    let own: HashMap<super::Name, HashSet<String>> = pool
        .iter()
        .filter_map(|(name, symbol)| match symbol {
            Symbol::Class(class) => Some((
                name.clone(),
                class
                    .static_methods
                    .iter()
                    .chain(&class.instance_methods)
                    .map(|m| m.name.to_string())
                    .collect(),
            )),
            _ => None,
        })
        .collect();
    for symbol in pool.values_mut() {
        let Symbol::Interface(interface) = symbol else {
            continue;
        };
        let iface_name = interface.name.clone();
        for implementation in &mut interface.implementations {
            let super::Ty::Class(class, _) = &implementation.for_ty else {
                continue;
            };
            let key = giver_key(&iface_name, &implementation.interface_args);
            for method in &mut implementation.methods {
                let name = method.function.name.to_string();
                let providers = givers.get(class).and_then(|names| names.get(&name));
                let count = providers.map_or(1, HashMap::len);
                let is_survivor = providers.is_none_or(|ps| ps.contains_key(&key));
                method.access = if count >= 2 || !is_survivor {
                    MethodAccess::ViewAmbiguous
                } else if own.get(class).is_some_and(|names| names.contains(&name)) {
                    MethodAccess::ViewOwnMethod
                } else {
                    MethodAccess::Plain
                };
            }
        }
    }
}

#[must_use]
pub fn without_projections(pool: &SymbolPool) -> SymbolPool {
    pool.iter()
        .filter(|(_, symbol)| !matches!(symbol, Symbol::Interface(_)))
        .map(|(name, symbol)| (name.clone(), symbol.projections_unknown()))
        .collect()
}

impl Symbol {
    fn projections_unknown(&self) -> Symbol {
        match self {
            Symbol::Function(function) => Symbol::Function(function.projections_unknown()),
            Symbol::Class(class) => Symbol::Class(Class {
                properties: class
                    .properties
                    .iter()
                    .map(|property| ClassProperty {
                        ty: property.ty.projections_unknown(),
                        ..property.clone()
                    })
                    .collect(),
                static_methods: class
                    .static_methods
                    .iter()
                    .map(Function::projections_unknown)
                    .collect(),
                instance_methods: class
                    .instance_methods
                    .iter()
                    .map(Function::projections_unknown)
                    .collect(),
                ..class.clone()
            }),
            Symbol::TypeAlias(alias) => Symbol::TypeAlias(TypeAlias {
                resolves_to: alias.resolves_to.projections_unknown(),
                ..alias.clone()
            }),
            Symbol::Enum(_) | Symbol::Interface(_) => self.clone(),
        }
    }
}

impl Function {
    #[must_use]
    pub fn projections_unknown(&self) -> Function {
        Function {
            arguments: self
                .arguments
                .iter()
                .map(|argument| FunctionArgument {
                    ty: argument.ty.projections_unknown(),
                    ..argument.clone()
                })
                .collect(),
            return_type: self.return_type.projections_unknown(),
            throws: self.throws.as_ref().map(super::Ty::projections_unknown),
            watchers: self
                .watchers
                .iter()
                .map(|(name, ty)| (name.clone(), ty.projections_unknown()))
                .collect(),
            ..self.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use baml_base::Name as BaseName;

    use super::*;
    use crate::Ty;

    fn name(value: &str) -> crate::Name {
        crate::Name::new(BaseName::new("user"), Vec::new(), BaseName::new(value))
    }

    #[test]
    fn requires_shadows_only_matching_generic_instantiation() {
        let cls_name = name("Item");
        let parent_name = name("Parent");
        let child_name = name("Child");
        let origin = || Origin {
            source_file_path: "main.baml".to_string(),
            span_start: 0,
        };
        let make_fn = |fname: &str| Function {
            explicit_name: None,
            name: fname.into(),
            generic_params: Vec::new(),
            docstring: None,
            arguments: Vec::new(),
            return_type: Ty::Int,
            throws: None,
            watchers: Vec::new(),
            origin: origin(),
        };
        let make_impl_method = |fname: &str| ImplementationMethod {
            function: make_fn(fname),
            is_instance: true,
            default: false,
            access: MethodAccess::Plain,
        };
        let mut pool = SymbolPool::new();
        pool.insert(
            parent_name.clone(),
            Symbol::Interface(Interface {
                name: parent_name.clone(),
                generic_params: vec!["T".into()],
                associated_types: Vec::new(),
                self_param: "Self".into(),
                requires: Vec::new(),
                fields: Vec::new(),
                methods: vec![InterfaceMethod {
                    function: make_fn("label"),
                    is_instance: true,
                    default: false,
                }],
                implementations: vec![
                    Implementation {
                        for_ty: Ty::Class(cls_name.clone(), Box::new([])),
                        generic_params: Vec::new(),
                        interface_args: vec![Ty::Int],
                        associated_types: Vec::new(),
                        methods: vec![make_impl_method("label")],
                    },
                    Implementation {
                        for_ty: Ty::Class(cls_name.clone(), Box::new([])),
                        generic_params: Vec::new(),
                        interface_args: vec![Ty::String],
                        associated_types: Vec::new(),
                        methods: vec![make_impl_method("label")],
                    },
                ],
                origin: origin(),
            }),
        );
        pool.insert(
            child_name.clone(),
            Symbol::Interface(Interface {
                name: child_name.clone(),
                generic_params: Vec::new(),
                associated_types: Vec::new(),
                self_param: "Self".into(),
                requires: vec![InterfaceRequirement {
                    name: parent_name.clone(),
                    args: vec![Ty::Int],
                }],
                fields: Vec::new(),
                methods: vec![InterfaceMethod {
                    function: make_fn("label"),
                    is_instance: true,
                    default: false,
                }],
                implementations: vec![Implementation {
                    for_ty: Ty::Class(cls_name, Box::new([])),
                    generic_params: Vec::new(),
                    interface_args: Vec::new(),
                    associated_types: Vec::new(),
                    methods: vec![make_impl_method("label")],
                }],
                origin: origin(),
            }),
        );

        resolve_method_access(&mut pool);

        let Symbol::Interface(child) = &pool[&child_name] else {
            panic!("missing Child");
        };
        assert_eq!(
            child.implementations[0].methods[0].access,
            MethodAccess::ViewAmbiguous
        );
        let Symbol::Interface(parent) = &pool[&parent_name] else {
            panic!("missing Parent");
        };
        assert_eq!(
            parent.implementations[0].methods[0].access,
            MethodAccess::ViewAmbiguous
        );
        assert_eq!(
            parent.implementations[1].methods[0].access,
            MethodAccess::ViewAmbiguous
        );
    }
}
