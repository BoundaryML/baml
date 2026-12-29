//! Which Rust type stands for each BAML type of a package.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use baml_bcu::{mangle_class_symbol, mangle_enum_symbol};
use baml_type::{
    FunctionParamMode, Literal, Name, QualifiedTypeName, is_synthetic_effect_param,
    substitute_params,
};

use crate::ident::to_pascal_case;

/// Which of the packages in a [`PackageInput`](super::PackageInput) it is. The
/// caller chooses the numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PackageId(pub usize);

/// The name of a type, with the package that declares it.
pub type TypeName = QualifiedTypeName<PackageId>;
pub type PackageInterface = baml_bcu::PackageInterface<TypeName>;
pub(super) type ExportedType = baml_bcu::ExportedType<TypeName>;
pub(super) type ExportedFunction = baml_bcu::ExportedFunction<TypeName>;
type Ty = baml_type::Ty<TypeName>;

/// A package whose types can appear in the generated Rust.
pub struct VisiblePackage<'a> {
    /// The name that the generated Rust has for it, such as `root` or the name
    /// of a dependency. `None` for a dependency's own dependency, which BAML
    /// cannot name either.
    pub module: Option<String>,
    /// The package's part of a symbol name, from `baml_bcu::mangle_package_id`.
    pub symbol_id: String,
    pub interface: &'a PackageInterface,
    /// Whether this is BAML's own package `baml`.
    pub is_baml: bool,
}

/// Where the generated crate has an item, such as `root::oauth::Provider`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct ItemPath {
    pub(super) modules: Vec<String>,
    pub(super) name: String,
}

impl ItemPath {
    /// As BAML writes it, such as `root.oauth.Provider`.
    pub(super) fn dotted(&self) -> String {
        format!("{}.{}", self.modules.join("."), self.name)
    }
}

/// A BAML type as Rust sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RustTy {
    Int,
    Float,
    Bool,
    Null,
    BigInt,
    Str,
    Bytes,
    OsThread,
    Never,
    Json,
    /// Any type that Rust cannot describe. The value can be looked at with
    /// `cast`, and is checked when it goes back to BAML.
    Any,
    Class(ItemPath),
    /// A BAML enum, or the generated enum of a union without objects.
    Enum(ItemPath),
    /// The generated enum of a union with objects.
    Union(ItemPath),
    /// A `rust class`. Its struct can be named if it is the package's own and
    /// `nameable`, and it is a `RustObject` otherwise.
    RustClass {
        path: ItemPath,
        nameable: bool,
    },
    List(Box<RustTy>),
    Map(Box<RustTy>, Box<RustTy>),
    Tuple(Vec<RustTy>),
    Option(Box<RustTy>),
    Func {
        params: Vec<RustTy>,
        ret: Box<RustTy>,
        throws: Box<RustTy>,
    },
}

/// An item of the generated crate.
#[derive(Debug)]
pub(super) enum Item {
    Class(ClassItem),
    Enum(EnumItem),
    Union(UnionItem),
}

#[derive(Debug)]
pub(super) struct ClassItem {
    pub(super) symbol: String,
    pub(super) is_generic: bool,
    pub(super) fields: Vec<(String, RustTy)>,
    /// Whether a plain Rust struct can hold everything the class holds.
    pub(super) is_ownable: bool,
}

#[derive(Debug)]
pub(super) struct EnumItem {
    pub(super) symbol: String,
    pub(super) variants: Vec<String>,
}

/// A union. No two of its variants match the same value.
#[derive(Debug)]
pub(super) struct UnionItem {
    pub(super) variants: Vec<(String, VariantTy)>,
    pub(super) is_ownable: bool,
}

