//! Class instances: one heap cell of 8-byte words, the header first and then
//! one slot per field at a fixed offset. A field of type `int`, `float` or
//! `bool` holds its raw value; every other field holds a tagged [`Value`].
//!
//! # Header
//!
//! An instance's header is its class pointer's bits with
//! [`OBJECT_BODY`](crate::OBJECT_BODY) clear; bit 0 is the BEP-042 cleanup
//! latch. `types/cell.rs` documents every header bit.
//!
#![allow(
    clippy::inline_always,
    reason = "every accessor is a compiled field access's fast path"
)]
//! Every slot is one atomic word, since an instance can be shared across
//! `spawn` fibers. A shared access orders like [`AtomicValueSlot`](crate::AtomicValueSlot)
//! whatever the slot's kind, so a field still publishes the writes before
//! it; an access escape analysis proved thread-local needs no ordering.

#![allow(unsafe_code)]

use std::{
    ptr::NonNull,
    sync::atomic::{AtomicU64, Ordering},
};

use crate::{
    CLEANED, Class, ClassField, HEADER_FLAGS, HeapPtr, Object, RealizedTy, RuntimeTy, Value,
};

/// How an instance stores one field, fixed for a class by the field's
/// declared type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotKind {
    /// A raw `i64`.
    Int,
    /// A raw `f64`, by its bits.
    Float,
    /// A raw `bool`: 0 or 1.
    Bool,
    /// A tagged [`Value`].
    Value,
}

impl SlotKind {
    /// The slot a field of type `ty` gets.
    #[must_use]
    #[inline(always)]
    pub fn of(ty: &RuntimeTy) -> Self {
        match ty {
            RuntimeTy::Int => Self::Int,
            RuntimeTy::Float => Self::Float,
            RuntimeTy::Bool => Self::Bool,
            _ => Self::Value,
        }
    }
}

/// Where an instance of a class keeps its fields. The one definition of an
/// instance's layout, read by the runtime, the collector and the Rust
/// emitter alike.
///
/// Field `i` is always word `1 + i`. A generic class's instances carry their
/// class type args in a hidden [`SlotKind::Value`] slot after the last
/// field, naming an [`Object::Type`] of the instantiated class.
#[derive(Clone, Copy)]
pub struct ClassLayout<'a> {
    fields: &'a [ClassField],
    generic: bool,
}

impl<'a> ClassLayout<'a> {
    #[must_use]
    #[inline(always)]
    pub fn of(class: &'a Class) -> Self {
        Self {
            fields: class.instance_fields(),
            generic: class.generic_param_count > 0,
        }
    }

    /// Words in an instance cell, the header included.
    #[must_use]
    #[inline(always)]
    pub fn words(self) -> usize {
        1 + self.fields.len() + usize::from(self.generic)
    }

    #[must_use]
    #[inline(always)]
    pub fn field_count(self) -> usize {
        self.fields.len()
    }

    #[must_use]
    #[inline(always)]
    pub fn kind(self, field: usize) -> SlotKind {
        SlotKind::of(&self.fields[field].field_type)
    }

    /// The word holding `field`.
    #[must_use]
    #[inline(always)]
    pub fn slot(self, field: usize) -> usize {
        1 + field
    }

    /// The word holding the class type args, for a generic class.
    #[must_use]
    pub fn type_args_slot(self) -> Option<usize> {
        self.generic.then_some(1 + self.fields.len())
    }

    /// Every word holding a [`Value`]: what the collector traces.
    pub fn value_slots(self) -> impl Iterator<Item = usize> + 'a {
        let fields = (0..self.fields.len())
            .filter(move |&field| self.kind(field) == SlotKind::Value)
            .map(move |field| self.slot(field));
        self.type_args_slot().into_iter().chain(fields)
    }
}

/// A class layout packed into one word, for a class of at most
/// [`ClassShape::MAX_FIELDS`] fields: the field count and each field's
/// [`SlotKind`] in two bits. What the interpreter
/// caches per class so a field access reads no class metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClassShape(u64);

