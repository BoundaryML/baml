//! 16-byte uniform `Value` representation, header bit layout, dense type tags,
//! and native 128-bit hardware atomic operations.
//!
//! Two-word value format:
//! - `header` (8 bytes): bits `0..31` dense `TypeId`, bits `32..58` 27-bit header
//!   payload (cached string hash / callable call-layout ID / GC slice count /
//!   `MapObject` seqlock version counter), bit 59 `FORWARDED_BIT` (also
//!   `THROWN_BIT` in native return registers), bit 60 `SLICE_MARK_BIT`,
//!   bit 61 `DYNAMIC_BIT`, bit 62 `PANIC_BIT`, bit 63 `LOCK_BIT` (per-container
//!   write serialization bit on `ArrayObject`, `MapObject`, and `BytesObject`).
//! - `payload` (8 bytes): inline scalar (`null`, `bool`, `int`, `float`, `omitted`)
//!   or heap object pointer for tags `>= FIRST_HEAP_TAG`.

use core::mem::{align_of, size_of};

/// Machine word size on all supported 64-bit targets.
pub const WORD_SIZE: usize = 8;

/// Byte size of a uniform [`Value`] slot.
pub const VALUE_SIZE: usize = 16;

/// Byte alignment of a uniform [`Value`] slot and every heap object.
pub const VALUE_ALIGN: usize = 16;

/// Mask for bits `0..31` (dense `TypeId`, no shift).
pub const TYPE_ID_MASK: usize = 0xFFFF_FFFF;

/// Bit offset of the 27-bit header payload (bits `32..58`).
pub const HEADER_PAYLOAD_SHIFT: u32 = 32;

/// Bit width of the header payload field.
pub const HEADER_PAYLOAD_BITS: u32 = 27;

/// Unshifted mask for the 27-bit header payload.
pub const HEADER_PAYLOAD_MASK: usize = (1usize << HEADER_PAYLOAD_BITS) - 1;

/// Bit offset of the 27-bit seqlock version counter on `MapObject::header` (bits `32..58`).
pub const SEQLOCK_VERSION_SHIFT: u32 = HEADER_PAYLOAD_SHIFT;

/// Bit width of the `MapObject` seqlock version counter.
pub const SEQLOCK_VERSION_BITS: u32 = HEADER_PAYLOAD_BITS;

/// Unshifted mask for the 27-bit `MapObject` seqlock version counter.
pub const SEQLOCK_VERSION_MASK: usize = HEADER_PAYLOAD_MASK;

/// Mask retaining bits `0..58` (type ID + callable call-layout ID) for callable value tags.
pub const HEADER_CALLABLE_TAG_MASK: usize = (1usize << 59) - 1;

/// Bit 59: collector forwarding marker (`new_address | FORWARDED_BIT`).
pub const FORWARDED_BIT: usize = 1usize << 59;

/// Bit 59 in a native return tag register: signals an exception was thrown.
pub const THROWN_BIT: usize = FORWARDED_BIT;

/// Bit 60: collector mark used while settling `StringSliceObject`s.
pub const SLICE_MARK_BIT: usize = 1usize << 60;

/// Bit 61: reserved for future dynamic / JIT-grafted object headers.
pub const DYNAMIC_BIT: usize = 1usize << 61;

/// Bit 62: marks an instance of a panic class.
pub const PANIC_BIT: usize = 1usize << 62;

/// Bit 63: per-container write lock bit (`ArrayObject`, `MapObject`, `BytesObject`).
pub const LOCK_BIT: usize = 1usize << 63;

/// Computes the canonical non-zero 27-bit FNV-1a string hash stored in bits `32..58`
/// of [`crate::StringObject::header`] and [`crate::ExternalStringObject::header`].
///
/// Exposed as a `const fn` so Cranelift codegen can precompute cached hashes on
/// static `.rodata` strings at compile time.
#[inline]
pub const fn fnv1a_27(bytes: &[u8]) -> u32 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut i = 0;
    while i < bytes.len() {
        h ^= bytes[i] as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
        i += 1;
    }
    #[allow(clippy::cast_possible_truncation)]
    let folded = ((h ^ (h >> 32)) as u32) & (HEADER_PAYLOAD_MASK as u32);
    if folded == 0 { 1 } else { folded }
}

/// Dense fixed type IDs shared between compiled code and the runtime.
///
/// Values `0..=4` are immediate scalars whose payload is never a heap pointer.
/// Values `>= 5` identify the exact `#[repr(C, align(16))]` heap object layout.
pub mod tag {
    use super::{HEADER_CALLABLE_TAG_MASK, TYPE_ID_MASK};

    // Immediates (payload is inline data, never a pointer)
    pub const NULL: u32 = 0;
    pub const BOOL: u32 = 1;
    pub const INT: u32 = 2;
    pub const FLOAT: u32 = 3;
    pub const OMITTED: u32 = 4;

    /// First heap-allocated object tag. Any tag `>= FIRST_HEAP_TAG` has a pointer payload.
    pub const FIRST_HEAP_TAG: u32 = 5;

