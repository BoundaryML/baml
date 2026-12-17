//! How each BAML type looks in Rust.

use std::{ffi::c_void, fmt, marker::PhantomData, sync::Arc};

use bex2_heap_types::RustPayloadVTable;

use super::{
    Any, Array, BamlBytes, BamlStr, BamlType, BigInt, Bytes, Cast, Decode, Depth, Expected, Func,
    Handle, Holding, IntoBaml, Json, Map, Part, ReadOwned, Reading, Ref, Roots, RustClass, Str,
};
use crate::{
    __glue::{self, __FromRawVal, __ToRawVal, ObjectLayout, RawVal},
    BamlCtx, ffi,
};

// ── Values that are the same everywhere ──────────────────────────────────────

/// Types whose Rust value owns everything: `$value` stands for `$ty`, and
/// reading one in place gives a `$read`.
macro_rules! plain_values {
    ($($ty:ty => $value:ty, read as $read:ty, if $matches:expr;)*) => {$(
        unsafe impl BamlType for $ty {
            type Ref<'a> = $read;
            type Held<'s> = $value;
            type Arg<'h> = $value;

            const EXACT: bool = true;

            unsafe fn type_object(ctx: *mut BamlCtx) -> RawVal {
                unsafe { <$value as __ToRawVal>::baml_type(ctx) }
            }
        }

        unsafe impl Cast for $ty {
            unsafe fn matches(raw: RawVal) -> bool {
                let matches: fn(RawVal) -> bool = $matches;
                matches(raw)
            }
        }

        unsafe impl<C: Copy> Decode<C> for $value {
            unsafe fn decode(_cx: C, raw: RawVal) -> Self {
                // These conversions do not use the worker.
                unsafe { __FromRawVal::from_raw(std::ptr::null_mut(), raw) }
            }
        }

        unsafe impl IntoBaml<$ty> for $value {
            unsafe fn encode(self, roots: Roots, _expected: Expected) -> RawVal {
                unsafe { __ToRawVal::to_raw(self, roots.ctx) }
            }
        }

        unsafe impl ReadOwned<$ty> for $value {
            unsafe fn read(raw: RawVal, _depth: Depth) -> Self {
                unsafe { Self::decode((), raw) }
            }
        }
    )*};
}

plain_values! {
    i64 => i64, read as i64, if |raw| raw.as_int().is_some();
    f64 => f64, read as f64, if |raw| raw.as_float().is_some();
    bool => bool, read as bool, if |raw| raw.as_boolean().is_some();
    () => (), read as (), if |raw| raw.is_null();
    BigInt => BigInt, read as BigInt, if |raw| has_layout(raw, ObjectLayout::BigInt);
    Bytes => BamlBytes, read as BamlBytes, if |raw| has_layout(raw, ObjectLayout::Bytes);
    Str => BamlStr, read as Ref<'a, Str>, if is_string;
}

fn has_layout(raw: RawVal, layout: ObjectLayout) -> bool {
    __glue::value_layout(raw) == Some(layout)
}

/// Whether the value is a `string`.
pub fn is_string(raw: RawVal) -> bool {
    matches!(
        __glue::value_layout(raw),
        Some(ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice)
    )
}

/// `never`, which no value has.
unsafe impl BamlType for ! {
    type Ref<'a> = Self;
    type Held<'s> = Self;
    type Arg<'h> = Self;

    const EXACT: bool = true;

    unsafe fn type_object(ctx: *mut BamlCtx) -> RawVal {
        unsafe { __glue::type_prim(ctx, __glue::PRIM_NEVER) }
    }
}

unsafe impl<C: Copy> Decode<C> for ! {
    unsafe fn decode(_cx: C, _raw: RawVal) -> Self {
        panic!("BAML gave Rust a value where none can exist")
    }
}

unsafe impl ReadOwned<!> for ! {
    unsafe fn read(raw: RawVal, _depth: Depth) -> Self {
        unsafe { Self::decode((), raw) }
    }
}

unsafe impl<T> IntoBaml<T> for ! {
    unsafe fn encode(self, _roots: Roots, _expected: Expected) -> RawVal {
        self
    }
}

