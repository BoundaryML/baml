use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt,
};

use baml_sdkgen_types::Name;

pub(crate) fn source_ns(symbol: &Name) -> Vec<Box<str>> {
    let mut out: Vec<Box<str>> = Vec::new();
    match symbol.package().as_str() {
        "user" => {}
        "baml" => out.push(Box::from("baml")),
        vendor => {
            out.push(Box::from("vendor"));
            out.push(Box::from(vendor));
        }
    }
    out.extend(
        symbol
            .namespace()
            .iter()
            .map(|seg| Box::<str>::from(seg.as_str())),
    );
    out
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct BamlFqn {
    pub(crate) symbol: Name,
    pub(crate) members: Vec<Box<str>>,
}

impl BamlFqn {
    pub(crate) fn symbol(symbol: &Name) -> Self {
        Self {
            symbol: symbol.clone(),
            members: Vec::new(),
        }
    }

    pub(crate) fn member(symbol: &Name, member: &str) -> Self {
        Self {
            symbol: symbol.clone(),
            members: vec![member.into()],
        }
    }

    pub(crate) fn child(&self, member: &str) -> Self {
        let mut members = self.members.clone();
        members.push(member.into());
        Self {
            symbol: self.symbol.clone(),
            members,
        }
    }

    fn scope(&self) -> NameScope {
        if self.members.is_empty() {
            NameScope::Namespace(source_ns(&self.symbol))
        } else {
            let mut parent = self.clone();
            parent.members.pop();
            NameScope::Owner(parent)
        }
    }

    fn source_token(&self) -> &str {
        self.members
            .last()
            .map(|m| &**m)
            .unwrap_or_else(|| self.symbol.name().as_str())
    }
}

impl Ord for BamlFqn {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.symbol
            .cmp(&other.symbol)
            .then_with(|| self.members.cmp(&other.members))
    }
}

impl PartialOrd for BamlFqn {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum CppNameKind {
    Namespace,
    Function,
    Method,
    Class,
    Enum,
    EnumVariant,
    TypeAlias,
    Field,
    Parameter,
    OptsStruct,
    Setter,
}

impl CppNameKind {
    fn renders_bare(self) -> bool {
        matches!(
            self,
            CppNameKind::EnumVariant
                | CppNameKind::Method
                | CppNameKind::Field
                | CppNameKind::Parameter
                | CppNameKind::Setter
        )
    }