    // Heap object tags
    pub const STRING: u32 = 5;
    pub const STRING_SLICE: u32 = 6;
    pub const INSTANCE: u32 = 7;
    pub const ENUM_VARIANT: u32 = 8;
    pub const CLASS: u32 = 9;
    pub const ARRAY: u32 = 10;
    pub const ARRAY_STORAGE: u32 = 11;
    pub const MAP: u32 = 12;
    pub const MAP_ENTRIES: u32 = 13;
    pub const MAP_INDEX: u32 = 14;
    pub const CELL: u32 = 15;
    pub const FUTURE: u32 = 16;
    pub const CLOSURE: u32 = 17;
    pub const BOUND_METHOD: u32 = 18;
    pub const BIGINT: u32 = 19;
    pub const BYTES: u32 = 20;
    /// Tag 21 is reserved (previously legacy bytes storage; replaced by non-moving `BytesObject`).
    pub const RESERVED_21: u32 = 21;
    pub const TUPLE: u32 = 22;
    pub const TYPE: u32 = 23;
    pub const OWNED: u32 = 24;
    pub const PLAIN: u32 = 25;
    pub const RAW_FUNCTION: u32 = 26;
    pub const REALIZED_FUNCTION: u32 = 27;
    pub const HOST_CLOSURE: u32 = 28;
    pub const PACKAGE: u32 = 29;
    pub const RUST_INSTANCE: u32 = 30;
    pub const INTERFACE: u32 = 31;
    pub const ENUM: u32 = 32;
    pub const EXTERNAL_STRING: u32 = 33;

    /// Exclusive upper bound on valid tag IDs.
    pub const TAGS_END: u32 = 34;

    /// Returns `true` if `id` identifies a heap object pointer rather than an immediate.
    #[inline]
    pub const fn is_heap_tag(id: u32) -> bool {
        id >= FIRST_HEAP_TAG && id < TAGS_END && id != RESERVED_21
    }

    /// Returns `true` if `id` is `STRING`, `STRING_SLICE`, or `EXTERNAL_STRING`.
    #[inline]
    pub const fn is_string_tag(id: u32) -> bool {
        id == STRING || id == STRING_SLICE || id == EXTERNAL_STRING
    }

    /// Returns `true` if `id` is a callable object whose value tag retains bits `32..58`
    /// (the call-layout ID).
    #[inline]
    pub const fn is_callable_tag(id: u32) -> bool {
        matches!(
            id,
            CLOSURE | BOUND_METHOD | RAW_FUNCTION | REALIZED_FUNCTION | HOST_CLOSURE
        )
    }

    /// Converts an object's header word into the canonical value tag word stored
    /// in `Value::header`.
    ///
    /// Callables retain bits `0..58` (type ID + call-layout ID). All other
    /// heap objects retain only bits `0..31` (leaving cached hashes, seqlock
    /// versions, lock bits, and panic bits on the object header).
    #[inline]
    pub const fn tag_of_header(header: usize) -> usize {
        #[allow(clippy::cast_possible_truncation)]
        let id = (header & TYPE_ID_MASK) as u32;
        if is_callable_tag(id) {
            header & HEADER_CALLABLE_TAG_MASK
        } else {
            header & TYPE_ID_MASK
        }
    }
}

/// The first word of every heap object.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ObjectHeader(pub usize);

impl ObjectHeader {
    /// Bit 63: per-container write lock bit.
    pub const LOCK_BIT: usize = LOCK_BIT;

    /// Bit shift for the 27-bit seqlock version counter on `MapObject::header`.
    pub const SEQLOCK_VERSION_SHIFT: u32 = SEQLOCK_VERSION_SHIFT;

    /// Bit width of the 27-bit seqlock version counter on `MapObject::header`.
    pub const SEQLOCK_VERSION_BITS: u32 = SEQLOCK_VERSION_BITS;

    /// Unshifted bitmask for the 27-bit seqlock version counter on `MapObject::header`.
    pub const SEQLOCK_VERSION_MASK: usize = SEQLOCK_VERSION_MASK;

    /// Creates a clean object header for `type_id` with zero payload and flags.
    #[inline]
    pub const fn new(type_id: u32) -> Self {
        Self(type_id as usize)
    }

    /// Creates an object header with a 27-bit payload (string hash, seqlock version, or call-layout ID).
    #[inline]
    pub const fn with_payload(type_id: u32, payload_27: u32) -> Self {
        let masked = (payload_27 as usize) & HEADER_PAYLOAD_MASK;
        Self((type_id as usize) | (masked << HEADER_PAYLOAD_SHIFT))
    }

    /// Extracts the dense 32-bit `TypeId` from bits `0..31`.
    #[inline]
    pub const fn type_id(self) -> u32 {
        #[allow(clippy::cast_possible_truncation)]
        {
            (self.0 & TYPE_ID_MASK) as u32
        }
    }