pub fn is_list(raw: RawVal) -> bool {
    has_layout(raw, ObjectLayout::Array)
}

pub fn is_map(raw: RawVal) -> bool {
    has_layout(raw, ObjectLayout::Map)
}

/// Whether the value is a tuple of `N` items.
///
/// # Safety
/// `raw` must be a live value.
pub unsafe fn is_tuple<const N: usize>(raw: RawVal) -> bool {
    has_layout(raw, ObjectLayout::Tuple)
        && unsafe { __glue::tuple_get_opt(raw, N) }.is_none()
        && (N == 0 || unsafe { __glue::tuple_get_opt(raw, N - 1) }.is_some())
}

// ── Objects ──────────────────────────────────────────────────────────────────

/// Types that are read through a [`Ref`] and kept as a [`Handle`].
macro_rules! object_types {
    ($([$($g:tt)*] $ty:ty, exact: $exact:expr, $type_object:expr;)*) => {$(
        unsafe impl<$($g)*> BamlType for $ty {
            type Ref<'a> = Ref<'a, Self>;
            type Held<'s> = Handle<'s, Self>;
            type Arg<'h> = &'h Handle<'h, Self>;

            const EXACT: bool = $exact;

            unsafe fn type_object(ctx: *mut BamlCtx) -> RawVal {
                let type_object: unsafe fn(*mut BamlCtx) -> RawVal = $type_object;
                unsafe { type_object(ctx) }
            }
        }
    )*};
}

object_types! {
    [] Any, exact: false, |_| RawVal::NULL;
    [] Json, exact: true, |ctx| unsafe { __glue::type_prim(ctx, __glue::PRIM_JSON) };
    [A: 'static, B: 'static, E: 'static] Func<A, B, E>, exact: false, |_| RawVal::NULL;
    [T: BamlType] Array<T>, exact: T::EXACT, |ctx| unsafe { __glue::type_list(ctx, T::type_object(ctx)) };
    [K: BamlType, V: BamlType] Map<K, V>, exact: K::EXACT && V::EXACT, |ctx| unsafe {
        let _guard = __glue::RootMarkGuard::enter(ctx);
        let key = __glue::push_root_raw(ctx, K::type_object(ctx));
        let value = V::type_object(ctx);
        __glue::type_map(ctx, __glue::get_root_raw(ctx, key), value)
    };
}

unsafe impl Cast for Array<Any> {
    unsafe fn matches(raw: RawVal) -> bool {
        is_list(raw)
    }
}

unsafe impl Cast for Map<Any, Any> {
    unsafe fn matches(raw: RawVal) -> bool {
        is_map(raw)
    }
}

unsafe impl Cast for Map<Str, Any> {
    unsafe fn matches(raw: RawVal) -> bool {
        // The type and not the keys it has, because this allows adding one.
        unsafe { <Map<Any, Any> as Cast>::matches(raw) && __glue::map_has_string_keys(raw) }
    }
}

unsafe impl<T: BamlType> IntoBaml<T> for Ref<'_, T> {
    unsafe fn pin(&mut self, roots: Roots) {
        let slot = unsafe { __glue::push_root_raw(roots.ctx, self.raw) };
        self.raw = RawVal::int(i64::try_from(slot).expect("a slot fits"));
    }

    unsafe fn encode(self, roots: Roots, expected: Expected) -> RawVal {
        // `pin` replaced the object by its place on the root stack.
        let slot = self
            .raw
            .as_int()
            .and_then(|slot| usize::try_from(slot).ok())
            .expect("a `Ref` is pinned first");
        unsafe {
            expected.check::<T>(roots, slot);
            __glue::get_root_raw(roots.ctx, slot)
        }
    }
}

unsafe impl<T: BamlType> IntoBaml<T> for Handle<'_, T> {
    unsafe fn encode(self, roots: Roots, expected: Expected) -> RawVal {
        unsafe {
            if !T::EXACT {
                roots.with_worker_slot(self.slot, |slot| expected.check::<T>(roots, slot));
            }
            roots.get(self.slot)
        }
    }
}

