//! What the generated crate has to say about each Rust function.

use std::collections::{BTreeMap, BTreeSet};

use baml_base::RustDirective;
use baml_bcu::{RustCallAbi, mangle_rust_free_fn, mangle_rust_method};
use baml_type::{Name, is_synthetic_effect_param};

use super::{
    PackageError, PackageInput, RustFunction,
    types::{ExportedFunction, ExportedType, ItemPath, Place, RustTy, Types},
};
use crate::ident::to_pascal_case;

/// The trait that holds the functions of a namespace. The classes of BAML have
/// traits next to it, with their own names.
pub(super) const NAMESPACE_TRAIT: &str = "Namespace";

/// One trait for people to implement.
#[derive(Debug)]
pub(super) struct Trait {
    pub(super) owner: Owner,
    pub(super) functions: Vec<Function>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Owner {
    /// The free functions and the Rust classes of a namespace.
    Namespace { classes: Vec<ItemPath> },
    /// The Rust methods of a BAML class.
    Class,
    /// The methods of a Rust class.
    RustClass,
}

impl Owner {
    /// The Rust classes that this trait has the structs of.
    pub(super) fn rust_classes(&self) -> &[ItemPath] {
        match self {
            Self::Namespace { classes } => classes,
            Self::Class | Self::RustClass => &[],
        }
    }
}

/// How much a function can do with BAML's objects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    /// Reads its arguments and returns a result.
    Plain,
    /// `//rust:allow_object_writes`.
    Writes,
    /// `//rust:async`.
    Async,
}

#[derive(Debug)]
pub(super) struct Function {
    /// As BAML writes it, such as `root.oauth.login`.
    pub(super) path: String,
    pub(super) name: String,
    pub(super) symbol: String,
    pub(super) abi: RustCallAbi,
    pub(super) mode: Mode,
    /// Whether it is a method of a Rust class on an object, which comes first
    /// in the call but is not one of the `params`.
    pub(super) has_self: bool,
    /// Declared type parameters, with their place among those of the call.
    pub(super) type_params: Vec<(usize, String)>,
    /// The object of a BAML method is the first one.
    pub(super) params: Vec<(String, RustTy)>,
    pub(super) ret: RustTy,
    pub(super) throws: RustTy,
}

impl Function {
    /// How many arguments come before the type arguments.
    pub(super) fn arg_count(&self) -> usize {
        usize::from(self.has_self) + self.params.len()
    }

    /// Whether an argument points into BAML's memory.
    pub(super) fn takes_objects(&self) -> bool {
        !self.type_params.is_empty() || self.params.iter().any(|(_, ty)| ty.has_objects())
    }

    /// Whether the code can run while the collector does, because it cannot
    /// hold anything that the collector moves.
    pub(super) fn needs_no_objects(&self) -> bool {
        self.mode == Mode::Plain && !self.takes_objects()
    }
}

/// The traits of a package, by module and name.
pub(super) type Traits = BTreeMap<ItemPath, Trait>;

pub(super) fn traits(
    input: &PackageInput<'_>,
    types: &mut Types<'_>,
) -> Result<Traits, PackageError> {
    let mut traits = Traits::new();
    for (namespace, declared) in &types.own_interface().types {
        for (name, ty) in declared {
            if is_rust_class(ty) {
                let class = types.own_path(namespace, name.as_str());
                if class.name == NAMESPACE_TRAIT {
                    return Err(PackageError::ClassNamedNamespace(class.dotted()));
                }
                let Owner::Namespace { classes } =
                    &mut namespace_trait(&mut traits, types, namespace).owner
                else {
                    unreachable!("a namespace has its own trait");
                };
                classes.push(class);
            }
        }
    }
    for function in &input.functions {
        let plan = plan_function(function, types)?;
        let owner = match &function.class {
            None => namespace_trait(&mut traits, types, &function.namespace),
            Some(class) => {
                let path = types.own_path(&function.namespace, class.as_str());
                if path.name == NAMESPACE_TRAIT {
                    return Err(PackageError::ClassNamedNamespace(path.dotted()));
                }
                let is_rust = types
                    .own_interface()
                    .lookup_type(&function.namespace, class)
                    .is_some_and(is_rust_class);
                traits.entry(path).or_insert_with(|| Trait {
                    owner: if is_rust {
                        Owner::RustClass
                    } else {
                        Owner::Class
                    },
                    functions: Vec::new(),
                })
            }
        };
        owner.functions.push(plan);
    }
    Ok(traits)
}

