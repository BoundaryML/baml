#![allow(
    clippy::inline_always,
    reason = "every accessor is a compiled field access's fast path"
)]

#![allow(unsafe_code)]

use std::{
    ptr::NonNull,
    sync::atomic::{AtomicU64, Ordering},
};

use crate::{
    CLEANED, Class, ClassField, HEADER_FLAGS, HeapPtr, Object, RealizedTy, RuntimeTy, Value,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotKind {
    Int,
    Float,
    Bool,
    Value,
}

impl SlotKind {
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

    #[must_use]
    #[inline(always)]
    pub fn slot(self, field: usize) -> usize {
        1 + field
    }

    #[must_use]
    pub fn type_args_slot(self) -> Option<usize> {
        self.generic.then_some(1 + self.fields.len())
    }

    pub fn value_slots(self) -> impl Iterator<Item = usize> + 'a {
        let fields = (0..self.fields.len())
            .filter(move |&field| self.kind(field) == SlotKind::Value)
            .map(move |field| self.slot(field));
        self.type_args_slot().into_iter().chain(fields)
    }
}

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

    #[must_use]
    #[inline(always)]
    pub fn kind_code(self, field: usize) -> u64 {
        (self.0 >> (Self::KINDS_SHIFT as usize + 2 * field)) & 0b11
    }

    #[must_use]
    #[inline(always)]
    pub fn decode(code: u64, bits: u64) -> Option<Value> {
        if code == 1 {
            return Value::try_inline_float(f64::from_bits(bits));
        }
        let shift = (0b0101 >> code) & 1;
        let add = (0x0002_0001 >> (code * 8)) & 0xff;
        let value = (bits << shift).wrapping_add(add);
        if code == 0 && !Value::fits_inline(bits.cast_signed()) {
            return None;
        }
        Some(unsafe { Value::from_bits(value) })
    }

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

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Field {
    Value(Value),
    Float(f64),
    Int(i64),
}

