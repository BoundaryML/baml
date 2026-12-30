//! What to generate for the standard library: its types, and the `rust function`s
//! of each crate.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt,
};

use baml_base::{LangPackage, Name, RustDirective};
use baml_bcu::{
    BcuMeta, BcuModule, ExportedClassBody, ExportedType, FuncKey, LocalFunc, LocalTypeDecl,
    RustCallAbi, RustFnMeta, TypeDefId, mangle_class_symbol, mangle_enum_symbol, mangle_package_id,
    mangle_rust_free_fn, mangle_rust_method,
    mir::{MirFunctionKind, RuntimeSignature},
};
use baml_type::{
    Literal, RealizedTy, TyTemplate, WireName,
    wire::{Digest, Locator},
};

use crate::ident::to_pascal_case;

/// The functions of `rust "baml_runtime"` are part of the runtime itself.
const RUNTIME_CRATE: &str = "baml_runtime";

const REFLECT_MODULE: &str = "reflect";
const SAP_MODULE: &str = "sap";

/// Where a type of the standard library is in `std_common_bindings`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct TypePath {
    pub(super) modules: Vec<String>,
    pub(super) name: String,
}

impl TypePath {
    fn new(modules: Vec<String>, name: &Name) -> Self {
        Self {
            modules,
            name: name.to_string(),
        }
    }

    fn in_reflect(namespace: &[Name], name: &Name) -> Self {
        let mut modules = vec![REFLECT_MODULE.to_owned()];
        modules.extend(strings(namespace));
        Self::new(modules, name)
    }

    fn in_sap(namespace: &[Name], name: &Name) -> Self {
        let mut modules = vec![SAP_MODULE.to_owned()];
        modules.extend(strings(namespace));
        Self::new(modules, name)
    }

    fn in_package(lang: LangPackage, namespace: &[Name], name: &Name) -> Self {
        match lang {
            LangPackage::Baml => Self::new(strings(namespace), name),
            LangPackage::Reflect => Self::in_reflect(namespace, name),
            LangPackage::Sap => Self::in_sap(namespace, name),
            other => panic!("unsupported stdlib package in std_crates: {other:?}"),
        }
    }
}

impl fmt::Display for TypePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for module in &self.modules {
            write!(f, "{module}.")?;
        }
        f.write_str(&self.name)
    }
}

/// A BAML type, as far as the Rust code can tell types apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum StdTy {
    Int,
    Float,
    Bool,
    Null,
    Never,
    String,
    Bytes,
    Bigint,
    /// An enum, or a union of string literals, which is an enum in Rust.
    Enum(TypePath),
    Class {
        path: TypePath,
        symbol: String,
        is_rust: bool,
    },
    List(Box<StdTy>),
    Map(Box<StdTy>, Box<StdTy>),
    Tuple(Vec<StdTy>),
    Option(Box<StdTy>),
    Type,
    Func {
        params: Vec<StdTy>,
        ret: Box<StdTy>,
    },
    Any,
}

impl StdTy {
    /// Whether it is the same Rust value everywhere, never a BAML object.
    pub(super) fn is_plain_value(&self) -> bool {
        matches!(
            self,
            Self::Int | Self::Float | Self::Bool | Self::Null | Self::Never | Self::Enum(_)
        )
    }

    /// Whether a Rust value can hold all of it without a reference to a BAML
    /// object, given which classes can.
    fn is_owned(&self, class_is_owned: &mut impl FnMut(&TypePath) -> bool) -> bool {
        match self {
            Self::Int
            | Self::Float
            | Self::Bool
            | Self::Null
            | Self::Never
            | Self::String
            | Self::Bytes
            | Self::Bigint
            | Self::Enum(_) => true,
            Self::Class { path, .. } => class_is_owned(path),
            Self::List(inner) | Self::Option(inner) => inner.is_owned(class_is_owned),
            Self::Map(key, value) => key.is_owned(class_is_owned) && value.is_owned(class_is_owned),
            Self::Tuple(elements) => elements.iter().all(|ty| ty.is_owned(class_is_owned)),
            Self::Type | Self::Func { .. } | Self::Any => false,
        }
    }
}

