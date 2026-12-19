pub mod bytecode;
pub mod cancellation;
pub mod class_builder;
pub mod csv;
mod csv_record;
pub mod errors;
pub mod float_order;
pub mod head_walk;
pub mod heap_ptr;
pub mod http;
pub mod identity;
pub mod indexable;
mod interface_witness;
pub mod lazy_biased_mutex;
pub mod limit;
pub mod media;
pub mod meter;
pub mod monitor;
pub mod network;
pub mod op_output;
mod owned_state;
pub mod prompt;
pub mod relink;
pub mod resource;
mod roots;
pub mod runtime_compile;
pub mod rust_data;
pub mod stack_effect;
pub mod trace;
pub mod type_head;
pub mod types;

pub use bex_str::BexStr;
pub use btel_types::{DefinitionCell, FunctionRegistration, TelemetryPolicyId};
pub use bytecode::{BinOp, Bytecode, CmpOp, Instruction, JumpTableData, UnaryOp};
pub use csv_record::{CsvCell, CsvHeader, CsvRecord};
pub use heap_ptr::HeapPtr;
pub use indexable::{
    GlobalIndex, GlobalPool, ObjectIndex, ObjectPool, SharedGlobals, StackIndex, VmGlobals,
};
pub use interface_witness::InterfaceWitness;
pub use limit::{Admission, AdmissionTicket, LimitInner, LimitSet, PermitState};
pub use media::{MediaContent, MediaValue};
pub use meter::{AllocDebt, Meter};
pub use monitor::{MonitorTable, Waiter};
pub use op_output::OpOutput;
pub use owned_state::OwnedState;
pub use prompt::{PromptAst, PromptAstSimple, StructuredMessage};
pub use roots::{
    CollectRoots, ForwardRoots, Forwarding, NothingCollected, PermitProof, RootHaver, RootHaverExt,
    RootVisitor, Survival, Weak,
};
pub use runtime_compile::{
    DeclFingerprints, MountHead, RecordBuild, RuntimeCompileDiagnostic, RuntimeCompileRequest,
    RuntimeDiagnosticAnnotation, RuntimeDiagnosticDetails, RuntimeDiagnosticHighlight,
    RuntimeDiagnosticHighlightKind, RuntimeDiagnosticPhase, RuntimeDiagnosticRelatedInfo,
    RuntimeDiagnosticSeverity, RuntimeMountEdge, RuntimeMountSurface, RuntimeMountedAlias,
    RuntimeMountedClass, RuntimeMountedEnum, RuntimeMountedFieldAttrs, RuntimeMountedImpl,
    RuntimeMountedVariantAttrs, RuntimePackageIdentity, RuntimePackageMount,
    RuntimeProjectedSurface, RuntimeReExport, RuntimeReExportKind, RuntimeSourceSpan,
};
pub use rust_data::{
    BexRustData, MeteredGuard, MeteredMutex, RetainedBytes, RetainedFootprint, RustDataArc,
    TestRustData,
};
pub use thin_vec::ThinVec;
pub use type_head::TypeHead;

const INIT_LET_HELPER_PREFIX: &str = "$init_let.";

#[must_use]
pub fn init_let_helper_name(global: &str) -> String {
    format!("{INIT_LET_HELPER_PREFIX}{global}")
}

#[must_use]
pub fn init_let_helper_global(function_name: &str) -> Option<&str> {
    function_name.strip_prefix(INIT_LET_HELPER_PREFIX)
}

pub type RuntimeTy = baml_type::RuntimeTy<TypeHead>;

pub type RealizedTy = baml_type::RealizedTy<TypeHead>;

pub type TyTemplate = baml_type::TyTemplate<TypeHead>;

pub type RuntimeInterface = baml_type::RuntimeInterface<TypeHead>;

pub type Interface = baml_type::Interface<TypeHead>;

pub type Ty = baml_type::Ty<TypeHead>;

pub type ConcreteRealizedTy = baml_type::ConcreteRealizedTy<TypeHead>;

pub type RealizedFunctionParamTy = baml_type::RealizedFunctionParamTy<TypeHead>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnnameableHead(pub baml_type::typetag::TypeTag);

impl std::fmt::Display for UnnameableHead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "type head #{} names no loaded declaration",
            self.0.as_i64()
        )
    }
}

impl std::error::Error for UnnameableHead {}

pub use types::{
    ArrayContainer, ArrayReadGuard, ArrayWriteGuard, AtomicValueSlot, BodyKey, BoundMethod,
    CLEANED, Class, ClassBody, ClassField, ClassLayout, ClassMethodDef, ClassShape, CleanupLatch,
    CleanupSubject, ConstValue, DeclPath, DeclarationName, EntryId, Enum, EnumVariant, FORWARDED,
    Field, FieldRef, FloatBits, FnPath, Function, FunctionKind, FunctionMeta, FunctionOrigin,
    Future, FutureRead, GenericFunction, HEADER_FLAGS, HostClosure, IdentityId, ImplBodyCoherence,
    ImplBodyKey, ImplCoherenceKey, InstanceRef, InterfaceBound, InterfaceKey, ItemPath,
    LockedContainer, LockedReadGuard, LockedWriteGuard, MapContainer, MapData, MapEntry,
    MapEpochChanged, MapKeyUndecided, MapReadGuard, MapWriteGuard, OBJECT_BODY, OBJECT_CELL_WORDS,
    Object, ObjectType, PanicClass, Program, RenderedCallable, RustInstance, RustPayload, SlotKind,
    SlotKindMismatch, SpelledBound, SysOp, SysOpErrorCategory, SysOpPanicCategory, Tuple,
    TupleShapeMismatch, Uint8ArrayContainer, Uint8ArrayReadGuard, Uint8ArrayWriteGuard,
    Unbuildable, Value, ValueKind, Variant, WORD_BYTES, format_float, map_int_hash, map_key_hasher,
    map_string_hash, payload, sys_op_for_path, type_tags,
};