unsafe impl<T: BamlType> IntoBaml<T> for &Handle<'_, T> {
    unsafe fn encode(self, roots: Roots, expected: Expected) -> RawVal {
        unsafe { (*self).encode(roots, expected) }
    }
}

// ── Options ──────────────────────────────────────────────────────────────────

unsafe impl<T: BamlType> BamlType for Option<T> {
    type Ref<'a> = Option<T::Ref<'a>>;
    type Held<'s> = Option<T::Held<'s>>;
    type Arg<'h> = Option<T::Arg<'h>>;

    const EXACT: bool = T::EXACT;

    unsafe fn type_object(ctx: *mut BamlCtx) -> RawVal {
        unsafe { __glue::type_optional(ctx, T::type_object(ctx)) }
    }
}

unsafe impl<C: Copy, R: Decode<C>> Decode<C> for Option<R> {
    unsafe fn decode(cx: C, raw: RawVal) -> Self {
        (!raw.is_null()).then(|| unsafe { R::decode(cx, raw) })
    }
}

unsafe impl<T, R: IntoBaml<T>> IntoBaml<Option<T>> for Option<R> {
    unsafe fn pin(&mut self, roots: Roots) {
        if let Some(value) = self {
            unsafe { value.pin(roots) };
        }
    }

    unsafe fn encode(self, roots: Roots, expected: Expected) -> RawVal {
        self.map_or(RawVal::NULL, |value| unsafe {
            value.encode(roots, expected)
        })
    }
}

unsafe impl<T, R: ReadOwned<T>> ReadOwned<Option<T>> for Option<R> {
    unsafe fn read(raw: RawVal, depth: Depth) -> Self {
        (!raw.is_null()).then(|| unsafe { R::read(raw, depth) })
    }
}

// ── Boxes ────────────────────────────────────────────────────────────────────

// A class that contains itself holds the inner one in a box.

unsafe impl<T, R: IntoBaml<T>> IntoBaml<T> for Box<R> {
    unsafe fn pin(&mut self, roots: Roots) {
        unsafe { (**self).pin(roots) }
    }

    unsafe fn encode(self, roots: Roots, expected: Expected) -> RawVal {
        unsafe { (*self).encode(roots, expected) }
    }
}

unsafe impl<T, R: ReadOwned<T>> ReadOwned<T> for Box<R> {
    unsafe fn read(raw: RawVal, depth: Depth) -> Self {
        Self::new(unsafe { R::read(raw, depth) })
    }
}

// ── Tuples ───────────────────────────────────────────────────────────────────

/// The parameters of a BAML function, as a tuple.
///
/// # Safety
/// `encode_each` must give one value per parameter, each of its type.
pub unsafe trait Params: 'static {
    /// The arguments, with objects as handles.
    type Args<'s>: Send;

    /// # Safety
    /// As for [`IntoBaml::encode`]. Entry `function` of `roots` must be a
    /// function with these parameters.
    unsafe fn encode_each(args: Self::Args<'_>, roots: Roots, function: u32) -> Vec<RawVal>;
}

unsafe impl Params for () {
    type Args<'s> = ();

    unsafe fn encode_each((): (), _roots: Roots, _function: u32) -> Vec<RawVal> {
        Vec::new()
    }
}

macro_rules! count {
    () => { 0 };
    ($head:ident $($tail:ident)*) => { 1 + count!($($tail)*) };
}