    fn tag(self) -> u8 {
        match self {
            CppNameKind::Namespace => 0,
            CppNameKind::Function => 1,
            CppNameKind::Class => 2,
            CppNameKind::Enum => 3,
            CppNameKind::EnumVariant => 4,
            CppNameKind::TypeAlias => 5,
            CppNameKind::Field => 6,
            CppNameKind::Parameter => 7,
            CppNameKind::OptsStruct => 8,
            CppNameKind::Setter => 9,
            CppNameKind::Method => 10,
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct NameRequest {
    pub(crate) fqn: BamlFqn,
    pub(crate) kind: CppNameKind,
    pub(crate) preferred: Option<Box<str>>,
}

impl NameRequest {
    pub(crate) fn new(fqn: BamlFqn, kind: CppNameKind) -> Self {
        Self {
            fqn,
            kind,
            preferred: None,
        }
    }

    pub(crate) fn synthesized(fqn: BamlFqn, kind: CppNameKind, preferred: &str) -> Self {
        Self {
            fqn,
            kind,
            preferred: Some(preferred.into()),
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) enum BamlWireName {
    Symbol(Name),
    Key(Box<str>),
}

impl fmt::Display for BamlWireName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BamlWireName::Symbol(name) => write!(f, "{name}"),
            BamlWireName::Key(key) => f.write_str(key),
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct CppIdent {
    pub(crate) ns: Vec<Box<str>>,
    pub(crate) name: Box<str>,
}

#[derive(Clone, Debug)]
pub(crate) struct CppName {
    canonical: CppIdent,
    wire: Option<BamlWireName>,
    kind: CppNameKind,
}

impl CppName {
    pub(crate) fn identifier(&self) -> CppIdentifier<'_> {
        CppIdentifier(self)
    }

    pub(crate) fn declared(&self) -> &str {
        &self.canonical.name
    }

    pub(crate) fn wire(&self) -> &BamlWireName {
        self.wire
            .as_ref()
            .expect("synthesized name has no wire identity")
    }
}

pub(crate) struct CppIdentifier<'a>(&'a CppName);

impl fmt::Display for CppIdentifier<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.kind.renders_bare() {
            return f.write_str(&self.0.canonical.name);
        }
        f.write_str("::baml_sdk")?;
        for seg in &self.0.canonical.ns {
            write!(f, "::{seg}")?;
        }
        write!(f, "::{}", self.0.canonical.name)
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum NameScope {
    Namespace(Vec<Box<str>>),
    Owner(BamlFqn),
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum GeneratorIdent {
    ArgsLocal,
    WriterParam,
    SetterValueParam,
    OptsParam,
    BamlParam,
    BamlOptions,
    InvocationNamespace,
    TraceAlias,
    InvocationTarget,
    InvocationArguments,
    TypeBindings,
    InvocationValue,
    Invoke,
    InvokeAsync,
    EnsureRuntime,
    DetailNamespace,
    OpaqueState,
}

impl GeneratorIdent {
    pub(crate) fn token(self) -> &'static str {
        match self {
            GeneratorIdent::ArgsLocal => "args",
            GeneratorIdent::WriterParam => "w",
            GeneratorIdent::SetterValueParam => "v",
            GeneratorIdent::OptsParam => "opts",
            GeneratorIdent::BamlParam => "baml",
            GeneratorIdent::BamlOptions => "baml_options",
            GeneratorIdent::InvocationNamespace => "invocation",
            GeneratorIdent::TraceAlias => "trace",
            GeneratorIdent::InvocationTarget => "target",
            GeneratorIdent::InvocationArguments => "arguments",
            GeneratorIdent::TypeBindings => "type_bindings",
            GeneratorIdent::InvocationValue => "value",
            GeneratorIdent::Invoke => "invoke",
            GeneratorIdent::InvokeAsync => "invoke_async",
            GeneratorIdent::EnsureRuntime => "ensure_runtime",
            GeneratorIdent::DetailNamespace => "detail",
            GeneratorIdent::OpaqueState => "state_",
        }
    }
}

const CALLABLE_RESERVED: &[GeneratorIdent] = &[
    GeneratorIdent::ArgsLocal,
    GeneratorIdent::WriterParam,
    GeneratorIdent::SetterValueParam,
    GeneratorIdent::OptsParam,
    GeneratorIdent::BamlParam,
];

const NAMESPACE_RESERVED: &[GeneratorIdent] = &[
    GeneratorIdent::EnsureRuntime,
    GeneratorIdent::DetailNamespace,
    GeneratorIdent::BamlOptions,
    GeneratorIdent::InvocationNamespace,
    GeneratorIdent::TraceAlias,
    GeneratorIdent::InvocationTarget,
    GeneratorIdent::InvocationArguments,
    GeneratorIdent::TypeBindings,
    GeneratorIdent::InvocationValue,
    GeneratorIdent::Invoke,
    GeneratorIdent::InvokeAsync,
];

const CLASS_RESERVED: &[GeneratorIdent] = &[GeneratorIdent::OpaqueState];

fn reserved_in(scope_kind: CppNameKind, token: &str) -> bool {
    let set: &[GeneratorIdent] = match scope_kind {
        CppNameKind::Parameter => CALLABLE_RESERVED,
        CppNameKind::Namespace
        | CppNameKind::Function
        | CppNameKind::Class
        | CppNameKind::Enum
        | CppNameKind::TypeAlias
        | CppNameKind::OptsStruct => NAMESPACE_RESERVED,
        CppNameKind::Method | CppNameKind::Field => CLASS_RESERVED,
        CppNameKind::EnumVariant | CppNameKind::Setter => &[],
    };
    set.iter().any(|ident| ident.token() == token)
}

const CPP_KEYWORDS: &[&str] = &[
    "alignas",
    "alignof",
    "and",
    "and_eq",
    "bitand",
    "bitor",
    "compl",
    "not",
    "not_eq",
    "or",
    "or_eq",
    "xor",
    "xor_eq",
    "asm",
    "auto",
    "bool",
    "break",
    "case",
    "catch",
    "char",
    "class",
    "concept",
    "const",
    "constexpr",
    "continue",
    "default",
    "delete",
    "do",
    "double",
    "else",
    "enum",
    "explicit",
    "export",
    "extern",
    "false",
    "float",
    "for",
    "friend",
    "goto",
    "if",
    "inline",
    "int",
    "long",
    "mutable",
    "namespace",
    "new",
    "noexcept",
    "nullptr",
    "operator",
    "private",
    "protected",
    "public",
    "register",
    "requires",
    "return",
    "short",
    "signed",
    "sizeof",
    "static",
    "struct",
    "switch",
    "template",
    "this",
    "throw",
    "true",
    "try",
    "typedef",
    "typeid",
    "typename",
    "union",
    "unsigned",
    "using",
    "virtual",
    "void",
    "volatile",
    "while",
];

pub(crate) fn project(token: &str) -> String {
    let mut out: String = token
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() || out.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    if CPP_KEYWORDS.contains(&out.as_str()) {
        out.push('_');
    }
    out
}

pub(crate) fn fnv1a64(s: &str) -> u64 {
    let mut hash = ComponentHash::new();
    hash.bytes(s.as_bytes());
    hash.0
}

struct ComponentHash(u64);

impl ComponentHash {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn bytes(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.0 ^= u64::from(*b);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn component(&mut self, s: &str) {
        self.usize(s.len());
        self.bytes(s.as_bytes());
    }

    fn usize(&mut self, v: usize) {
        self.bytes(&(v as u64).to_le_bytes());
    }

    fn byte(&mut self, b: u8) {
        self.bytes(&[b]);
    }
}

fn collision_suffix(request: &NameRequest) -> String {
    const ALPHABET: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut hash = ComponentHash::new();
    hash.component(request.fqn.symbol.package().as_str());
    hash.usize(request.fqn.symbol.namespace().len());
    for segment in request.fqn.symbol.namespace() {
        hash.component(segment.as_str());
    }
    hash.component(request.fqn.symbol.name().as_str());
    hash.usize(request.fqn.members.len());
    for member in &request.fqn.members {
        hash.component(member);
    }
    hash.byte(request.kind.tag());

    let mut value = hash.0;
    let mut out = String::with_capacity(4);
    for _ in 0..4 {
        let digit = usize::try_from(value % 36).expect("a mod-36 digit fits in usize");
        out.push(char::from(ALPHABET[digit]));
        value /= 36;
    }
    out
}

pub(crate) struct CppNames {
    allocations: HashMap<NameRequest, CppName>,
    ns_paths: HashMap<Vec<Box<str>>, Vec<Box<str>>>,
    ns_children: HashMap<Vec<Box<str>>, BTreeSet<Box<str>>>,
}

impl CppNames {
    pub(crate) fn allocate(requests: &BTreeSet<NameRequest>) -> Self {
        let mut names = CppNames {
            allocations: HashMap::new(),
            ns_paths: HashMap::new(),
            ns_children: HashMap::new(),
        };
        names.ns_paths.insert(Vec::new(), Vec::new());

        let namespace_requests: BTreeSet<&NameRequest> = requests
            .iter()
            .filter(|r| r.kind == CppNameKind::Namespace)
            .collect();
        for group in group_by_scope_and_preferred(namespace_requests.iter().copied()) {
            names.allocate_group(group);
        }

        let other_requests: BTreeSet<&NameRequest> = requests
            .iter()
            .filter(|r| r.kind != CppNameKind::Namespace)
            .collect();
        for group in group_by_scope_and_preferred(other_requests.iter().copied()) {
            names.allocate_group(group);
        }
        names
    }

    pub(crate) fn get(&self, request: &NameRequest) -> &CppName {
        self.allocations.get(request).unwrap_or_else(|| {
            panic!("name not allocated (emitter bug): {request:?}");
        })
    }

    pub(crate) fn ns_path(&self, source: &[Box<str>]) -> &[Box<str>] {
        self.ns_paths
            .get(source)
            .map(Vec::as_slice)
            .unwrap_or_else(|| {
                panic!("namespace path not allocated (emitter bug): {source:?}");
            })
    }

    fn allocate_group(&mut self, group: Vec<&NameRequest>) {
        let scope_kind = group[0].kind;
        let preferred = preferred_token(group[0]);
        let needs_suffix = group.len() > 1
            || reserved_in(scope_kind, &preferred)
            || self.collides_with_namespace(group[0], &preferred);
        for request in group {
            let name = if needs_suffix {
                format!("{preferred}_{}", collision_suffix(request))
            } else {
                preferred.clone()
            };
            self.insert(request, name.into());
        }
    }

    fn collides_with_namespace(&self, request: &NameRequest, preferred: &str) -> bool {
        if request.kind == CppNameKind::Namespace {
            return false;
        }
        match request.fqn.scope() {
            NameScope::Namespace(path) => self
                .ns_children
                .get(&path)
                .is_some_and(|children| children.contains(preferred)),
            NameScope::Owner(_) => false,
        }
    }

    fn insert(&mut self, request: &NameRequest, name: Box<str>) {
        let source_ns: Vec<Box<str>> = source_ns(&request.fqn.symbol);
        if request.kind == CppNameKind::Namespace {
            let mut source_path = source_ns.clone();
            source_path.push(Box::from(request.fqn.symbol.name().as_str()));
            let mut allocated = self.ns_paths.get(&source_ns).cloned().unwrap_or_default();
            allocated.push(name.clone());
            self.ns_paths.insert(source_path, allocated);
            self.ns_children
                .entry(source_ns.clone())
                .or_default()
                .insert(name.clone());
        }
        let ns = self
            .ns_paths
            .get(&source_ns)
            .cloned()
            .unwrap_or_else(|| source_ns.iter().map(|s| Box::from(project(s))).collect());
        let wire = match request.kind {
            CppNameKind::OptsStruct | CppNameKind::Setter => None,
            CppNameKind::Parameter | CppNameKind::Field | CppNameKind::EnumVariant => request
                .fqn
                .members
                .last()
                .map(|m| BamlWireName::Key(m.clone())),
            _ => Some(BamlWireName::Symbol(request.fqn.symbol.clone())),
        };
        self.allocations.insert(
            request.clone(),
            CppName {
                canonical: CppIdent { ns, name },
                wire,
                kind: request.kind,
            },
        );
    }
}

fn preferred_token(request: &NameRequest) -> String {
    match &request.preferred {
        Some(preferred) => project(preferred),
        None => project(request.fqn.source_token()),
    }
}

fn group_by_scope_and_preferred<'a>(
    requests: impl Iterator<Item = &'a NameRequest>,
) -> Vec<Vec<&'a NameRequest>> {
    let mut grouped: BTreeMap<(NameScope, String), Vec<&'a NameRequest>> = BTreeMap::new();
    for request in requests {
        grouped
            .entry((request.fqn.scope(), preferred_token(request)))
            .or_default()
            .push(request);
    }
    grouped.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(ns: &[&str], name: &str) -> Name {
        Name::new(
            baml_base::Name::from("user"),
            ns.iter().map(|s| baml_base::Name::from(*s)).collect(),
            baml_base::Name::from(name),
        )
    }

    #[test]
    fn test_keyword_projection() {
        assert_eq!(project("void"), "void_");
        assert_eq!(project("value"), "value");
        assert_eq!(project("9lives"), "_9lives");
    }

    #[test]
    fn test_fnv1a64_known_vectors() {
        assert_eq!(fnv1a64(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64("a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a64("foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn test_single_request_gets_clean_name() {
        let req = NameRequest::new(BamlFqn::symbol(&name(&["a"], "Foo")), CppNameKind::Class);
        let mut set = BTreeSet::new();
        set.insert(req.clone());
        set.insert(NameRequest::new(
            BamlFqn::symbol(&name(&[], "a")),
            CppNameKind::Namespace,
        ));
        let names = CppNames::allocate(&set);
        assert_eq!(names.get(&req).declared(), "Foo");
        assert_eq!(
            names.get(&req).identifier().to_string(),
            "::baml_sdk::a::Foo"
        );
    }

    #[test]
    fn test_colliding_projections_get_stable_typed_suffixes() {
        let owner = BamlFqn::symbol(&name(&[], "f"));
        let a = NameRequest::new(owner.child("void"), CppNameKind::Parameter);
        let b = NameRequest::new(owner.child("void_"), CppNameKind::Parameter);
        let mut set = BTreeSet::new();
        set.insert(a.clone());
        set.insert(b.clone());
        let names = CppNames::allocate(&set);
        let named_a = names.get(&a).declared().to_string();
        let named_b = names.get(&b).declared().to_string();
        assert_ne!(named_a, named_b);
        assert!(named_a.starts_with("void__"));
        assert!(named_b.starts_with("void__"));
        assert_eq!(names.get(&a).wire().to_string(), "void");
        assert_eq!(names.get(&b).wire().to_string(), "void_");
        let again = CppNames::allocate(&set);
        assert_eq!(again.get(&a).declared(), named_a);
        assert_eq!(again.get(&b).declared(), named_b);
    }

    #[test]
    fn test_generator_locals_reserved_in_callable_scope() {
        let owner = BamlFqn::symbol(&name(&[], "f"));
        let req = NameRequest::new(owner.child("args"), CppNameKind::Parameter);
        let mut set = BTreeSet::new();
        set.insert(req.clone());
        let names = CppNames::allocate(&set);
        assert_ne!(names.get(&req).declared(), "args");
        assert_eq!(names.get(&req).wire().to_string(), "args");
    }

    #[test]
    fn test_invocation_facades_reserve_namespace_names_without_changing_wire_names() {
        for ident in [
            "trace",
            "target",
            "arguments",
            "type_bindings",
            "value",
            "invoke",
            "invoke_async",
        ] {
            let request = NameRequest::new(BamlFqn::symbol(&name(&[], ident)), CppNameKind::Class);
            let requests = BTreeSet::from([request.clone()]);
            let names = CppNames::allocate(&requests);
            assert_ne!(names.get(&request).declared(), ident);
            assert_eq!(
                names.get(&request).wire().to_string(),
                format!("user.{ident}")
            );
        }
    }

    #[test]
    fn test_same_preferred_in_different_scopes_no_collision() {
        let f = BamlFqn::symbol(&name(&[], "f"));
        let g = BamlFqn::symbol(&name(&[], "g"));
        let a = NameRequest::new(f.child("value"), CppNameKind::Parameter);
        let b = NameRequest::new(g.child("value"), CppNameKind::Parameter);
        let mut set = BTreeSet::new();
        set.insert(a.clone());
        set.insert(b.clone());
        let names = CppNames::allocate(&set);
        assert_eq!(names.get(&a).declared(), "value");
        assert_eq!(names.get(&b).declared(), "value");
    }
}
