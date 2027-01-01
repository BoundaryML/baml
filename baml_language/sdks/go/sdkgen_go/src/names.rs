use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fmt,
};

use baml_base::ConcreteMediaKind;
use baml_sdkgen_types::{ClassCrossing, Name, Symbol, SymbolPool};

use crate::{
    packages::GoPackages,
    rendering::{ReferenceWrapperMethod, is_protected_go_identifier},
    types::{
        GoCallbackReturn, GoCallbackThrows, GoFunctionKey, GoFunctionParamMode, GoLiteral,
        GoTupleKey, GoTy, GoTypeProjection, GoUnionKey,
    },
};

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct BamlFqn {
    symbol: Name,
    members: Vec<baml_base::Name>,
}

impl BamlFqn {
    pub(crate) fn symbol(symbol: &Name) -> Self {
        Self {
            symbol: symbol.clone(),
            members: Vec::new(),
        }
    }

    pub(crate) fn member(&self, member: &baml_base::Name) -> Self {
        let mut result = self.clone();
        result.members.push(member.clone());
        result
    }

    fn parent(&self) -> Option<Self> {
        let mut result = self.clone();
        result.members.pop()?;
        Some(result)
    }

    fn leaf(&self) -> &baml_base::Name {
        self.members.last().unwrap_or(self.symbol.name())
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum GoNameKind {
    Function,
    Method,
    MethodHelper,
    FunctionOptionType,
    MethodOptionType,
    FunctionOptionSetter,
    MethodOptionSetter,
    Class,
    ClassConstructor,
    InterfaceToken,
    InterfaceView,
    InterfaceAsMethod,
    Enum,
    EnumVariant,
    TypeAlias,
    ClassTypeParameter,
    CallableTypeParameter,
    HelperTypeParameter,
    Parameter,
    Field,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum GoVisibility {
    Exported,
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum BamlWireName {
    Symbol(Name),
    Method {
        owner: Name,
        method: baml_base::Name,
    },
    Key(baml_base::Name),
    StructuralUnion,
    StructuralTuple,
    StructuralCallback,
}

impl fmt::Display for BamlWireName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Symbol(name) => write!(f, "{name}"),
            Self::Method { owner, method } => write!(f, "{owner}.{method}"),
            Self::Key(name) => write!(f, "{name}"),
            Self::StructuralUnion => f.write_str("<structural union>"),
            Self::StructuralTuple => f.write_str("<structural tuple>"),
            Self::StructuralCallback => f.write_str("<structural callback>"),
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct GoPackageName(Box<str>);

impl GoPackageName {
    pub(crate) fn new(value: &str) -> Self {
        assert!(is_go_identifier(value), "invalid Go package name: {value}");
        assert!(
            !is_go_keyword(value),
            "Go package name is a keyword: {value}"
        );
        Self(value.into())
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
struct GoIdent {
    package: GoPackageName,
    name: Box<str>,
}

impl GoIdent {
    fn new(package: GoPackageName, value: String) -> Self {
        assert!(
            is_go_identifier(&value),
            "invalid projected Go name: {value}"
        );
        assert!(
            !is_go_keyword(&value),
            "Go keyword escaped too late: {value}"
        );
        Self {
            package,
            name: value.into_boxed_str(),
        }
    }

    fn with_suffix(&self, suffix: &str) -> Self {
        Self::new(self.package.clone(), format!("{}_{suffix}", self.name))
    }

    fn with_trailing_underscore(&self) -> Self {
        Self::new(self.package.clone(), format!("{}{}", self.name, '_'))
    }
}

pub(crate) struct GoIdentifier<'a> {
    identifier: &'a GoIdent,
    current_package: &'a GoPackageName,
}

impl fmt::Display for GoIdentifier<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.identifier.package == *self.current_package {
            f.write_str(&self.identifier.name)
        } else {
            write!(
                f,
                "{}.{}",
                self.identifier.package.as_str(),
                self.identifier.name
            )
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct GoName {
    canonical: GoIdent,
    wire: BamlWireName,
}

impl GoName {
    pub(crate) fn base(&self) -> &str {
        &self.canonical.name
    }

    pub(crate) fn identifier<'a>(&'a self, current_package: &'a GoPackageName) -> GoIdentifier<'a> {
        GoIdentifier {
            identifier: &self.canonical,
            current_package,
        }
    }

    pub(crate) fn wire(&self) -> &BamlWireName {
        &self.wire
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
struct NameRequest {
    fqn: BamlFqn,
    kind: GoNameKind,
    visibility: GoVisibility,
}

impl NameRequest {
    fn new(fqn: BamlFqn, kind: GoNameKind, visibility: GoVisibility) -> Self {
        Self {
            fqn,
            kind,
            visibility,
        }
    }

    fn scope(&self) -> NameScope {
        match self.kind {
            GoNameKind::Function
            | GoNameKind::MethodHelper
            | GoNameKind::FunctionOptionType
            | GoNameKind::FunctionOptionSetter
            | GoNameKind::MethodOptionType
            | GoNameKind::MethodOptionSetter
            | GoNameKind::Class
            | GoNameKind::ClassConstructor
            | GoNameKind::InterfaceToken
            | GoNameKind::InterfaceView
            | GoNameKind::Enum
            | GoNameKind::EnumVariant
            | GoNameKind::TypeAlias => NameScope::Package(self.fqn.symbol.package().clone()),
            GoNameKind::Method | GoNameKind::InterfaceAsMethod => NameScope::Class(
                self.fqn
                    .parent()
                    .expect("method FQN must include its owning class"),
            ),
            GoNameKind::Parameter
            | GoNameKind::CallableTypeParameter
            | GoNameKind::HelperTypeParameter => NameScope::Function(
                self.fqn
                    .parent()
                    .expect("parameter FQN must include its owner"),
            ),
            GoNameKind::Field | GoNameKind::ClassTypeParameter => NameScope::Class(
                self.fqn
                    .parent()
                    .expect("field FQN must include its owning class"),
            ),
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum NameScope {
    Package(baml_base::Name),
    Function(BamlFqn),
    Class(BamlFqn),
}

impl NameScope {
    /// `wrapper_method` is set for an instance method of an opaque class,
    /// which renders on a reference wrapper whose own methods it must not take.
    fn escape_reserved(
        &self,
        mut candidate: GoIdent,
        generated_package_aliases: &BTreeSet<String>,
        wrapper_method: bool,
    ) -> GoIdent {
        while (matches!(self, Self::Function(_))
            && (is_protected_go_identifier(candidate.name.as_ref())
                || generated_package_aliases.contains(candidate.name.as_ref())))
            || (matches!(self, Self::Class(_))
                && is_protected_go_identifier(candidate.name.as_ref()))
            || (wrapper_method
                && ReferenceWrapperMethod::ALL
                    .iter()
                    .any(|method| method.as_str() == candidate.name.as_ref()))
            || (matches!(self, Self::Package(name) if name.as_str() == "user")
                && matches!(
                    candidate.name.as_ref(),
                    "BamlOptions"
                        | "WithOptions"
                        | "CallOption"
                        | "Invoke"
                        | "Target"
                        | "Arguments"
                        | "TypeBindings"
                        | "Value"
                        | "NamedTarget"
                        | "FunctionTarget"
                ))
        {
            candidate = candidate.with_trailing_underscore();
        }
        candidate
    }
}

struct GoScope {
    used: HashSet<GoIdent>,
}

impl GoScope {
    fn new() -> Self {
        Self {
            used: HashSet::new(),
        }
    }

    fn allocate(&mut self, candidate: GoIdent, request: &NameRequest) -> GoIdent {
        if self.used.insert(candidate.clone()) {
            return candidate;
        }

        let hashed = candidate.with_suffix(&short_hash(request));
        if self.used.insert(hashed.clone()) {
            return hashed;
        }

        for suffix in 2.. {
            let numbered = hashed.with_suffix(&suffix.to_string());
            if self.used.insert(numbered.clone()) {
                return numbered;
            }
        }
        unreachable!()
    }
}

pub(crate) struct GoNames {
    allocations: HashMap<NameRequest, GoName>,
    unions: BTreeMap<(baml_base::Name, GoUnionKey), GoUnionNames>,
    alias_constructors: BTreeMap<(Name, GoTy), GoName>,
    tuples: BTreeMap<(baml_base::Name, GoTupleKey), GoName>,
    callback_options: BTreeMap<(baml_base::Name, GoFunctionKey), GoCallbackOptionNames>,
}

pub(crate) struct GoCallbackOptionNames {
    type_name: GoName,
    fields: BTreeMap<baml_base::Name, GoName>,
}

impl GoCallbackOptionNames {
    pub(crate) fn type_name(&self) -> &GoName {
        &self.type_name
    }

    pub(crate) fn field(&self, name: &baml_base::Name) -> &GoName {
        &self.fields[name]
    }
}

pub(crate) struct GoUnionNames {
    type_name: GoName,
    variant_name: GoName,
    kind_name: GoName,
    arms: BTreeMap<GoTy, GoUnionArmNames>,
}

pub(crate) struct GoUnionArmNames {
    wrapper: GoName,
    constructor: GoName,
    kind_constant: GoName,
    #[allow(dead_code)]
    as_method: GoName,
}

impl GoUnionNames {
    pub(crate) fn type_name(&self) -> &GoName {
        &self.type_name
    }

    pub(crate) fn arm(&self, ty: &GoTy) -> &GoUnionArmNames {
        &self.arms[ty]
    }
}

impl GoUnionArmNames {
    pub(crate) fn wrapper(&self) -> &GoName {
        &self.wrapper
    }

    pub(crate) fn constructor(&self) -> &GoName {
        &self.constructor
    }
}

impl GoNames {
    /// Build one name table for every generated package. All declarations
    /// reserve names even when their codegen feature has not been implemented.
    pub(crate) fn for_pool(
        pool: &SymbolPool,
        packages: &GoPackages,
        projection: &GoTypeProjection<'_>,
        interface_tokens: &BTreeSet<Name>,
    ) -> Self {
        let mut requests = Vec::new();
        let mut wire_overrides = HashMap::new();
        let mut explicit_overrides: HashMap<NameRequest, String> = HashMap::new();
        for (name, symbol) in pool {
            let fqn = BamlFqn::symbol(name);
            let kind = match symbol {
                Symbol::Function(_) => GoNameKind::Function,
                Symbol::Class(_) => GoNameKind::Class,
                Symbol::Enum(_) => GoNameKind::Enum,
                Symbol::TypeAlias(_) => GoNameKind::TypeAlias,
                Symbol::Interface(interface) => {
                    requests.push(NameRequest::new(
                        fqn.clone(),
                        GoNameKind::InterfaceToken,
                        GoVisibility::Exported,
                    ));
                    requests.push(NameRequest::new(
                        fqn.clone(),
                        GoNameKind::InterfaceView,
                        GoVisibility::Exported,
                    ));
                    requests.extend(crate::projections::view_params(interface).iter().map(
                        |parameter| {
                            NameRequest::new(
                                fqn.member(parameter),
                                GoNameKind::ClassTypeParameter,
                                GoVisibility::Exported,
                            )
                        },
                    ));
                    requests.extend(interface.fields.iter().map(|field| {
                        NameRequest::new(
                            fqn.member(&field.name),
                            GoNameKind::Field,
                            GoVisibility::Exported,
                        )
                    }));
                    for method in &interface.methods {
                        let method_fqn = fqn.member(&method.function.name);
                        requests.push(NameRequest::new(
                            method_fqn.clone(),
                            GoNameKind::Method,
                            GoVisibility::Exported,
                        ));
                        requests.extend(method.function.arguments.iter().map(|argument| {
                            NameRequest::new(
                                method_fqn.member(&argument.name),
                                GoNameKind::Parameter,
                                GoVisibility::Exported,
                            )
                        }));
                    }
                    continue;
                }
            };
            let sym_req = NameRequest::new(fqn.clone(), kind, GoVisibility::Exported);
            match symbol {
                Symbol::Class(c) => {
                    if let Some(explicit) = &c.explicit_name {
                        explicit_overrides.insert(sym_req.clone(), explicit.clone());
                    }
                }
                Symbol::Enum(e) => {
                    if let Some(explicit) = &e.explicit_name {
                        explicit_overrides.insert(sym_req.clone(), explicit.clone());
                    }
                }
                Symbol::Function(f) => {
                    if let Some(explicit) = &f.explicit_name {
                        explicit_overrides.insert(sym_req.clone(), explicit.clone());
                    }
                }
                _ => {}
            }
            requests.push(sym_req);

            if let Symbol::Function(function) = symbol {
                requests.extend(
                    function
                        .generic_params
                        .iter()
                        .chain(&crate::projections::projection_params(function, pool))
                        .map(|parameter| {
                            NameRequest::new(
                                fqn.member(parameter),
                                GoNameKind::CallableTypeParameter,
                                GoVisibility::Exported,
                            )
                        }),
                );
                if function
                    .arguments
                    .iter()
                    .any(|argument| argument.default.is_some())
                    || !function.generic_params.is_empty()
                {
                    requests.push(NameRequest::new(
                        fqn.clone(),
                        GoNameKind::FunctionOptionType,
                        GoVisibility::Exported,
                    ));
                }
                requests.extend(function.arguments.iter().map(|argument| {
                    NameRequest::new(
                        fqn.member(&argument.name),
                        GoNameKind::Parameter,
                        GoVisibility::Exported,
                    )
                }));
                requests.extend(
                    function
                        .arguments
                        .iter()
                        .filter(|argument| argument.default.is_some())
                        .map(|argument| {
                            NameRequest::new(
                                fqn.member(&argument.name),
                                GoNameKind::FunctionOptionSetter,
                                GoVisibility::Exported,
                            )
                        }),
                );
            }
            if let Symbol::Class(class) = symbol {
                if class.crossing == ClassCrossing::Fields && class.constructible {
                    let ctor_req = NameRequest::new(
                        fqn.clone(),
                        GoNameKind::ClassConstructor,
                        GoVisibility::Exported,
                    );
                    if let Some(explicit) = &class.explicit_name {
                        explicit_overrides.insert(ctor_req.clone(), format!("New{explicit}"));
                    }
                    requests.push(ctor_req);
                }
                requests.extend(class.generic_params.iter().map(|parameter| {
                    NameRequest::new(
                        fqn.member(parameter),
                        GoNameKind::ClassTypeParameter,
                        GoVisibility::Exported,
                    )
                }));
                for property in &class.properties {
                    let field_req = NameRequest::new(
                        fqn.member(&property.name),
                        GoNameKind::Field,
                        GoVisibility::Exported,
                    );
                    if let Some(explicit) = &property.explicit_name {
                        explicit_overrides.insert(field_req.clone(), explicit.clone());
                    }
                    requests.push(field_req);
                }
                for (method, is_static) in class
                    .static_methods
                    .iter()
                    .map(|method| (method, true))
                    .chain(class.instance_methods.iter().map(|method| (method, false)))
                {
                    let method_fqn = fqn.member(&method.name);
                    if is_static || !method.generic_params.is_empty() {
                        let helper_req = NameRequest::new(
                            method_fqn.clone(),
                            GoNameKind::MethodHelper,
                            GoVisibility::Exported,
                        );
                        if let Some(explicit) = &method.explicit_name {
                            explicit_overrides.insert(helper_req.clone(), explicit.clone());
                        }
                        requests.push(helper_req);
                        requests.extend(
                            class
                                .generic_params
                                .iter()
                                .filter(|parameter| {
                                    !is_static
                                        || crate::method_references_type_var(
                                            method, parameter, projection,
                                        )
                                })
                                .chain(&method.generic_params)
                                .map(|parameter| {
                                    NameRequest::new(
                                        method_fqn.member(parameter),
                                        GoNameKind::HelperTypeParameter,
                                        GoVisibility::Exported,
                                    )
                                }),
                        );
                    }
                    if !is_static {
                        let method_req = NameRequest::new(
                            method_fqn.clone(),
                            GoNameKind::Method,
                            GoVisibility::Exported,
                        );
                        if let Some(explicit) = &method.explicit_name {
                            explicit_overrides.insert(method_req.clone(), explicit.clone());
                        }
                        requests.push(method_req);
                    }
                    if method
                        .arguments
                        .iter()
                        .any(|argument| argument.default.is_some())
                        || !class.generic_params.is_empty()
                        || !method.generic_params.is_empty()
                    {
                        requests.push(NameRequest::new(
                            method_fqn.clone(),
                            GoNameKind::MethodOptionType,
                            GoVisibility::Exported,
                        ));
                    }
                    requests.extend(method.arguments.iter().map(|argument| {
                        NameRequest::new(
                            method_fqn.member(&argument.name),
                            GoNameKind::Parameter,
                            GoVisibility::Exported,
                        )
                    }));
                    requests.extend(
                        method
                            .arguments
                            .iter()
                            .filter(|argument| argument.default.is_some())
                            .map(|argument| {
                                NameRequest::new(
                                    method_fqn.member(&argument.name),
                                    GoNameKind::MethodOptionSetter,
                                    GoVisibility::Exported,
                                )
                            }),
                    );
                }
            }
            if let Symbol::Enum(enum_) = symbol {
                for variant in &enum_.variants {
                    let request = NameRequest::new(
                        fqn.member(&variant.name),
                        GoNameKind::EnumVariant,
                        GoVisibility::Exported,
                    );
                    wire_overrides.insert(
                        request.clone(),
                        BamlWireName::Key(baml_base::Name::new(&variant.value)),
                    );
                    if let Some(explicit) = &variant.explicit_name {
                        explicit_overrides.insert(request.clone(), explicit.clone());
                    }
                    requests.push(request);
                }
            }
        }
        for name in interface_tokens {
            if !matches!(pool.get(name), Some(Symbol::Interface(_))) {
                requests.push(NameRequest::new(
                    BamlFqn::symbol(name),
                    GoNameKind::InterfaceToken,
                    GoVisibility::Exported,
                ));
            }
        }
        for implementation in crate::projections::class_implementations(pool) {
            let Some(Symbol::Class(class)) = pool.get(implementation.class_name) else {
                continue;
            };
            let class_fqn = BamlFqn::symbol(implementation.class_name);
            let as_fqn = class_fqn.member(&implementation.as_member);
            requests.push(NameRequest::new(
                as_fqn.clone(),
                GoNameKind::InterfaceAsMethod,
                GoVisibility::Exported,
            ));
            for method in &implementation.implementation.methods {
                let helper_fqn = as_fqn.member(&method.function.name);
                requests.push(NameRequest::new(
                    helper_fqn.clone(),
                    GoNameKind::MethodHelper,
                    GoVisibility::Exported,
                ));
                requests.extend(
                    class
                        .generic_params
                        .iter()
                        .chain(&method.function.generic_params)
                        .map(|parameter| {
                            NameRequest::new(
                                helper_fqn.member(parameter),
                                GoNameKind::HelperTypeParameter,
                                GoVisibility::Exported,
                            )
                        }),
                );
                requests.extend(method.function.arguments.iter().map(|argument| {
                    NameRequest::new(
                        helper_fqn.member(&argument.name),
                        GoNameKind::Parameter,
                        GoVisibility::Exported,
                    )
                }));
                if method.is_instance && method.access == baml_sdkgen_types::MethodAccess::Plain {
                    requests.push(NameRequest::new(
                        class_fqn.member(&method.function.name),
                        GoNameKind::Method,
                        GoVisibility::Exported,
                    ));
                }
            }
        }
        let generated_package_aliases = packages
            .iter()
            .map(|package| package.go_name().as_str().to_string())
            .collect();
        // The class that crosses as a prompt is the runtime's `Prompt`, so it
        // keeps its own name even where another declaration's collides.
        let canonical_classes = pool
            .iter()
            .filter_map(|(name, symbol)| match symbol {
                Symbol::Class(class) if class.crossing == ClassCrossing::Prompt => {
                    Some(BamlFqn::symbol(name))
                }
                Symbol::Class(_)
                | Symbol::Enum(_)
                | Symbol::Function(_)
                | Symbol::TypeAlias(_)
                | Symbol::Interface(_) => None,
            })
            .collect();
        let reference_classes = pool
            .iter()
            .filter_map(|(name, symbol)| match symbol {
                Symbol::Class(class) if class.crossing == ClassCrossing::Opaque => {
                    Some(BamlFqn::symbol(name))
                }
                Symbol::Class(_)
                | Symbol::Enum(_)
                | Symbol::Function(_)
                | Symbol::TypeAlias(_)
                | Symbol::Interface(_) => None,
            })
            .collect();
        let mut names = Self::allocate(
            requests,
            |request| packages.get(request.fqn.symbol.package()).go_name().clone(),
            &generated_package_aliases,
            &wire_overrides,
            &explicit_overrides,
            &canonical_classes,
            &reference_classes,
        );
        names.allocate_unions(packages, projection);
        names.allocate_alias_constructors(pool, packages, projection);
        names.allocate_tuples(packages, projection);
        names.allocate_callback_options(packages, projection);
        names
    }

    pub(crate) fn alias_constructor(&self, alias: &Name, member: &GoTy) -> &GoName {
        self.alias_constructors
            .get(&(alias.clone(), member.clone()))
            .unwrap_or_else(|| panic!("alias constructor not allocated for {alias} / {member:?}"))
    }

    pub(crate) fn project(
        &self,
        fqn: &BamlFqn,
        kind: GoNameKind,
        visibility: GoVisibility,
    ) -> &GoName {
        let request = NameRequest::new(fqn.clone(), kind, visibility);
        self.allocations.get(&request).unwrap_or_else(|| {
            panic!("name request was not registered during allocation: {request:?}")
        })
    }

    pub(crate) fn try_project(
        &self,
        fqn: &BamlFqn,
        kind: GoNameKind,
        visibility: GoVisibility,
    ) -> Option<&GoName> {
        self.allocations
            .get(&NameRequest::new(fqn.clone(), kind, visibility))
    }

    pub(crate) fn union(&self, package: &baml_base::Name, key: &GoUnionKey) -> &GoUnionNames {
        self.unions
            .get(&(package.clone(), key.clone()))
            .expect("typed union name was not registered during allocation")
    }

    pub(crate) fn callback_options(
        &self,
        package: &baml_base::Name,
        key: &GoFunctionKey,
    ) -> &GoCallbackOptionNames {
        self.callback_options
            .get(&(package.clone(), key.clone()))
            .expect("callback option names were not registered during allocation")
    }

    /// Returns every package-level Go identifier allocated in `package`
    /// (functions, classes, constructors, enums, enum variant constants,
    /// type aliases, option types/setters, unions, alias constructors, tuples,
    /// and callback option structs).
    pub(crate) fn package_declarations(
        &self,
        package: &baml_base::Name,
        go_package: &GoPackageName,
    ) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for (req, name) in &self.allocations {
            if matches!(&req.scope(), NameScope::Package(pkg) if pkg == package) {
                out.insert(name.identifier(go_package).to_string());
            }
        }
        for ((pkg, _), union) in &self.unions {
            if pkg == package {
                out.insert(union.type_name.identifier(go_package).to_string());
                for arm in union.arms.values() {
                    out.insert(arm.wrapper.identifier(go_package).to_string());
                    out.insert(arm.constructor.identifier(go_package).to_string());
                }
            }
        }
        for ((alias, _), name) in &self.alias_constructors {
            if alias.package() == package {
                out.insert(name.identifier(go_package).to_string());
            }
        }
        for ((pkg, _), name) in &self.tuples {
            if pkg == package {
                out.insert(name.identifier(go_package).to_string());
            }
        }
        for ((pkg, _), opts) in &self.callback_options {
            if pkg == package {
                out.insert(opts.type_name.identifier(go_package).to_string());
            }
        }
        out
    }

    #[cfg(test)]
    fn new(package: &GoPackageName, requests: Vec<NameRequest>) -> Self {
        Self::allocate(
            requests,
            |_| package.clone(),
            &BTreeSet::default(),
            &HashMap::new(),
            &HashMap::new(),
            &BTreeSet::default(),
            &BTreeSet::default(),
        )
    }

    #[cfg(test)]
    fn new_with_wire_overrides(
        package: &GoPackageName,
        requests: Vec<NameRequest>,
        wire_overrides: &HashMap<NameRequest, BamlWireName>,
    ) -> Self {
        Self::allocate(
            requests,
            |_| package.clone(),
            &BTreeSet::default(),
            wire_overrides,
            &HashMap::new(),
            &BTreeSet::default(),
            &BTreeSet::default(),
        )
    }

    fn allocate(
        requests: Vec<NameRequest>,
        package_for: impl Fn(&NameRequest) -> GoPackageName,
        generated_package_aliases: &BTreeSet<String>,
        wire_overrides: &HashMap<NameRequest, BamlWireName>,
        explicit_overrides: &HashMap<NameRequest, String>,
        canonical_classes: &BTreeSet<BamlFqn>,
        reference_classes: &BTreeSet<BamlFqn>,
    ) -> Self {
        let mut groups = BTreeMap::<NameScope, BTreeMap<GoIdent, Vec<NameRequest>>>::new();
        for request in requests {
            let scope = request.scope();
            let wrapper_method = matches!(request.kind, GoNameKind::Method)
                && matches!(&scope, NameScope::Class(class) if reference_classes.contains(class));
            let projected = match explicit_overrides.get(&request) {
                Some(explicit) => GoIdent {
                    package: package_for(&request),
                    name: explicit.as_str().into(),
                },
                None => project_base(package_for(&request), &request),
            };
            let base = scope.escape_reserved(projected, generated_package_aliases, wrapper_method);
            groups
                .entry(scope)
                .or_default()
                .entry(base)
                .or_default()
                .push(request);
        }

        let mut allocations = HashMap::new();
        for (name_scope, base_groups) in &mut groups {
            let mut scope = GoScope::new();
            // In package scope, allocate classes first (shortest name first)
            // and immediately reserve their generated `BAMLWrap<Class>` and
            // `BAMLDecode<Class>` helpers so explicit overrides (e.g. an enum
            // variant tagged `name = "BAMLWrapFoo"`) cannot collide with them.
            let is_pkg_scope = matches!(name_scope, NameScope::Package(_));
            let mut ordered_bases: Vec<GoIdent> = base_groups.keys().cloned().collect();
            if is_pkg_scope {
                ordered_bases.sort_by(|a, b| {
                    let a_has_class = base_groups[a]
                        .iter()
                        .any(|r| matches!(r.kind, GoNameKind::Class));
                    let b_has_class = base_groups[b]
                        .iter()
                        .any(|r| matches!(r.kind, GoNameKind::Class));
                    b_has_class
                        .cmp(&a_has_class)
                        .then_with(|| a.name.len().cmp(&b.name.len()))
                        .then_with(|| a.cmp(b))
                });
            }
            for base in ordered_bases {
                let requests = base_groups.get_mut(&base).expect("base key present");
                requests.sort();
                let collides = requests.len() > 1;
                // A name with a leading underscore is private by BAML's
                // convention: beside exactly one public name of the same Go
                // spelling (`_read` and `read` are both `Read`), the public
                // one keeps it and only the private ones take a suffix.
                let private = |request: &NameRequest| {
                    request
                        .fqn
                        .members
                        .last()
                        .is_some_and(|member| member.as_str().starts_with('_'))
                };
                let is_as_method =
                    |request: &NameRequest| matches!(request.kind, GoNameKind::InterfaceAsMethod);
                let as_count = requests
                    .iter()
                    .filter(|request| is_as_method(request))
                    .count();
                let public = requests.iter().filter(|request| !private(request)).count();
                for request in requests {
                    let canonical_runtime_prompt = matches!(request.kind, GoNameKind::Class)
                        && canonical_classes.contains(&request.fqn);
                    // A unique `As<Interface>` method keeps its base name so
                    // generic interface constraints (`interface{ AsSource() ... }`)
                    // stay valid; colliding class fields or methods take a suffix.
                    let keeps_base = if as_count == 1 {
                        is_as_method(request)
                    } else {
                        public == 1 && !private(request)
                    };
                    let candidate = if collides && !canonical_runtime_prompt && !keeps_base {
                        base.with_suffix(&short_hash(request))
                    } else {
                        base.clone()
                    };
                    let canonical = scope.allocate(candidate, request);
                    if is_pkg_scope && matches!(request.kind, GoNameKind::Class) {
                        for prefix in ["BAMLWrap", "BAMLDecode"] {
                            scope.used.insert(GoIdent::new(
                                canonical.package.clone(),
                                format!("{prefix}{}", canonical.name),
                            ));
                        }
                    }
                    allocations.insert(
                        request.clone(),
                        GoName {
                            canonical,
                            wire: wire_overrides
                                .get(request)
                                .cloned()
                                .unwrap_or_else(|| wire_name(request)),
                        },
                    );
                }
            }
        }
        Self {
            allocations,
            unions: BTreeMap::new(),
            alias_constructors: BTreeMap::new(),
            tuples: BTreeMap::new(),
            callback_options: BTreeMap::new(),
        }
    }

    fn allocate_unions(&mut self, packages: &GoPackages, projection: &GoTypeProjection<'_>) {
        let mut used = BTreeMap::<GoPackageName, BTreeSet<Box<str>>>::new();
        for name in self.allocations.values() {
            used.entry(name.canonical.package.clone())
                .or_default()
                .insert(name.canonical.name.clone());
        }

        let namer = baml_sdkgen_types::UnionNamer::new(projection.pool());
        for package in packages.iter() {
            let package_name = package.go_name().clone();
            let keys = projection
                .typed_unions_in(package.baml_name())
                .cloned()
                .collect::<Vec<_>>();
            let shapes = keys
                .iter()
                .map(|key| {
                    projection.union_source(key).map_or_else(
                        || baml_sdkgen_types::UnionShape {
                            members: Vec::new(),
                            nullable: false,
                        },
                        |source| namer.shape(&source),
                    )
                })
                .collect::<Vec<_>>();
            let shared_names = baml_sdkgen_types::name_unions(&shapes);
            for ((key, shape), shared_name) in keys.iter().zip(&shapes).zip(&shared_names) {
                let raw_arm_components = key
                    .members()
                    .iter()
                    .map(|member| union_type_component(member, self))
                    .collect::<Vec<_>>();
                let disambiguated = raw_arm_components
                    .iter()
                    .enumerate()
                    .map(|(index, component)| {
                        if raw_arm_components
                            .iter()
                            .filter(|candidate| *candidate == component)
                            .count()
                            == 1
                        {
                            component.clone()
                        } else {
                            disambiguated_union_component(&key.members()[index], component)
                        }
                    })
                    .collect::<Vec<_>>();
                let arm_components = disambiguated
                    .iter()
                    .enumerate()
                    .map(|(index, component)| {
                        if disambiguated
                            .iter()
                            .filter(|candidate| *candidate == component)
                            .count()
                            == 1
                        {
                            component.clone()
                        } else {
                            // A theoretical full identity-hash collision is
                            // still made mathematically unique by structural
                            // order, which is independent of declaration order.
                            format!("{component}Arm{}", index + 1)
                        }
                    })
                    .collect::<Vec<_>>();
                let shared_components = key
                    .members()
                    .iter()
                    .map(|member| {
                        shape
                            .members
                            .iter()
                            .find(|shared| projection.project(&shared.ty) == *member)
                            .map(|shared| shared.component.pascal())
                    })
                    .collect::<Vec<_>>();
                let own_base = arm_components.join("Or");
                let arm_components = if shape.members.len() == key.members().len()
                    && shared_components.iter().all(Option::is_some)
                {
                    let components = shared_components.into_iter().flatten().collect::<Vec<_>>();
                    let collides_with_metadata =
                        components.iter().any(|c| c == "Kind" || c == "Variant");
                    if !collides_with_metadata
                        && components.iter().collect::<BTreeSet<_>>().len() == components.len()
                    {
                        components
                    } else {
                        arm_components
                    }
                } else {
                    arm_components
                };
                let mut base = if shape.members.is_empty() {
                    own_base
                } else {
                    shared_name.pascal()
                };
                if base.is_empty() {
                    base.push_str("BamlUnion");
                }
                loop {
                    let mut family = vec![
                        base.clone(),
                        format!("{base}Variant"),
                        format!("{base}Kind"),
                    ];
                    for component in &arm_components {
                        family.push(format!("{base}{component}"));
                        family.push(format!("New{base}From{component}"));
                        family.push(format!("{base}Kind{component}"));
                    }
                    let unique_family = family.iter().collect::<BTreeSet<_>>();
                    assert_eq!(
                        unique_family.len(),
                        family.len(),
                        "structural union generated duplicate package declarations: {family:?}"
                    );
                    let methods = arm_components
                        .iter()
                        .map(|component| format!("As{component}"))
                        .collect::<Vec<_>>();
                    assert_eq!(
                        methods.iter().collect::<BTreeSet<_>>().len(),
                        methods.len(),
                        "structural union generated duplicate arm methods: {methods:?}"
                    );
                    let package_used = used.entry(package_name.clone()).or_default();
                    if family
                        .iter()
                        .all(|candidate| !package_used.contains(candidate.as_str()))
                    {
                        package_used.extend(family.into_iter().map(Into::into));
                        break;
                    }
                    base.push('_');
                }

                let synthetic = |value: String| GoName {
                    canonical: GoIdent::new(package_name.clone(), value),
                    wire: BamlWireName::StructuralUnion,
                };
                let arms = key
                    .members()
                    .iter()
                    .cloned()
                    .zip(arm_components.iter())
                    .map(|(member, component)| {
                        let arm = GoUnionArmNames {
                            wrapper: synthetic(format!("{base}{component}")),
                            constructor: synthetic(format!("New{base}From{component}")),
                            kind_constant: synthetic(format!("{base}Kind{component}")),
                            as_method: synthetic(format!("As{component}")),
                        };
                        (member, arm)
                    })
                    .collect();
                self.unions.insert(
                    (package.baml_name().clone(), key.clone()),
                    GoUnionNames {
                        type_name: synthetic(base.clone()),
                        variant_name: synthetic(format!("{base}Variant")),
                        kind_name: synthetic(format!("{base}Kind")),
                        arms,
                    },
                );
            }
        }
    }

    fn allocate_alias_constructors(
        &mut self,
        pool: &SymbolPool,
        packages: &GoPackages,
        projection: &GoTypeProjection<'_>,
    ) {
        let mut used = BTreeMap::<GoPackageName, BTreeSet<Box<str>>>::new();
        for name in self.allocations.values() {
            used.entry(name.canonical.package.clone())
                .or_default()
                .insert(name.canonical.name.clone());
        }
        for names in self.unions.values() {
            let package_used = used
                .entry(names.type_name.canonical.package.clone())
                .or_default();
            package_used.insert(names.type_name.canonical.name.clone());
            package_used.insert(names.variant_name.canonical.name.clone());
            package_used.insert(names.kind_name.canonical.name.clone());
            for arm in names.arms.values() {
                package_used.insert(arm.wrapper.canonical.name.clone());
                package_used.insert(arm.constructor.canonical.name.clone());
                package_used.insert(arm.kind_constant.canonical.name.clone());
            }
        }
        let mut aliases: Vec<(&Name, &baml_sdkgen_types::TypeAlias)> = pool
            .iter()
            .filter_map(|(name, sym)| match sym {
                Symbol::TypeAlias(alias) => Some((name, alias)),
                _ => None,
            })
            .collect();
        aliases.sort_by_key(|(a, _)| a.to_string());
        for (alias_baml_name, alias) in aliases {
            let projected = projection.project(&alias.resolves_to);
            let key = match &projected {
                GoTy::TypedUnion(key) => key,
                GoTy::Optional(inner) => match inner.as_ref() {
                    GoTy::TypedUnion(key) => key,
                    _ => continue,
                },
                _ => continue,
            };
            let baml_pkg = alias_baml_name.package();
            let Some(union_names) = self.unions.get(&(baml_pkg.clone(), key.clone())) else {
                continue;
            };
            let go_pkg = packages.get(baml_pkg).go_name().clone();
            let alias_go = self
                .project(
                    &BamlFqn::symbol(alias_baml_name),
                    GoNameKind::TypeAlias,
                    GoVisibility::Exported,
                )
                .canonical
                .name
                .to_string();
            let union_go = union_names.type_name.canonical.name.to_string();
            let members: Vec<(GoTy, String)> = key
                .members()
                .iter()
                .map(|member| {
                    let ctor = union_names.arms[member].constructor.canonical.name.as_ref();
                    let component = ctor
                        .strip_prefix(&format!("New{union_go}From"))
                        .unwrap_or(ctor)
                        .to_string();
                    (member.clone(), component)
                })
                .collect();
            let package_used = used.entry(go_pkg.clone()).or_default();
            for (member, component) in members {
                let mut cand = format!("New{alias_go}From{component}");
                while package_used.contains(cand.as_str()) {
                    cand.push('_');
                }
                package_used.insert(cand.clone().into());
                self.alias_constructors.insert(
                    (alias_baml_name.clone(), member),
                    GoName {
                        canonical: GoIdent::new(go_pkg.clone(), cand),
                        wire: BamlWireName::StructuralUnion,
                    },
                );
            }
        }
    }

    fn allocate_tuples(&mut self, packages: &GoPackages, projection: &GoTypeProjection<'_>) {
        let mut used = BTreeMap::<GoPackageName, BTreeSet<Box<str>>>::new();
        for name in self.allocations.values() {
            used.entry(name.canonical.package.clone())
                .or_default()
                .insert(name.canonical.name.clone());
        }
        for name in self.alias_constructors.values() {
            used.entry(name.canonical.package.clone())
                .or_default()
                .insert(name.canonical.name.clone());
        }
        for names in self.unions.values() {
            let package_used = used
                .entry(names.type_name.canonical.package.clone())
                .or_default();
            package_used.insert(names.type_name.canonical.name.clone());
            package_used.insert(names.variant_name.canonical.name.clone());
            package_used.insert(names.kind_name.canonical.name.clone());
            for arm in names.arms.values() {
                package_used.insert(arm.wrapper.canonical.name.clone());
                package_used.insert(arm.constructor.canonical.name.clone());
                package_used.insert(arm.kind_constant.canonical.name.clone());
            }
        }

        for package in packages.iter() {
            let package_name = package.go_name().clone();
            for key in projection.typed_tuples_in(package.baml_name()) {
                let mut base = tuple_type_component(key, self);
                let package_used = used.entry(package_name.clone()).or_default();
                while is_protected_go_identifier(&base) || package_used.contains(base.as_str()) {
                    base.push('_');
                }
                package_used.insert(base.clone().into());
                self.tuples.insert(
                    (package.baml_name().clone(), key.clone()),
                    GoName {
                        canonical: GoIdent::new(package_name.clone(), base),
                        wire: BamlWireName::StructuralTuple,
                    },
                );
            }
        }
    }

    fn allocate_callback_options(
        &mut self,
        packages: &GoPackages,
        projection: &GoTypeProjection<'_>,
    ) {
        let mut used = BTreeMap::<GoPackageName, BTreeSet<Box<str>>>::new();
        for name in self.allocations.values() {
            used.entry(name.canonical.package.clone())
                .or_default()
                .insert(name.canonical.name.clone());
        }
        for names in self.unions.values() {
            let package = names.type_name.canonical.package.clone();
            let package_used = used.entry(package).or_default();
            package_used.insert(names.type_name.canonical.name.clone());
            package_used.insert(names.variant_name.canonical.name.clone());
            package_used.insert(names.kind_name.canonical.name.clone());
            for arm in names.arms.values() {
                package_used.insert(arm.wrapper.canonical.name.clone());
                package_used.insert(arm.constructor.canonical.name.clone());
                package_used.insert(arm.kind_constant.canonical.name.clone());
            }
        }
        for name in self.alias_constructors.values() {
            used.entry(name.canonical.package.clone())
                .or_default()
                .insert(name.canonical.name.clone());
        }
        for name in self.tuples.values() {
            used.entry(name.canonical.package.clone())
                .or_default()
                .insert(name.canonical.name.clone());
        }

        for package in packages.iter() {
            let package_name = package.go_name().clone();
            for key in projection.callback_options_in(package.baml_name()) {
                let mut base = callback_options_component(key, self);
                let package_used = used.entry(package_name.clone()).or_default();
                while package_used.contains(base.as_str()) {
                    base.push('_');
                }
                package_used.insert(base.clone().into());
                let synthetic = |value: String, wire: BamlWireName| GoName {
                    canonical: GoIdent::new(package_name.clone(), value),
                    wire,
                };
                let mut field_used = BTreeSet::<String>::new();
                let mut fields = BTreeMap::new();
                for param in key.optional_params() {
                    let wire_name = param
                        .name()
                        .expect("optional callback parameter must have a wire name")
                        .clone();
                    let mut projected = String::new();
                    push_upper_component(&mut projected, &wire_name);
                    if projected.is_empty() {
                        projected.push_str("Value");
                    }
                    while is_go_keyword(&projected)
                        || is_protected_go_identifier(&projected)
                        || field_used.contains(&projected)
                    {
                        projected.push('_');
                    }
                    field_used.insert(projected.clone());
                    fields.insert(
                        wire_name.clone(),
                        synthetic(projected, BamlWireName::Key(wire_name)),
                    );
                }
                self.callback_options.insert(
                    (package.baml_name().clone(), key.clone()),
                    GoCallbackOptionNames {
                        type_name: synthetic(base, BamlWireName::StructuralCallback),
                        fields,
                    },
                );
            }
        }
    }
}

fn callback_options_component(key: &GoFunctionKey, names: &GoNames) -> String {
    let mut base = String::from("Callback");
    for param in key.params() {
        match param.mode() {
            GoFunctionParamMode::Required => {
                base.push_str(&union_type_component(param.ty(), names));
            }
            GoFunctionParamMode::Optional => {
                base.push_str("With");
                push_upper_component(
                    &mut base,
                    param
                        .name()
                        .expect("optional callback parameter must have a name"),
                );
                base.push_str(&union_type_component(param.ty(), names));
            }
        }
    }
    base.push_str("Options");
    base
}

fn tuple_type_component(key: &GoTupleKey, names: &GoNames) -> String {
    let mut component = format!("Tuple{}_", key.slots().len());
    for slot in key.slots() {
        component.push_str(&union_type_component(slot, names));
    }
    component
}

fn union_type_component(ty: &GoTy, names: &GoNames) -> String {
    match ty {
        GoTy::RecursiveAlias(name) => names
            .project(
                &BamlFqn::symbol(name),
                GoNameKind::TypeAlias,
                GoVisibility::Exported,
            )
            .canonical
            .name
            .to_string(),
        GoTy::String => "String".into(),
        GoTy::Int => "Int".into(),
        GoTy::Bigint => "Bigint".into(),
        GoTy::Float => "Float".into(),
        GoTy::Bool => "Bool".into(),
        GoTy::Null => "Null".into(),
        GoTy::Uint8Array => "Uint8Array".into(),
        GoTy::Media(kind) => media_component(*kind).to_string(),
        GoTy::Json => "Json".into(),
        GoTy::ReflectedType => "Type".into(),
        GoTy::HostValue => "HostValue".into(),
        GoTy::FunctionSpec { output } => {
            format!("FunctionSpec{}", union_type_component(output, names))
        }
        GoTy::Stream { value } => format!("Stream{}", union_type_component(value, names)),
        GoTy::TypeVar(name) => format!("TypeVar{}", name.as_str()),
        GoTy::Literal(literal) => literal_component(literal),
        // A reference-crossing class keeps the component its declaration
        // names, so a union's Go name does not depend on how it crosses.
        GoTy::Prompt(name) => names
            .project(
                &BamlFqn::symbol(name),
                GoNameKind::Class,
                GoVisibility::Exported,
            )
            .canonical
            .name
            .to_string(),
        GoTy::Class(name, arguments) | GoTy::Opaque(name, arguments) => {
            let mut component = names
                .project(
                    &BamlFqn::symbol(name),
                    GoNameKind::Class,
                    GoVisibility::Exported,
                )
                .canonical
                .name
                .to_string();
            for argument in arguments {
                component.push_str(&union_type_component(argument, names));
            }
            component
        }
        GoTy::Interface(name, arguments) => {
            let mut component = names
                .project(
                    &BamlFqn::symbol(name),
                    GoNameKind::InterfaceToken,
                    GoVisibility::Exported,
                )
                .canonical
                .name
                .to_string();
            for argument in arguments {
                component.push_str(&union_type_component(argument, names));
            }
            component
        }
        GoTy::Enum(name) => names
            .project(
                &BamlFqn::symbol(name),
                GoNameKind::Enum,
                GoVisibility::Exported,
            )
            .canonical
            .name
            .to_string(),
        GoTy::EnumVariant(name, variant) => format!(
            "{}{}",
            names
                .project(
                    &BamlFqn::symbol(name),
                    GoNameKind::Enum,
                    GoVisibility::Exported,
                )
                .canonical
                .name,
            variant.as_str()
        ),
        GoTy::List(inner) => format!("{}List", union_type_component(inner, names)),
        GoTy::Map { key, value } => format!(
            "{}To{}Map",
            union_type_component(key, names),
            union_type_component(value, names)
        ),
        GoTy::Optional(inner) => format!("Optional{}", union_type_component(inner, names)),
        GoTy::TypedUnion(key) | GoTy::DynamicUnion { key, .. } => key
            .members()
            .iter()
            .map(|member| union_type_component(member, names))
            .collect::<Vec<_>>()
            .join("Or"),
        GoTy::Tuple(key) => tuple_type_component(key, names),
        GoTy::Function(_) => "Function".into(),
        GoTy::Future { value } => format!("Future{}", union_type_component(value, names)),
        GoTy::Unsupported => "Unsupported".into(),
    }
}

fn disambiguated_union_component(ty: &GoTy, base: &str) -> String {
    match ty {
        GoTy::String => "PrimitiveString".into(),
        GoTy::Int => "PrimitiveInt".into(),
        GoTy::Bigint => "PrimitiveBigint".into(),
        GoTy::Float => "PrimitiveFloat".into(),
        GoTy::Bool => "PrimitiveBool".into(),
        GoTy::Null => "PrimitiveNull".into(),
        GoTy::Uint8Array => "PrimitiveUint8Array".into(),
        GoTy::Media(kind) => format!("Primitive{}", media_component(*kind)),
        GoTy::Json => "StdlibJson".into(),
        GoTy::ReflectedType => "PrimitiveType".into(),
        GoTy::HostValue => "PrimitiveHostValue".into(),
        GoTy::TypeVar(_) => {
            let mut hash = StableFnv::new();
            hash_go_ty(&mut hash, ty);
            format!("{base}Type{:016x}", hash.finish())
        }
        GoTy::Class(name, arguments) if arguments.is_empty() => {
            format!("Class{base}{}", nominal_type_hash(name, GoNameKind::Class))
        }
        GoTy::Enum(name) => format!("Enum{base}{}", nominal_type_hash(name, GoNameKind::Enum)),
        GoTy::EnumVariant(name, variant) => format!(
            "EnumVariant{base}{}{}",
            nominal_type_hash(name, GoNameKind::Enum),
            variant.as_str()
        ),
        _ => {
            let mut hash = StableFnv::new();
            hash_go_ty(&mut hash, ty);
            format!("{base}Type{:016x}", hash.finish())
        }
    }
}

fn hash_go_ty(hash: &mut StableFnv, ty: &GoTy) {
    match ty {
        GoTy::RecursiveAlias(name) => {
            hash.byte(240);
            for byte in name.to_string().bytes() {
                hash.byte(byte);
            }
        }
        GoTy::String => hash.byte(0),
        GoTy::Int => hash.byte(1),
        GoTy::Bigint => hash.byte(2),
        GoTy::Float => hash.byte(3),
        GoTy::Bool => hash.byte(4),
        GoTy::Null => hash.byte(5),
        GoTy::Uint8Array => hash.byte(6),
        GoTy::Media(kind) => {
            hash.byte(15);
            hash.component(media_component(*kind));
        }
        GoTy::Json => hash.byte(18),
        GoTy::ReflectedType => hash.byte(19),
        GoTy::HostValue => hash.byte(20),
        GoTy::FunctionSpec { output } => {
            hash.byte(23);
            hash_go_ty(hash, output);
        }
        GoTy::Stream { value } => {
            hash.byte(24);
            hash_go_ty(hash, value);
        }
        GoTy::Future { value } => {
            hash.byte(25);
            hash_go_ty(hash, value);
        }
        GoTy::TypeVar(name) => {
            hash.byte(21);
            hash.component(name.as_str());
        }
        GoTy::Literal(literal) => {
            hash.byte(7);
            hash.component(&literal_component(literal));
        }
        // An opaque class is hashed as the class it is, so its identity does
        // not depend on how it crosses.
        GoTy::Class(name, arguments) | GoTy::Opaque(name, arguments) => {
            hash.byte(8);
            hash.component(&nominal_type_hash(name, GoNameKind::Class));
            for argument in arguments {
                hash_go_ty(hash, argument);
            }
        }
        GoTy::Interface(name, arguments) => {
            hash.byte(26);
            hash.component(&nominal_type_hash(name, GoNameKind::InterfaceToken));
            for argument in arguments {
                hash_go_ty(hash, argument);
            }
        }
        // Hashed as the class it is, so its identity does not depend on how
        // it crosses.
        GoTy::Prompt(name) => {
            hash.byte(8);
            hash.component(&nominal_type_hash(name, GoNameKind::Class));
        }
        GoTy::Enum(name) => {
            hash.byte(9);
            hash.component(&nominal_type_hash(name, GoNameKind::Enum));
        }
        GoTy::EnumVariant(name, variant) => {
            hash.byte(22);
            hash.component(&nominal_type_hash(name, GoNameKind::Enum));
            hash.component(variant.as_str());
        }
        GoTy::List(inner) => {
            hash.byte(10);
            hash_go_ty(hash, inner);
        }
        GoTy::Map { key, value } => {
            hash.byte(11);
            hash_go_ty(hash, key);
            hash_go_ty(hash, value);
        }
        GoTy::Optional(inner) => {
            hash.byte(12);
            hash_go_ty(hash, inner);
        }
        GoTy::TypedUnion(key) => {
            hash.byte(13);
            for member in key.members() {
                hash_go_ty(hash, member);
            }
        }
        GoTy::DynamicUnion { key, nullable } => {
            hash.byte(14);
            hash.byte(u8::from(*nullable));
            for member in key.members() {
                hash_go_ty(hash, member);
            }
        }
        GoTy::Tuple(key) => {
            hash.byte(25);
            hash.usize(key.slots().len());
            for slot in key.slots() {
                hash_go_ty(hash, slot);
            }
        }
        GoTy::Unsupported => hash.byte(16),
        GoTy::Function(key) => {
            hash.byte(17);
            for param in key.params() {
                hash.byte(match param.mode() {
                    GoFunctionParamMode::Required => 0,
                    GoFunctionParamMode::Optional => 1,
                });
                if let Some(name) = param.name() {
                    hash.component(name.as_str());
                }
                hash_go_ty(hash, param.ty());
            }
            match key.returns() {
                GoCallbackReturn::Null => hash.byte(0),
                GoCallbackReturn::Value(ret) => {
                    hash.byte(1);
                    hash_go_ty(hash, ret);
                }
                GoCallbackReturn::Never => hash.byte(2),
            }
            match key.throws() {
                GoCallbackThrows::Never => hash.byte(0),
                GoCallbackThrows::HostCallable => hash.byte(1),
                GoCallbackThrows::Open => hash.byte(2),
                GoCallbackThrows::Values {
                    thrown,
                    host_callable,
                } => {
                    hash.byte(3);
                    hash.byte(u8::from(*host_callable));
                    hash_go_ty(hash, thrown);
                }
            }
        }
    }
}

fn media_component(kind: ConcreteMediaKind) -> &'static str {
    match kind {
        ConcreteMediaKind::Image => "Image",
        ConcreteMediaKind::Audio => "Audio",
        ConcreteMediaKind::Video => "Video",
        ConcreteMediaKind::Pdf => "Pdf",
    }
}

fn nominal_type_hash(name: &Name, kind: GoNameKind) -> String {
    let mut hash = StableFnv::new();
    hash.component(name.package().as_str());
    hash.usize(name.namespace().len());
    for segment in name.namespace() {
        hash.component(segment.as_str());
    }
    hash.component(name.name().as_str());
    hash.byte(match kind {
        GoNameKind::Class => 1,
        GoNameKind::Enum => 2,
        GoNameKind::InterfaceToken => 3,
        _ => unreachable!("only nominal union-arm kinds are hashed"),
    });
    format!("{:016x}", hash.finish())
}

fn literal_component(literal: &GoLiteral) -> String {
    let kind = match literal {
        GoLiteral::String(_) => "String",
        GoLiteral::Int(_) => "Int",
        GoLiteral::Bigint(_) => "Bigint",
        GoLiteral::Float(_) => "Float",
        GoLiteral::Bool(_) => "Bool",
    };
    let value = match literal {
        GoLiteral::String(value) | GoLiteral::Bigint(value) | GoLiteral::Float(value) => {
            value.clone()
        }
        GoLiteral::Int(value) => value.to_string(),
        GoLiteral::Bool(value) => value.to_string(),
    };
    let mut hash = StableFnv::new();
    hash.component(kind);
    hash.component(&value);
    let bytes = hash.finish().to_le_bytes();
    let short = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    format!("{kind}Literal{short:08x}")
}

fn project_base(package: GoPackageName, request: &NameRequest) -> GoIdent {
    let mut value = String::new();
    match request.kind {
        GoNameKind::Function
        | GoNameKind::Class
        | GoNameKind::InterfaceToken
        | GoNameKind::Enum
        | GoNameKind::TypeAlias => {
            for segment in request.fqn.symbol.namespace() {
                push_upper_component(&mut value, segment);
            }
            push_upper_component(&mut value, request.fqn.symbol.name());
        }
        GoNameKind::ClassConstructor => {
            value.push_str("New");
            for segment in request.fqn.symbol.namespace() {
                push_upper_component(&mut value, segment);
            }
            push_upper_component(&mut value, request.fqn.symbol.name());
        }
        GoNameKind::InterfaceView => {
            for segment in request.fqn.symbol.namespace() {
                push_upper_component(&mut value, segment);
            }
            push_upper_component(&mut value, request.fqn.symbol.name());
            value.push_str("View");
        }
        GoNameKind::Method | GoNameKind::InterfaceAsMethod => {
            push_upper_component(&mut value, request.fqn.leaf());
        }
        GoNameKind::MethodHelper => {
            for segment in request.fqn.symbol.namespace() {
                push_upper_component(&mut value, segment);
            }
            push_upper_component(&mut value, request.fqn.symbol.name());
            for member in &request.fqn.members {
                push_upper_component(&mut value, member);
            }
        }
        GoNameKind::FunctionOptionType => {
            for segment in request.fqn.symbol.namespace() {
                push_upper_component(&mut value, segment);
            }
            push_upper_component(&mut value, request.fqn.symbol.name());
            value.push_str("Option");
        }
        GoNameKind::MethodOptionType => {
            for segment in request.fqn.symbol.namespace() {
                push_upper_component(&mut value, segment);
            }
            push_upper_component(&mut value, request.fqn.symbol.name());
            for member in &request.fqn.members {
                push_upper_component(&mut value, member);
            }
            value.push_str("Option");
        }
        GoNameKind::FunctionOptionSetter => {
            value.push_str("With");
            for segment in request.fqn.symbol.namespace() {
                push_upper_component(&mut value, segment);
            }
            push_upper_component(&mut value, request.fqn.symbol.name());
            push_upper_component(&mut value, request.fqn.leaf());
        }
        GoNameKind::MethodOptionSetter => {
            value.push_str("With");
            for segment in request.fqn.symbol.namespace() {
                push_upper_component(&mut value, segment);
            }
            push_upper_component(&mut value, request.fqn.symbol.name());
            for member in &request.fqn.members {
                push_upper_component(&mut value, member);
            }
        }
        GoNameKind::EnumVariant => {
            for segment in request.fqn.symbol.namespace() {
                push_upper_component(&mut value, segment);
            }
            push_upper_component(&mut value, request.fqn.symbol.name());
            push_upper_component(&mut value, request.fqn.leaf());
        }
        GoNameKind::ClassTypeParameter
        | GoNameKind::CallableTypeParameter
        | GoNameKind::HelperTypeParameter
        | GoNameKind::Parameter
        | GoNameKind::Field => {
            push_upper_component(&mut value, request.fqn.leaf());
        }
    }

    if value.is_empty() {
        value.push_str("BamlSymbol");
    } else if value.starts_with(|ch: char| ch.is_ascii_digit()) {
        value.insert_str(0, "Baml");
    }
    if matches!(request.kind, GoNameKind::Parameter) {
        lowercase_first(&mut value);
    }

    while is_go_keyword(&value) {
        value.push('_');
    }
    GoIdent::new(package, value)
}

fn wire_name(request: &NameRequest) -> BamlWireName {
    match request.kind {
        GoNameKind::Function
        | GoNameKind::FunctionOptionType
        | GoNameKind::Class
        | GoNameKind::ClassConstructor
        | GoNameKind::InterfaceToken
        | GoNameKind::InterfaceView
        | GoNameKind::Enum
        | GoNameKind::TypeAlias => BamlWireName::Symbol(request.fqn.symbol.clone()),
        GoNameKind::Method
        | GoNameKind::InterfaceAsMethod
        | GoNameKind::MethodHelper
        | GoNameKind::MethodOptionType => BamlWireName::Method {
            owner: request.fqn.symbol.clone(),
            method: request.fqn.leaf().clone(),
        },
        GoNameKind::FunctionOptionSetter
        | GoNameKind::MethodOptionSetter
        | GoNameKind::EnumVariant
        | GoNameKind::ClassTypeParameter
        | GoNameKind::CallableTypeParameter
        | GoNameKind::HelperTypeParameter
        | GoNameKind::Parameter
        | GoNameKind::Field => BamlWireName::Key(request.fqn.leaf().clone()),
    }
}

fn push_upper_component(output: &mut String, component: &baml_base::Name) {
    for word in component
        .as_str()
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
    {
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            output.push(first.to_ascii_uppercase());
            output.push_str(chars.as_str());
        }
    }
}

fn lowercase_first(value: &mut String) {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return;
    };
    let mut lowered = first.to_ascii_lowercase().to_string();
    lowered.push_str(chars.as_str());
    *value = lowered;
}

fn short_hash(request: &NameRequest) -> String {
    let mut hash = StableFnv::new();
    hash.component(request.fqn.symbol.package().as_str());
    hash.usize(request.fqn.symbol.namespace().len());
    for segment in request.fqn.symbol.namespace() {
        hash.component(segment.as_str());
    }
    hash.component(request.fqn.symbol.name().as_str());
    hash.usize(request.fqn.members.len());
    for member in &request.fqn.members {
        hash.component(member.as_str());
    }
    hash.byte(match request.kind {
        GoNameKind::Function => 0,
        GoNameKind::Method => 9,
        GoNameKind::MethodHelper => 14,
        GoNameKind::Class => 1,
        GoNameKind::ClassConstructor => 20,
        GoNameKind::InterfaceToken => 16,
        GoNameKind::InterfaceView => 18,
        GoNameKind::InterfaceAsMethod => 19,
        GoNameKind::Enum => 2,
        GoNameKind::TypeAlias => 3,
        GoNameKind::Parameter => 4,
        GoNameKind::ClassTypeParameter => 12,
        GoNameKind::CallableTypeParameter => 13,
        GoNameKind::HelperTypeParameter => 15,
        GoNameKind::Field => 5,
        GoNameKind::FunctionOptionType => 6,
        GoNameKind::FunctionOptionSetter => 7,
        GoNameKind::EnumVariant => 8,
        GoNameKind::MethodOptionType => 10,
        GoNameKind::MethodOptionSetter => 11,
    });
    hash.byte(match request.visibility {
        GoVisibility::Exported => 0,
    });
    format!("{:016x}", hash.finish())[..8].to_string()
}

struct StableFnv(u64);

impl StableFnv {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn byte(&mut self, byte: u8) {
        self.0 ^= u64::from(byte);
        self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
    }

    fn usize(&mut self, value: usize) {
        for byte in (value as u64).to_le_bytes() {
            self.byte(byte);
        }
    }

    fn component(&mut self, value: &str) {
        self.usize(value.len());
        for byte in value.bytes() {
            self.byte(byte);
        }
    }

    fn finish(self) -> u64 {
        self.0
    }
}

fn is_go_identifier(value: &str) -> bool {
    let mut chars = value.chars();
    chars
        .next()
        .is_some_and(|ch| ch == '_' || ch.is_ascii_alphabetic())
        && chars.all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
}

pub(crate) fn is_go_keyword(value: &str) -> bool {
    matches!(
        value,
        "break"
            | "default"
            | "func"
            | "interface"
            | "select"
            | "case"
            | "defer"
            | "go"
            | "map"
            | "struct"
            | "chan"
            | "else"
            | "goto"
            | "package"
            | "switch"
            | "const"
            | "fallthrough"
            | "if"
            | "range"
            | "type"
            | "continue"
            | "for"
            | "import"
            | "return"
            | "var"
    )
}

#[cfg(test)]
mod tests {
    use baml_base::Name as BaseName;
    use baml_sdkgen_types::Name;

    use super::*;
    use crate::rendering::GeneratorIdent;

    fn symbol(namespace: &[&str], name: &str) -> BamlFqn {
        BamlFqn::symbol(&Name::new(
            BaseName::new("user"),
            namespace
                .iter()
                .map(|value| BaseName::new(*value))
                .collect(),
            BaseName::new(name),
        ))
    }

    fn request(fqn: BamlFqn, kind: GoNameKind, visibility: GoVisibility) -> NameRequest {
        NameRequest::new(fqn, kind, visibility)
    }

    fn generated_package() -> GoPackageName {
        GoPackageName::new("baml_sdk")
    }

    fn identifier(name: &GoName) -> String {
        name.identifier(&generated_package()).to_string()
    }

    #[test]
    fn projects_fqn_kind_and_visibility_without_initialism_rules() {
        let cases = [
            (
                symbol(&["billing_v2"], "lookup_invoice"),
                GoNameKind::Function,
                GoVisibility::Exported,
                "BillingV2LookupInvoice",
            ),
            (
                symbol(&[], "http_client"),
                GoNameKind::Class,
                GoVisibility::Exported,
                "HttpClient",
            ),
            (
                symbol(&[], "HTTP_client"),
                GoNameKind::Class,
                GoVisibility::Exported,
                "HTTPClient",
            ),
        ];
        let names = GoNames::new(
            &generated_package(),
            cases
                .iter()
                .map(|(fqn, kind, visibility, _)| request(fqn.clone(), *kind, *visibility))
                .collect(),
        );

        for (fqn, kind, visibility, expected) in cases {
            let projected = names.project(&fqn, kind, visibility);
            assert_eq!(identifier(projected), expected);
            assert_eq!(projected.wire(), &BamlWireName::Symbol(fqn.symbol.clone()));
        }
    }

    #[test]
    fn identifier_is_relative_to_the_current_package() {
        let fqn = symbol(&[], "lookup_invoice");
        let names = GoNames::new(
            &generated_package(),
            vec![request(
                fqn.clone(),
                GoNameKind::Function,
                GoVisibility::Exported,
            )],
        );
        let projected = names.project(&fqn, GoNameKind::Function, GoVisibility::Exported);

        assert_eq!(
            projected.identifier(&generated_package()).to_string(),
            "LookupInvoice"
        );
        assert_eq!(
            projected
                .identifier(&GoPackageName::new("consumer"))
                .to_string(),
            "baml_sdk.LookupInvoice"
        );
        assert_eq!(projected.wire().to_string(), "user.lookup_invoice");
    }

    #[test]
    fn function_options_are_typed_package_declarations_with_wire_identity() {
        let function = symbol(&["billing"], "lookup_invoice");
        let limit = function.member(&BaseName::new("max_rows"));
        let names = GoNames::new(
            &generated_package(),
            vec![
                request(
                    function.clone(),
                    GoNameKind::FunctionOptionType,
                    GoVisibility::Exported,
                ),
                request(
                    limit.clone(),
                    GoNameKind::FunctionOptionSetter,
                    GoVisibility::Exported,
                ),
            ],
        );

        let option_type = names.project(
            &function,
            GoNameKind::FunctionOptionType,
            GoVisibility::Exported,
        );
        assert_eq!(identifier(option_type), "BillingLookupInvoiceOption");
        assert_eq!(
            option_type.wire(),
            &BamlWireName::Symbol(function.symbol.clone())
        );

        let setter = names.project(
            &limit,
            GoNameKind::FunctionOptionSetter,
            GoVisibility::Exported,
        );
        assert_eq!(identifier(setter), "WithBillingLookupInvoiceMaxRows");
        assert_eq!(setter.wire(), &BamlWireName::Key(BaseName::new("max_rows")));
    }

    #[test]
    fn methods_have_exact_wire_identity_and_share_the_class_collision_scope() {
        let class = symbol(&["method_edges"], "edge_box");
        let method = class.member(&BaseName::new("roundTrip"));
        let field = class.member(&BaseName::new("round_trip"));
        let marker_method = class.member(&BaseName::new("BAMLClassName"));
        let value = method.member(&BaseName::new("value"));
        let names = GoNames::new(
            &generated_package(),
            vec![
                request(method.clone(), GoNameKind::Method, GoVisibility::Exported),
                request(field.clone(), GoNameKind::Field, GoVisibility::Exported),
                request(
                    marker_method.clone(),
                    GoNameKind::Method,
                    GoVisibility::Exported,
                ),
                request(
                    method.clone(),
                    GoNameKind::MethodOptionType,
                    GoVisibility::Exported,
                ),
                request(
                    value.clone(),
                    GoNameKind::MethodOptionSetter,
                    GoVisibility::Exported,
                ),
            ],
        );

        let method_name = names.project(&method, GoNameKind::Method, GoVisibility::Exported);
        let field_name = names.project(&field, GoNameKind::Field, GoVisibility::Exported);
        assert_ne!(identifier(method_name), identifier(field_name));
        assert!(identifier(method_name).starts_with("RoundTrip_"));
        assert!(identifier(field_name).starts_with("RoundTrip_"));
        assert_eq!(
            method_name.wire(),
            &BamlWireName::Method {
                owner: method.symbol.clone(),
                method: BaseName::new("roundTrip"),
            }
        );
        assert_eq!(
            identifier(names.project(&marker_method, GoNameKind::Method, GoVisibility::Exported,)),
            "BAMLClassName_"
        );
        assert_eq!(
            identifier(names.project(
                &method,
                GoNameKind::MethodOptionType,
                GoVisibility::Exported,
            )),
            "MethodEdgesEdgeBoxRoundTripOption"
        );
        assert_eq!(
            identifier(names.project(
                &value,
                GoNameKind::MethodOptionSetter,
                GoVisibility::Exported,
            )),
            "WithMethodEdgesEdgeBoxRoundTripValue"
        );
    }

    #[test]
    fn method_helpers_collide_in_package_scope_without_losing_wire_identity() {
        let free_function = symbol(&["static_method_edges"], "edge_round_trip");
        let edge = symbol(&["static_method_edges"], "edge");
        let edge_method = edge.member(&BaseName::new("round_trip"));
        let edge_round = symbol(&["static_method_edges"], "edge_round");
        let edge_round_method = edge_round.member(&BaseName::new("trip"));
        let colliding_type = symbol(&["static_method"], "edges_edge_round_trip");
        let names = GoNames::new(
            &generated_package(),
            vec![
                request(
                    free_function.clone(),
                    GoNameKind::Function,
                    GoVisibility::Exported,
                ),
                request(
                    edge_method.clone(),
                    GoNameKind::MethodHelper,
                    GoVisibility::Exported,
                ),
                request(
                    edge_round_method.clone(),
                    GoNameKind::MethodHelper,
                    GoVisibility::Exported,
                ),
                request(
                    colliding_type.clone(),
                    GoNameKind::Class,
                    GoVisibility::Exported,
                ),
            ],
        );

        let projected = [
            names.project(&free_function, GoNameKind::Function, GoVisibility::Exported),
            names.project(
                &edge_method,
                GoNameKind::MethodHelper,
                GoVisibility::Exported,
            ),
            names.project(
                &edge_round_method,
                GoNameKind::MethodHelper,
                GoVisibility::Exported,
            ),
            names.project(&colliding_type, GoNameKind::Class, GoVisibility::Exported),
        ];
        assert_eq!(
            projected
                .iter()
                .map(|name| identifier(name))
                .collect::<BTreeSet<_>>()
                .len(),
            4
        );
        assert_eq!(
            projected[0].wire(),
            &BamlWireName::Symbol(free_function.symbol.clone())
        );
        assert_eq!(
            projected[1].wire(),
            &BamlWireName::Method {
                owner: edge.symbol,
                method: BaseName::new("round_trip"),
            }
        );
        assert_eq!(
            projected[2].wire(),
            &BamlWireName::Method {
                owner: edge_round.symbol,
                method: BaseName::new("trip"),
            }
        );
        assert_eq!(
            projected[3].wire(),
            &BamlWireName::Symbol(colliding_type.symbol.clone())
        );
    }

    #[test]
    fn enum_variants_are_type_prefixed_package_declarations_with_wire_identity() {
        let enum_ = symbol(&["review_queue"], "response_state");
        let variant = enum_.member(&BaseName::new("pending_review"));
        let colliding_function = symbol(&[], "review_queue_response_state_pending_review");
        let enum_request = request(
            variant.clone(),
            GoNameKind::EnumVariant,
            GoVisibility::Exported,
        );
        let names = GoNames::new_with_wire_overrides(
            &generated_package(),
            vec![
                request(enum_.clone(), GoNameKind::Enum, GoVisibility::Exported),
                enum_request.clone(),
                request(
                    colliding_function.clone(),
                    GoNameKind::Function,
                    GoVisibility::Exported,
                ),
            ],
            &HashMap::from([(
                enum_request,
                BamlWireName::Key(BaseName::new("pending-review")),
            )]),
        );

        assert_eq!(
            identifier(names.project(&enum_, GoNameKind::Enum, GoVisibility::Exported)),
            "ReviewQueueResponseState"
        );
        let projected = names.project(&variant, GoNameKind::EnumVariant, GoVisibility::Exported);
        assert!(identifier(projected).starts_with("ReviewQueueResponseStatePendingReview_"));
        assert_eq!(
            projected.wire(),
            &BamlWireName::Key(BaseName::new("pending-review"))
        );
        assert!(
            identifier(names.project(
                &colliding_function,
                GoNameKind::Function,
                GoVisibility::Exported,
            ))
            .starts_with("ReviewQueueResponseStatePendingReview_")
        );
    }

    #[test]
    fn parameters_use_their_own_scope_and_escape_generator_locals() {
        let left = symbol(&["left"], "call");
        let right = symbol(&["right"], "call");
        let left_value = left.member(&BaseName::new("user_id"));
        let right_value = right.member(&BaseName::new("user_id"));
        let ctx = left.member(&BaseName::new("ctx"));
        let err_local = left.member(&BaseName::new("err_"));
        let nil = left.member(&BaseName::new("nil"));
        let type_ = left.member(&BaseName::new("type"));
        let requests = vec![
            request(
                left_value.clone(),
                GoNameKind::Parameter,
                GoVisibility::Exported,
            ),
            request(
                right_value.clone(),
                GoNameKind::Parameter,
                GoVisibility::Exported,
            ),
            request(ctx.clone(), GoNameKind::Parameter, GoVisibility::Exported),
            request(
                err_local.clone(),
                GoNameKind::Parameter,
                GoVisibility::Exported,
            ),
            request(nil.clone(), GoNameKind::Parameter, GoVisibility::Exported),
            request(type_.clone(), GoNameKind::Parameter, GoVisibility::Exported),
        ];
        let names = GoNames::new(&generated_package(), requests);

        assert_eq!(
            names
                .project(&left_value, GoNameKind::Parameter, GoVisibility::Exported,)
                .identifier(&generated_package())
                .to_string(),
            "userId"
        );
        assert_eq!(
            names
                .project(&left_value, GoNameKind::Parameter, GoVisibility::Exported,)
                .wire(),
            &BamlWireName::Key(BaseName::new("user_id"))
        );
        assert_eq!(
            names
                .project(&right_value, GoNameKind::Parameter, GoVisibility::Exported,)
                .identifier(&generated_package())
                .to_string(),
            "userId"
        );
        assert_eq!(
            names
                .project(&ctx, GoNameKind::Parameter, GoVisibility::Exported,)
                .identifier(&generated_package())
                .to_string(),
            "ctx"
        );
        assert_eq!(
            names
                .project(&err_local, GoNameKind::Parameter, GoVisibility::Exported,)
                .identifier(&generated_package())
                .to_string(),
            "err"
        );
        assert_eq!(
            names
                .project(&nil, GoNameKind::Parameter, GoVisibility::Exported,)
                .identifier(&generated_package())
                .to_string(),
            "nil_"
        );
        assert_eq!(
            names
                .project(&type_, GoNameKind::Parameter, GoVisibility::Exported,)
                .identifier(&generated_package())
                .to_string(),
            "type_"
        );
    }

    #[test]
    fn parameters_escape_every_go_keyword() {
        let owner = symbol(&[], "call");
        let keywords = [
            "break",
            "default",
            "func",
            "interface",
            "select",
            "case",
            "defer",
            "go",
            "map",
            "struct",
            "chan",
            "else",
            "goto",
            "package",
            "switch",
            "const",
            "fallthrough",
            "if",
            "range",
            "type",
            "continue",
            "for",
            "import",
            "return",
            "var",
        ];
        let fqns = keywords
            .iter()
            .map(|keyword| owner.member(&BaseName::new(*keyword)))
            .collect::<Vec<_>>();
        let names = GoNames::new(
            &generated_package(),
            fqns.iter()
                .cloned()
                .map(|fqn| request(fqn, GoNameKind::Parameter, GoVisibility::Exported))
                .collect(),
        );

        for (keyword, fqn) in keywords.into_iter().zip(fqns) {
            assert_eq!(
                names
                    .project(&fqn, GoNameKind::Parameter, GoVisibility::Exported)
                    .identifier(&generated_package())
                    .to_string(),
                format!("{keyword}_")
            );
        }
    }

    #[test]
    fn parameters_never_equal_a_generator_owned_identifier() {
        let owner = symbol(&[], "call");
        let fqns = GeneratorIdent::ALL
            .iter()
            .map(|identifier| owner.member(&BaseName::new(identifier.as_str())))
            .collect::<Vec<_>>();
        let names = GoNames::new(
            &generated_package(),
            fqns.iter()
                .cloned()
                .map(|fqn| request(fqn, GoNameKind::Parameter, GoVisibility::Exported))
                .collect(),
        );

        for (identifier, fqn) in GeneratorIdent::ALL.iter().zip(fqns) {
            let projected = names.project(&fqn, GoNameKind::Parameter, GoVisibility::Exported);
            assert_ne!(
                projected.identifier(&generated_package()).to_string(),
                identifier.as_str()
            );
            assert_eq!(
                projected.wire(),
                &BamlWireName::Key(BaseName::new(identifier.as_str()))
            );
        }
    }

    #[test]
    fn collisions_are_typed_and_deterministic_within_a_scope() {
        let function = symbol(&[], "foo_bar");
        let class = symbol(&[], "fooBar");
        let requests = vec![
            request(
                function.clone(),
                GoNameKind::Function,
                GoVisibility::Exported,
            ),
            request(class.clone(), GoNameKind::Class, GoVisibility::Exported),
        ];
        let forward = GoNames::new(&generated_package(), requests.clone());
        let reverse = GoNames::new(&generated_package(), requests.into_iter().rev().collect());

        let function_name =
            forward.project(&function, GoNameKind::Function, GoVisibility::Exported);
        let class_name = forward.project(&class, GoNameKind::Class, GoVisibility::Exported);
        assert!(identifier(function_name).starts_with("FooBar_"));
        assert!(identifier(class_name).starts_with("FooBar_"));
        assert_ne!(identifier(function_name), identifier(class_name));
        assert_eq!(
            function_name,
            reverse.project(&function, GoNameKind::Function, GoVisibility::Exported,)
        );
        assert_eq!(
            class_name,
            reverse.project(&class, GoNameKind::Class, GoVisibility::Exported)
        );
    }

    #[test]
    fn field_collisions_are_local_to_their_class_and_keep_wire_keys() {
        let class = symbol(&[], "record");
        let snake = class.member(&BaseName::new("foo_bar"));
        let camel = class.member(&BaseName::new("fooBar"));
        let names = GoNames::new(
            &generated_package(),
            vec![
                request(snake.clone(), GoNameKind::Field, GoVisibility::Exported),
                request(camel.clone(), GoNameKind::Field, GoVisibility::Exported),
            ],
        );
        let snake_name = names.project(&snake, GoNameKind::Field, GoVisibility::Exported);
        let camel_name = names.project(&camel, GoNameKind::Field, GoVisibility::Exported);

        assert!(identifier(snake_name).starts_with("FooBar_"));
        assert!(identifier(camel_name).starts_with("FooBar_"));
        assert_ne!(identifier(snake_name), identifier(camel_name));
        assert_eq!(
            snake_name.wire(),
            &BamlWireName::Key(BaseName::new("foo_bar"))
        );
        assert_eq!(
            camel_name.wire(),
            &BamlWireName::Key(BaseName::new("fooBar"))
        );
    }
}