macro_rules! tuples {
    ($($T:ident $R:ident $i:tt),+) => {
        unsafe impl<$($T: BamlType),+> BamlType for ($($T,)+) {
            type Ref<'a> = ($($T::Ref<'a>,)+);
            type Held<'s> = ($($T::Held<'s>,)+);
            type Arg<'h> = ($($T::Arg<'h>,)+);

            const EXACT: bool = $($T::EXACT)&&+;

            unsafe fn type_object(ctx: *mut BamlCtx) -> RawVal {
                unsafe {
                    let _guard = __glue::RootMarkGuard::enter(ctx);
                    let slots = [$(__glue::push_root_raw(ctx, $T::type_object(ctx))),+];
                    __glue::type_tuple(ctx, &slots.map(|slot| __glue::get_root_raw(ctx, slot)))
                }
            }
        }

        unsafe impl<Cx: Copy, $($R: Decode<Cx>),+> Decode<Cx> for ($($R,)+) {
            unsafe fn decode(cx: Cx, raw: RawVal) -> Self {
                unsafe { ($($R::decode(cx, __glue::tuple_get(raw, $i)),)+) }
            }
        }

        unsafe impl<$($T: BamlType, $R: IntoBaml<$T>),+> IntoBaml<($($T,)+)> for ($($R,)+) {
            unsafe fn pin(&mut self, roots: Roots) {
                unsafe { $(self.$i.pin(roots);)+ }
            }

            unsafe fn encode(self, roots: Roots, expected: Expected) -> RawVal {
                const N: usize = count!($($T)+);
                let ctx = roots.ctx;
                unsafe {
                    let _guard = __glue::RootMarkGuard::enter(ctx);
                    let parts = [$(expected.part::<$T>(roots, Part::TupleItem, $i)),+];
                    let types = [$(
                        __glue::push_root_raw(ctx, parts[$i].type_object::<$T>(roots))
                    ),+];
                    let items = [$(
                        __glue::push_root_raw(ctx, self.$i.encode(roots, parts[$i]))
                    ),+];
                    let get = |slot| __glue::get_root_raw(ctx, slot);
                    __glue::alloc_tuple_typed(
                        ctx,
                        &types.map(get) as &[RawVal; N],
                        &items.map(get) as &[RawVal; N],
                    )
                }
            }
        }

        unsafe impl<$($T, $R: ReadOwned<$T>),+> ReadOwned<($($T,)+)> for ($($R,)+) {
            unsafe fn read(raw: RawVal, depth: Depth) -> Self {
                let depth = depth.down();
                unsafe { ($($R::read(__glue::tuple_get(raw, $i), depth),)+) }
            }
        }

        unsafe impl<$($T: BamlType),+> Params for ($($T,)+) {
            type Args<'s> = ($($T::Held<'s>,)+);

            unsafe fn encode_each(
                args: Self::Args<'_>,
                roots: Roots,
                function: u32,
            ) -> Vec<RawVal> {
                let ctx = roots.ctx;
                unsafe {
                    let _guard = __glue::RootMarkGuard::enter(ctx);
                    let ty = if $($T::EXACT)&&+ {
                        Expected::UNKNOWN
                    } else {
                        let function = __glue::push_root_raw(ctx, roots.get(function));
                        Expected::of_object(roots, function)
                    };
                    let slots = [$({
                        let param = ty.part::<$T>(roots, Part::Param, $i);
                        __glue::push_root_raw(ctx, args.$i.encode(roots, param))
                    }),+];
                    slots.map(|slot| __glue::get_root_raw(ctx, slot)).to_vec()
                }
            }
        }
    };
}

tuples!(A RA 0);
tuples!(A RA 0, B RB 1);
tuples!(A RA 0, B RB 1, C RC 2);
tuples!(A RA 0, B RB 1, C RC 2, D RD 3);
tuples!(A RA 0, B RB 1, C RC 2, D RD 3, E RE 4);
tuples!(A RA 0, B RB 1, C RC 2, D RD 3, E RE 4, F RF 5);
tuples!(A RA 0, B RB 1, C RC 2, D RD 3, E RE 4, F RF 5, G RG 6);
tuples!(A RA 0, B RB 1, C RC 2, D RD 3, E RE 4, F RF 5, G RG 6, H RH 7);

// ── Lists and maps ───────────────────────────────────────────────────────────

unsafe impl<T: BamlType, R: IntoBaml<T>> IntoBaml<Array<T>> for Vec<R> {
    unsafe fn pin(&mut self, roots: Roots) {
        for item in self {
            unsafe { item.pin(roots) };
        }
    }

    unsafe fn encode(self, roots: Roots, expected: Expected) -> RawVal {
        unsafe {
            let _guard = __glue::RootMarkGuard::enter(roots.ctx);
            let item = expected.part::<T>(roots, Part::Item, 0);
            let item_type = item.type_object::<T>(roots);
            __glue::alloc_list_typed_with(roots.ctx, item_type, self, |_, value| {
                value.encode(roots, item)
            })
        }
    }
}