impl Field {
    #[must_use]
    pub fn as_value(self) -> Option<Value> {
        match self {
            Self::Value(value) => Some(value),
            Self::Float(_) | Self::Int(_) => None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SlotKindMismatch {
    pub field: usize,
    pub kind: SlotKind,
    pub value: Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InstanceRef {
    cell: NonNull<AtomicU64>,
}

impl InstanceRef {
    #[must_use]
    #[inline(always)]
    pub unsafe fn of(ptr: HeapPtr) -> Option<Self> {
        ptr.is_instance()
            .then(|| unsafe { Self::from_cell(ptr.cell()) })
    }

    #[must_use]
    #[inline(always)]
    pub unsafe fn with_class_bits(ptr: HeapPtr) -> Option<(Self, u64)> {
        let cell = ptr.cell_start();
        let header = unsafe { (*cell).load(Ordering::Relaxed) };
        (header & crate::OBJECT_BODY == 0)
            .then(|| (unsafe { Self::from_cell(cell) }, header & !HEADER_FLAGS))
    }

    #[must_use]
    #[inline(always)]
    pub unsafe fn from_cell(cell: *mut AtomicU64) -> Self {
        Self {
            cell: NonNull::new(cell).expect("a cell is never null"),
        }
    }

    #[must_use]
    #[inline(always)]
    pub fn header(class: HeapPtr) -> u64 {
        let bits = class.as_ptr() as u64;
        debug_assert_eq!(bits & HEADER_FLAGS, 0, "class {class:?} is misaligned");
        bits
    }

    #[must_use]
    #[inline(always)]
    fn class_of_header(header: u64) -> HeapPtr {
        let class = unsafe { Value::from_bits(header & !HEADER_FLAGS) }.as_object_ptr();
        class.expect("an instance header names its class")
    }

    #[must_use]
    #[inline(always)]
    pub fn ptr(self) -> HeapPtr {
        unsafe { HeapPtr::from_cell(self.cell.as_ptr()) }
    }

    #[must_use]
    pub fn head(self) -> crate::TypeHead {
        crate::TypeHead::new(self.class(), self.class_object().type_tag)
    }

    #[must_use]
    #[inline(always)]
    pub unsafe fn word(self, slot: usize) -> &'static AtomicU64 {
        unsafe { &*self.cell.as_ptr().add(slot) }
    }

    #[inline(always)]
    fn header_word(self) -> &'static AtomicU64 {
        unsafe { self.word(0) }
    }

    #[must_use]
    #[inline(always)]
    pub fn class(self) -> HeapPtr {
        Self::class_of_header(self.header_word().load(Ordering::Relaxed))
    }

    pub unsafe fn set_class(self, class: HeapPtr) {
        let flags = self.header_word().load(Ordering::Relaxed) & HEADER_FLAGS;
        self.header_word()
            .store(Self::header(class) | flags, Ordering::Relaxed);
    }

    #[must_use]
    pub unsafe fn slot_value(self, slot: usize) -> Value {
        unsafe { Value::from_bits(self.word(slot).load(Ordering::Acquire)) }
    }

    pub unsafe fn set_slot_value(self, slot: usize, value: Value) {
        unsafe { self.word(slot) }.store(value.bits(), Ordering::Release);
    }

    #[must_use]
    #[inline(always)]
    pub fn class_object(self) -> &'static Class {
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

    #[must_use]
    pub fn begin_cleanup(self) -> bool {
        self.header_word().fetch_or(CLEANED, Ordering::AcqRel) & CLEANED == 0
    }

    #[must_use]
    pub fn is_cleaned(self) -> bool {
        self.header_word().load(Ordering::Acquire) & CLEANED != 0
    }

    #[must_use]
    pub fn type_args(self) -> &'static [RealizedTy] {
        let Some(slot) = self.layout().type_args_slot() else {
            return &[];
        };
        let Some(ptr) = unsafe { self.slot_value(slot) }.as_object_ptr() else {
            return &[];
        };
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
            word: unsafe { self.word(layout.slot(field)) },
        })
    }

    #[inline(always)]
    fn expect_field(self, field: usize) -> FieldRef {
        self.field(field)
            .unwrap_or_else(|| panic!("no field {field} in {}", self.class_object()))
    }

    #[must_use]
    #[inline(always)]
    pub fn load(self, field: usize) -> Field {
        self.expect_field(field).load(Ordering::Acquire)
    }

    #[must_use]
    pub fn load_value(self, field: usize) -> Value {
        match self.load(field) {
            Field::Value(value) => value,
            Field::Float(_) => panic!("field {field} is a raw float"),
            Field::Int(_) => panic!("field {field} is a raw int with no inline encoding"),
        }
    }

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

    #[must_use]
    pub fn load_float(self, field: usize) -> f64 {
        match self.load(field) {
            Field::Float(float) => float,
            Field::Value(value) => panic!("field {field} holds {value:?}, not a raw float"),
            Field::Int(int) => panic!("field {field} holds {int}, not a raw float"),
        }
    }

    pub fn fields(self) -> impl Iterator<Item = Field> {
        (0..self.field_len()).map(move |field| self.load(field))
    }

    #[inline(always)]
    pub fn store(self, field: usize, value: Value) -> Result<(), SlotKindMismatch> {
        self.expect_field(field).store(value, Ordering::Release)
    }

    #[inline(always)]
    pub fn store_relaxed(self, field: usize, value: Value) -> Result<(), SlotKindMismatch> {
        self.expect_field(field).store(value, Ordering::Relaxed)
    }
}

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
            SlotKind::Value => Field::Value(unsafe { Value::from_bits(bits) }),
        }
    }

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

#[inline(always)]
fn slot_bits(kind: SlotKind, value: Value) -> Option<u64> {
    match kind {
        SlotKind::Int => value.as_int().map(i64::cast_unsigned),
        SlotKind::Bool => value.as_bool().map(u64::from),
        SlotKind::Value => Some(value.bits()),
        SlotKind::Float => value.as_float().map(f64::to_bits),
    }
}