impl UnionItem {
    pub(super) fn can_be_cast_to(&self, types: &Types<'_>) -> bool {
        self.variants.iter().all(|(_, ty)| match ty {
            VariantTy::Value(ty) => ty.can_be_cast_to(types),
            _ => true,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum VariantTy {
    Str(String),
    Int(i64),
    Bool(bool),
    Value(RustTy),
}

/// Where a type is written, which names the enum of a union there.
#[derive(Clone)]
pub(super) struct Place {
    pub(super) modules: Vec<String>,
    pub(super) name: String,
    /// Whether this is a parameter or a result, where the struct of a
    /// `rust class` can be named.
    pub(super) in_signature: bool,
}

impl Place {
    pub(super) fn inner(&self) -> Self {
        Self {
            in_signature: false,
            ..self.clone()
        }
    }
}

/// Finds the Rust type of each BAML type, and collects the items they need.
pub(super) struct Types<'a> {
    own: PackageId,
    packages: &'a HashMap<PackageId, VisiblePackage<'a>>,
    pub(super) items: BTreeMap<ItemPath, Item>,
    /// Classes that were mentioned and whose fields were not looked at yet.
    pending: Vec<(ItemPath, TypeName)>,
    recursive_aliases: HashMap<TypeName, bool>,
    /// The symbol of each Rust class that was mentioned.
    rust_classes: BTreeMap<ItemPath, String>,
    /// Every type that a function or callback throws.
    pub(super) thrown: Vec<RustTy>,
    /// How many parts of the current type were looked at.
    parts: usize,
}

/// A type with more parts than this is `Any`. Aliases that share others can
/// stand for a type of exponential size.
const MAX_PARTS: usize = 1000;

impl<'a> Types<'a> {
    pub(super) fn new(
        own: PackageId,
        packages: &'a HashMap<PackageId, VisiblePackage<'a>>,
    ) -> Self {
        Self {
            own,
            packages,
            items: BTreeMap::new(),
            pending: Vec::new(),
            recursive_aliases: HashMap::new(),
            rust_classes: BTreeMap::new(),
            thrown: Vec::new(),
            parts: 0,
        }
    }

    pub(super) fn own_interface(&self) -> &'a PackageInterface {
        self.packages[&self.own].interface
    }

    /// The path of an item of the package itself.
    pub(super) fn own_path(&self, namespace: &[Name], name: &str) -> ItemPath {
        let module = self.packages[&self.own].module.as_deref();
        item_path(
            module.expect("the package itself has a name"),
            namespace,
            name,
        )
    }

    pub(super) fn own_symbol_id(&self) -> &'a str {
        &self.packages[&self.own].symbol_id
    }

    fn class_symbol(&self, class: &TypeName) -> String {
        let package = &self.packages[class.key()];
        mangle_class_symbol(
            &package.symbol_id,
            &strs(class.namespace()),
            class.name().as_str(),
        )
    }

    pub(super) fn symbol_of_rust_class(&self, path: &ItemPath) -> &str {
        &self.rust_classes[path]
    }

    /// Every Rust class that was mentioned.
    pub(super) fn rust_classes(&self) -> impl Iterator<Item = &ItemPath> {
        self.rust_classes.keys()
    }

    /// Whether the generated crate has an item or a module with this path. Rust
    /// does not allow both.
    pub(super) fn is_taken(&self, path: &ItemPath) -> bool {
        let mut module = path.modules.clone();
        module.push(path.name.clone());
        // What is in the module is sorted right after this.
        let start = ItemPath {
            modules: module,
            name: String::new(),
        };
        let mut inside = self.items.range(&start..);
        self.items.contains_key(path)
            || inside
                .next()
                .is_some_and(|(item, _)| item.modules.starts_with(&start.modules))
    }

    pub(super) fn rust_classes_named(&self, name: &str) -> usize {
        let names = self.rust_classes.keys().map(|path| &path.name);
        names.filter(|other| *other == name).count()
    }

    /// Adds every class and enum that the package declares.
    pub(super) fn add_own_types(&mut self) {
        for (namespace, types) in &self.own_interface().types {
            for (name, ty) in types {
                let head = TypeName::qualified(self.own, namespace.clone(), name.clone());
                match ty {
                    ExportedType::Class { .. } => {
                        self.class(&head, false);
                    }
                    ExportedType::Enum { .. } => {
                        self.baml_enum(&head);
                    }
                    ExportedType::TypeAlias { generic_params, .. } => {
                        if generic_params.is_empty() {
                            let place = self.place(&head);
                            self.lower(&Ty::TypeAlias(head), &place);
                        }
                    }
                    ExportedType::Interface { .. } => {}
                }
            }
        }
    }

    fn place(&self, head: &TypeName) -> Place {
        let path = self.path(head).expect("an own item has a path");
        Place {
            modules: path.modules,
            name: path.name,
            in_signature: false,
        }
    }

    fn path(&self, head: &TypeName) -> Option<ItemPath> {
        let module = self.packages.get(head.key())?.module.as_deref()?;
        Some(item_path(module, head.namespace(), head.name().as_str()))
    }

    fn exported(&self, head: &TypeName) -> Option<&'a ExportedType> {
        let package = self.packages.get(head.key())?;
        package.interface.lookup_type(head.namespace(), head.name())
    }