    /// Extracts the 27-bit header payload from bits `32..58`.
    #[inline]
    pub const fn payload_27(self) -> u32 {
        #[allow(clippy::cast_possible_truncation)]
        {
            ((self.0 >> HEADER_PAYLOAD_SHIFT) & HEADER_PAYLOAD_MASK) as u32
        }
    }

    /// Replaces the 27-bit header payload while preserving all other bits.
    #[inline]
    #[must_use]
    pub const fn set_payload_27(self, payload_27: u32) -> Self {
        let cleared = self.0 & !(HEADER_PAYLOAD_MASK << HEADER_PAYLOAD_SHIFT);
        let masked = (payload_27 as usize) & HEADER_PAYLOAD_MASK;
        Self(cleared | (masked << HEADER_PAYLOAD_SHIFT))
    }

    /// Extracts the 27-bit seqlock version counter from bits `32..58`.
    #[inline]
    pub const fn seqlock_version(self) -> u32 {
        self.payload_27()
    }

    /// Increments the 27-bit seqlock version counter (wrapping within 27 bits)
    /// while preserving all other header bits.
    #[inline]
    #[must_use]
    pub const fn next_seqlock_version(self) -> Self {
        #[allow(clippy::cast_possible_truncation)]
        let next = self.payload_27().wrapping_add(1) & (SEQLOCK_VERSION_MASK as u32);
        self.set_payload_27(next)
    }

    /// Returns `true` if `LOCK_BIT` (bit 63) is set.
    #[inline]
    pub const fn is_locked(self) -> bool {
        (self.0 & LOCK_BIT) != 0
    }

    /// Returns a copy with `LOCK_BIT` set.
    #[inline]
    #[must_use]
    pub const fn with_lock(self) -> Self {
        Self(self.0 | LOCK_BIT)
    }

    /// Returns a copy with `LOCK_BIT` cleared.
    #[inline]
    #[must_use]
    pub const fn without_lock(self) -> Self {
        Self(self.0 & !LOCK_BIT)
    }

    /// Returns `true` if the GC has forwarded this object to to-space.
    #[inline]
    pub const fn is_forwarded(self) -> bool {
        (self.0 & FORWARDED_BIT) != 0
    }

    /// Constructs a forwarding header pointing to `new_addr`.
    #[inline]
    pub const fn forwarded(new_addr: usize) -> Self {
        Self(new_addr | FORWARDED_BIT)
    }

    /// Extracts the forwarding address when `is_forwarded()` is true.
    #[inline]
    pub const fn forwarding_addr(self) -> usize {
        self.0 & !FORWARDED_BIT
    }

    /// Returns `true` if `SLICE_MARK_BIT` (bit 60) is set.
    #[inline]
    pub const fn is_slice_marked(self) -> bool {
        (self.0 & SLICE_MARK_BIT) != 0
    }

    /// Returns a copy with `SLICE_MARK_BIT` set.
    #[inline]
    #[must_use]
    pub const fn with_slice_mark(self) -> Self {
        Self(self.0 | SLICE_MARK_BIT)
    }

    /// Returns a copy with `SLICE_MARK_BIT` cleared.
    #[inline]
    #[must_use]
    pub const fn without_slice_mark(self) -> Self {
        Self(self.0 & !SLICE_MARK_BIT)
    }

    /// Returns `true` if `DYNAMIC_BIT` (bit 61) is set.
    #[inline]
    pub const fn is_dynamic(self) -> bool {
        (self.0 & DYNAMIC_BIT) != 0
    }

    /// Returns a copy with `DYNAMIC_BIT` set.
    #[inline]
    #[must_use]
    pub const fn with_dynamic(self) -> Self {
        Self(self.0 | DYNAMIC_BIT)
    }

    /// Returns `true` if `PANIC_BIT` (bit 62) is set.
    #[inline]
    pub const fn is_panic(self) -> bool {
        (self.0 & PANIC_BIT) != 0
    }

    /// Returns a copy with `PANIC_BIT` set.
    #[inline]
    #[must_use]
    pub const fn with_panic(self) -> Self {
        Self(self.0 | PANIC_BIT)
    }

    /// Produces the canonical [`ValueHeader`] tag for a reference to this object.
    #[inline]
    pub const fn to_value_header(self) -> ValueHeader {
        ValueHeader(tag::tag_of_header(self.0))
    }
}

/// The first word of a [`Value`]: a tag in the format of an object's header.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ValueHeader(pub usize);

impl ValueHeader {
    /// Creates a value header for `type_id`.
    #[inline]
    pub const fn new(type_id: u32) -> Self {
        Self(type_id as usize)
    }

    /// Extracts the dense 32-bit `TypeId` from bits `0..31`.
    #[inline]
    pub const fn type_id(self) -> u32 {
        #[allow(clippy::cast_possible_truncation)]
        {
            (self.0 & TYPE_ID_MASK) as u32
        }
    }

    /// Extracts the 27-bit payload (call-layout ID for callable tags).
    #[inline]
    pub const fn payload_27(self) -> u32 {
        #[allow(clippy::cast_possible_truncation)]
        {
            ((self.0 >> HEADER_PAYLOAD_SHIFT) & HEADER_PAYLOAD_MASK) as u32
        }
    }

