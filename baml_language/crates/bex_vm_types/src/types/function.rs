use baml_base::Name;
use borsh::{BorshDeserialize, BorshSerialize};

use super::{BodyKey, FnPath, ImplBodyKey, InterfaceBound, ItemPath};
use crate::{AtomicValueSlot, Bytecode, HeapPtr, SysOp, TyTemplate, Value};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FunctionKind {
    Bytecode,

    SysOp(SysOp),

    NativeUnresolved,

    Native(*const (), Option<*const ()>),
}

#[allow(unsafe_code)]
unsafe impl Send for FunctionKind {}
#[allow(unsafe_code)]
unsafe impl Sync for FunctionKind {}

#[derive(BorshSerialize, BorshDeserialize)]
enum FunctionKindWire {
    Bytecode,
    SysOp(SysOp),
    NativeUnresolved,
}

impl BorshSerialize for FunctionKind {
    fn serialize<W: std::io::Write>(&self, writer: &mut W) -> std::io::Result<()> {
        let wire = match self {
            Self::Bytecode => FunctionKindWire::Bytecode,
            Self::SysOp(op) => FunctionKindWire::SysOp(*op),
            Self::NativeUnresolved | Self::Native(..) => FunctionKindWire::NativeUnresolved,
        };
        wire.serialize(writer)
    }
}