    fn is_json(&self, alias: &TypeName) -> bool {
        alias.name().as_str() == "json"
            && matches!(alias.namespace().as_slice(), [namespace] if namespace.as_str() == "json")
            && self
                .packages
                .get(alias.key())
                .is_some_and(|package| package.is_baml)
    }

    fn is_os_thread(&self, class: &TypeName) -> bool {
        class.name().as_str() == "OsThread"
            && matches!(class.namespace().as_slice(), [namespace] if namespace.as_str() == "sys")
            && self
                .packages
                .get(class.key())
                .is_some_and(|package| package.is_baml)
    }

    // ── Aliases ──────────────────────────────────────────────────────────────

    /// What an alias stands for. `None` if it contains itself.
    fn alias_body(&mut self, head: &TypeName, args: &[Ty]) -> Option<Ty> {
        if self.is_recursive(head) {
            return None;
        }
        match self.exported(head)? {
            ExportedType::TypeAlias {
                generic_params,
                resolved,
                ..
            } => Some(substitute_params(resolved, generic_params, args)),
            _ => None,
        }
    }

    /// Whether an alias leads back to itself.
    fn is_recursive(&mut self, head: &TypeName) -> bool {
        if let Some(&known) = self.recursive_aliases.get(head) {
            return known;
        }
        let mut seen = HashSet::new();
        let mut next = vec![head.clone()];
        let mut is_recursive = false;
        while let Some(alias) = next.pop() {
            let Some(ExportedType::TypeAlias { resolved, .. }) = self.exported(&alias) else {
                continue;
            };
            for inner in aliases_in(resolved) {
                is_recursive |= inner == *head;
                if !self.is_json(&inner) && seen.insert(inner.clone()) {
                    next.push(inner);
                }
            }
        }
        self.recursive_aliases.insert(head.clone(), is_recursive);
        is_recursive
    }

    // ── Types ────────────────────────────────────────────────────────────────

    pub(super) fn lower(&mut self, ty: &Ty, place: &Place) -> RustTy {
        let is_whole = self.parts == 0;
        self.parts += 1;
        let lowered = if self.parts > MAX_PARTS {
            RustTy::Any
        } else {
            self.lower_part(ty, place)
        };
        if is_whole && std::mem::take(&mut self.parts) > MAX_PARTS {
            return RustTy::Any;
        }
        lowered
    }