    /// Returns `true` if `THROWN_BIT` (bit 59) is set.
    #[inline]
    pub const fn is_thrown(self) -> bool {
        (self.0 & THROWN_BIT) != 0
    }

    /// Returns `true` if the tag refers to a heap object pointer.
    #[inline]
    pub const fn is_heap_ptr(self) -> bool {
        tag::is_heap_tag(self.type_id())
    }
}

/// The second word of a [`Value`], interpreted according to [`ValueHeader`].
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ValuePayload(pub usize);

/// Uniform 16-byte, 16-byte-aligned runtime value slot.
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Value {
    pub header: ValueHeader,
    pub payload: ValuePayload,
}

const _: () = assert!(size_of::<ValueHeader>() == WORD_SIZE);
const _: () = assert!(size_of::<ValuePayload>() == WORD_SIZE);
const _: () = assert!(size_of::<ObjectHeader>() == WORD_SIZE);
const _: () = assert!(size_of::<Value>() == VALUE_SIZE);
const _: () = assert!(align_of::<Value>() == VALUE_ALIGN);

impl Value {
    /// Constant `null` value (all zero bytes).
    pub const NULL: Self = Self {
        header: ValueHeader(tag::NULL as usize),
        payload: ValuePayload(0),
    };

    /// Constant `OMITTED` sentinel for defaulted arguments.
    pub const OMITTED: Self = Self {
        header: ValueHeader(tag::OMITTED as usize),
        payload: ValuePayload(0),
    };

    /// Constructs a [`Value`] from raw `(header, payload)` scalar words across the C ABI.
    #[inline]
    pub const fn from_parts(header: usize, payload: usize) -> Self {
        Self {
            header: ValueHeader(header),
            payload: ValuePayload(payload),
        }
    }

    /// Splits a [`Value`] into raw `(header, payload)` scalar words for cross-platform C-ABI calls.
    #[inline]
    pub const fn to_parts(self) -> (usize, usize) {
        (self.header.0, self.payload.0)
    }

    /// Packs this [`Value`] into a little-endian 128-bit integer (`header` in low
    /// 64 bits `0..64`, `payload` in high 64 bits `64..128`), matching both
    /// `#[repr(C, align(16))] Value` in memory and Cranelift's `I128` SSA layout.
    #[inline]
    pub const fn to_u128(self) -> u128 {
        (self.header.0 as u128) | ((self.payload.0 as u128) << 64)
    }

    /// Unpacks a little-endian 128-bit integer (`header` in low 64 bits `0..64`,
    /// `payload` in high 64 bits `64..128`) into a [`Value`].
    #[inline]
    pub const fn from_u128(raw: u128) -> Self {
        #[allow(clippy::cast_possible_truncation)]
        Self {
            header: ValueHeader(raw as usize),
            payload: ValuePayload((raw >> 64) as usize),
        }
    }

    /// Creates a `null` value.
    #[inline]
    pub const fn null() -> Self {
        Self::NULL
    }

    /// Creates an `OMITTED` sentinel value for an omitted defaulted parameter.
    #[inline]
    pub const fn omitted() -> Self {
        Self::OMITTED
    }

    /// Creates a `bool` value.
    #[inline]
    pub const fn bool(b: bool) -> Self {
        Self {
            header: ValueHeader(tag::BOOL as usize),
            payload: ValuePayload(b as usize),
        }
    }

    /// Creates a 64-bit signed `int` value.
    #[inline]
    pub const fn int(n: i64) -> Self {
        #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
        Self {
            header: ValueHeader(tag::INT as usize),
            payload: ValuePayload(n as usize),
        }
    }

    /// Creates a 64-bit IEEE-754 `float` value.
    #[inline]
    pub const fn float(f: f64) -> Self {
        #[allow(clippy::cast_possible_truncation)]
        Self {
            header: ValueHeader(tag::FLOAT as usize),
            payload: ValuePayload(f.to_bits() as usize),
        }
    }

    /// Creates a heap-pointer value with the given tag and object address.
    #[inline]
    pub fn ptr(type_id: u32, ptr: *mut u8) -> Self {
        debug_assert!(tag::is_heap_tag(type_id));
        Self {
            header: ValueHeader(type_id as usize),
            payload: ValuePayload(ptr as usize),
        }
    }

    /// Creates a heap-pointer value deriving its canonical tag from the object's header.
    #[inline]
    pub fn from_object_header(obj_header: ObjectHeader, ptr: *mut u8) -> Self {
        debug_assert!(tag::is_heap_tag(obj_header.type_id()));
        Self {
            header: obj_header.to_value_header(),
            payload: ValuePayload(ptr as usize),
        }
    }

    /// Returns the dense 32-bit `TypeId`.
    #[inline]
    pub const fn type_id(self) -> u32 {
        self.header.type_id()
    }