unsafe impl<T, R: ReadOwned<T>> ReadOwned<Array<T>> for Vec<R> {
    unsafe fn read(raw: RawVal, depth: Depth) -> Self {
        let depth = depth.down();
        unsafe { __glue::take_list_with(std::ptr::null_mut(), raw, |_, item| R::read(item, depth)) }
    }
}

unsafe impl<K, V, A, B> IntoBaml<Map<K, V>> for Vec<(A, B)>
where
    K: BamlType,
    V: BamlType,
    A: IntoBaml<K>,
    B: IntoBaml<V>,
{
    unsafe fn pin(&mut self, roots: Roots) {
        for (key, value) in self {
            unsafe {
                key.pin(roots);
                value.pin(roots);
            }
        }
    }

    unsafe fn encode(self, roots: Roots, expected: Expected) -> RawVal {
        let ctx = roots.ctx;
        unsafe {
            let _guard = __glue::RootMarkGuard::enter(ctx);
            let key_expected = expected.part::<K>(roots, Part::Key, 0);
            let value_expected = expected.part::<V>(roots, Part::Value, 0);
            let key_type = __glue::push_root_raw(ctx, key_expected.type_object::<K>(roots));
            let value_type = value_expected.type_object::<V>(roots);
            let map = __glue::alloc_map_typed_with(
                ctx,
                __glue::get_root_raw(ctx, key_type),
                value_type,
                self,
                |_, key| key.encode(roots, key_expected),
                |_, value| value.encode(roots, value_expected),
            );
            super::baml::check_key(ctx);
            map
        }
    }
}

unsafe impl<K, V, A: ReadOwned<K>, B: ReadOwned<V>> ReadOwned<Map<K, V>> for Vec<(A, B)> {
    unsafe fn read(raw: RawVal, depth: Depth) -> Self {
        let depth = depth.down();
        unsafe {
            __glue::take_map_with(
                std::ptr::null_mut(),
                raw,
                |_, key| A::read(key, depth),
                |_, value| B::read(value, depth),
            )
        }
    }
}

// ── Rust classes ─────────────────────────────────────────────────────────────

/// An object of a Rust class whose struct the generated crate cannot name.
///
/// Use `.into()` to make one from an `Arc`, and [`get`](Self::get) to open it.
pub struct RustObject {
    /// One owner of the struct, which `vtable.drop_fn` gives back.
    data: *const c_void,
    vtable: &'static RustPayloadVTable,
    class: *const u8,
}

// SAFETY: A `RustPayloadVTable` with `share_fn` is only made for an `Arc` of a
// `Send + Sync` struct. `class` is never written through.
unsafe impl Send for RustObject {}
// SAFETY: As above.
unsafe impl Sync for RustObject {}

impl RustObject {
    /// The struct, if it is a `T`.
    pub fn get<T: Send + Sync + 'static>(&self) -> Option<Arc<T>> {
        if (self.vtable.type_id)() != std::any::TypeId::of::<T>() {
            return None;
        }
        let data = self.data.cast::<T>();
        // SAFETY: `data` is an `Arc<T>`, as the type id says.
        unsafe {
            Arc::increment_strong_count(data);
            Some(Arc::from_raw(data))
        }
    }

    /// Adds an owner, if the struct can have one outside BAML's heap.
    unsafe fn share(
        data: *const c_void,
        vtable: &'static RustPayloadVTable,
        class: *const u8,
    ) -> Option<Self> {
        unsafe { vtable.share_fn?(data) };
        Some(Self {
            data,
            vtable,
            class,
        })
    }
}

impl Clone for RustObject {
    fn clone(&self) -> Self {
        // SAFETY: `self` is an owner of `data`.
        unsafe { Self::share(self.data, self.vtable, self.class) }.expect("it was shared before")
    }
}

impl Drop for RustObject {
    fn drop(&mut self) {
        // SAFETY: `self` is one owner of `data`.
        unsafe { (self.vtable.drop_fn)(self.data.cast_mut()) };
    }
}

impl fmt::Debug for RustObject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RustObject")
    }
}