    fn lower_part(&mut self, ty: &Ty, place: &Place) -> RustTy {
        match ty {
            Ty::Int => RustTy::Int,
            Ty::Float => RustTy::Float,
            Ty::Bool => RustTy::Bool,
            Ty::Null => RustTy::Null,
            Ty::Bigint => RustTy::BigInt,
            Ty::String => RustTy::Str,
            Ty::Uint8Array => RustTy::Bytes,
            Ty::Never => RustTy::Never,
            Ty::Class(head, _) => self.class(head, place.in_signature),
            Ty::Enum(head) => self.baml_enum(head),
            Ty::ReadOnly(inner) => self.lower_part(inner, place),
            Ty::List(item) => RustTy::List(Box::new(self.lower(item, &place.inner()))),
            Ty::Map { key, value } => {
                let place = place.inner();
                RustTy::Map(
                    Box::new(self.lower(key, &place)),
                    Box::new(self.lower(value, &place)),
                )
            }
            Ty::Tuple(items) if (1..=MAX_TUPLE).contains(&items.len()) => {
                RustTy::Tuple(items.iter().map(|item| self.lower(item, place)).collect())
            }
            Ty::Union(_) | Ty::Literal(..) => self.union(ty, place),
            Ty::TypeAlias(head) if self.is_json(head) => RustTy::Json,
            Ty::TypeAlias(head) => match self.alias_body(head, &[]) {
                // The enum of a union that has a name in BAML gets that name.
                Some(body) => match self.path(head) {
                    Some(path) if is_union(&body) => {
                        let place = Place {
                            modules: path.modules,
                            name: path.name,
                            in_signature: false,
                        };
                        self.lower(&body, &place)
                    }
                    _ => self.lower(&body, place),
                },
                None => RustTy::Any,
            },
            Ty::GenericTypeAlias(head, args) => match self.alias_body(head, args) {
                Some(body) => self.lower(&body, place),
                None => RustTy::Any,
            },
            Ty::Function {
                params,
                ret,
                throws,
            } if params.len() <= MAX_TUPLE
                // Rust has no way to pass an optional parameter, which needs its name.
                && params.iter().all(|param| param.mode == FunctionParamMode::Required) =>
            {
                let place = place.inner();
                RustTy::Func {
                    params: params
                        .iter()
                        .map(|param| self.lower(&param.ty, &place))
                        .collect(),
                    ret: Box::new(self.lower(ret, &place)),
                    throws: Box::new(self.throws(throws, &place)),
                }
            }
            // One variant of an enum would need its own Rust type to be safe.
            Ty::EnumVariant(..)
            | Ty::Tuple(_)
            | Ty::Function { .. }
            | Ty::Interface(..)
            | Ty::Future(..)
            | Ty::Type
            | Ty::Resource
            | Ty::PromptAst
            | Ty::TypeVar(_)
            | Ty::AssociatedTypeProjection { .. }
            | Ty::Unknown
            | Ty::Error => RustTy::Any,
        }
    }

    /// What `throws` is in Rust. `place` names the enum of several errors.
    pub(super) fn throws(&mut self, throws: &Ty, place: &Place) -> RustTy {
        // A callback without `throws` may have a hidden type parameter there.
        if matches!(throws, Ty::TypeVar(param) if is_synthetic_effect_param(param.name())) {
            return RustTy::Never;
        }
        let place = Place {
            name: format!(
                "{}Error",
                place.name.strip_suffix("Return").unwrap_or(&place.name)
            ),
            ..place.inner()
        };
        let ty = self.lower(throws, &place);
        if ty != RustTy::Never && !self.thrown.contains(&ty) {
            self.thrown.push(ty.clone());
        }
        ty
    }

    fn class(&mut self, head: &TypeName, nameable: bool) -> RustTy {
        if self.is_os_thread(head) {
            return RustTy::OsThread;
        }
        let (Some(path), Some(ExportedType::Class { body, .. })) =
            (self.path(head), self.exported(head))
        else {
            return RustTy::Any;
        };
        if body.is_rust_type() {
            let symbol = self.class_symbol(head);
            self.rust_classes.insert(path.clone(), symbol);
            return RustTy::RustClass {
                path,
                nameable: nameable && *head.key() == self.own,
            };
        }
        if !self.items.contains_key(&path) && !self.pending.iter().any(|(p, _)| *p == path) {
            self.pending.push((path.clone(), head.clone()));
        }
        RustTy::Class(path)
    }

    fn baml_enum(&mut self, head: &TypeName) -> RustTy {
        let (Some(path), Some(ExportedType::Enum { variants, .. })) =
            (self.path(head), self.exported(head))
        else {
            return RustTy::Any;
        };
        let symbol = mangle_enum_symbol(
            &self.packages[head.key()].symbol_id,
            &strs(head.namespace()),
            head.name().as_str(),
        );
        self.items.entry(path.clone()).or_insert_with(|| {
            Item::Enum(EnumItem {
                symbol,
                variants: variants.iter().map(ToString::to_string).collect(),
            })
        });
        RustTy::Enum(path)
    }

    // ── Unions ───────────────────────────────────────────────────────────────