    /// Returns `true` if this value is `null`.
    #[inline]
    pub const fn is_null(self) -> bool {
        self.type_id() == tag::NULL
    }

    /// Returns `true` if this value is the `OMITTED` sentinel.
    #[inline]
    pub const fn is_omitted(self) -> bool {
        self.type_id() == tag::OMITTED
    }

    /// Returns `true` if this value holds a heap object pointer (tag `>= FIRST_HEAP_TAG`).
    #[inline]
    pub const fn is_heap_ptr(self) -> bool {
        self.header.is_heap_ptr()
    }

    /// Returns `true` if this value is a `STRING`, `STRING_SLICE`, or `EXTERNAL_STRING`.
    #[inline]
    pub const fn is_string(self) -> bool {
        tag::is_string_tag(self.type_id())
    }

    /// Extracts a `bool` if tagged `BOOL`.
    #[inline]
    pub const fn as_bool(self) -> Option<bool> {
        if self.type_id() == tag::BOOL {
            Some(self.payload.0 != 0)
        } else {
            None
        }
    }

    /// Extracts an `i64` if tagged `INT`.
    #[inline]
    pub const fn as_int(self) -> Option<i64> {
        if self.type_id() == tag::INT {
            #[allow(clippy::cast_possible_wrap)]
            Some(self.payload.0 as i64)
        } else {
            None
        }
    }

    /// Extracts an `f64` if tagged `FLOAT`.
    #[inline]
    pub const fn as_float(self) -> Option<f64> {
        if self.type_id() == tag::FLOAT {
            Some(f64::from_bits(self.payload.0 as u64))
        } else {
            None
        }
    }

    /// Extracts the raw object pointer if this value is a heap pointer.
    #[inline]
    pub const fn as_ptr(self) -> Option<*mut u8> {
        if self.is_heap_ptr() {
            Some(self.payload.0 as *mut u8)
        } else {
            None
        }
    }

    /// Extracts the payload as a raw pointer without checking the tag.
    #[inline]
    pub const fn as_ptr_unchecked(self) -> *mut u8 {
        self.payload.0 as *mut u8
    }
}

// ============================================================================
// Native 128-bit Atomic Operations (Value Slots & 16-Byte Aligned Pairs)
// ============================================================================

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
compile_error!("bex2_heap_types 128-bit atomic operations require aarch64 or x86_64");

/// Emits x86_64 `lock cmpxchg16b` inline assembly with explicit ABI-safe
/// caller-saved registers so LLVM can NEVER allocate `rbx` or `bl` to pointer,
/// save, or output operands even in leaf functions.
///
/// - SysV x86_64 (`not(windows)`): `dst = rdi`, `save = rsi` (both caller-saved).
/// - Windows x64 (`windows`): `dst = r9`, `save = r8` (both caller-saved; `rdi`/`rsi` are callee-saved on Windows).
#[cfg(target_arch = "x86_64")]
macro_rules! x86_64_cmpxchg16b_regs {
    ($mac:ident) => {
        #[cfg(not(windows))]
        {
            $mac!("rdi", "rsi")
        }
        #[cfg(windows)]
        {
            $mac!("r9", "r8")
        }
    };
}

/// Atomically loads two 64-bit words `(lo, hi)` from a 16-byte-aligned address
/// with Acquire (on `aarch64`) or sequentially consistent (on `x86_64`) ordering.
///
/// # Safety
/// - `ptr` must be non-null, 16-byte aligned, and valid for reads (and writes
///   on targets without `FEAT_LSE2` or AVX).
#[inline]
pub unsafe fn atomic_load_u128(ptr: *const u128) -> (usize, usize) {
    debug_assert!(!ptr.is_null(), "atomic_load_u128: null pointer");
    debug_assert_eq!(
        (ptr as usize) % VALUE_ALIGN,
        0,
        "atomic_load_u128: pointer {ptr:p} is not 16-byte aligned"
    );

    #[cfg(all(
        target_arch = "aarch64",
        any(target_os = "macos", target_feature = "lse2")
    ))]
    {
        let lo: usize;
        let hi: usize;
        unsafe {
            core::arch::asm!(
                "ldp {lo}, {hi}, [{ptr}]",
                "dmb ishld",
                ptr = in(reg) ptr,
                lo = out(reg) lo,
                hi = out(reg) hi,
                options(nostack, preserves_flags),
            );
        }
        (lo, hi)
    }

    #[cfg(all(
        target_arch = "aarch64",
        not(any(target_os = "macos", target_feature = "lse2"))
    ))]
    {
        let lo: usize;
        let hi: usize;
        unsafe {
            core::arch::asm!(
                "2:",
                "ldaxp {lo}, {hi}, [{ptr}]",
                "stxp {tmp:w}, {lo}, {hi}, [{ptr}]",
                "cbnz {tmp:w}, 2b",
                ptr = in(reg) ptr,
                lo = out(reg) lo,
                hi = out(reg) hi,
                tmp = out(reg) _,
                options(nostack, preserves_flags),
            );
        }
        (lo, hi)
    }

    #[cfg(all(target_arch = "x86_64", target_feature = "avx"))]
    {
        let lo: usize;
        let hi: usize;
        unsafe {
            core::arch::asm!(
                "vmovdqa {tmp}, xmmword ptr [{ptr}]",
                "vmovq {lo}, {tmp}",
                "vpextrq {hi}, {tmp}, 1",
                ptr = in(reg) ptr,
                tmp = out(xmm_reg) _,
                lo = out(reg) lo,
                hi = out(reg) hi,
                options(nostack, preserves_flags),
            );
        }
        (lo, hi)
    }

    #[cfg(all(target_arch = "x86_64", not(target_feature = "avx")))]
    {
        let lo: usize;
        let hi: usize;
        macro_rules! do_load {
            ($dst:tt, $save:tt) => {
                unsafe {
                    core::arch::asm!(
                        concat!("mov ", $save, ", rbx"),
                        "xor rbx, rbx",
                        concat!("lock cmpxchg16b xmmword ptr [", $dst, "]"),
                        concat!("mov rbx, ", $save),
                        out($save) _,
                        in("rcx") 0usize,
                        inout("rax") 0usize => lo,
                        inout("rdx") 0usize => hi,
                        in($dst) ptr,
                        options(nostack),
                    );
                }
            };
        }
        x86_64_cmpxchg16b_regs!(do_load);
        (lo, hi)
    }
}

