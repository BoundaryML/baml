use crate::{
    AbiSlot, AbiUsize, ClassObject, EnumObject, ImplRuleObject, InterfaceObject, Object,
    ObjectHeader, ObjectLayout, RawFunctionObject, SharedStr, ThinPtr, TypeAliasObject, Value,
    arena::{ArenaList, ArenaMap, ArenaOption, PackageArena},
};

#[derive(crate::Bake)]
#[bake(object_layout = Package)]
#[repr(C, align(16))]
pub struct PackageObject {
    pub(crate) header: ObjectHeader,
    pub kind: PackageKind,
    pub claimed_name: SharedStr,
    pub claimed_version: SharedStr,
    #[bake(as = crate::OwnArena)]
    arena: ThinPtr<PackageArena>,
    pub dependencies: ArenaList<Edge>,
    pub classes: ArenaMap<LocalName, ThinPtr<ClassObject>>,
    pub enums: ArenaMap<LocalName, ThinPtr<EnumObject>>,
    pub free_functions: ArenaMap<LocalName, ThinPtr<RawFunctionObject>>,
    pub interfaces: ArenaMap<LocalName, ThinPtr<InterfaceObject>>,
    pub impl_rules: ArenaMap<ThinPtr<InterfaceObject>, ArenaList<ImplRuleObject>>,
    pub type_aliases: ArenaMap<LocalName, ThinPtr<TypeAliasObject>>,
    pub global_consts: ArenaMap<LocalName, Value>,
    #[bake(as = ArenaMap<LocalName, crate::BakedGlobalSlot>)]
    pub global_slots: ArenaMap<LocalName, u32>,
    pub surface: ArenaOption<PackageSurface>,
    pub metadata: ArenaOption<()>,
}

impl PackageObject {
    #[expect(clippy::too_many_arguments)]
    pub const fn new(
        kind: PackageKind,
        claimed_name: SharedStr,
        claimed_version: SharedStr,
        arena: ThinPtr<PackageArena>,
        dependencies: ArenaList<Edge>,
        classes: ArenaMap<LocalName, ThinPtr<ClassObject>>,
        enums: ArenaMap<LocalName, ThinPtr<EnumObject>>,
        free_functions: ArenaMap<LocalName, ThinPtr<RawFunctionObject>>,
        interfaces: ArenaMap<LocalName, ThinPtr<InterfaceObject>>,
        impl_rules: ArenaMap<ThinPtr<InterfaceObject>, ArenaList<ImplRuleObject>>,
        type_aliases: ArenaMap<LocalName, ThinPtr<TypeAliasObject>>,
        global_consts: ArenaMap<LocalName, Value>,
        global_slots: ArenaMap<LocalName, u32>,
        surface: ArenaOption<PackageSurface>,
        metadata: ArenaOption<()>,
    ) -> Self {
        Self {
            header: ObjectHeader::new(ObjectLayout::Package),
            kind,
            claimed_name,
            claimed_version,
            arena,
            dependencies,
            classes,
            enums,
            free_functions,
            interfaces,
            impl_rules,
            type_aliases,
            global_consts,
            global_slots,
            surface,
            metadata,
        }
    }

    pub const fn arena(&self) -> ThinPtr<PackageArena> {
        self.arena
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct PackageSurface {
    ptr: AbiSlot<core::ptr::NonNull<u8>>,
    len: AbiUsize,
}

impl PackageSurface {
    pub(crate) const PTR_OFFSET: usize = core::mem::offset_of!(Self, ptr);
    pub(crate) const LEN_OFFSET: usize = core::mem::offset_of!(Self, len);

    #[expect(unsafe_code)]
    pub const unsafe fn from_raw_parts(ptr: core::ptr::NonNull<u8>, len: usize) -> Self {
        Self {
            ptr: AbiSlot::new(ptr),
            len: AbiUsize::new(len),
        }
    }

    pub const fn bytes(&self) -> &[u8] {
        #[expect(unsafe_code)]
        unsafe {
            core::slice::from_raw_parts(self.ptr.get().as_ptr(), self.len.get())
        }
    }
}

#[derive(crate::Bake)]
#[repr(C)]
pub struct LocalName {
    pub name: SharedStr,
    pub namespace: SharedStr,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, crate::Bake)]
#[repr(C, u8)]
pub enum PackageKind {
    Language(LangPackage),
    #[default]
    Ordinary,
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, borsh::BorshSerialize, borsh::BorshDeserialize,
)]
#[repr(u8)]
pub enum LangPackage {
    Baml,
    Reflect,
    Ai,
    Log,
    Trace,
    Testing,
    Assert,
    Openai,
    Anthropic,
    Typesafeai,
    Google,
    Aws,
    Vercel,
    ClaudeCode,
    Codex,
}

impl LangPackage {
    pub const fn manifest_name(self) -> &'static str {
        match self {
            Self::Baml => "baml",
            Self::Reflect => "reflect",
            Self::Ai => "ai",
            Self::Log => "log",
            Self::Trace => "trace",
            Self::Testing => "testing",
            Self::Assert => "assert",
            Self::Openai => "openai",
            Self::Anthropic => "anthropic",
            Self::Typesafeai => "typesafeai",
            Self::Google => "google",
            Self::Aws => "aws",
            Self::Vercel => "vercel",
            Self::ClaudeCode => "claude_code",
            Self::Codex => "codex",
        }
    }
}

#[derive(Clone, crate::Bake)]
#[repr(C)]
pub struct Edge {
    pub name: SharedStr,
    pub target: ThinPtr<Object>,
    pub kind: EdgeKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum EdgeKind {
    Dependency,
    ReExported,
}