/// A type that `std_common_bindings` declares.
#[derive(Debug)]
pub(super) enum TypeDef {
    Class {
        symbol: String,
        is_rust: bool,
        is_panic: bool,
        /// `None` for a class whose fields Rust code cannot name: a `rust class`
        /// or a generic one.
        fields: Option<Vec<(String, StdTy)>>,
        /// Whether the class also gets an `Owned` struct.
        is_owned: bool,
    },
    Enum {
        symbol: String,
        /// For panic messages. It does not have the package.
        name: String,
        variants: Vec<String>,
    },
    Literals {
        /// The name of each Rust variant, and its string.
        variants: Vec<(String, String)>,
    },
}

/// How a `rust function` is called.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CallMode {
    /// Takes and returns unboxed scalars.
    BareScalar,
    OwnedSync,
    OwnedAsync,
    GcSync,
    GcAsync,
}

impl CallMode {
    pub(super) const fn is_async(self) -> bool {
        matches!(self, Self::OwnedAsync | Self::GcAsync)
    }

    /// Whether the function works with BAML objects, not with Rust values.
    pub(super) const fn is_gc(self) -> bool {
        matches!(self, Self::GcSync | Self::GcAsync)
    }
}

#[derive(Debug)]
pub(super) enum Throws {
    Never,
    One(StdTy),
    /// Several classes, for which the function gets an error enum of its own.
    Many {
        enum_name: String,
        classes: Vec<(String, StdTy)>,
    },
}

/// What a `Rust` trait is for.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum TraitOwner {
    Namespace(Vec<String>),
    Class { path: TypePath, is_rust: bool },
}

impl TraitOwner {
    pub(super) fn modules(&self) -> &[String] {
        match self {
            Self::Namespace(modules) => modules,
            Self::Class { path, .. } => &path.modules,
        }
    }
}

#[derive(Debug)]
pub(super) struct RustFn {
    pub(super) name: String,
    pub(super) symbol: String,
    pub(super) mode: CallMode,
    /// Whether it takes `&self`, as a method of a `rust class` does. For a plain
    /// class, `self` is the parameter `this`.
    pub(super) takes_self: bool,
    /// Whether it is a constructor: it returns the `rust class` that it is in.
    pub(super) returns_self: bool,
    pub(super) type_params: Vec<String>,
    pub(super) params: Vec<(String, StdTy)>,
    pub(super) return_ty: StdTy,
    pub(super) throws: Throws,
}

/// What one `std_*` crate implements.
#[derive(Debug, Default)]
pub(super) struct StdCrate {
    pub(super) rust_classes: Vec<TypePath>,
    pub(super) traits: BTreeMap<TraitOwner, Vec<RustFn>>,
}

pub(super) struct Plan {
    pub(super) types: BTreeMap<TypePath, TypeDef>,
    pub(super) crates: BTreeMap<String, StdCrate>,
}

pub(super) fn plan(baml: &BcuModule, sap: &BcuModule, reflect: &BcuMeta) -> Plan {
    let mut declared = BTreeMap::new();
    let mut type_deps = BTreeMap::new();
    let baml_types = declare_module_types(LangPackage::Baml, baml, &mut declared, &mut type_deps);
    let sap_types = declare_module_types(LangPackage::Sap, sap, &mut declared, &mut type_deps);
    declare_reflect_types(reflect, &mut declared, &mut type_deps);

    let reachable = collect_reachable_types(
        &declared,
        &type_deps,
        &[(baml, &baml_types), (sap, &sap_types)],
    );

    let mut planner = Planner {
        declared: &declared,
        types: BTreeMap::new(),
        literals: HashMap::new(),
        owned_classes: HashMap::new(),
    };
    planner.define_types(&reachable);
    planner.find_owned_classes(&reachable);
    let mut crates = BTreeMap::new();
    planner.plan_crates_for(LangPackage::Baml, baml, &baml_types, &mut crates);
    planner.plan_crates_for(LangPackage::Sap, sap, &sap_types, &mut crates);
    Plan {
        types: planner.types,
        crates,
    }
}