/// Atomically stores two 64-bit words `(lo, hi)` to a 16-byte-aligned address
/// with Release (on `aarch64`) or sequentially consistent (on `x86_64`) ordering.
///
/// # Safety
/// - `ptr` must be non-null, 16-byte aligned, and valid for writes.
#[inline]
pub unsafe fn atomic_store_u128(ptr: *mut u128, lo: usize, hi: usize) {
    debug_assert!(!ptr.is_null(), "atomic_store_u128: null pointer");
    debug_assert_eq!(
        (ptr as usize) % VALUE_ALIGN,
        0,
        "atomic_store_u128: pointer {ptr:p} is not 16-byte aligned"
    );

    #[cfg(all(
        target_arch = "aarch64",
        any(target_os = "macos", target_feature = "lse2")
    ))]
    {
        unsafe {
            core::arch::asm!(
                "dmb ish",
                "stp {lo}, {hi}, [{ptr}]",
                ptr = in(reg) ptr,
                lo = in(reg) lo,
                hi = in(reg) hi,
                options(nostack, preserves_flags),
            );
        }
    }

    #[cfg(all(
        target_arch = "aarch64",
        not(any(target_os = "macos", target_feature = "lse2"))
    ))]
    {
        unsafe {
            core::arch::asm!(
                "2:",
                "ldxp xzr, {tmp}, [{ptr}]",
                "stlxp {tmp:w}, {lo}, {hi}, [{ptr}]",
                "cbnz {tmp:w}, 2b",
                ptr = in(reg) ptr,
                lo = in(reg) lo,
                hi = in(reg) hi,
                tmp = out(reg) _,
                options(nostack, preserves_flags),
            );
        }
    }

    #[cfg(all(target_arch = "x86_64", target_feature = "avx"))]
    {
        unsafe {
            core::arch::asm!(
                "vmovq {lo_xmm}, {lo}",
                "vmovq {hi_xmm}, {hi}",
                "vpunpcklqdq {lo_xmm}, {lo_xmm}, {hi_xmm}",
                "vmovdqa xmmword ptr [{ptr}], {lo_xmm}",
                "mfence",
                ptr = in(reg) ptr,
                lo = in(reg) lo,
                hi = in(reg) hi,
                lo_xmm = out(xmm_reg) _,
                hi_xmm = out(xmm_reg) _,
                options(nostack, preserves_flags),
            );
        }
    }

    #[cfg(all(target_arch = "x86_64", not(target_feature = "avx")))]
    {
        macro_rules! do_store {
            ($dst:tt, $save:tt) => {
                unsafe {
                    core::arch::asm!(
                        concat!("xchg ", $save, ", rbx"),
                        concat!("mov rax, qword ptr [", $dst, "]"),
                        concat!("mov rdx, qword ptr [", $dst, " + 8]"),
                        "2:",
                        concat!("lock cmpxchg16b xmmword ptr [", $dst, "]"),
                        "jnz 2b",
                        concat!("mov rbx, ", $save),
                        inout($save) lo => _,
                        in("rcx") hi,
                        out("rax") _,
                        out("rdx") _,
                        in($dst) ptr,
                        options(nostack),
                    );
                }
            };
        }
        x86_64_cmpxchg16b_regs!(do_store);
    }
}