    fn union(&mut self, ty: &Ty, place: &Place) -> RustTy {
        // `Level?` uses the enum of `Level`, and does not need another.
        if let Ty::Union(members) = ty
            && let [Ty::Null, alias @ Ty::TypeAlias(_)] | [alias @ Ty::TypeAlias(_), Ty::Null] =
                &**members
        {
            return match self.lower(alias, place) {
                RustTy::Null => RustTy::Null,
                RustTy::Any => RustTy::Any,
                inner @ RustTy::Option(_) => inner,
                inner => RustTy::Option(Box::new(inner)),
            };
        }
        let mut members = Vec::new();
        if !self.flatten(ty, &mut HashSet::new(), &mut members) {
            return RustTy::Any;
        }
        let nullable = members.contains(&Ty::Null);
        // `"low" | string` is just a `string`.
        let has = |ty: &Ty| members.contains(ty);
        let covered = |member: &Ty| match member {
            Ty::Null => true,
            Ty::Literal(Literal::String(_), _) => has(&Ty::String),
            Ty::Literal(Literal::Int(_), _) => has(&Ty::Int),
            Ty::Literal(Literal::Bool(_), _) => has(&Ty::Bool),
            _ => false,
        };
        let members: Vec<&Ty> = members.iter().filter(|member| !covered(member)).collect();
        let inner = match members.as_slice() {
            [] => return RustTy::Null,
            [member] if !matches!(member, Ty::Literal(..)) => self.lower(member, place),
            _ => self.union_enum(&members, place),
        };
        match inner {
            RustTy::Option(_) => inner,
            _ if nullable => RustTy::Option(Box::new(inner)),
            _ => inner,
        }
    }

    /// Lists the members of a union, through aliases. Returns `false` if one
    /// contains itself.
    ///
    /// `seen` has what is listed already. Looking at it again would take
    /// exponential time for aliases that share others.
    fn flatten(&mut self, ty: &Ty, seen: &mut HashSet<Ty>, out: &mut Vec<Ty>) -> bool {
        if !seen.insert(ty.clone()) {
            return true;
        }
        match ty {
            Ty::Union(members) => members.iter().all(|member| self.flatten(member, seen, out)),
            Ty::TypeAlias(head) if !self.is_json(head) => match self.alias_body(head, &[]) {
                Some(body) => self.flatten(&body, seen, out),
                None => false,
            },
            Ty::GenericTypeAlias(head, args) => match self.alias_body(head, args) {
                Some(body) => self.flatten(&body, seen, out),
                None => false,
            },
            Ty::Never => true,
            _ => {
                out.push(ty.clone());
                true
            }
        }
    }

    fn union_enum(&mut self, members: &[&Ty], place: &Place) -> RustTy {
        let mut variants: Vec<(String, VariantTy)> = Vec::new();
        let mut kinds = Vec::new();
        for member in members {
            let variant = match member {
                Ty::Literal(Literal::String(text), _) => VariantTy::Str(text.clone()),
                Ty::Literal(Literal::Int(value), _) => VariantTy::Int(*value),
                Ty::Literal(Literal::Bool(value), _) => VariantTy::Bool(*value),
                // Rust could not stop you from returning another number.
                Ty::Literal(..) => return RustTy::Any,
                _ => VariantTy::Value(self.lower(member, &place.inner())),
            };
            if let VariantTy::Value(ty) = &variant {
                let Some(kind) = Kind::of(ty) else {
                    return RustTy::Any;
                };
                if kinds.contains(&kind) {
                    return RustTy::Any;
                }
                kinds.push(kind);
            }
            variants.push((String::new(), variant));
        }
        name_variants(&mut variants);

        let has_objects = variants
            .iter()
            .any(|(_, variant)| matches!(variant, VariantTy::Value(ty) if ty.has_objects()));
        let path = self.free_path(place, &variants);
        self.items.entry(path.clone()).or_insert_with(|| {
            Item::Union(UnionItem {
                variants,
                is_ownable: false,
            })
        });
        if has_objects {
            RustTy::Union(path)
        } else {
            RustTy::Enum(path)
        }
    }