impl BorshDeserialize for FunctionKind {
    fn deserialize_reader<R: std::io::Read>(reader: &mut R) -> std::io::Result<Self> {
        Ok(match FunctionKindWire::deserialize_reader(reader)? {
            FunctionKindWire::Bytecode => Self::Bytecode,
            FunctionKindWire::SysOp(op) => Self::SysOp(op),
            FunctionKindWire::NativeUnresolved => Self::NativeUnresolved,
        })
    }
}

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub enum FunctionMeta {
    Llm,
    ModelInvoke,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum FunctionOrigin {
    UserDefined,
    Companion,
    Internal,
    Builtin,
    AutoDerive,
}

impl FunctionOrigin {
    pub const fn is_user_callable(self) -> bool {
        matches!(self, Self::UserDefined | Self::Companion | Self::AutoDerive)
    }

    pub const fn is_auto_derived(self) -> bool {
        matches!(self, Self::AutoDerive)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum FunctionIdentity {
    Declared(FnPath),
    InterfaceBody(BodyKey),
    Synthetic {
        parent: Box<SyntheticParent>,
        kind: SyntheticKind,
        ordinal: u32,
    },
    Init,
    InitLet(ItemPath),
    Entry(Box<str>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum SyntheticKind {
    Lambda,
    Tagged,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum SyntheticParent {
    Function(FunctionIdentity),
    Let(ItemPath),
}

impl FunctionIdentity {
    #[must_use]
    pub fn synthetic(parent: SyntheticParent, kind: SyntheticKind, ordinal: u32) -> Self {
        Self::Synthetic {
            parent: Box::new(parent),
            kind,
            ordinal,
        }
    }

    #[must_use]
    pub fn declared_name(&self) -> Option<&Name> {
        match self {
            Self::Declared(FnPath::Free(path)) => Some(&path.name),
            Self::Declared(FnPath::Method { name, .. }) => Some(name),
            Self::InterfaceBody(BodyKey::Default { method, .. }) => Some(method),
            Self::InterfaceBody(BodyKey::ImplMethod(body)) => Some(&body.method),
            Self::Synthetic { .. } | Self::Init | Self::InitLet(_) | Self::Entry(_) => None,
        }
    }

    #[must_use]
    pub fn is_interface_body(&self) -> bool {
        matches!(self, Self::InterfaceBody(_))
    }

    #[must_use]
    pub fn namespace(&self) -> &[Name] {
        match self {
            Self::Declared(FnPath::Free(path) | FnPath::Method { class: path, .. })
            | Self::InterfaceBody(BodyKey::Default {
                interface: path, ..
            }) => &path.namespace,
            Self::InterfaceBody(BodyKey::ImplMethod(_))
            | Self::Synthetic { .. }
            | Self::Init
            | Self::InitLet(_)
            | Self::Entry(_) => &[],
        }
    }

    #[must_use]
    pub fn tail(&self, label: Option<&Name>) -> String {
        match self {
            Self::Declared(FnPath::Free(path)) => path.name.to_string(),
            Self::Declared(FnPath::Method { class, name }) => format!("{}.{name}", class.name),
            Self::InterfaceBody(BodyKey::Default { interface, method }) => {
                format!("{}.{method}", interface.name)
            }
            Self::InterfaceBody(BodyKey::ImplMethod(body)) => impl_body_tail(body, label),
            Self::Synthetic {
                parent,
                kind,
                ordinal,
            } => {
                let kind = match kind {
                    SyntheticKind::Lambda => "lambda",
                    SyntheticKind::Tagged => "tagged",
                };
                let parent = match parent.as_ref() {
                    SyntheticParent::Function(function) => function.tail(label),
                    SyntheticParent::Let(path) => path.name.to_string(),
                };
                format!("<{kind}({parent}, {ordinal})>")
            }
            Self::Init => "$init".to_string(),
            Self::InitLet(path) => crate::init_let_helper_name(&path.render_under(label)),
            Self::Entry(callee) => format!("$entry::{callee}"),
        }
    }

    #[must_use]
    pub fn render(&self, label: Option<&Name>) -> String {
        match self {
            Self::Declared(_) | Self::InterfaceBody(_) => {
                let mut segments: Vec<&str> = Vec::new();
                if let Some(label) = label {
                    segments.push(label.as_str());
                }
                segments.extend(self.namespace().iter().map(Name::as_str));
                let tail = self.tail(label);
                segments.push(&tail);
                segments.join(".")
            }
            Self::Synthetic { .. } => format!(".{}", self.tail(label)),
            Self::Init | Self::InitLet(_) | Self::Entry(_) => self.tail(label),
        }
    }
}

fn impl_body_tail(body: &ImplBodyKey, label: Option<&Name>) -> String {
    struct BodySpelling<'a> {
        label: Option<&'a Name>,
    }
    impl BodySpelling<'_> {
        fn package(&self, path: &baml_type::wire::EdgePath) -> String {
            match self.label {
                Some(label) if path.is_own() => label.to_string(),
                _ => path.to_string(),
            }
        }
    }
    impl baml_type::TyRenderStrategy<baml_type::PathName> for BodySpelling<'_> {
        fn qtn(&self, head: &baml_type::PathName) -> String {
            std::iter::once(self.package(head.key()))
                .chain(head.namespace().iter().map(ToString::to_string))
                .chain(std::iter::once(head.name().to_string()))
                .collect::<Vec<_>>()
                .join(".")
        }

        fn type_var(&self, name: &Name) -> String {
            name.to_string()
        }
    }
    let spelling = BodySpelling { label };
    let display = |template: &baml_type::TyTemplate<baml_type::PathName>| {
        template.to_display_ty().render_with(&spelling)
    };
    let mut interface = format!(
        "{}.{}",
        spelling.package(&body.interface.package),
        body.interface.path
    );
    if !body.coherence.interface_args.is_empty() {
        let args: Vec<String> = body.coherence.interface_args.iter().map(display).collect();
        interface.push('<');
        interface.push_str(&args.join(", "));
        interface.push('>');
    }
    format!(
        "<({} as {interface})>.{}",
        display(&body.coherence.for_ty_pattern),
        body.method
    )
}

pub struct HotswapRedirect(AtomicValueSlot);

impl HotswapRedirect {
    #[inline]
    #[must_use]
    pub fn get(&self) -> Option<HeapPtr> {
        self.0.load_relaxed().as_object_ptr()
    }

    pub fn set(&self, replacement: Option<HeapPtr>) {
        self.0
            .store_relaxed(replacement.map_or(Value::NULL, Value::object));
    }
}

impl Default for HotswapRedirect {
    fn default() -> Self {
        Self(AtomicValueSlot::new(Value::NULL))
    }
}

impl Clone for HotswapRedirect {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl std::fmt::Debug for HotswapRedirect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "HotswapRedirect({:?})", self.get())
    }
}

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct Function {
    #[borsh(skip)]
    pub telemetry_function_id: Option<btel_types::FunctionId>,

    #[borsh(skip)]
    pub telemetry_registration: btel_types::FunctionRegistration,

    pub identity: FunctionIdentity,

    pub source_file: String,

    pub docstring: Option<String>,

    pub arity: usize,

    pub real_local_count: usize,

    pub bytecode: Bytecode,

    pub kind: FunctionKind,

    #[borsh(skip)]
    pub telemetry_policy_id: btel_types::TelemetryPolicyId,

    #[borsh(skip)]
    pub hotswap_redirect: HotswapRedirect,

    pub local_names: Vec<String>,

    pub debug_locals: Vec<crate::bytecode::DebugLocalScope>,

    pub span: baml_base::Span,

    pub return_type: TyTemplate,

    pub param_names: Vec<String>,

    pub param_types: Vec<TyTemplate>,

    pub param_has_default: Vec<bool>,

    pub display_type_params: Vec<String>,

    pub type_param_names: Vec<String>,

    pub generic_param_bounds: Vec<Vec<InterfaceBound>>,

    pub display_param_types: Vec<String>,

    pub display_return_type: String,

    pub throws_type: TyTemplate,

    pub origin: FunctionOrigin,

    pub native_key: Option<Box<str>>,

    pub body_meta: Option<FunctionMeta>,

    pub trace_passthrough: bool,

    #[borsh(skip)]
    pub owner: HeapPtr,
}

impl Function {
    #[must_use]
    pub fn frame_reserve(&self) -> usize {
        self.bytecode
            .compact
            .as_ref()
            .map_or(crate::stack_effect::UNVERIFIED_MAX_STACK, |code| {
                code.frame_slots
            })
    }

    #[must_use]
    pub fn name(&self) -> String {
        self.identity
            .render(super::owner::package_label(self.owner).as_ref())
    }

    #[must_use]
    pub fn inlined_name(&self, inlined: &crate::bytecode::InlineFrame) -> String {
        match &inlined.package {
            Some(label) => inlined.function.render(Some(label)),
            None => inlined
                .function
                .render(super::owner::package_label(self.owner).as_ref()),
        }
    }

    #[must_use]
    pub fn declared_name(&self) -> Option<&Name> {
        self.identity.declared_name()
    }

    #[must_use]
    pub fn is_interface_body(&self) -> bool {
        self.identity.is_interface_body()
    }
}

impl std::fmt::Display for Function {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "<fn {}>", self.name())
    }
}

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct Closure {
    pub function: HeapPtr,
    pub captures: Box<[Value]>,
    pub captured_type_args: Box<[crate::RealizedTy]>,
    #[borsh(skip)]
    pub identity_id: crate::IdentityId,
}

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct BoundMethod {
    pub function: HeapPtr,
    pub receiver: Value,
    pub type_args: Box<[crate::RealizedTy]>,
}

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct GenericFunction {
    pub function: crate::GlobalIndex,
    pub type_args: Box<[crate::RealizedTy]>,
    #[borsh(skip)]
    pub runtime_package: HeapPtr,
}