type Template = TyTemplate<TypePath>;

/// A type of BAML source, before its fields are looked at.
enum Declared {
    Class {
        symbol: String,
        is_rust: bool,
        /// The crate of a `rust class`, if it is in this package.
        crate_name: Option<String>,
        is_panic: bool,
        fields: Option<Vec<(String, Template)>>,
    },
    Enum {
        symbol: String,
        name: String,
        variants: Vec<String>,
    },
}

/// Returns the path of each [`TypeDefId`].
fn declare_module_types(
    lang: LangPackage,
    module: &BcuModule,
    declared: &mut BTreeMap<TypePath, Declared>,
    type_deps: &mut BTreeMap<TypePath, Vec<TypePath>>,
) -> Vec<TypePath> {
    let package = package_symbol(lang);
    let own = module
        .type_defs
        .locals()
        .iter()
        .map(|def| TypePath::in_package(lang, &def.namespace, &def.name));
    let imported = module.type_defs.imports().iter().map(|def| {
        let dep_idx = def
            .0
            .slot()
            .dependency_index()
            .expect("imported type must name a dependency slot");
        let Locator::Prelude(dep_lang) = module.dependencies.entries[dep_idx] else {
            panic!("stdlib module depends on non-prelude package");
        };
        TypePath::in_package(dep_lang, def.0.namespace(), def.0.name())
    });
    let paths: Vec<TypePath> = own.chain(imported).collect();

    for (def, path) in module.type_defs.locals().iter().zip(&paths) {
        let baml_namespace = strings(&def.namespace);
        let declaration = match &def.decl {
            LocalTypeDecl::Class(class) => {
                let mut deps = Vec::new();
                for field in &class.fields {
                    field
                        .template
                        .visit_heads(&mut |id| deps.push(paths[id.as_usize()].clone()));
                }
                if !deps.is_empty() {
                    type_deps.insert(path.clone(), deps);
                }
                Declared::Class {
                    symbol: mangle_class_symbol(&package, &baml_namespace, &path.name),
                    is_rust: class.rust.is_some(),
                    crate_name: class
                        .rust
                        .as_ref()
                        .and_then(|rust| {
                            rust.crate_name
                                .as_deref()
                                .or_else(|| lang.default_rust_crate())
                        })
                        .map(ToOwned::to_owned),
                    is_panic: class.is_panic,
                    fields: (class.rust.is_none() && class.generic_param_count == 0).then(|| {
                        class
                            .fields
                            .iter()
                            .map(|field| {
                                (field.name.to_string(), with_paths(&field.template, &paths))
                            })
                            .collect()
                    }),
                }
            }
            LocalTypeDecl::Enum(def) => Declared::Enum {
                symbol: mangle_enum_symbol(&package, &baml_namespace, &path.name),
                name: path.to_string(),
                variants: def.variants.iter().map(|v| v.name.to_string()).collect(),
            },
            LocalTypeDecl::RecursiveTypeAlias { definition } => {
                let mut deps = Vec::new();
                definition.visit_heads(&mut |id| deps.push(paths[id.as_usize()].clone()));
                if !deps.is_empty() {
                    type_deps.insert(path.clone(), deps);
                }
                continue;
            }
            LocalTypeDecl::Interface(_) => continue,
        };
        declared.insert(path.clone(), declaration);
    }
    paths
}