    /// A name for the enum of the union at `place`: that of the place, or the
    /// next free one if the package declares it or it has another union.
    fn free_path(&self, place: &Place, variants: &[(String, VariantTy)]) -> ItemPath {
        let mut path = ItemPath {
            modules: place.modules.clone(),
            name: place.name.clone(),
        };
        let mut number = 1;
        loop {
            let is_free = match self.items.get(&path) {
                Some(Item::Union(other)) => other.variants == variants,
                Some(_) => false,
                None => !self.is_declared(&path, place),
            };
            if is_free {
                return path;
            }
            number += 1;
            path.name = format!("{}{number}", place.name);
        }
    }

    /// Whether BAML declares something else with this name.
    fn is_declared(&self, path: &ItemPath, place: &Place) -> bool {
        let Some(package) = self
            .packages
            .values()
            .find(|package| package.module.as_deref() == place.modules.first().map(String::as_str))
        else {
            return false;
        };
        let namespace: Vec<Name> = path.modules[1..].iter().map(Name::new).collect();
        package
            .interface
            .lookup_type(&namespace, &Name::new(&path.name))
            .is_some_and(
                |ty| !matches!(ty, ExportedType::TypeAlias { resolved, .. } if is_union(resolved)),
            )
    }

    // ── Classes ──────────────────────────────────────────────────────────────

    /// Looks at the fields of every class that was mentioned, and at which
    /// classes a plain struct can stand for.
    pub(super) fn finish(&mut self) {
        while let Some((path, head)) = self.pending.pop() {
            let Some(ExportedType::Class {
                body,
                generic_params,
                ..
            }) = self.exported(&head)
            else {
                unreachable!("`class` only adds classes");
            };
            let fields = body
                .fields()
                .iter()
                .map(|(name, ty, _)| {
                    let place = Place {
                        modules: path.modules.clone(),
                        name: format!("{}{}", path.name, to_pascal_case(name.as_str())),
                        in_signature: false,
                    };
                    (name.to_string(), self.lower(ty, &place))
                })
                .collect();
            let class = ClassItem {
                symbol: self.class_symbol(&head),
                is_generic: !generic_params.is_empty(),
                fields,
                is_ownable: false,
            };
            self.items.insert(path, Item::Class(class));
        }
        for path in self.ownable_items() {
            match self.items.get_mut(&path) {
                Some(Item::Class(class)) => class.is_ownable = true,
                Some(Item::Union(union)) => union.is_ownable = true,
                _ => {}
            }
        }
    }

    /// The classes and unions that a plain Rust value can hold: nothing inside
    /// is opaque.
    fn ownable_items(&self) -> BTreeSet<ItemPath> {
        let mut ownable: BTreeSet<ItemPath> = self
            .items
            .iter()
            .filter(|(_, item)| !matches!(item, Item::Class(class) if class.is_generic))
            .map(|(path, _)| path.clone())
            .collect();
        loop {
            let opaque: Vec<ItemPath> = ownable
                .iter()
                .filter(|path| {
                    let parts = self.items[*path].parts();
                    !parts
                        .iter()
                        .all(|ty| ty.is_ownable(&|path| ownable.contains(path)))
                })
                .cloned()
                .collect();
            if opaque.is_empty() {
                return ownable;
            }
            for path in &opaque {
                ownable.remove(path);
            }
        }
    }

    /// Whether Rust has a value for an error of this type. If not, Rust can only
    /// pass the error on.
    pub(super) fn is_throwable(&self, ty: &RustTy) -> bool {
        match ty {
            RustTy::Class(path) | RustTy::Union(path) => self.is_item_ownable(path),
            RustTy::Enum(_)
            | RustTy::Str
            | RustTy::Bytes
            | RustTy::Int
            | RustTy::Float
            | RustTy::Bool
            | RustTy::BigInt
            | RustTy::OsThread
            | RustTy::Null => true,
            _ => false,
        }
    }

    fn is_item_ownable(&self, path: &ItemPath) -> bool {
        match self.items.get(path) {
            Some(Item::Class(class)) => class.is_ownable,
            Some(Item::Union(union)) => union.is_ownable,
            _ => false,
        }
    }