#[derive(Clone, Debug)]
pub struct HostClosure {
    pub handle: std::sync::Arc<bex_resource_types::HostValueArc>,
    pub ret_ty: Box<crate::RealizedTy>,
    pub throws_ty: Box<crate::RealizedTy>,
    pub arity: usize,
    pub params: Box<Vec<baml_type::RealizedFunctionParamTy<crate::TypeHead>>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum FunctionType {
    Any,
    Callable,
    SysOp,
}

impl std::fmt::Display for FunctionType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FunctionType::Any => write!(f, "any"),
            FunctionType::Callable => write!(f, "callable"),
            FunctionType::SysOp => write!(f, "sys_op"),
        }
    }
}

impl From<&FunctionKind> for FunctionType {
    fn from(value: &FunctionKind) -> Self {
        if matches!(value, FunctionKind::SysOp(_)) {
            FunctionType::SysOp
        } else {
            FunctionType::Callable
        }
    }
}

impl Function {
    fn optional_param_name(&self, index: usize) -> Option<&str> {
        self.param_has_default
            .get(index)
            .copied()
            .unwrap_or(false)
            .then(|| self.param_names.get(index).map(String::as_str))
            .flatten()
    }

    pub fn argument_layout(&self) -> baml_type::CallLayout {
        baml_type::CallLayout(
            (0..self.arity)
                .map(|index| self.optional_param_name(index).map(baml_type::Name::new))
                .collect(),
        )
    }

    pub fn argument_layout_is(&self, layout: &baml_type::CallLayout) -> bool {
        layout.len() == self.arity
            && layout
                .0
                .iter()
                .enumerate()
                .all(|(index, slot)| slot.as_deref() == self.optional_param_name(index))
    }
}

impl Function {
    pub fn telemetry_argument_layout(&self) -> Option<btel_types::ArgumentLayout> {
        (self.param_names.len() == self.arity).then(|| btel_types::ArgumentLayout {
            slots: self
                .param_names
                .iter()
                .map(|name| btel_types::ArgumentSlot {
                    receiver: name == "self",
                    name: Some(name.clone()),
                })
                .collect(),
        })
    }