/// Tear-free, relaxed 128-bit load of two 64-bit words `(lo, hi)` from a
/// 16-byte-aligned address.
///
/// Reuses the exact LSE2 / AVX single-copy 128-bit atomic paths:
/// - `aarch64` with `FEAT_LSE2`: bare `ldp` (0 fences).
/// - `x86_64` with `+avx`: VEX `vmovdqa` + `vmovq` + `vpextrq` (0 fences).
/// - Portable fallback: delegates to [`atomic_load_u128`].
///
/// # Safety
/// - `ptr` must be non-null, 16-byte aligned, and point to a valid 16-byte slot.
///   On targets without `FEAT_LSE2` or AVX, the slot must also be writable.
#[inline]
pub unsafe fn atomic_load_u128_relaxed(ptr: *const u128) -> (usize, usize) {
    debug_assert!(!ptr.is_null(), "atomic_load_u128_relaxed: null pointer");
    debug_assert_eq!(
        (ptr as usize) % VALUE_ALIGN,
        0,
        "atomic_load_u128_relaxed: pointer {ptr:p} is not 16-byte aligned"
    );

    #[cfg(all(
        target_arch = "aarch64",
        any(target_os = "macos", target_feature = "lse2")
    ))]
    {
        let lo: usize;
        let hi: usize;
        unsafe {
            core::arch::asm!(
                "ldp {lo}, {hi}, [{ptr}]",
                ptr = in(reg) ptr,
                lo = out(reg) lo,
                hi = out(reg) hi,
                options(nostack, preserves_flags),
            );
        }
        (lo, hi)
    }

    #[cfg(all(target_arch = "x86_64", target_feature = "avx"))]
    {
        let lo: usize;
        let hi: usize;
        unsafe {
            core::arch::asm!(
                "vmovdqa {tmp}, xmmword ptr [{ptr}]",
                "vmovq {lo}, {tmp}",
                "vpextrq {hi}, {tmp}, 1",
                ptr = in(reg) ptr,
                tmp = out(xmm_reg) _,
                lo = out(reg) lo,
                hi = out(reg) hi,
                options(nostack, preserves_flags),
            );
        }
        (lo, hi)
    }

    #[cfg(not(any(
        all(
            target_arch = "aarch64",
            any(target_os = "macos", target_feature = "lse2")
        ),
        all(target_arch = "x86_64", target_feature = "avx")
    )))]
    {
        unsafe { atomic_load_u128(ptr) }
    }
}

/// Tear-free, publication-safe 128-bit store of two 64-bit words `(lo, hi)` to
/// a 16-byte-aligned address.
///
/// Guarantees prior object-initialization stores are visible before the stored
/// pair becomes visible to other threads:
/// - `aarch64` with `FEAT_LSE2`: `dmb ishst` + single-copy `stp`.
/// - `x86_64` with `+avx`: bare VEX `vmovdqa` (x86-TSO orders Store-Store).
/// - Portable fallback: delegates to [`atomic_store_u128`].
///
/// # Safety
/// - `ptr` must be non-null, 16-byte aligned, and valid for writes.
#[inline]
pub unsafe fn atomic_store_u128_pub(ptr: *mut u128, lo: u64, hi: u64) {
    debug_assert!(!ptr.is_null(), "atomic_store_u128_pub: null pointer");
    debug_assert_eq!(
        (ptr as usize) % VALUE_ALIGN,
        0,
        "atomic_store_u128_pub: pointer {ptr:p} is not 16-byte aligned"
    );

    #[allow(clippy::cast_possible_truncation)]
    let lo_w = lo as usize;
    #[allow(clippy::cast_possible_truncation)]
    let hi_w = hi as usize;

    #[cfg(all(
        target_arch = "aarch64",
        any(target_os = "macos", target_feature = "lse2")
    ))]
    {
        unsafe {
            core::arch::asm!(
                "dmb ishst",
                "stp {lo}, {hi}, [{ptr}]",
                ptr = in(reg) ptr,
                lo = in(reg) lo_w,
                hi = in(reg) hi_w,
                options(nostack, preserves_flags),
            );
        }
    }

    #[cfg(all(target_arch = "x86_64", target_feature = "avx"))]
    {
        unsafe {
            core::arch::asm!(
                "vmovq {lo_xmm}, {lo}",
                "vmovq {hi_xmm}, {hi}",
                "vpunpcklqdq {lo_xmm}, {lo_xmm}, {hi_xmm}",
                "vmovdqa xmmword ptr [{ptr}], {lo_xmm}",
                ptr = in(reg) ptr,
                lo = in(reg) lo_w,
                hi = in(reg) hi_w,
                lo_xmm = out(xmm_reg) _,
                hi_xmm = out(xmm_reg) _,
                options(nostack, preserves_flags),
            );
        }
    }

    #[cfg(not(any(
        all(
            target_arch = "aarch64",
            any(target_os = "macos", target_feature = "lse2")
        ),
        all(target_arch = "x86_64", target_feature = "avx")
    )))]
    {
        unsafe { atomic_store_u128(ptr, lo_w, hi_w) }
    }
}

/// Atomically loads a 16-byte [`Value`] from `ptr` with Acquire (on `aarch64`)
/// or sequentially consistent (on `x86_64`) ordering.
///
/// # Safety
/// - `ptr` must be non-null, 16-byte aligned, and point to a valid [`Value`] slot.
#[inline]
pub unsafe fn atomic_load_value(ptr: *const Value) -> Value {
    let (lo, hi) = unsafe { atomic_load_u128(ptr.cast::<u128>()) };
    Value::from_parts(lo, hi)
}