fn namespace_trait<'t>(
    traits: &'t mut Traits,
    types: &Types<'_>,
    namespace: &[Name],
) -> &'t mut Trait {
    traits
        .entry(types.own_path(namespace, NAMESPACE_TRAIT))
        .or_insert_with(|| Trait {
            owner: Owner::Namespace {
                classes: Vec::new(),
            },
            functions: Vec::new(),
        })
}

fn is_rust_class(ty: &ExportedType) -> bool {
    matches!(ty, ExportedType::Class { body, .. } if body.is_rust_type())
}

fn plan_function(
    function: &RustFunction<'_>,
    types: &mut Types<'_>,
) -> Result<Function, PackageError> {
    let interface = types.own_interface();
    let class = function
        .class
        .as_ref()
        .map(|class| (class, interface.lookup_type(&function.namespace, class)));
    let declared: Option<&ExportedFunction> = match &class {
        None => interface
            .functions
            .get(&function.namespace)
            .and_then(|functions| functions.get(&function.name)),
        Some((_, Some(ExportedType::Class { methods, .. }))) => {
            methods.iter().find(|method| method.name == function.name)
        }
        Some(_) => None,
    };
    let path = function.path();
    let Some(declared) = declared else {
        return Err(PackageError::NotDeclared(path));
    };

    let is_rust_method = class.is_some_and(|(_, ty)| ty.is_some_and(is_rust_class));
    let prefix = function
        .class
        .as_ref()
        .map_or_else(String::new, |class| to_pascal_case(class.as_str()));
    let prefix = prefix + &to_pascal_case(function.name.as_str());
    let modules = types.own_path(&function.namespace, "").modules;
    let place = |suffix: &str| Place {
        modules: modules.clone(),
        name: format!("{prefix}{suffix}"),
        in_signature: true,
    };

    let mut has_self = false;
    let mut params = Vec::new();
    let mut used = BTreeSet::from(["baml".to_owned()]);
    for param in &declared.params {
        let mut name = param.name.as_ref().map_or("value", |name| name.as_str());
        if name == "self" {
            if is_rust_method {
                has_self = true;
                continue;
            }
            name = function.class.as_ref().map_or(name, |class| class.as_str());
        }
        let ty = types.lower(&param.ty, &place(&to_pascal_case(name)));
        params.push((unique(to_snake_case(name), &mut used), ty));
    }
    let type_params = function
        .signature
        .type_param_names
        .iter()
        .enumerate()
        .filter(|(_, name)| !is_synthetic_effect_param(&Name::new(name)))
        .map(|(index, name)| {
            (
                index,
                unique(format!("{}_type", to_snake_case(name)), &mut used),
            )
        })
        .collect();

    let directives = function.meta.directives;
    let symbol_id = types.own_symbol_id();
    let namespace: Vec<&str> = function.namespace.iter().map(Name::as_str).collect();
    let name = function.name.as_str();
    Ok(Function {
        path,
        name: name.to_owned(),
        symbol: match &function.class {
            None => mangle_rust_free_fn(symbol_id, &namespace, name),
            Some(class) => mangle_rust_method(symbol_id, &namespace, class.as_str(), name),
        },
        abi: RustCallAbi::of(
            function.meta,
            Some(function.signature),
            is_rust_method,
            false,
        ),
        mode: if directives.has(RustDirective::Async) {
            Mode::Async
        } else if directives.has(RustDirective::ObjectWrites) {
            Mode::Writes
        } else {
            Mode::Plain
        },
        has_self,
        type_params,
        params,
        ret: types.lower(&declared.return_type, &place("Return")),
        throws: types.throws(&declared.callable_throws, &place("")),
    })
}

/// `name`, with underscores after it until no other one in `used` is the same.
pub(super) fn unique(mut name: String, used: &mut BTreeSet<String>) -> String {
    while !used.insert(name.clone()) {
        name.push('_');
    }
    name
}

/// `passwordHash` and `PasswordHash` become `password_hash`.
pub(super) fn to_snake_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    let mut previous = '_';
    for ch in name.chars() {
        if ch.is_ascii_uppercase() && (previous.is_ascii_lowercase() || previous.is_ascii_digit()) {
            out.push('_');
        }
        out.push(ch.to_ascii_lowercase());
        previous = ch;
    }
    out
}