impl ClassShape {
    pub const MAX_FIELDS: usize = 28;
    pub const EMPTY: Self = Self(0);
    const KINDS_SHIFT: u32 = 8;

    #[must_use]
    pub fn of(layout: ClassLayout<'_>) -> Option<Self> {
        let count = layout.field_count();
        if count > Self::MAX_FIELDS {
            return None;
        }
        let kinds = (0..count).fold(0u64, |bits, field| {
            let kind = match layout.kind(field) {
                SlotKind::Int => 0,
                SlotKind::Float => 1,
                SlotKind::Bool => 2,
                SlotKind::Value => 3,
            };
            bits | kind << (Self::KINDS_SHIFT as usize + 2 * field)
        });
        Some(Self(count as u64 | kinds))
    }

    #[must_use]
    #[inline(always)]
    pub fn field_count(self) -> usize {
        (self.0 & 0x3f) as usize
    }

    /// The two-bit code of `field`'s [`SlotKind`]: 0 int, 1 float, 2 bool,
    /// 3 value.
    #[must_use]
    #[inline(always)]
    pub fn kind_code(self, field: usize) -> u64 {
        (self.0 >> (Self::KINDS_SHIFT as usize + 2 * field)) & 0b11
    }

    /// The value raw word `bits` of a slot of kind `code` holds, decoded
    /// without a branch on the kind: an int slot's value is `bits * 2 + 1`,
    /// a bool's `bits * 2 + 2`, a value slot's `bits` itself. `None` for a
    /// raw float or a raw int with no inline encoding, which only boxing
    /// makes a value.
    #[must_use]
    #[inline(always)]
    pub fn decode(code: u64, bits: u64) -> Option<Value> {
        if code == 1 {
            return Value::try_inline_float(f64::from_bits(bits));
        }
        let shift = (0b0101 >> code) & 1;
        let add = (0x0002_0001 >> (code * 8)) & 0xff;
        let value = (bits << shift).wrapping_add(add);
        // An int slot holds all 64 bits, and only some have an inline form.
        if code == 0 && !Value::fits_inline(bits.cast_signed()) {
            return None;
        }
        Some(unsafe { Value::from_bits(value) })
    }

    /// The value raw word `bits` of `field` holds; see [`Self::decode`].
    #[must_use]
    #[inline(always)]
    pub fn value_of(self, field: usize, bits: u64) -> Option<Value> {
        Self::decode(self.kind_code(field), bits)
    }

    #[must_use]
    #[inline(always)]
    pub fn kind(self, field: usize) -> SlotKind {
        match (self.0 >> (Self::KINDS_SHIFT as usize + 2 * field)) & 0b11 {
            0 => SlotKind::Int,
            1 => SlotKind::Float,
            2 => SlotKind::Bool,
            _ => SlotKind::Value,
        }
    }
}

/// A field as an instance holds it: a value, or a raw float or a raw int
/// with no inline encoding, which become a [`Value`] only by boxing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Field {
    Value(Value),
    Float(f64),
    /// An `int` outside the inline range of [`Value`]. One inside it is a
    /// [`Field::Value`].
    Int(i64),
}

impl Field {
    /// The value this field holds, unless it is a raw float or a raw int
    /// with no inline encoding.
    #[must_use]
    pub fn as_value(self) -> Option<Value> {
        match self {
            Self::Value(value) => Some(value),
            Self::Float(_) | Self::Int(_) => None,
        }
    }
}

/// A value of the wrong kind for the slot it was stored into.
#[derive(Clone, Copy, Debug)]
pub struct SlotKindMismatch {
    pub field: usize,
    pub kind: SlotKind,
    pub value: Value,
}

/// A view of a live instance cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstanceRef {
    cell: NonNull<AtomicU64>,
}