/// Atomically stores a 16-byte [`Value`] to `ptr` with Release (on `aarch64`)
/// or sequentially consistent (on `x86_64`) ordering.
///
/// # Safety
/// - `ptr` must be non-null, 16-byte aligned, and point to a valid, writable [`Value`] slot.
#[inline]
pub unsafe fn atomic_store_value(ptr: *mut Value, val: Value) {
    let (lo, hi) = val.to_parts();
    unsafe { atomic_store_u128(ptr.cast::<u128>(), lo, hi) };
}

/// Atomically compares the 16-byte [`Value`] at `ptr` with `expected`, replacing it
/// with `new` if equal, with `AcqRel` ordering on `aarch64` and `SeqCst` ordering
/// on `x86_64`.
///
/// # Safety
/// - `ptr` must be non-null, 16-byte aligned, and point to a valid, writable [`Value`] slot.
#[inline]
pub unsafe fn atomic_cas_value(
    ptr: *mut Value,
    expected: Value,
    new: Value,
) -> Result<Value, Value> {
    debug_assert!(!ptr.is_null(), "atomic_cas_value: null pointer");
    debug_assert_eq!(
        (ptr as usize) % VALUE_ALIGN,
        0,
        "atomic_cas_value: pointer {ptr:p} is not 16-byte aligned"
    );

    let (exp_lo, exp_hi) = expected.to_parts();
    let (new_lo, new_hi) = new.to_parts();

    #[cfg(target_arch = "aarch64")]
    {
        let cur_lo: usize;
        let cur_hi: usize;
        unsafe {
            core::arch::asm!(
                "2:",
                "ldaxp {cur_lo}, {cur_hi}, [{ptr}]",
                "cmp {cur_lo}, {exp_lo}",
                "ccmp {cur_hi}, {exp_hi}, #0, eq",
                "csel {wr_lo}, {new_lo}, {cur_lo}, eq",
                "csel {wr_hi}, {new_hi}, {cur_hi}, eq",
                "stlxp {status:w}, {wr_lo}, {wr_hi}, [{ptr}]",
                "cbnz {status:w}, 2b",
                ptr = in(reg) ptr,
                exp_lo = in(reg) exp_lo,
                exp_hi = in(reg) exp_hi,
                new_lo = in(reg) new_lo,
                new_hi = in(reg) new_hi,
                cur_lo = out(reg) cur_lo,
                cur_hi = out(reg) cur_hi,
                wr_lo = out(reg) _,
                wr_hi = out(reg) _,
                status = out(reg) _,
                options(nostack),
            );
        }
        let observed = Value::from_parts(cur_lo, cur_hi);
        if observed == expected {
            Ok(observed)
        } else {
            Err(observed)
        }
    }

    #[cfg(target_arch = "x86_64")]
    {
        let cur_lo: usize;
        let cur_hi: usize;
        let ok_rcx: usize;
        macro_rules! do_cas {
            ($dst:tt, $_save:tt) => {
                unsafe {
                    core::arch::asm!(
                        "xchg r8, rbx",
                        concat!("lock cmpxchg16b xmmword ptr [", $dst, "]"),
                        "sete cl",
                        "mov rbx, r8",
                        inout("r8") new_lo => _,
                        inout("rcx") new_hi => ok_rcx,
                        inout("rax") exp_lo => cur_lo,
                        inout("rdx") exp_hi => cur_hi,
                        in($dst) ptr,
                        options(nostack),
                    );
                }
            };
        }
        x86_64_cmpxchg16b_regs!(do_cas);
        let observed = Value::from_parts(cur_lo, cur_hi);
        if (ok_rcx & 0xff) != 0 {
            Ok(observed)
        } else {
            Err(observed)
        }
    }
}

/// Tear-free, relaxed 128-bit load of a 16-byte [`Value`] from `ptr` for
/// ordinary shared heap and global slots.
///
/// # Safety
/// - `ptr` must be non-null, 16-byte aligned, and point to a valid [`Value`] slot.
#[inline]
pub unsafe fn atomic_load_value_relaxed(ptr: *const Value) -> Value {
    let (lo, hi) = unsafe { atomic_load_u128_relaxed(ptr.cast::<u128>()) };
    Value::from_parts(lo, hi)
}

/// Tear-free, publication-safe 128-bit store of a 16-byte [`Value`] to `ptr`
/// for ordinary shared heap and global slots.
///
/// # Safety
/// - `ptr` must be non-null, 16-byte aligned, and point to a valid, writable [`Value`] slot.
#[inline]
pub unsafe fn atomic_store_value_pub(ptr: *mut Value, val: Value) {
    let (lo, hi) = val.to_parts();
    unsafe { atomic_store_u128_pub(ptr.cast::<u128>(), lo as u64, hi as u64) };
}