fn declare_reflect_types(
    reflect: &BcuMeta,
    declared: &mut BTreeMap<TypePath, Declared>,
    type_deps: &mut BTreeMap<TypePath, Vec<TypePath>>,
) {
    let package = package_symbol(LangPackage::Reflect);
    for (namespace, types) in &reflect.rows.types {
        let modules = strings(namespace);
        for (name, exported) in types {
            let path = TypePath::in_reflect(namespace, name);
            let declaration = match exported {
                ExportedType::Class {
                    body,
                    generic_params,
                    is_panic,
                    ..
                } => {
                    if let ExportedClassBody::Fields(fields) = body {
                        let mut deps = Vec::new();
                        for (_, ty, _) in fields {
                            ty.visit_heads(&mut |wire| {
                                deps.push(TypePath::in_reflect(wire.namespace(), wire.name()));
                            });
                        }
                        if !deps.is_empty() {
                            type_deps.insert(path.clone(), deps);
                        }
                    }
                    Declared::Class {
                        symbol: mangle_class_symbol(&package, &modules, name.as_str()),
                        is_rust: body.is_rust_type(),
                        crate_name: None,
                        is_panic: *is_panic,
                        fields: match body {
                            ExportedClassBody::Fields(fields) if generic_params.is_empty() => Some(
                                fields
                                    .iter()
                                    .map(|(field, ty, _)| (field.to_string(), reflect_template(ty)))
                                    .collect(),
                            ),
                            _ => None,
                        },
                    }
                }
                ExportedType::Enum { variants, .. } => Declared::Enum {
                    symbol: mangle_enum_symbol(&package, &modules, name.as_str()),
                    name: TypePath::new(modules.clone(), name).to_string(),
                    variants: strings(variants),
                },
                ExportedType::TypeAlias { resolved, .. } => {
                    let mut deps = Vec::new();
                    resolved.visit_heads(&mut |wire| {
                        deps.push(TypePath::in_reflect(wire.namespace(), wire.name()));
                    });
                    if !deps.is_empty() {
                        type_deps.insert(path, deps);
                    }
                    continue;
                }
                ExportedType::Interface { .. } => continue,
            };
            declared.insert(path, declaration);
        }
    }
}

/// Returns every stdlib type reachable from `std_*` crate `rust class`es,
/// `rust function` signatures (owner class, params, return type, throws type),
/// and panic classes (which populate `Panic`, `AsyncPanic`, and `OwnedPanic`),
/// transitively through class fields, recursive type aliases, unions, generic
/// arguments, and function types.
fn collect_reachable_types(
    declared: &BTreeMap<TypePath, Declared>,
    type_deps: &BTreeMap<TypePath, Vec<TypePath>>,
    modules: &[(&BcuModule, &[TypePath])],
) -> BTreeSet<TypePath> {
    let mut reachable = BTreeSet::new();
    let mut worklist = Vec::new();
    let mut enqueue = |path: TypePath| {
        if reachable.insert(path.clone()) {
            worklist.push(path);
        }
    };

    // Panic classes are always needed for `Panic`, `AsyncPanic`, and `OwnedPanic`,
    // which any `std_*` crate may construct at runtime without listing them in `throws`.
    for (path, decl) in declared {
        if matches!(decl, Declared::Class { is_panic: true, .. }) {
            enqueue(path.clone());
        }
    }

    for &(module, own_types) in modules {
        for path in own_types.iter().take(module.type_defs.local_len()) {
            if let Some(Declared::Class {
                crate_name: Some(crate_name),
                ..
            }) = declared.get(path)
                && crate_name != RUNTIME_CRATE
            {
                enqueue(path.clone());
            }
        }

        for function in module.funcs.locals() {
            let MirFunctionKind::Builtin {
                rust: Some(rust), ..
            } = &function.body.kind
            else {
                continue;
            };
            let (owner_class, class_crate) = match &function.key {
                FuncKey::Free(_) => (None, None),
                FuncKey::Method { class, .. } => {
                    let path = &own_types[class.as_usize()];
                    let class_crate = match declared.get(path) {
                        Some(Declared::Class { crate_name, .. }) => crate_name.as_deref(),
                        _ => None,
                    };
                    (Some(path), class_crate)
                }
                _ => continue,
            };
            let crate_name = rust.crate_name.as_ref().map(Name::as_str).or(class_crate);
            if crate_name == Some(RUNTIME_CRATE) {
                continue;
            }
            if let Some(owner_path) = owner_class {
                enqueue(owner_path.clone());
            }
            if let Some(signature) = &function.body.signature {
                for ty in &signature.param_types {
                    ty.visit_heads(&mut |id| enqueue(own_types[id.as_usize()].clone()));
                }
                signature
                    .return_type
                    .visit_heads(&mut |id| enqueue(own_types[id.as_usize()].clone()));
                signature
                    .throws_type
                    .visit_heads(&mut |id| enqueue(own_types[id.as_usize()].clone()));
            }
        }
    }

    while let Some(path) = worklist.pop() {
        if let Some(deps) = type_deps.get(&path) {
            for dep in deps {
                if reachable.insert(dep.clone()) {
                    worklist.push(dep.clone());
                }
            }
        }
    }

    reachable
}

