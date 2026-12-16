//! Typed runtime panic, error, and `baml.errors.Context` construction API.
//!
//! Raw-string exceptions are unrepresentable at compile time: all runtime
//! faults enter through [`OSWorker::throw_panic`], [`OSWorker::throw_error`],
//! [`OSWorker::raise_exception`], or [`OSWorker::rethrow_exception`], each of
//! which guarantees a typed `InstanceObject` (with `IS_PANIC` set automatically
//! via `ClassKind::PANIC`) and a non-null `baml.errors.Context`.

use baml_type::RealizedTy;
use bex2_heap_types::{ClassObject, Object, ObjectLayout, ThinPtr, TypeHead, Value};

use crate::{
    abi::{instance_slots_ptr, value_as_raw_ptr, value_layout},
    static_meta::WellKnownClass,
    worker::OSWorker,
};

/// Typed runtime panic variants matching the 15 `baml.panics.*` stdlib classes.
#[derive(Debug, Clone, Copy)]
pub enum RtPanic<'a> {
    DivisionByZero {
        dividend: Value,
    },
    IndexOutOfBounds {
        index: i64,
        length: i64,
    },
    InvalidFieldAccess {
        field_index: i64,
        field_count: i64,
    },
    MapKeyNotFound {
        key: &'a str,
    },
    StackOverflow(&'a str),
    AssertionFailed(&'a str),
    Unreachable(&'a str),
    Cancelled(&'a str),
    UserPanic(&'a str),
    Exit {
        code: i64,
    },
    AllocFailure(&'a str),
    HostUnavailable {
        resource: &'a str,
        message: &'a str,
    },
    NegativeBitShift(&'a str),
    SdkPanic(&'a str),
    HostContractViolation {
        message: &'a str,
        class_name: Option<&'a str>,
        language: Option<&'a str>,
    },
    Todo(&'a str),
}

/// Typed runtime error variants matching `baml.errors.*` and `baml.json.*` classes.
#[derive(Debug, Clone, Copy)]
pub enum RtError<'a> {
    InvalidArgument(&'a str),
    JsonParseError(&'a str),
    JsonDecodeError {
        message: &'a str,
        path: &'a str,
    },
    JsonSerializationError {
        message: &'a str,
        path: &'a str,
        reason: &'a str,
    },
}

/// Compact trap codes emitted by Cranelift for cold `baml_rt_trap(worker, code, arg0, arg1)`.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RtTrap {
    /// `arg0 = dividend (i64)`, `arg1 = 0`.
    DivisionByZero = 0,
    /// `arg0 = shift_count (i64)`, `arg1 = 0`.
    NegativeBitShift = 1,
    /// `arg0 = index (i64)`, `arg1 = length (i64)`.
    IndexOutOfBounds = 2,
}

impl RtTrap {
    #[inline]
    pub const fn from_u8(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::DivisionByZero),
            1 => Some(Self::NegativeBitShift),
            2 => Some(Self::IndexOutOfBounds),
            _ => None,
        }
    }
}

/// Reads field slot `field_idx` of a `ClassObject` instance if it is an `InstanceObject`
/// with at least `field_idx + 1` fields.
#[inline]
unsafe fn read_instance_field(val: Value, field_idx: usize) -> Option<Value> {
    if unsafe { value_layout(val) } != Some(ObjectLayout::Instance) {
        return None;
    }
    let obj = val.as_ptr()?;
    let inst = unsafe { obj.cast::<bex2_heap_types::InstanceObject>().as_ref() };
    let cls_ref = unsafe { inst.class().as_ref() };
    if field_idx >= usize::from(*cls_ref.field_count()) {
        return None;
    }
    let base = usize::from(*cls_ref.type_args());
    let slots = unsafe { instance_slots_ptr(value_as_raw_ptr(val)) };
    Some(unsafe { (*slots.add(base + field_idx)).get_relaxed() })
}

impl OSWorker {
    /// Allocates an instance of `cls` and writes `fields` into its slots with
    /// full GC rooting and write barriers.
    pub fn alloc_instance_with_fields(
        &mut self,
        cls: ThinPtr<ClassObject>,
        fields: &[Value],
    ) -> Value {
        let mark = self.root_mark();
        let mut rooted = [0usize; 3];
        debug_assert!(fields.len() <= rooted.len());
        for (i, &v) in fields.iter().enumerate() {
            rooted[i] = self.push_root(v);
        }
        let inst = unsafe { self.alloc_instance_val(cls) };
        let cls_ref = unsafe { cls.as_ref() };
        let base = usize::from(*cls_ref.type_args());
        let field_count = usize::from(*cls_ref.field_count());
        let raw = value_as_raw_ptr(inst);
        let slots = unsafe { instance_slots_ptr(raw) };
        let no_gc = self.no_gc();
        for (i, &r_idx) in rooted[..fields.len()].iter().enumerate() {
            if i < field_count {
                let v = self.get_root(r_idx);
                self.heap()
                    .store_slot(no_gc, unsafe { &*slots.add(base + i) }, v);
            }
        }
        self.pop_roots_to(mark);
        inst
    }

    /// Allocates an instance of `kind` with one value per field.
    pub fn alloc_well_known_with_fields(
        &mut self,
        kind: WellKnownClass,
        fields: &[Value],
    ) -> Value {
        let cls = self.runtime().resolve_or_synth_well_known(kind);
        self.alloc_instance_with_fields(cls, fields)
    }

    /// Allocates string (or null) field values and constructs a [`WellKnownClass`] instance.
    fn alloc_well_known_strs(&mut self, kind: WellKnownClass, fields: &[Option<&str>]) -> Value {
        let mark = self.root_mark();
        let mut rooted = [0usize; 3];
        debug_assert!(fields.len() <= rooted.len());
        for (i, opt) in fields.iter().enumerate() {
            let v = match opt {
                Some(s) => self.alloc_string_val(s),
                None => Value::NULL,
            };
            rooted[i] = self.push_root(v);
        }
        let mut vals = [Value::NULL; 3];
        for (i, &r_idx) in rooted[..fields.len()].iter().enumerate() {
            vals[i] = self.get_root(r_idx);
        }
        let inst = self.alloc_well_known_with_fields(kind, &vals[..fields.len()]);
        self.pop_roots_to(mark);
        inst
    }

    /// Allocates a typed `baml.panics.*` [`Value`] (with `IS_PANIC` set by `ClassKind::PANIC`).
    pub fn alloc_panic(&mut self, panic: RtPanic<'_>) -> Value {
        match panic {
            RtPanic::DivisionByZero { dividend } => {
                self.alloc_well_known_with_fields(WellKnownClass::DivisionByZero, &[dividend])
            }
            RtPanic::IndexOutOfBounds { index, length } => self.alloc_well_known_with_fields(
                WellKnownClass::IndexOutOfBounds,
                &[Value::int(index), Value::int(length)],
            ),
            RtPanic::InvalidFieldAccess {
                field_index,
                field_count,
            } => self.alloc_well_known_with_fields(
                WellKnownClass::InvalidFieldAccess,
                &[Value::int(field_index), Value::int(field_count)],
            ),
            RtPanic::MapKeyNotFound { key } => {
                self.alloc_well_known_strs(WellKnownClass::MapKeyNotFound, &[Some(key)])
            }
            RtPanic::StackOverflow(msg) => {
                self.alloc_well_known_strs(WellKnownClass::StackOverflow, &[Some(msg)])
            }
            RtPanic::AssertionFailed(msg) => {
                self.alloc_well_known_strs(WellKnownClass::AssertionFailed, &[Some(msg)])
            }
            RtPanic::Unreachable(msg) => {
                self.alloc_well_known_strs(WellKnownClass::Unreachable, &[Some(msg)])
            }
            RtPanic::Cancelled(msg) => {
                self.alloc_well_known_strs(WellKnownClass::Cancelled, &[Some(msg)])
            }
            RtPanic::UserPanic(msg) => {
                self.alloc_well_known_strs(WellKnownClass::UserPanic, &[Some(msg)])
            }
            RtPanic::Exit { code } => {
                self.alloc_well_known_with_fields(WellKnownClass::Exit, &[Value::int(code)])
            }
            RtPanic::AllocFailure(msg) => {
                self.alloc_well_known_strs(WellKnownClass::AllocFailure, &[Some(msg)])
            }
            RtPanic::HostUnavailable { resource, message } => self.alloc_well_known_strs(
                WellKnownClass::HostUnavailable,
                &[Some(resource), Some(message)],
            ),
            RtPanic::NegativeBitShift(msg) => {
                self.alloc_well_known_strs(WellKnownClass::NegativeBitShift, &[Some(msg)])
            }
            RtPanic::SdkPanic(msg) => {
                self.alloc_well_known_strs(WellKnownClass::SdkPanic, &[Some(msg)])
            }
            RtPanic::HostContractViolation {
                message,
                class_name,
                language,
            } => self.alloc_well_known_strs(
                WellKnownClass::HostContractViolation,
                &[Some(message), class_name, language],
            ),
            RtPanic::Todo(msg) => self.alloc_well_known_strs(WellKnownClass::Todo, &[Some(msg)]),
        }
    }

    /// Allocates a typed `baml.errors.*` or `baml.json.*` [`Value`].
    pub fn alloc_error(&mut self, err: RtError<'_>) -> Value {
        match err {
            RtError::InvalidArgument(msg) => {
                self.alloc_well_known_strs(WellKnownClass::InvalidArgument, &[Some(msg)])
            }
            RtError::JsonParseError(msg) => {
                self.alloc_well_known_strs(WellKnownClass::JsonParseError, &[Some(msg)])
            }
            RtError::JsonDecodeError { message, path } => self.alloc_well_known_strs(
                WellKnownClass::JsonDecodeError,
                &[Some(message), Some(path)],
            ),
            RtError::JsonSerializationError {
                message,
                path,
                reason,
            } => self.alloc_well_known_strs(
                WellKnownClass::JsonSerializationError,
                &[Some(message), Some(path), Some(reason)],
            ),
        }
    }

    /// Allocates `baml.errors.Context { error, stack_trace: StackTrace { frames: [] }, cause }`.
    pub fn build_error_context(&mut self, error: Value, cause: Value) -> Value {
        let mark = self.root_mark();
        let r_err = self.push_root(error);
        let r_cause = self.push_root(cause);
        let frame_ty = if let Some(cls) = self
            .ext
            .runtime
            .well_known_class(WellKnownClass::StackFrame)
        {
            let head = unsafe { TypeHead::new(*cls.as_ref().type_tag(), cls.cast::<Object>()) };
            self.alloc_type(None, RealizedTy::Class(head, Box::new([])))
        } else {
            self.sentinels().unknown_type
        };
        let frames = self.alloc_array_val(0, frame_ty);
        let st = self.alloc_well_known_with_fields(WellKnownClass::StackTrace, &[frames]);
        let live_err = self.get_root(r_err);
        let live_cause = self.get_root(r_cause);
        let ctx = self.alloc_well_known_with_fields(
            WellKnownClass::ErrorContext,
            &[live_err, st, live_cause],
        );
        self.pop_roots_to(mark);
        ctx
    }

    /// Allocates `(panic_instance, Context)` using `cause` as the context's `cause` link.
    pub fn build_panic_with_cause(&mut self, panic: RtPanic<'_>, cause: Value) -> (Value, Value) {
        let mark = self.root_mark();
        let r_cause = self.push_root(cause);
        let exc = self.alloc_panic(panic);
        let r_exc = self.push_root(exc);
        let live_cause = self.get_root(r_cause);
        let ctx = self.build_error_context(exc, live_cause);
        let live_exc = self.get_root(r_exc);
        self.pop_roots_to(mark);
        (live_exc, ctx)
    }

    /// Allocates `(panic_instance, Context)` chained onto the current `handling_ctx`.
    pub fn build_panic_with_context(&mut self, panic: RtPanic<'_>) -> (Value, Value) {
        let cause = self.ext.handling_ctx;
        self.build_panic_with_cause(panic, cause)
    }

    /// Raises an arbitrary BAML value as a new exception, eagerly attaching a
    /// `baml.errors.Context` (retargeting any pending `preserve_error_context`
    /// transfer recorded for this value inside the active handler, or otherwise
    /// chaining `cause = self.ext.handling_ctx`).
    pub fn raise_exception(&mut self, value: Value) {
        let handling = self.ext.handling_ctx;
        let retarget_src = if !self.ext.transfer_ctx.is_null()
            && self.ext.transfer_ctx.to_words() == handling.to_words()
            && self.ext.transfer_target.to_words() == value.to_words()
        {
            let src = self.ext.transfer_ctx;
            self.ext.transfer_target = Value::NULL;
            self.ext.transfer_ctx = Value::NULL;
            Some(src)
        } else {
            if handling.is_null() && !self.ext.transfer_ctx.is_null() {
                self.ext.transfer_target = Value::NULL;
                self.ext.transfer_ctx = Value::NULL;
            }
            None
        };

        let mark = self.root_mark();
        let r_val = self.push_root(value);
        let ctx = if let Some(src_ctx) = retarget_src {
            let stack_trace = unsafe { read_instance_field(src_ctx, 1) }.unwrap_or(Value::NULL);
            let cause = unsafe { read_instance_field(src_ctx, 2) }.unwrap_or(Value::NULL);
            self.alloc_well_known_with_fields(
                WellKnownClass::ErrorContext,
                &[value, stack_trace, cause],
            )
        } else {
            self.build_error_context(value, handling)
        };
        let live_val = self.get_root(r_val);
        self.pop_roots_to(mark);
        self.set_exception_with_context(live_val, ctx);
    }

    /// Rethrows `value` with its existing `context` (synthesizing a fresh
    /// `Context` only if `context` is unexpectedly null).
    pub fn rethrow_exception(&mut self, value: Value, context: Value) {
        if !context.is_null() {
            self.set_exception_with_context(value, context);
        } else {
            self.raise_exception(value);
        }
    }

    /// Allocates a typed `baml.panics.*` instance and raises it with context.
    pub fn throw_panic(&mut self, panic: RtPanic<'_>) {
        let exc = self.alloc_panic(panic);
        self.raise_exception(exc);
    }

    /// Allocates a typed `baml.errors.*` or `baml.json.*` instance and raises it with context.
    pub fn throw_error(&mut self, err: RtError<'_>) {
        let exc = self.alloc_error(err);
        self.raise_exception(exc);
    }

    /// Records that `dst` is a conversion of `src` inside the active catch
    /// handler (`baml.errors.UnknownError._preserve_context`), so a subsequent
    /// `throw dst` from that handler preserves `src`'s stack trace and `cause`.
    pub fn preserve_error_context(&mut self, src: Value, dst: Value) {
        if src.to_words() == dst.to_words() {
            return;
        }
        let handling = self.ext.handling_ctx;
        if handling.is_null() {
            return;
        }
        if unsafe { read_instance_field(handling, 0) }
            .is_some_and(|handled_err| handled_err.to_words() == src.to_words())
        {
            self.ext.transfer_target = dst;
            self.ext.transfer_ctx = handling;
        }
    }
}