pub struct EarlyYieldCheck {
    gc_pressure: Option<::std::sync::Arc<::std::sync::atomic::AtomicBool>>,
    counter: u64,
    interval: u64,
    #[cfg(not(target_arch = "wasm32"))]
    park_requested: ::std::sync::Arc<::std::sync::atomic::AtomicBool>,
}

pub const EARLY_YIELD_INTERVAL: u64 = 1 << 25;

impl EarlyYieldCheck {
    #[must_use]
    pub fn with_gc_pressure(
        mut self,
        pressure: ::std::sync::Arc<::std::sync::atomic::AtomicBool>,
        interval: u64,
    ) -> Self {
        assert!(interval > 0);
        self.gc_pressure = Some(pressure);
        self.interval = interval;
        self.counter = interval;
        self
    }
    #[cfg(target_arch = "wasm32")]
    #[expect(clippy::new_without_default)]
    pub const fn new() -> Self {
        Self {
            gc_pressure: None,
            counter: EARLY_YIELD_INTERVAL,
            interval: EARLY_YIELD_INTERVAL,
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn new(park_requested: ::std::sync::Arc<::std::sync::atomic::AtomicBool>) -> Self {
        Self {
            gc_pressure: None,
            counter: EARLY_YIELD_INTERVAL,
            interval: EARLY_YIELD_INTERVAL,
            park_requested,
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_interval(
        park_requested: ::std::sync::Arc<::std::sync::atomic::AtomicBool>,
        interval: u64,
    ) -> Self {
        assert!(
            interval > 0,
            "early-yield interval must be greater than zero"
        );
        Self {
            gc_pressure: None,
            counter: interval,
            interval,
            park_requested,
        }
    }
    #[allow(clippy::inline_always)]
    #[inline(always)]
    pub fn should_early_yield(&mut self) -> bool {
        self.tick() && self.poll()
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    pub fn tick(&mut self) -> bool {
        self.counter -= 1;
        self.counter == 0
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    pub fn tick_unless_due(&mut self) -> bool {
        if self.counter > 1 {
            self.counter -= 1;
            true
        } else {
            false
        }
    }

    #[inline]
    pub fn poll_soon(&mut self) {
        self.counter = 1;
    }

    #[cold]
    #[inline(never)]
    pub fn poll(&mut self) -> bool {
        self.counter = self.interval;

        if self
            .gc_pressure
            .as_ref()
            .is_some_and(|p| p.load(::std::sync::atomic::Ordering::Relaxed))
        {
            return true;
        }

        #[cfg(target_arch = "wasm32")]
        {

            if self.gc_pressure.is_some() {
                return true;
            }
            self.counter > (1 << 16)
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.park_requested
                .load(::core::sync::atomic::Ordering::Relaxed)
        }
    }
    pub const fn reset(&mut self) {
        self.counter = self.interval;
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use ::std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    use super::EarlyYieldCheck;

    const TEST_INTERVAL: u64 = 1 << 10;
    const POLL_WINDOW: u64 = TEST_INTERVAL + 100;

    #[test]
    fn flag_false_never_yields() {
        let flag = Arc::new(AtomicBool::new(false));
        let mut check = EarlyYieldCheck::with_interval(flag, TEST_INTERVAL);
        for _ in 0..10_000 {
            assert!(!check.should_early_yield());
        }
    }

    #[test]
    fn flag_true_yields_within_poll_window() {
        let flag = Arc::new(AtomicBool::new(true));
        let mut check = EarlyYieldCheck::with_interval(flag, TEST_INTERVAL);
        let mut yielded_at = None;
        for i in 0..POLL_WINDOW {
            if check.should_early_yield() {
                yielded_at = Some(i);
                break;
            }
        }
        assert!(
            yielded_at.is_some(),
            "should have yielded within {POLL_WINDOW} increments when flag was set"
        );
    }

    #[test]
    fn flag_set_mid_execution_is_observed() {
        let flag = Arc::new(AtomicBool::new(false));
        let mut check = EarlyYieldCheck::with_interval(Arc::clone(&flag), TEST_INTERVAL);

        for _ in 0..2_000 {
            assert!(!check.should_early_yield());
        }

        flag.store(true, Ordering::Relaxed);

        let mut yielded = false;
        for _ in 0..POLL_WINDOW {
            if check.should_early_yield() {
                yielded = true;
                break;
            }
        }
        assert!(
            yielded,
            "yield should fire within one poll window after the flag flips"
        );
    }

    #[test]
    fn reset_clears_counter() {
        let flag = Arc::new(AtomicBool::new(true));
        let mut check = EarlyYieldCheck::with_interval(Arc::clone(&flag), TEST_INTERVAL);

        let mut saw_yield = false;
        for _ in 0..POLL_WINDOW {
            if check.should_early_yield() {
                saw_yield = true;
                break;
            }
        }
        assert!(saw_yield, "precondition: counter should have yielded once");

        check.reset();
        flag.store(false, Ordering::Relaxed);

        for _ in 0..2_000 {
            assert!(!check.should_early_yield());
        }
    }

    #[test]
    fn reset_is_public() {
        let _: fn(&mut EarlyYieldCheck) = EarlyYieldCheck::reset;
    }
}