impl InstanceRef {
    /// The instance `ptr` names, or `None` when it names an [`Object`].
    ///
    /// # Safety
    ///
    /// As for [`HeapPtr::get`]: the cell must be live.
    #[must_use]
    #[inline(always)]
    pub unsafe fn of(ptr: HeapPtr) -> Option<Self> {
        // SAFETY: the caller guarantees the cell is live.
        ptr.is_instance()
            .then(|| unsafe { Self::from_cell(ptr.cell()) })
    }

    /// The instance `ptr` names and its header's class bits, from one header
    /// read, or `None` when it names an [`Object`].
    ///
    /// # Safety
    ///
    /// As for [`HeapPtr::get`]: the cell must be live.
    #[must_use]
    #[inline(always)]
    pub unsafe fn with_class_bits(ptr: HeapPtr) -> Option<(Self, u64)> {
        let cell = ptr.cell_start();
        let header = unsafe { (*cell).load(Ordering::Relaxed) };
        (header & crate::OBJECT_BODY == 0)
            .then(|| (unsafe { Self::from_cell(cell) }, header & !HEADER_FLAGS))
    }

    /// The instance whose cell starts at `cell`.
    ///
    /// # Safety
    ///
    /// `cell` is a live instance cell, or one being built.
    #[must_use]
    #[inline(always)]
    pub unsafe fn from_cell(cell: *mut AtomicU64) -> Self {
        Self {
            cell: NonNull::new(cell).expect("a cell is never null"),
        }
    }

    /// The header of a fresh cell of `class`.
    #[must_use]
    #[inline(always)]
    pub fn header(class: HeapPtr) -> u64 {
        let bits = class.as_ptr() as u64;
        debug_assert_eq!(bits & HEADER_FLAGS, 0, "class {class:?} is misaligned");
        bits
    }

    /// The class pointer a header names, as a [`Value`] holds one.
    #[must_use]
    #[inline(always)]
    fn class_of_header(header: u64) -> HeapPtr {
        // SAFETY: a header holds its class pointer's bits.
        let class = unsafe { Value::from_bits(header & !HEADER_FLAGS) }.as_object_ptr();
        class.expect("an instance header names its class")
    }

    /// The `HeapPtr` naming this instance.
    #[must_use]
    #[inline(always)]
    pub fn ptr(self) -> HeapPtr {
        // SAFETY: `self` names an instance cell.
        unsafe { HeapPtr::from_cell(self.cell.as_ptr()) }
    }

    /// The type head of the instance's class.
    #[must_use]
    pub fn head(self) -> crate::TypeHead {
        crate::TypeHead::new(self.class(), self.class_object().type_tag)
    }