fn package_symbol(package: LangPackage) -> String {
    mangle_package_id(Some(package), &Digest::default(), None)
}

fn strings(names: &[Name]) -> Vec<String> {
    names.iter().map(ToString::to_string).collect()
}

fn with_paths(template: &TyTemplate<TypeDefId>, paths: &[TypePath]) -> Template {
    template.map_heads(&mut |id: &TypeDefId| paths[id.as_usize()].clone())
}

fn reflect_template(ty: &baml_type::Ty<WireName>) -> Template {
    let ty = RealizedTy::try_from(ty).unwrap_or_else(|_| {
        panic!("a field of a `reflect` class has a type that is not supported here: {ty:?}")
    });
    TyTemplate::from(ty)
        .map_heads(&mut |wire: &WireName| TypePath::in_reflect(wire.namespace(), wire.name()))
}

struct Planner<'a> {
    declared: &'a BTreeMap<TypePath, Declared>,
    types: BTreeMap<TypePath, TypeDef>,
    /// The enum of each set of string literals in a module.
    literals: HashMap<(Vec<String>, BTreeSet<String>), TypePath>,
    owned_classes: HashMap<TypePath, bool>,
}

impl Planner<'_> {
    fn define_types(&mut self, reachable: &BTreeSet<TypePath>) {
        for path in reachable {
            let Some(declaration) = self.declared.get(path) else {
                continue;
            };
            let def = match declaration {
                Declared::Class {
                    symbol,
                    is_rust,
                    is_panic,
                    fields,
                    ..
                } => TypeDef::Class {
                    symbol: symbol.clone(),
                    is_rust: *is_rust,
                    is_panic: *is_panic,
                    fields: fields.as_ref().map(|fields| {
                        fields
                            .iter()
                            .map(|(name, ty)| (name.clone(), self.lower(ty, &path.modules, name)))
                            .collect()
                    }),
                    is_owned: false,
                },
                Declared::Enum {
                    symbol,
                    name,
                    variants,
                } => TypeDef::Enum {
                    symbol: symbol.clone(),
                    name: name.clone(),
                    variants: variants.clone(),
                },
            };
            self.types.insert(path.clone(), def);
        }
    }

    fn find_owned_classes(&mut self, reachable: &BTreeSet<TypePath>) {
        for path in reachable {
            if self.types.contains_key(path) {
                class_is_owned(path, &self.types, &mut self.owned_classes);
            }
        }
        for (path, def) in &mut self.types {
            if let TypeDef::Class { is_owned, .. } = def {
                *is_owned = self.owned_classes[path];
            }
        }
    }

    /// `module` and `hint` name the enum that a union of string literals gets.
    fn lower(&mut self, ty: &Template, module: &[String], hint: &str) -> StdTy {
        let mut inner = |ty: &Template| self.lower(ty, module, hint);
        match ty {
            TyTemplate::Int | TyTemplate::Literal(Literal::Int(_), _) => StdTy::Int,
            TyTemplate::Float | TyTemplate::Literal(Literal::Float(_), _) => StdTy::Float,
            TyTemplate::Bool | TyTemplate::Literal(Literal::Bool(_), _) => StdTy::Bool,
            TyTemplate::Bigint | TyTemplate::Literal(Literal::Bigint(_), _) => StdTy::Bigint,
            TyTemplate::String => StdTy::String,
            TyTemplate::Null => StdTy::Null,
            TyTemplate::Never => StdTy::Never,
            TyTemplate::Uint8Array => StdTy::Bytes,
            TyTemplate::Type => StdTy::Type,
            TyTemplate::Enum(path) | TyTemplate::EnumVariant(path, _) => StdTy::Enum(path.clone()),
            TyTemplate::Class(path, _) => {
                let Declared::Class {
                    symbol, is_rust, ..
                } = &self.declared[path]
                else {
                    panic!("{path} is not a class");
                };
                StdTy::Class {
                    path: path.clone(),
                    symbol: symbol.clone(),
                    is_rust: *is_rust,
                }
            }
            TyTemplate::List(element) => StdTy::List(Box::new(inner(element))),
            TyTemplate::Map { key, value } => {
                StdTy::Map(Box::new(inner(key)), Box::new(inner(value)))
            }
            TyTemplate::Tuple(elements) => StdTy::Tuple(elements.iter().map(inner).collect()),
            TyTemplate::Function { params, ret, .. } => StdTy::Func {
                params: params.iter().map(|param| inner(&param.ty)).collect(),
                ret: Box::new(inner(ret)),
            },
            TyTemplate::Union(_) | TyTemplate::Literal(Literal::String(_), _) => {
                self.lower_union(ty, module, hint)
            }
            TyTemplate::Interface(..)
            | TyTemplate::Future(..)
            | TyTemplate::Resource
            | TyTemplate::PromptAst
            | TyTemplate::TypeAlias(_)
            | TyTemplate::TypeArgRef(_)
            | TyTemplate::AssociatedTypeProjection { .. }
            | TyTemplate::Unknown => StdTy::Any,
        }
    }

    fn lower_union(&mut self, union: &Template, module: &[String], hint: &str) -> StdTy {
        let mut members = Vec::new();
        union_members(union, &mut members);
        let count = members.len();
        members.retain(|member| !matches!(member, TyTemplate::Null));
        let is_optional = members.len() < count;
        if members.is_empty() {
            return StdTy::Null;
        }

        let literals: Option<Vec<&str>> = members
            .iter()
            .map(|member| match member {
                TyTemplate::Literal(Literal::String(literal), _) => Some(literal.as_str()),
                _ => None,
            })
            .collect();
        let ty = match (literals, members.as_slice()) {
            (Some(literals), _) => self.literal_enum(&literals, module, hint),
            (None, [member]) => self.lower(member, module, hint),
            (None, _) => StdTy::Any,
        };
        if is_optional {
            StdTy::Option(Box::new(ty))
        } else {
            ty
        }
    }

    fn literal_enum(&mut self, literals: &[&str], module: &[String], hint: &str) -> StdTy {
        let key = (
            module.to_vec(),
            literals.iter().map(ToString::to_string).collect(),
        );
        if let Some(path) = self.literals.get(&key) {
            return StdTy::Enum(path.clone());
        }
        let path = TypePath {
            modules: module.to_vec(),
            name: to_pascal_case(hint),
        };
        let variants = literals
            .iter()
            .map(|literal| {
                let name = to_pascal_case(&literal.replace('+', "_plus"));
                (name, (*literal).to_owned())
            })
            .collect();
        let previous = self
            .types
            .insert(path.clone(), TypeDef::Literals { variants });
        assert!(
            previous.is_none() && !self.declared.contains_key(&path),
            "the literals {literals:?} need the name {path}, which is taken"
        );
        self.literals.insert(key, path.clone());
        StdTy::Enum(path)
    }

    fn plan_crates_for(
        &mut self,
        lang: LangPackage,
        module: &BcuModule,
        own_types: &[TypePath],
        crates: &mut BTreeMap<String, StdCrate>,
    ) {
        let package = package_symbol(lang);
        let module_prefix: &[&str] = match lang {
            LangPackage::Baml => &[],
            LangPackage::Sap => &[SAP_MODULE],
            other => panic!("unsupported stdlib package in std_crates: {other:?}"),
        };
        // In the order of the source, unlike `declared`.
        for path in own_types.iter().take(module.type_defs.local_len()) {
            if let Some(Declared::Class {
                crate_name: Some(crate_name),
                ..
            }) = self.declared.get(path)
                && crate_name != RUNTIME_CRATE
            {
                let rust_classes = &mut crates.entry(crate_name.clone()).or_default().rust_classes;
                rust_classes.push(path.clone());
            }
        }

        for function in module.funcs.locals() {
            let MirFunctionKind::Builtin {
                rust: Some(rust), ..
            } = &function.body.kind
            else {
                continue;
            };
            if let Some((crate_name, owner, function)) =
                self.plan_function(lang, &package, module_prefix, own_types, function, rust)
            {
                let traits = &mut crates.entry(crate_name).or_default().traits;
                traits.entry(owner).or_default().push(function);
            }
        }
    }

    /// Returns the crate and the trait of the function too, or `None` if it is
    /// part of the runtime.
    fn plan_function(
        &mut self,
        lang: LangPackage,
        package: &str,
        module_prefix: &[&str],
        own_types: &[TypePath],
        function: &LocalFunc,
        rust: &RustFnMeta,
    ) -> Option<(String, TraitOwner, RustFn)> {
        let (owner, baml_namespace, name, class_crate) = match &function.key {
            FuncKey::Free(wire) => {
                let baml_namespace = strings(wire.namespace());
                let mut modules: Vec<String> =
                    module_prefix.iter().map(|s| (*s).to_owned()).collect();
                modules.extend(baml_namespace.iter().cloned());
                let owner = TraitOwner::Namespace(modules);
                (owner, baml_namespace, wire.name().to_string(), None)
            }
            FuncKey::Method { class, name } => {
                let path = &own_types[class.as_usize()];
                let baml_namespace = path.modules[module_prefix.len()..].to_vec();
                let Declared::Class {
                    is_rust,
                    crate_name,
                    ..
                } = &self.declared[path]
                else {
                    panic!("{path} is not a class");
                };
                let owner = TraitOwner::Class {
                    path: path.clone(),
                    is_rust: *is_rust,
                };
                (owner, baml_namespace, name.to_string(), crate_name.clone())
            }
            other => panic!("{other:?} cannot be a `rust function`"),
        };
        let crate_name = rust
            .crate_name
            .as_ref()
            .map(ToString::to_string)
            .or(class_crate)
            .or_else(|| lang.default_rust_crate().map(ToOwned::to_owned))
            .unwrap_or_else(|| panic!("`rust function {name}` does not say which crate it is in"));
        if crate_name == RUNTIME_CRATE {
            return None;
        }
        let signature = function
            .body
            .signature
            .as_ref()
            .unwrap_or_else(|| panic!("`rust function {name}` has no signature"));
        let function = self.plan_signature(
            package,
            &baml_namespace,
            own_types,
            &crate_name,
            &owner,
            name,
            rust,
            signature,
        );
        Some((crate_name, owner, function))
    }

    #[allow(clippy::too_many_arguments)]
    fn plan_signature(
        &mut self,
        package: &str,
        baml_namespace: &[String],
        own_types: &[TypePath],
        crate_name: &str,
        owner: &TraitOwner,
        name: String,
        rust: &RustFnMeta,
        signature: &RuntimeSignature,
    ) -> RustFn {
        let module = owner.modules();
        let (symbol, rust_class) = match owner {
            TraitOwner::Namespace(_) => (mangle_rust_free_fn(package, baml_namespace, &name), None),
            TraitOwner::Class { path, is_rust } => (
                mangle_rust_method(package, baml_namespace, &path.name, &name),
                is_rust.then_some(path),
            ),
        };
        let has_self = signature.param_names.first().is_some_and(|p| p == "self");
        let takes_self = has_self && rust_class.is_some();
        let params: Vec<(String, StdTy)> = signature
            .param_names
            .iter()
            .zip(&signature.param_types)
            .skip(usize::from(takes_self))
            .map(|(param, ty)| {
                let param = if param == "self" { "this" } else { param };
                (
                    param.to_owned(),
                    self.lower_own(own_types, ty, module, param),
                )
            })
            .collect();
        let return_ty = self.lower_own(
            own_types,
            &signature.return_type,
            module,
            &format!("{name}_return"),
        );
        let throws = self.plan_throws(own_types, &name, module, &signature.throws_type);

        let is_owned = |ty: &StdTy| ty.is_owned(&mut |path| self.owned_classes[path]);
        // A `rust class` is a plain Rust value in its own crate.
        let is_owned_here = |ty: &StdTy| {
            ty.is_owned(&mut |path| {
                self.owned_classes[path]
                    || matches!(
                        &self.declared[path],
                        Declared::Class { crate_name: Some(class_crate), .. }
                            if class_crate == crate_name
                    )
            })
        };
        let is_gc = rust.directives.has(RustDirective::ObjectWrites)
            || !signature.type_param_names.is_empty()
            || !params.iter().all(|(_, ty)| is_owned_here(ty))
            || !is_owned_here(&return_ty)
            || !match &throws {
                Throws::Never => true,
                Throws::One(ty) => is_owned(ty),
                Throws::Many { classes, .. } => classes.iter().all(|(_, ty)| is_owned(ty)),
            };
        let is_async = rust.directives.has(RustDirective::Async);
        let abi = RustCallAbi::of(rust, Some(signature), rust_class.is_some(), true);
        let mode = match (is_gc, is_async) {
            (true, true) => CallMode::GcAsync,
            (true, false) => CallMode::GcSync,
            (false, true) => CallMode::OwnedAsync,
            (false, false) if matches!(abi, RustCallAbi::BareScalar { .. }) => CallMode::BareScalar,
            (false, false) => CallMode::OwnedSync,
        };
        let returns_self = !is_gc
            && matches!(
                (&return_ty, rust_class),
                (StdTy::Class { path, .. }, Some(class)) if path == class
            );

        RustFn {
            name,
            symbol,
            mode,
            takes_self,
            returns_self,
            type_params: signature.type_param_names.clone(),
            params,
            return_ty,
            throws,
        }
    }

    fn lower_own(
        &mut self,
        own_types: &[TypePath],
        template: &TyTemplate<TypeDefId>,
        module: &[String],
        hint: &str,
    ) -> StdTy {
        let template = with_paths(template, own_types);
        self.lower(&template, module, hint)
    }

    fn plan_throws(
        &mut self,
        own_types: &[TypePath],
        function: &str,
        module: &[String],
        throws: &TyTemplate<TypeDefId>,
    ) -> Throws {
        let throws = with_paths(throws, own_types);
        let mut members = Vec::new();
        union_members(&throws, &mut members);
        let mut types: Vec<StdTy> = Vec::new();
        for member in members {
            let ty = self.lower(member, module, &format!("{function}_err"));
            if !types.contains(&ty) {
                types.push(ty);
            }
        }
        if types.len() < 2 {
            return types.pop().map_or(Throws::Never, Throws::One);
        }
        Throws::Many {
            enum_name: format!("{}Error", to_pascal_case(function)),
            classes: types
                .into_iter()
                .map(|ty| match &ty {
                    StdTy::Class { path, .. } => (path.name.clone(), ty),
                    _ => panic!("`rust function {function}` throws {ty:?} and other types"),
                })
                .collect(),
        }
    }
}

/// The members of a union and of the unions in it. A type that is not a union is
/// its own only member.
fn union_members<'a>(ty: &'a Template, members: &mut Vec<&'a Template>) {
    match ty {
        TyTemplate::Union(inner) => {
            for member in inner {
                union_members(member, members);
            }
        }
        TyTemplate::Never => {}
        _ => members.push(ty),
    }
}

/// Whether every field of a class can be an owned Rust value. A class that
/// contains itself is not owned, as its struct would have no size.
fn class_is_owned(
    path: &TypePath,
    types: &BTreeMap<TypePath, TypeDef>,
    known: &mut HashMap<TypePath, bool>,
) -> bool {
    if let Some(&is_owned) = known.get(path) {
        return is_owned;
    }
    known.insert(path.clone(), false);
    let is_owned = match &types[path] {
        TypeDef::Class {
            fields: Some(fields),
            ..
        } => fields
            .iter()
            .all(|(_, ty)| ty.is_owned(&mut |path| class_is_owned(path, types, known))),
        _ => false,
    };
    known.insert(path.clone(), is_owned);
    is_owned
}