    /// Whether a Rust value of `outer` would store one of `inner` in place, so
    /// with no list or map between.
    pub(super) fn stores(&self, outer: &ItemPath, inner: &ItemPath) -> bool {
        let mut seen = HashSet::from([outer]);
        let mut open = vec![outer];
        while let Some(path) = open.pop() {
            if path == inner {
                return true;
            }
            let Some(item) = self.items.get(path) else {
                continue;
            };
            let mut direct = Vec::new();
            for ty in item.parts() {
                ty.direct_items(&mut direct);
            }
            open.extend(direct.into_iter().filter(|next| seen.insert(next)));
        }
        false
    }
}

/// `baml_native_rt` implements its traits for tuples up to this size.
const MAX_TUPLE: usize = 8;

impl UnionItem {
    /// The variants that look different as a `Ref`, a `Handle` and a Rust value.
    pub(super) fn objects(&self) -> impl Iterator<Item = (&str, &RustTy)> {
        self.values().filter(|(_, ty)| ty.has_objects())
    }

    /// The variants that hold something.
    pub(super) fn values(&self) -> impl Iterator<Item = (&str, &RustTy)> {
        self.variants
            .iter()
            .filter_map(|(name, variant)| match variant {
                VariantTy::Value(ty) => Some((name.as_str(), ty)),
                _ => None,
            })
    }
}

impl Item {
    fn parts(&self) -> Vec<&RustTy> {
        match self {
            Self::Class(class) => class.fields.iter().map(|(_, ty)| ty).collect(),
            Self::Enum(_) => Vec::new(),
            Self::Union(union) => union.values().map(|(_, ty)| ty).collect(),
        }
    }
}

impl RustTy {
    /// Whether the Rust type depends on how the value is held: as a `Ref`, as
    /// a `Handle` or as a plain Rust value.
    pub(super) fn has_objects(&self) -> bool {
        match self {
            Self::Class(_)
            | Self::Union(_)
            | Self::List(_)
            | Self::Map(..)
            | Self::Json
            | Self::Any
            | Self::Func { .. } => true,
            Self::Tuple(items) => items.iter().any(Self::has_objects),
            Self::Option(inner) => inner.has_objects(),
            _ => false,
        }
    }

    /// Whether a plain Rust value can hold everything that this type allows.
    pub(super) fn is_held_by_rust(&self, types: &Types<'_>) -> bool {
        self.is_ownable(&|path| types.is_item_ownable(path))
    }

    fn is_ownable(&self, item: &impl Fn(&ItemPath) -> bool) -> bool {
        match self {
            Self::Class(path) | Self::Union(path) => item(path),
            Self::List(inner) | Self::Option(inner) => inner.is_ownable(item),
            Self::Map(key, value) => key.is_ownable(item) && value.is_ownable(item),
            Self::Tuple(items) => items.iter().all(|ty| ty.is_ownable(item)),
            Self::Any | Self::Func { .. } | Self::Never => false,
            _ => true,
        }
    }

    /// Whether looking at a value is enough to know that it has this type. A
    /// list does not say cheaply what is in it, and Rust could add a wrong item.
    pub(super) fn can_be_cast_to(&self, types: &Types<'_>) -> bool {
        match self {
            Self::List(_) | Self::Map(..) | Self::Tuple(_) => false,
            Self::Enum(path) | Self::Union(path) => match types.items.get(path) {
                Some(Item::Union(union)) => union.can_be_cast_to(types),
                _ => true,
            },
            _ => true,
        }
    }

    /// The items whose Rust value is stored inside a value of this type.
    fn direct_items<'t>(&'t self, out: &mut Vec<&'t ItemPath>) {
        match self {
            Self::Class(path) | Self::Union(path) => out.push(path),
            Self::Option(inner) => inner.direct_items(out),
            Self::Tuple(items) => items.iter().for_each(|item| item.direct_items(out)),
            _ => {}
        }
    }
}

/// What tells the members of a union apart at run time.
#[derive(PartialEq, Eq)]
enum Kind {
    Int,
    Float,
    Bool,
    Str,
    Bytes,
    BigInt,
    OsThread,
    List,
    Map,
    Tuple(usize),
    Item(ItemPath),
}

