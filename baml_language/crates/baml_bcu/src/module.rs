use std::fmt;

use baml_base::{Name, RustPayloadKind};
use baml_type::{
    ClassCrossing, MediaKind, StructuralInterface, WireName,
    wire::{DepSlot, Dependencies, Digest},
};
use borsh::{BorshDeserialize, BorshSerialize};
use sha2::Digest as _;

use crate::{
    ids::{
        BcuFileId, BcuSpan, Func, FuncId, Global, GlobalId, GlobalRef, SymbolTable, TypeDef,
        TypeDefId, TypeDefRef,
    },
    mir::{
        ImplKey, ImplRule, MirFunction, MirVisitorMut, RealizedTy, RuntimeInterface, RuntimeTy,
        TyTemplate,
    },
};

#[derive(Debug, Clone, PartialEq, BorshSerialize)]
pub struct BcuModule(BcuModuleTables);

impl std::ops::Deref for BcuModule {
    type Target = BcuModuleTables;

    fn deref(&self) -> &BcuModuleTables {
        &self.0
    }
}

impl BcuModule {
    pub fn into_tables(self) -> BcuModuleTables {
        self.0
    }

    pub(crate) fn from_arranged(tables: BcuModuleTables) -> Result<Self, NotDeterministic> {
        match tables.arrangement_fault() {
            None => Ok(Self(tables)),
            Some(fault) => Err(NotDeterministic(fault)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the module is not in deterministic form: {0}")]
pub struct NotDeterministic(&'static str);

impl BorshDeserialize for BcuModule {
    fn deserialize_reader<R: std::io::Read>(reader: &mut R) -> std::io::Result<Self> {
        Self::from_arranged(BcuModuleTables::deserialize_reader(reader)?)
            .map_err(|fault| std::io::Error::new(std::io::ErrorKind::InvalidData, fault))
    }
}

#[derive(Debug, Clone, PartialEq, BorshSerialize, BorshDeserialize)]
pub struct BcuModuleTables {
    pub meta_digest: Digest,
    pub compiler_version: String,
    pub claimed_version: Option<String>,
    pub dependencies: Dependencies,

    pub files: Vec<String>,
    pub file_line_starts: Vec<Vec<u32>>,
    pub foreign_file_owners: Vec<(BcuFileId, DepSlot)>,
    pub type_defs: SymbolTable<TypeDef, LocalTypeDef, TypeDefRef>,
    pub globals: SymbolTable<Global, LocalGlobal, GlobalRef>,
    pub funcs: SymbolTable<Func, LocalFunc, FuncKey>,

    pub impl_rules: Vec<ImplRule>,
    pub global_init_order: Vec<(FuncId, GlobalId)>,
    pub init_func: Option<FuncId>,
    pub test_init: Option<FuncId>,
    pub well_known_types: Vec<(WellKnownType, TypeDefId)>,
}

#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, BorshSerialize, BorshDeserialize,
)]
#[borsh(use_discriminant = true)]
pub enum WellKnownType {
    DivisionByZero = 0,
    IndexOutOfBounds = 1,
    InvalidFieldAccess = 2,
    MapKeyNotFound = 3,
    StackOverflow = 4,
    AssertionFailed = 5,
    Unreachable = 6,
    Cancelled = 7,
    UserPanic = 8,
    Exit = 9,
    AllocFailure = 10,
    HostUnavailable = 11,
    NegativeBitShift = 12,
    SdkPanic = 13,
    HostContractViolation = 14,
    Todo = 15,
    InvalidArgument = 16,
    ErrorContext = 17,
    StackTrace = 18,
    StackFrame = 19,
    JsonParseError = 20,
    JsonDecodeError = 21,
    JsonSerializationError = 22,
    DefaultHasher = 23,
    OrderingEnum = 24,
}

impl WellKnownType {
    pub const fn expected_fields(self) -> Option<&'static [&'static str]> {
        match self {
            Self::DivisionByZero => Some(&["dividend"]),
            Self::IndexOutOfBounds => Some(&["index", "length"]),
            Self::InvalidFieldAccess => Some(&["field_index", "field_count"]),
            Self::MapKeyNotFound => Some(&["key"]),
            Self::StackOverflow
            | Self::AssertionFailed
            | Self::Unreachable
            | Self::Cancelled
            | Self::UserPanic
            | Self::AllocFailure
            | Self::NegativeBitShift
            | Self::SdkPanic
            | Self::Todo
            | Self::InvalidArgument
            | Self::JsonParseError => Some(&["message"]),
            Self::Exit => Some(&["code"]),
            Self::HostUnavailable => Some(&["resource", "message"]),
            Self::HostContractViolation => Some(&["message", "class_name", "language"]),
            Self::ErrorContext => Some(&["error", "stack_trace", "cause"]),
            Self::StackTrace => Some(&["frames"]),
            Self::StackFrame => Some(&["file", "line", "function_name"]),
            Self::JsonDecodeError => Some(&["message", "path"]),
            Self::JsonSerializationError => Some(&["message", "path", "reason"]),
            Self::DefaultHasher => Some(&[]),
            Self::OrderingEnum => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum FuncKey {
    Free(WireName),
    Method { class: TypeDefId, name: Name },
    InterfaceDefault { interface: TypeDefId, name: Name },
    ImplMethod {
        slot: DepSlot,
        impl_key: Box<ImplKey>,
        name: Name,
    },
    GlobalInit(GlobalId),
    PackageInit,
    TestInit,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalTypeDef {
    pub namespace: Vec<Name>,
    pub name: Name,
    pub decl: LocalTypeDecl,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum LocalTypeDecl {
    Class(LocalClassDecl),
    Enum(LocalEnumDecl),
    Interface(LocalInterfaceDecl),
    RecursiveTypeAlias {
        definition: RealizedTy,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct RustClassMeta {
    pub crate_name: Option<Name>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
#[allow(non_snake_case)]
pub struct LocalClassDecl {
    pub fields: Vec<LocalClassField>,
    pub description: Option<String>,
    pub alias: Option<String>,
    pub docstring: Option<String>,
    pub stream_done: bool,
    pub redact: bool,
    pub is_panic: bool,
    pub declared_crossing: ClassCrossing,
    pub media: Option<MediaKind>,
    pub rust_type__vm_only: Option<RustPayloadKind>,
    pub rust: Option<RustClassMeta>,
    pub generic_param_count: u32,
    pub methods: Vec<(Name, FuncId)>,
    pub cleanup: Option<FuncId>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
#[allow(clippy::struct_excessive_bools)]
pub struct LocalClassField {
    pub name: Name,
    pub ty: RuntimeTy,
    pub template: TyTemplate,
    pub description: Option<String>,
    pub alias: Option<String>,
    pub docstring: Option<String>,
    pub skip: bool,
    pub stream_done: bool,
    pub must_exist: bool,
    pub json_rename: Option<String>,
    pub json_flatten: bool,
    pub json_fallback: bool,
    pub json_omit_null: bool,
    pub redact: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalEnumDecl {
    pub variants: Vec<LocalEnumVariant>,
    pub description: Option<String>,
    pub alias: Option<String>,
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalEnumVariant {
    pub name: Name,
    pub description: Option<String>,
    pub alias: Option<String>,
    pub docstring: Option<String>,
    pub skip: bool,
    pub json_rename: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalInterfaceDecl {
    pub args: Vec<(Name, Vec<RuntimeInterface>)>,
    pub requires: Vec<RuntimeInterface>,
    pub assoc: Vec<(Name, Option<RuntimeInterface>)>,
    pub fields: Vec<LocalInterfaceField>,
    pub methods: Vec<LocalInterfaceMethod>,
    pub structural_default: Option<(StructuralInterface, Vec<(Name, FuncId)>)>,
    pub in_class_only: bool,
}

impl LocalInterfaceDecl {
    pub fn method_default(&self, method: &LocalInterfaceMethod) -> Option<FuncId> {
        method.default.or_else(|| {
            let (_, methods) = self.structural_default.as_ref()?;
            methods
                .iter()
                .find(|(n, _)| n == &method.name)
                .map(|&(_, f)| f)
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalInterfaceField {
    pub name: Name,
    pub ty: RuntimeTy,
    pub docstring: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalInterfaceMethod {
    pub name: Name,
    pub args: Vec<RuntimeTy>,
    pub kwargs: Vec<(Name, RuntimeTy)>,
    pub returns: RuntimeTy,
    pub errors: RuntimeTy,
    pub default: Option<FuncId>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalGlobal {
    pub namespace: Vec<Name>,
    pub name: Name,
    pub ty: RuntimeTy,
    pub span: Option<BcuSpan>,
}

#[derive(Debug, Clone, PartialEq, BorshSerialize, BorshDeserialize)]
pub struct LocalFunc {
    pub key: FuncKey,
    pub file: Option<BcuFileId>,
    pub body: MirFunction,
}

artifact_methods!(BcuModule, BcuModule, ".bcu");

impl BcuModule {
    pub fn has_rust(&self) -> bool {
        let has_function = self.funcs.locals().iter().any(|function| {
            matches!(
                function.body.kind,
                crate::mir::MirFunctionKind::Builtin { rust: Some(_), .. }
            )
        });
        let has_class = self
            .type_defs
            .locals()
            .iter()
            .any(|ty| matches!(&ty.decl, LocalTypeDecl::Class(class) if class.rust.is_some()));
        has_function || has_class
    }

    pub fn semantic_digest(&self) -> Digest {
        struct Sha256Writer(sha2::Sha256);
        impl std::io::Write for Sha256Writer {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.update(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        struct StripSpans;
        impl MirVisitorMut for StripSpans {
            fn visit_span(&mut self, span: &mut Option<BcuSpan>) {
                *span = None;
            }
        }

        fn hash_borsh<T: BorshSerialize + ?Sized>(writer: &mut Sha256Writer, val: &T) {
            val.serialize(writer)
                .unwrap_or_else(|_| unreachable!("hashing BcuModule into Sha256 is infallible"));
        }

        let mut writer = Sha256Writer(sha2::Sha256::new());
        writer.0.update(b"baml-bcu-semantic-v1");

        hash_borsh(&mut writer, &self.meta_digest);
        hash_borsh(&mut writer, &self.compiler_version);
        hash_borsh(&mut writer, &self.claimed_version);
        hash_borsh(&mut writer, &self.dependencies);
        hash_borsh(&mut writer, &self.type_defs);

        hash_borsh(
            &mut writer,
            &u32::try_from(self.globals.locals().len()).expect("globals fit u32"),
        );
        for g in self.globals.locals() {
            hash_borsh(&mut writer, &g.namespace);
            hash_borsh(&mut writer, &g.name);
            hash_borsh(&mut writer, &g.ty);
        }
        hash_borsh(&mut writer, self.globals.imports());

        hash_borsh(
            &mut writer,
            &u32::try_from(self.funcs.locals().len()).expect("funcs fit u32"),
        );
        for f in self.funcs.locals() {
            hash_borsh(&mut writer, &f.key);
            let norm_file: Option<String> = f
                .file
                .and_then(|fid| self.files.get(fid.as_usize()))
                .map(|p| p.replace('\\', "/"));
            hash_borsh(&mut writer, &norm_file);
            let mut stripped = f.body.clone();
            StripSpans.visit_function(&mut stripped);
            hash_borsh(&mut writer, &stripped);
        }
        hash_borsh(&mut writer, self.funcs.imports());

        hash_borsh(&mut writer, &self.impl_rules);
        hash_borsh(&mut writer, &self.global_init_order);
        hash_borsh(&mut writer, &self.init_func);
        hash_borsh(&mut writer, &self.test_init);
        hash_borsh(&mut writer, &self.well_known_types);

        writer.0.finalize().into()
    }
}

impl BcuModuleTables {
    pub fn format_text(&self) -> String {
        crate::module_text::format_bcu_module(self)
    }
}

impl fmt::Display for BcuModuleTables {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        crate::module_text::fmt_bcu_module(self, f)
    }
}

impl fmt::Display for BcuModule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