    /// Word `slot` of the cell, the header being word 0.
    ///
    /// # Safety
    ///
    /// `slot` is within the cell: below its class layout's
    /// [`words`](ClassLayout::words).
    #[must_use]
    #[inline(always)]
    pub unsafe fn word(self, slot: usize) -> &'static AtomicU64 {
        // SAFETY: the cell is live, and the caller keeps `slot` within it.
        unsafe { &*self.cell.as_ptr().add(slot) }
    }

    #[inline(always)]
    fn header_word(self) -> &'static AtomicU64 {
        // SAFETY: every cell has its header.
        unsafe { self.word(0) }
    }

    #[must_use]
    #[inline(always)]
    pub fn class(self) -> HeapPtr {
        Self::class_of_header(self.header_word().load(Ordering::Relaxed))
    }

    /// Whether this is an instance of exactly `class`, from its header alone.
    #[must_use]
    #[inline(always)]
    pub fn is_of(self, class: HeapPtr) -> bool {
        self.header_word().load(Ordering::Relaxed) & !HEADER_FLAGS == Self::header(class)
    }

    /// Point the instance at `class`, keeping its flags: how an allocator
    /// writes a fresh cell's header, and how the collector moves a class.
    ///
    /// # Safety
    ///
    /// `class` is a live class whose layout is this cell's, and no other
    /// thread reads the header meanwhile.
    pub unsafe fn set_class(self, class: HeapPtr) {
        let flags = self.header_word().load(Ordering::Relaxed) & HEADER_FLAGS;
        self.header_word()
            .store(Self::header(class) | flags, Ordering::Relaxed);
    }

    /// The value in word `slot`.
    ///
    /// # Safety
    ///
    /// `slot` is a [`SlotKind::Value`] slot of the instance's layout.
    #[must_use]
    pub unsafe fn slot_value(self, slot: usize) -> Value {
        // SAFETY: the caller names a `Value` slot, which holds a live value's
        // bits.
        unsafe { Value::from_bits(self.word(slot).load(Ordering::Acquire)) }
    }

    /// Store `value` into word `slot`.
    ///
    /// # Safety
    ///
    /// As for [`Self::slot_value`].
    pub unsafe fn set_slot_value(self, slot: usize, value: Value) {
        // SAFETY: the caller names a slot within the cell.
        unsafe { self.word(slot) }.store(value.bits(), Ordering::Release);
    }

    #[must_use]
    #[inline(always)]
    pub fn class_object(self) -> &'static Class {
        // SAFETY: an instance keeps its class alive.
        match unsafe { self.class().get() } {
            Object::Class(class) => class,
            other => unreachable!("an instance's class is a {}", crate::ObjectType::of(other)),
        }
    }

    #[must_use]
    #[inline(always)]
    pub fn layout(self) -> ClassLayout<'static> {
        ClassLayout::of(self.class_object())
    }

    #[must_use]
    #[inline(always)]
    pub fn field_len(self) -> usize {
        self.layout().field_count()
    }

    /// Set the BEP-042 cleanup latch: `true` only for the first call, which
    /// runs the body. Set on entry, so a body that throws is not retried.
    #[must_use]
    pub fn begin_cleanup(self) -> bool {
        self.header_word().fetch_or(CLEANED, Ordering::AcqRel) & CLEANED == 0
    }

    #[must_use]
    pub fn is_cleaned(self) -> bool {
        self.header_word().load(Ordering::Acquire) & CLEANED != 0
    }

    /// The class type args the instance was built with; empty when its
    /// class is not generic or none were given.
    #[must_use]
    pub fn type_args(self) -> &'static [RealizedTy] {
        let Some(slot) = self.layout().type_args_slot() else {
            return &[];
        };
        // SAFETY: the layout says `slot` holds the type args value.
        let Some(ptr) = unsafe { self.slot_value(slot) }.as_object_ptr() else {
            return &[];
        };
        // SAFETY: the instance keeps its type args alive.
        match unsafe { ptr.get() } {
            Object::Type(ty) => match &ty.ty {
                RealizedTy::Class(_, args) => args,
                other => unreachable!("an instance's type args are a {other}"),
            },
            other => unreachable!(
                "an instance's type args are a {}",
                crate::ObjectType::of(other)
            ),
        }
    }

    /// Field `field`, or `None` when the class has no such field.
    #[must_use]
    #[inline(always)]
    pub fn field(self, field: usize) -> Option<FieldRef> {
        let layout = self.layout();
        if field >= layout.field_count() {
            return None;
        }
        Some(FieldRef {
            field,
            kind: layout.kind(field),
            // SAFETY: the instance's own layout places `field` within its
            // cell.
            word: unsafe { self.word(layout.slot(field)) },
        })
    }

    /// [`Self::field`] for a field the class is known to have.
    #[inline(always)]
    fn expect_field(self, field: usize) -> FieldRef {
        self.field(field)
            .unwrap_or_else(|| panic!("no field {field} in {}", self.class_object()))
    }

    /// `field`, ordered for an instance other threads can reach.
    #[must_use]
    #[inline(always)]
    pub fn load(self, field: usize) -> Field {
        self.expect_field(field).load(Ordering::Acquire)
    }

    /// `field`, which the class declares as anything but a `float` or an
    /// `int`.
    ///
    /// # Panics
    ///
    /// When `field` is a raw float or a raw int with no inline encoding,
    /// which only boxing makes a value.
    #[must_use]
    pub fn load_value(self, field: usize) -> Value {
        match self.load(field) {
            Field::Value(value) => value,
            Field::Float(_) => panic!("field {field} is a raw float"),
            Field::Int(_) => panic!("field {field} is a raw int with no inline encoding"),
        }
    }

    /// `field`, which the class declares as an `int`.
    ///
    /// # Panics
    ///
    /// When `field` is not an int.
    #[must_use]
    pub fn load_int(self, field: usize) -> i64 {
        match self.load(field) {
            Field::Int(int) => int,
            Field::Value(value) => value
                .as_inline_int()
                .unwrap_or_else(|| panic!("field {field} holds {value:?}, not an int")),
            Field::Float(float) => panic!("field {field} holds {float}, not an int"),
        }
    }

    /// `field`, which the class declares as a `float`.
    ///
    /// # Panics
    ///
    /// When `field` is not a raw float.
    #[must_use]
    pub fn load_float(self, field: usize) -> f64 {
        match self.load(field) {
            Field::Float(float) => float,
            Field::Value(value) => panic!("field {field} holds {value:?}, not a raw float"),
            Field::Int(int) => panic!("field {field} holds {int}, not a raw float"),
        }
    }

    /// Every field, in order.
    pub fn fields(self) -> impl Iterator<Item = Field> {
        (0..self.field_len()).map(move |field| self.load(field))
    }

    /// Store `value` into `field`, ordered for an instance other threads can
    /// reach. A value of the wrong kind for the slot is refused, never
    /// stored.
    #[inline(always)]
    pub fn store(self, field: usize, value: Value) -> Result<(), SlotKindMismatch> {
        self.expect_field(field).store(value, Ordering::Release)
    }

    /// [`Self::store`] on an instance no other thread can reach.
    #[inline(always)]
    pub fn store_relaxed(self, field: usize, value: Value) -> Result<(), SlotKindMismatch> {
        self.expect_field(field).store(value, Ordering::Relaxed)
    }
}

