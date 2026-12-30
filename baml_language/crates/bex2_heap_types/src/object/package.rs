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
    /// Lifetime of `arena`
    pub dependencies: ArenaList<Edge>,
    pub classes: ArenaMap<LocalName, ThinPtr<ClassObject>>,
    pub enums: ArenaMap<LocalName, ThinPtr<EnumObject>>,
    pub free_functions: ArenaMap<LocalName, ThinPtr<RawFunctionObject>>,
    pub interfaces: ArenaMap<LocalName, ThinPtr<InterfaceObject>>,
    pub impl_rules: ArenaMap<ThinPtr<InterfaceObject>, ArenaList<ImplRuleObject>>,
    pub type_aliases: ArenaMap<LocalName, ThinPtr<TypeAliasObject>>,
    pub global_consts: ArenaMap<LocalName, Value>,
    /// Static global variable slots indexing into per-`Runtime` GC-traced `Runtime::globals`.
    #[bake(as = ArenaMap<LocalName, crate::BakedGlobalSlot>)]
    pub global_slots: ArenaMap<LocalName, u32>,
    /// What a compiler needs to compile against the package: set on packages
    /// loaded at run time, `None` on packages compiled ahead of time (whose
    /// surface is in the host image).
    pub surface: ArenaOption<PackageSurface>,
    /// TODO: telemetry metadata BEP-085 look at `bex_vm_types`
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

    /// Where the declarations of the package and their lists are.
    pub const fn arena(&self) -> ThinPtr<PackageArena> {
        self.arena
    }
}

/// The serialized compile surface of a package loaded at run time: its
/// interface, bytecode unit, and dependency edges, in the encoding of the
/// compiler that produced it. The bytes are owned by the runtime's package
/// registry and live as long as the package.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct PackageSurface {
    ptr: AbiSlot<core::ptr::NonNull<u8>>,
    len: AbiUsize,
}

impl PackageSurface {
    pub(crate) const PTR_OFFSET: usize = core::mem::offset_of!(Self, ptr);
    pub(crate) const LEN_OFFSET: usize = core::mem::offset_of!(Self, len);

    /// Refers to `len` bytes at `ptr`.
    ///
    /// # Safety
    ///
    /// The bytes must stay valid and unchanged as long as any package holds
    /// the surface.
    #[expect(unsafe_code)]
    pub const unsafe fn from_raw_parts(ptr: core::ptr::NonNull<u8>, len: usize) -> Self {
        Self {
            ptr: AbiSlot::new(ptr),
            len: AbiUsize::new(len),
        }
    }

    /// The surface bytes.
    pub const fn bytes(&self) -> &[u8] {
        // SAFETY: `from_raw_parts` guarantees the bytes.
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

/// What a package is, as opposed to how another package reaches it
/// ([`EdgeKind`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, crate::Bake)]
#[repr(C, u8)]
pub enum PackageKind {
    /// One of the standard library's packages, and which: shipped with the
    /// toolchain and reached by every package under its fixed name without
    /// being declared — the prelude. A dependency slot binds one by this identity
    /// and carries no interface fingerprint (`Locator::Prelude`). The
    /// language's own implementation reaches the package by this identity
    /// (a `baml_base::LangItem` names a declaration of it), so
    /// an executable holds at most one package per language package.
    Language(LangPackage),
    /// Any other package: the program's root or one of its dependencies, a
    /// `Package.compile` result, a session, a `with_types` view.
    #[default]
    Ordinary,
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, borsh::BorshSerialize, borsh::BorshDeserialize,
)]
#[repr(u8)]
pub enum LangPackage {
    /// The core package: builtin companion classes, `baml.panics`, `baml.ops`.
    Baml,
    /// Reflection: `reflect.Type`, `reflect.AnyFunction`, `reflect.AnyClass`
    /// and the sealed `reflect.<Kind>` views.
    Reflect,
    /// LLM specs, clients and agents; prompt template lowering names its
    /// declarations.
    Ai,
    /// The `log` package, whose `info`/`debug`/`warn`/`error` are the
    /// compiler intrinsics MIR lowers to log statements.
    Log,
    /// Invocation tracing options accepted by the reserved `$trace` argument.
    Trace,
    /// The test harness: a `test` block lowers to a registrar over its
    /// `TestCollector`.
    Testing,
    /// Assertions for test bodies.
    Assert,
    /// A provider package: the client classes a `"provider/model"` shorthand
    /// constructs.
    Openai,
    /// See [`Self::Openai`].
    Anthropic,
    /// See [`Self::Openai`].
    Typesafeai,
    /// See [`Self::Openai`].
    Google,
    /// See [`Self::Openai`].
    Aws,
    /// See [`Self::Openai`].
    Vercel,
    /// See [`Self::Openai`].
    ClaudeCode,
    /// See [`Self::Openai`].
    Codex,
    /// Schema-aligned parsing (`sap.parse`, `sap.coerce`, `sap.FromLlmOutput`).
    Sap,
    Ast,
}

impl LangPackage {
    /// Returns the canonical manifest / source package name for this built-in package.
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
            Self::Sap => "sap",
            Self::Ast => "ast",
        }
    }
}

/// An entry of a package's edge table on the heap: a package, or a class or
/// enum declaration belonging to no package (a `with_types` view's minted
/// declaration); the object at `target` says which.
#[derive(Clone, crate::Bake)]
#[repr(C)]
pub struct Edge {
    /// Edge name under which this package reaches `target` (e.g. `"dep"`, `"baml"`).
    pub name: SharedStr,
    /// Usually a [`PackageObject`] but could also be an anonymous declaration
    pub target: ThinPtr<Object>,
    pub kind: EdgeKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum EdgeKind {
    Dependency,
    ReExported,
}