impl RustObject {
    /// The object of a `rust class` whose struct the package `Pkg` names. The
    /// generated crate of each package has `rust_object`, which picks `Pkg`.
    pub fn from_class<Pkg, T: RustClass<Pkg>>(value: Arc<T>) -> Self {
        Self {
            data: Arc::into_raw(value).cast(),
            vtable: bex2_heap_types::user_payload_vtable::<T>(),
            class: T::class().0,
        }
    }
}

/// A [`RustObject`] whose struct the package `Pkg` names. What a function
/// returns as `Arc<T>` is written as this.
pub struct OwnRustObject<Pkg>(PhantomData<fn() -> Pkg>);

unsafe impl<Pkg: 'static> BamlType for OwnRustObject<Pkg> {
    type Ref<'a> = RustObject;
    type Held<'s> = RustObject;
    type Arg<'h> = RustObject;

    const EXACT: bool = false;

    unsafe fn type_object(_ctx: *mut BamlCtx) -> RawVal {
        RawVal::NULL
    }
}

unsafe impl BamlType for RustObject {
    type Ref<'a> = Self;
    type Held<'s> = Self;
    type Arg<'h> = Self;

    const EXACT: bool = false;

    unsafe fn type_object(_ctx: *mut BamlCtx) -> RawVal {
        RawVal::NULL
    }
}

unsafe impl Cast for RustObject {
    unsafe fn matches(raw: RawVal) -> bool {
        has_layout(raw, ObjectLayout::RustInstance)
            && unsafe { __glue::rust_class_payload(raw) }
                .1
                .is_some_and(|vtable| vtable.share_fn.is_some())
    }
}

unsafe impl<C: Copy> Decode<C> for RustObject {
    unsafe fn decode(_cx: C, raw: RawVal) -> Self {
        unsafe {
            let (data, vtable) = __glue::rust_class_payload(raw);
            vtable
                .and_then(|vtable| Self::share(data, vtable, __glue::rust_instance_class(raw)))
                .expect("this Rust class belongs to BAML's own library")
        }
    }
}

unsafe impl ReadOwned<Self> for RustObject {
    unsafe fn read(raw: RawVal, _depth: Depth) -> Self {
        unsafe { Self::decode((), raw) }
    }
}

unsafe impl IntoBaml<Self> for RustObject {
    unsafe fn encode(self, roots: Roots, expected: Expected) -> RawVal {
        let object = std::mem::ManuallyDrop::new(self);
        let mut raw = RawVal::NULL;
        // SAFETY: The new object takes over this owner of `data`.
        unsafe {
            ffi::baml_native_rt_alloc_rust_object(
                roots.ctx,
                object.class,
                expected.slot_or_none(),
                object.data.cast_mut(),
                object.vtable,
                &raw mut raw,
            );
            let _guard = __glue::RootMarkGuard::enter(roots.ctx);
            let slot = __glue::push_root_raw(roots.ctx, raw);
            expected.check::<Self>(roots, slot);
            __glue::get_root_raw(roots.ctx, slot)
        }
    }
}

unsafe impl<Pkg, T: RustClass<Pkg>> IntoBaml<OwnRustObject<Pkg>> for Arc<T> {
    unsafe fn encode(self, roots: Roots, expected: Expected) -> RawVal {
        unsafe {
            IntoBaml::<RustObject>::encode(RustObject::from_class::<Pkg, T>(self), roots, expected)
        }
    }
}

unsafe impl<Pkg> IntoBaml<OwnRustObject<Pkg>> for RustObject {
    unsafe fn encode(self, roots: Roots, expected: Expected) -> RawVal {
        unsafe { IntoBaml::<Self>::encode(self, roots, expected) }
    }
}

unsafe impl<'s, T: Send + Sync + 'static> Decode<Holding<'s>> for Arc<T> {
    unsafe fn decode(_cx: Holding<'s>, raw: RawVal) -> Self {
        unsafe { __glue::share_rust_class(raw) }
    }
}

unsafe impl<'a, T: Send + Sync + 'static> Decode<Reading<'a>> for Arc<T> {
    unsafe fn decode(_cx: Reading<'a>, raw: RawVal) -> Self {
        unsafe { __glue::share_rust_class(raw) }
    }
}