/// One field of a live instance, checked to be one of its class's: where it
/// lives and how it is stored.
#[derive(Clone, Copy)]
pub struct FieldRef {
    field: usize,
    kind: SlotKind,
    word: &'static AtomicU64,
}

impl FieldRef {
    #[must_use]
    #[inline(always)]
    pub fn load(self, order: Ordering) -> Field {
        let bits = self.word.load(order);
        match self.kind {
            SlotKind::Int => {
                let int = bits.cast_signed();
                Value::try_inline_int(int).map_or(Field::Int(int), Field::Value)
            }
            SlotKind::Float => Field::Float(f64::from_bits(bits)),
            SlotKind::Bool => Field::Value(Value::bool(bits != 0)),
            // SAFETY: a `Value` slot holds a live value's bits.
            SlotKind::Value => Field::Value(unsafe { Value::from_bits(bits) }),
        }
    }

    /// Store `value`, refusing one of the wrong kind for the slot.
    #[inline(always)]
    pub fn store(self, value: Value, order: Ordering) -> Result<(), SlotKindMismatch> {
        let kind = self.kind;
        let bits = slot_bits(kind, value).ok_or(SlotKindMismatch {
            field: self.field,
            kind,
            value,
        })?;
        self.word.store(bits, order);
        Ok(())
    }
}

/// The bits a slot of `kind` holds for `value`, if it is of that kind.
#[inline(always)]
fn slot_bits(kind: SlotKind, value: Value) -> Option<u64> {
    match kind {
        SlotKind::Int => value.as_int().map(i64::cast_unsigned),
        SlotKind::Bool => value.as_bool().map(u64::from),
        SlotKind::Value => Some(value.bits()),
        SlotKind::Float => value.as_float().map(f64::to_bits),
    }
}