impl Kind {
    /// `None` for a type that can look like any other one.
    fn of(ty: &RustTy) -> Option<Self> {
        Some(match ty {
            RustTy::Int => Self::Int,
            RustTy::Float => Self::Float,
            RustTy::Bool => Self::Bool,
            RustTy::Str => Self::Str,
            RustTy::Bytes => Self::Bytes,
            RustTy::BigInt => Self::BigInt,
            RustTy::OsThread => Self::OsThread,
            RustTy::List(_) => Self::List,
            RustTy::Map(..) => Self::Map,
            RustTy::Tuple(items) => Self::Tuple(items.len()),
            RustTy::Class(path) | RustTy::Enum(path) | RustTy::RustClass { path, .. } => {
                Self::Item(path.clone())
            }
            _ => return None,
        })
    }
}

/// Names each variant after its type or value, with a number on a repetition.
fn name_variants(variants: &mut [(String, VariantTy)]) {
    let mut used = HashSet::new();
    for (name, variant) in variants {
        let base = match variant {
            VariantTy::Str(text) => literal_name(text),
            VariantTy::Int(value) if *value < 0 => format!("Minus{}", value.unsigned_abs()),
            VariantTy::Int(value) => format!("N{value}"),
            VariantTy::Bool(true) => "True".into(),
            VariantTy::Bool(false) => "False".into(),
            VariantTy::Value(ty) => type_name(ty),
        };
        name.clone_from(&base);
        let mut number = 1;
        while !used.insert(name.clone()) {
            number += 1;
            *name = format!("{base}{number}");
        }
    }
}

fn type_name(ty: &RustTy) -> String {
    match ty {
        RustTy::Int => "Int".into(),
        RustTy::Float => "Float".into(),
        RustTy::Bool => "Bool".into(),
        RustTy::Str => "String".into(),
        RustTy::Bytes => "Bytes".into(),
        RustTy::BigInt => "BigInt".into(),
        RustTy::OsThread => "OsThread".into(),
        RustTy::List(_) => "List".into(),
        RustTy::Map(..) => "Map".into(),
        RustTy::Tuple(_) => "Tuple".into(),
        RustTy::Class(path) | RustTy::Enum(path) | RustTy::RustClass { path, .. } => {
            to_pascal_case(&path.name)
        }
        _ => unreachable!("`Kind::of` refuses other types"),
    }
}

/// `tar.gz` becomes `TarGz`. Symbols that often stand alone get a name.
fn literal_name(text: &str) -> String {
    if text.is_empty() {
        return "Empty".into();
    }
    let spelled: String = text
        .chars()
        .map(|ch| match ch {
            '+' => "_plus_".into(),
            '*' => "_star_".into(),
            '/' => "_slash_".into(),
            ch if ch.is_ascii_alphanumeric() => ch.to_string(),
            _ => "_".into(),
        })
        .collect();
    to_pascal_case(&spelled)
}

/// Whether a type alias with this body names a union that Rust has an enum for.
fn is_union(body: &Ty) -> bool {
    match body {
        Ty::Literal(..) => true,
        Ty::Union(members) => members.iter().filter(|member| !member.is_null()).count() > 1,
        _ => false,
    }
}

/// The aliases that a type mentions.
fn aliases_in(ty: &Ty) -> Vec<TypeName> {
    let mut aliases = Vec::new();
    visit_aliases(ty, &mut aliases);
    aliases
}

fn visit_aliases(ty: &Ty, out: &mut Vec<TypeName>) {
    if let Ty::TypeAlias(head) | Ty::GenericTypeAlias(head, _) = ty {
        out.push(head.clone());
    }
    ty.visit_children(&mut |child| visit_aliases(child, out));
}

fn item_path(module: &str, namespace: &[Name], name: &str) -> ItemPath {
    let namespace = namespace.iter().map(ToString::to_string);
    ItemPath {
        modules: std::iter::once(module.to_string())
            .chain(namespace)
            .collect(),
        name: name.to_string(),
    }
}

fn strs(names: &[Name]) -> Vec<&str> {
    names.iter().map(Name::as_str).collect()
}