    pub fn runtime_metadata(&self) -> Option<btel_types::FunctionMetadata> {
        let function_id = self.telemetry_function_id?;
        let label = super::owner::package_label(self.owner);
        let fqn = self.identity.render(label.as_ref());
        let display_name = self
            .identity
            .declared_name()
            .map_or_else(|| self.identity.tail(label.as_ref()), ToString::to_string);
        let package_name = label.as_ref().map(ToString::to_string);
        let namespace: Vec<String> = self
            .identity
            .namespace()
            .iter()
            .map(ToString::to_string)
            .collect();
        let under_label = |path: &super::LocalName| match &label {
            Some(label) => path.under(label).to_string(),
            None => path.to_string(),
        };
        let owner_type = match &self.identity {
            FunctionIdentity::Declared(FnPath::Method { class, .. }) => Some(
                btel_types::DefinitionKey(format!("class:{}", under_label(class))),
            ),
            FunctionIdentity::InterfaceBody(BodyKey::Default { interface, .. }) => Some(
                btel_types::DefinitionKey(format!("interface:{}", under_label(interface))),
            ),
            FunctionIdentity::Declared(FnPath::Free(_))
            | FunctionIdentity::InterfaceBody(BodyKey::ImplMethod(_))
            | FunctionIdentity::Synthetic { .. }
            | FunctionIdentity::Init
            | FunctionIdentity::InitLet(_)
            | FunctionIdentity::Entry(_) => None,
        };
        let (parent_function, lambda_path) = match &self.identity {
            FunctionIdentity::Synthetic { parent, .. } => {
                let parent = match parent.as_ref() {
                    SyntheticParent::Function(function) => Some(btel_types::DefinitionKey(
                        format!("function:{}", function.render(label.as_ref())),
                    )),
                    SyntheticParent::Let(_) => None,
                };
                (parent, Some(self.identity.tail(label.as_ref())))
            }
            _ => (None, None),
        };
        let source_file = (!self.source_file.is_empty()).then(|| self.source_file.clone());
        let source_span = Some(btel_types::SourceSpan {
            file_id: self.span.file_id.as_u32(),
            start: self.span.range.start().into(),
            end: self.span.range.end().into(),
        });

        Some(btel_types::FunctionMetadata {
            function_id,
            fqn: fqn.clone(),
            display_name,
            source_file,
            source_span,
            kind: self.kind.into(),
            origin: self.origin.into(),
            owner_type,
            parent_function,
            lambda_path,
            definition_key: Some(btel_types::DefinitionKey(format!("function:{fqn}"))),
            package_name,
            compilation_unit_hash: super::owner::package_compilation_unit_hash(self.owner)
                .map(|hash| hash.0),
            build_id: super::owner::package_build_id(self.owner),
            namespace,
            argument_layout: self.telemetry_argument_layout(),
            source_map: self.telemetry_source_map(),
            model_invoke: matches!(self.body_meta, Some(FunctionMeta::ModelInvoke)),
        })
    }

    pub fn telemetry_source_map(&self) -> Option<btel_types::SourceMap> {
        if !matches!(self.kind, FunctionKind::Bytecode) {
            return None;
        }
        let compact = self.bytecode.compact.as_ref()?;
        let clamp = |value: usize| u32::try_from(value).unwrap_or(u32::MAX);
        Some(btel_types::SourceMap {
            code_bytes: clamp(compact.code.len()),
            entries: compact
                .line_table
                .iter()
                .map(|entry| btel_types::SourceMapEntry {
                    pc: clamp(entry.pc),
                    file_id: entry.span.file_id.as_u32(),
                    start: entry.span.range.start().into(),
                    end: entry.span.range.end().into(),
                    line: clamp(entry.line),
                })
                .collect(),
        })
    }
}

impl From<crate::FunctionKind> for btel_types::RuntimeFunctionKind {
    fn from(value: crate::FunctionKind) -> Self {
        match value {
            crate::FunctionKind::Bytecode => Self::Bytecode,
            crate::FunctionKind::SysOp(op) => Self::SysOp(format!("{op:?}")),
            crate::FunctionKind::NativeUnresolved => Self::NativeUnresolved,
            crate::FunctionKind::Native(..) => Self::Native,
        }
    }
}

impl From<crate::FunctionOrigin> for btel_types::RuntimeFunctionOrigin {
    fn from(value: crate::FunctionOrigin) -> Self {
        match value {
            crate::FunctionOrigin::UserDefined => Self::UserDefined,
            crate::FunctionOrigin::Companion => Self::Companion,
            crate::FunctionOrigin::Internal => Self::Internal,
            crate::FunctionOrigin::Builtin => Self::Builtin,
            crate::FunctionOrigin::AutoDerive => Self::AutoDerive,
        }
    }
}
