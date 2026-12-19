mod array;
mod bigint;
mod cell;
mod class;
mod enums;
mod function;
mod future;
mod instance;
mod interface;
mod map;
mod package;
mod string;
mod tuple;
mod type_alias;
mod types;
mod uint8array;

use std::sync::atomic::{AtomicU8, Ordering};

pub use array::*;
pub use bex2_heap_types_macros::ThinAccess;
pub use bigint::*;
use bitflags::bitflags;
pub use cell::*;
pub use class::*;
pub use enums::*;
pub use function::*;
pub use future::*;
pub use instance::*;
pub use interface::*;
pub use map::*;
pub use package::*;
use ptr_meta::Pointee;
pub use string::*;
pub use tuple::*;
pub use type_alias::*;
pub use types::*;
pub use uint8array::*;

use crate::ThinPtr;

#[derive(Pointee)]
#[repr(C, align(16))]
pub struct Object {
    pub(crate) header: ObjectHeader,
    _data: [u8],
}

#[repr(C)]
pub struct ObjectHeader {
    pub layout: ObjectLayout,
    pub flags: AtomicObjectHeaderFlags,
}
const _: () = assert!(::core::mem::size_of::<ObjectHeader>() == 2);
const _: () = assert!(::core::mem::align_of::<ObjectHeader>() == 1);
const _: () = assert!(::core::mem::offset_of!(ObjectHeader, layout) == 0);
const _: () = assert!(::core::mem::offset_of!(ObjectHeader, flags) == 1);

impl ObjectHeader {
    pub const fn new(layout: ObjectLayout) -> Self {
        Self {
            layout,
            flags: AtomicObjectHeaderFlags::new(ObjectHeaderFlags::empty()),
        }
    }

    pub const fn with_flags(layout: ObjectLayout, flags: ObjectHeaderFlags) -> Self {
        Self {
            layout,
            flags: AtomicObjectHeaderFlags::new(flags),
        }
    }

    pub fn flags(&self) -> ObjectHeaderFlags {
        self.flags.load(Ordering::Relaxed)
    }

    pub fn try_lock(&self) -> bool {
        !self
            .flags
            .fetch_or(ObjectHeaderFlags::LOCKED, Ordering::Acquire)
            .contains(ObjectHeaderFlags::LOCKED)
    }

    pub fn lock(&self) {
        while !self.try_lock() {
            ::core::hint::spin_loop();
        }
    }

    pub fn unlock(&self) {
        self.flags
            .fetch_and(ObjectHeaderFlags::LOCKED.complement(), Ordering::Release);
    }

    #[inline]
    pub fn begin_cleanup(&self) -> bool {
        !self
            .flags
            .fetch_or(ObjectHeaderFlags::CLEANED_UP, Ordering::AcqRel)
            .contains(ObjectHeaderFlags::CLEANED_UP)
    }
}

#[inline]
#[expect(unsafe_code)]
pub const unsafe fn write_header(ptr: *mut u8, layout: ObjectLayout) {
    unsafe { ptr.cast::<ObjectHeader>().write(ObjectHeader::new(layout)) }
}

#[inline]
#[expect(unsafe_code)]
pub unsafe fn try_lock_object(obj: *mut u8) -> bool {
    unsafe { (&*obj.cast::<ObjectHeader>()).try_lock() }
}

#[inline]
#[expect(unsafe_code)]
pub unsafe fn lock_object(obj: *mut u8) {
    unsafe { (&*obj.cast::<ObjectHeader>()).lock() }
}

#[inline]
#[expect(unsafe_code)]
pub unsafe fn unlock_object(obj: *mut u8) {
    unsafe { (&*obj.cast::<ObjectHeader>()).unlock() }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ObjectLayout {
    Tombstone = 0,
    Instance,
    RustInstance,
    Array,
    ArrayStorage,
    Map,
    MapEntries,
    MapIndex,
    String,
    SmallString,
    StringSlice,
    Type,
    RawFunction,
    RealizedFunction,
    Closure,
    BoundMethod,
    HostClosure,
    Cell,
    Future,
    BigInt,
    Bytes,
    Tuple,
    EnumVariant,
    Class,
    Enum,
    Interface,
    ImplRule,
    ImplRuleTable,
    Package,
    TypeAlias,
}

bitflags! {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct ObjectHeaderFlags: u8 {
        const SLICE_MARK = 1 << 0;
        const CLEANED_UP = 1 << 1;
        const LOCKED = 1 << 7;
    }
}

#[repr(transparent)]
pub struct AtomicObjectHeaderFlags(AtomicU8);
const _: () = assert!(::core::mem::size_of::<AtomicObjectHeaderFlags>() == 1);

impl AtomicObjectHeaderFlags {
    pub const fn new(flags: ObjectHeaderFlags) -> Self {
        Self(AtomicU8::new(flags.bits()))
    }

    pub fn load(&self, ordering: Ordering) -> ObjectHeaderFlags {
        ObjectHeaderFlags::from_bits_retain(self.0.load(ordering))
    }

    pub fn store(&self, flags: ObjectHeaderFlags, ordering: Ordering) {
        self.0.store(flags.bits(), ordering);
    }

    pub fn fetch_or(&self, flags: ObjectHeaderFlags, ordering: Ordering) -> ObjectHeaderFlags {
        ObjectHeaderFlags::from_bits_retain(self.0.fetch_or(flags.bits(), ordering))
    }

    pub fn fetch_and(&self, flags: ObjectHeaderFlags, ordering: Ordering) -> ObjectHeaderFlags {
        ObjectHeaderFlags::from_bits_retain(self.0.fetch_and(flags.bits(), ordering))
    }
}

impl<'h> crate::Ref<'h, Object> {
    #[expect(unsafe_code)]
    pub const fn header(self) -> &'h ObjectHeader {
        let addr: ::core::ptr::NonNull<ObjectHeader> = self.addr().cast();
        unsafe { addr.as_ref() }
    }

    #[inline]
    pub const fn layout(self) -> ObjectLayout {
        self.header().layout
    }

    #[inline]
    pub fn flags(self) -> ObjectHeaderFlags {
        self.header().flags()
    }
}
impl crate::Mut<'_, Object> {
    #[inline]
    #[expect(unsafe_code)]
    pub const fn header(&self) -> &ObjectHeader {
        let addr: ::core::ptr::NonNull<ObjectHeader> = self.addr().cast();
        unsafe { addr.as_ref() }
    }

    #[inline]
    pub const fn layout(&self) -> ObjectLayout {
        self.header().layout
    }

    pub fn flags(&self) -> ObjectHeaderFlags {
        self.header().flags()
    }
}

#[repr(C, align(16))]
pub struct TombstoneObject {
    pub(crate) header: ObjectHeader,
    reserved: [u8; 6],
    pub forward: Option<ThinPtr<Object>>,
}
const _: () = assert!(::core::mem::size_of::<TombstoneObject>() == 16);
const _: () = assert!(::core::mem::offset_of!(TombstoneObject, forward) == 8);

impl TombstoneObject {
    const fn new(forward: Option<ThinPtr<Object>>) -> Self {
        Self {
            header: ObjectHeader::new(ObjectLayout::Tombstone),
            reserved: [0; 6],
            forward,
        }
    }
}

struct Entomb(::core::ptr::NonNull<TombstoneObject>);

impl Drop for Entomb {
    #[expect(unsafe_code)]
    fn drop(&mut self) {
        unsafe { self.0.write(TombstoneObject::new(None)) }
    }
}

impl crate::Mut<'_, Object> {
    #[expect(unsafe_code)]
    pub unsafe fn forward(self, to: ThinPtr<Object>) {
        let start: ::core::ptr::NonNull<TombstoneObject> = self.addr().cast();
        unsafe { start.write(TombstoneObject::new(Some(to))) }
    }
}

#[expect(unsafe_code)]
pub unsafe trait ObjectTail {
    unsafe fn tail_len(prefix: &Self) -> u64;

    unsafe fn bytes_after_tail(_prefix: &Self) -> u64 {
        0
    }
}

#[expect(unsafe_code)]
unsafe impl<T> ObjectTail for T {
    unsafe fn tail_len(_prefix: &Self) -> u64 {
        0
    }
}

#[repr(C)]
struct AlignProbe<T: ?Sized> {
    _byte: u8,
    object: T,
}

#[repr(C, align(64))]
struct AlignScratch([u8; 128]);

#[expect(unsafe_code)]
const unsafe fn align_of_pointee<T: ?Sized>(probe: *const AlignProbe<T>) -> usize {
    unsafe {
        (&raw const (*probe).object)
            .cast::<u8>()
            .offset_from_unsigned(probe.cast::<u8>())
    }
}

macro_rules! align_of_object {
    ($object:ty) => {
        const {
            let scratch = AlignScratch([0; 128]);
            #[allow(
                clippy::ptr_as_ptr,
                reason = "`cast` takes only sized types, and most layouts are not"
            )]
            let probe = ::core::ptr::slice_from_raw_parts(&raw const scratch, 0)
                as *const AlignProbe<$object>;
            unsafe { align_of_pointee(probe) }
        }
    };
}

macro_rules! object_layouts {
    ($($variant:ident),+ $(,)?) => {
        ::paste::paste! {
            object_layouts!(@ $($variant => [<$variant Object>]),+);
        }
    };
    (@ $($variant:ident => $object:ty),+) => {
        const _: fn(&ObjectLayout) = |layout| match layout {
            $(ObjectLayout::$variant => {})+
        };
        $(
            #[expect(unsafe_code)]
            const _: () = assert!(align_of_object!($object) == align_of_object!(Object));
            const _: () = assert!(::core::mem::offset_of!($object, header) == 0);
            const _: fn(&$object) -> &ObjectHeader = |object| &object.header;

            impl<'h> crate::Ref<'h, $object> {
                #[expect(unsafe_code)]
                pub const fn header(self) -> &'h ObjectHeader {
                    let addr: ::core::ptr::NonNull<ObjectHeader> = self.addr().cast();
                    unsafe { addr.as_ref() }
                }
            }
            impl crate::Mut<'_, $object> {
                #[expect(unsafe_code)]
                pub const fn header(&self) -> &ObjectHeader {
                    let addr: ::core::ptr::NonNull<ObjectHeader> = self.addr().cast();
                    unsafe { addr.as_ref() }
                }
            }
        )+
        impl crate::Ref<'_, Object> {
            #[expect(unsafe_code)]
            #[expect(
                clippy::ptr_as_ptr,
                reason = "`cast` takes only sized types, and most layouts are not"
            )]
            pub fn size_in_bytes(self) -> usize {
                let start = self.addr().cast::<TombstoneObject>().as_ptr().cast_const();
                let (size, after) = match self.header().layout {
                    $(
                        ObjectLayout::$variant => {
                            let prefix =
                                ::core::ptr::slice_from_raw_parts(start, 0) as *const $object;
                            let (len, after) = unsafe {
                                (
                                    <$object as ObjectTail>::tail_len(&*prefix),
                                    <$object as ObjectTail>::bytes_after_tail(&*prefix),
                                )
                            };
                            let len = usize::try_from(len).unwrap_or_else(|_| {
                                unreachable!("the tail of an object is in memory")
                            });
                            let object =
                                ::core::ptr::slice_from_raw_parts(start, len) as *const $object;
                            (unsafe { ::core::mem::size_of_val(&*object) }, after)
                        }
                    )+
                };
                usize::try_from(after)
                    .ok()
                    .and_then(|after| size.checked_add(after))
                    .and_then(|size| size.checked_next_multiple_of(::core::mem::align_of::<TombstoneObject>()))
                    .unwrap_or_else(|| unreachable!("an object is in memory"))
            }
        }

        impl crate::Mut<'_, Object> {
            #[expect(unsafe_code)]
            #[expect(
                clippy::ptr_as_ptr,
                reason = "`cast` takes only sized types, and most layouts are not"
            )]
            pub unsafe fn entomb(self) {
                let layout = self.layout();
                let start: ::core::ptr::NonNull<TombstoneObject> = self.addr().cast();
                let _tombstone = Entomb(start);
                match layout {
                    $(
                        ObjectLayout::$variant => {
                            if const { ::core::mem::needs_drop::<$object>() } {
                                let start = start.as_ptr();
                                let prefix =
                                    ::core::ptr::slice_from_raw_parts_mut(start, 0) as *mut $object;
                                let len = unsafe { <$object as ObjectTail>::tail_len(&*prefix) };
                                let len = usize::try_from(len).unwrap_or_else(|_| {
                                    unreachable!("the tail of an object is in memory")
                                });
                                let object =
                                    ::core::ptr::slice_from_raw_parts_mut(start, len) as *mut $object;
                                unsafe { ::core::ptr::drop_in_place(object) };
                            }
                        }
                    )+
                }
            }
        }
    };
}

object_layouts! {
    Tombstone,
    Instance,
    RustInstance,
    Array,
    ArrayStorage,
    Map,
    MapEntries,
    MapIndex,
    String,
    SmallString,
    StringSlice,
    Type,
    RawFunction,
    RealizedFunction,
    Closure,
    BoundMethod,
    HostClosure,
    Cell,
    Future,
    BigInt,
    Bytes,
    Tuple,
    EnumVariant,
    Class,
    Enum,
    Interface,
    ImplRule,
    ImplRuleTable,
    Package,
    TypeAlias,
}

#[cfg(test)]
mod tests {
    use std::{
        alloc::{Layout, alloc_zeroed, dealloc},
        mem,
        num::NonZeroU32,
        ptr::{self, NonNull},
    };

    use baml_type::TyTemplate;

    use super::*;
    use crate::{ArenaList, AtomicOptionThinPtr, SharedValue, ThinArc, TypeHead, Value};

    struct Room {
        start: NonNull<u8>,
        layout: Layout,
    }

    impl Room {
        fn new() -> Self {
            Self::of(512)
        }

        #[expect(unsafe_code)]
        fn of(size: usize) -> Self {
            let layout = Layout::from_size_align(size, 16).unwrap();
            let start = NonNull::new(unsafe { alloc_zeroed(layout) }).unwrap();
            Self { start, layout }
        }

        fn start(&self) -> *mut TombstoneObject {
            self.start.cast::<TombstoneObject>().as_ptr()
        }

        #[expect(unsafe_code)]
        fn object(&self) -> ThinPtr<Object> {
            unsafe { ThinPtr::from_addr(self.start.cast()) }
        }

        #[expect(unsafe_code)]
        fn first_words(&self) -> [u64; 2] {
            unsafe { self.start.cast::<[u64; 2]>().read() }
        }

        fn is_freed_tombstone(&self) -> bool {
            self.first_words() == [0, 0]
        }

        #[expect(unsafe_code)]
        fn size_in_bytes(&self) -> usize {
            unsafe { self.object().as_ref() }.size_in_bytes()
        }
    }

    impl Drop for Room {
        #[expect(unsafe_code)]
        fn drop(&mut self) {
            unsafe { dealloc(self.start.as_ptr(), self.layout) }
        }
    }

    macro_rules! room_for {
        ($layout:ty, $len:expr) => {
            room_for!($layout, $len, 0)
        };
        ($layout:ty, $len:expr, $after:expr) => {{
            let len: usize = $len;
            let scratch = Room::new();
            let size = unsafe {
                mem::size_of_val(
                    &*(ptr::slice_from_raw_parts(scratch.start(), len) as *const $layout),
                )
            };
            assert!(size <= scratch.layout.size());
            let room = Room::of((size + $after).next_multiple_of(16));
            let object = ptr::slice_from_raw_parts_mut(room.start(), len) as *mut $layout;
            (room, object)
        }};
    }

    macro_rules! set {
        ($object:ident . $field:ident = $value:expr) => {
            unsafe { (&raw mut (*$object).$field).write($value) }
        };
    }

    macro_rules! set_tail {
        ($object:ident . $field:ident : $element:ty = $values:expr) => {
            for (index, value) in $values.into_iter().enumerate() {
                unsafe {
                    (&raw mut (*$object).$field)
                        .cast::<$element>()
                        .add(index)
                        .write(value)
                }
            }
        };
    }

    fn header(layout: ObjectLayout) -> ObjectHeader {
        ObjectHeader::new(layout)
    }

    #[expect(unsafe_code)]
    fn nowhere<T: ?Sized>() -> ThinPtr<T> {
        unsafe { ThinPtr::from_addr(NonNull::dangling()) }
    }

    #[expect(unsafe_code)]
    fn entry() -> EntryPoint {
        unsafe { EntryPoint::from_ptr(NonNull::dangling()) }
    }

    #[expect(unsafe_code)]
    fn function(
        room: &Room,
        type_params: &mut [RawFunctionTypeParam],
        captures: u32,
    ) -> ThinPtr<RawFunctionObject> {
        let function = room.start().cast::<RawFunctionObject>();
        set!(function.header = header(ObjectLayout::RawFunction));
        set!(function.entry = entry());
        set!(function.identity = FunctionIdentity::Init);
        set!(function.owner = nowhere());
        set!(
            function.type_args = ArenaList::for_test(
                NonNull::new(type_params.as_mut_ptr()).unwrap(),
                type_params.len() as u64,
            )
        );
        set!(function.capture_count = captures);
        unsafe { room.object().cast() }
    }

    fn type_params(count: usize) -> Vec<RawFunctionTypeParam> {
        (0..count)
            .map(|_| RawFunctionTypeParam {
                name: SharedStr::from("T"),
                bounds: ArenaList::for_test(NonNull::dangling(), 0),
            })
            .collect()
    }

    #[test]
    #[expect(unsafe_code)]
    fn entomb_releases_what_a_sized_object_owns() {
        let room = Room::new();
        let bytes = ThinArc::<[u8]>::from(&[1, 2, 3][..]);
        unsafe {
            room.start()
                .cast::<BytesObject>()
                .write(BytesObject::from_arc(bytes.clone()));
        }
        assert_eq!(bytes.strong_count(), 2);
        assert_eq!(room.size_in_bytes(), 32);

        unsafe { room.object().as_mut().entomb() };
        assert!(room.is_freed_tombstone());
        assert_eq!(room.size_in_bytes(), 16);
        assert_eq!(bytes.strong_count(), 1);
        assert_eq!(&*bytes, [1, 2, 3]);

        unsafe { room.object().as_mut().entomb() };
        assert!(room.is_freed_tombstone());
        assert_eq!(bytes.strong_count(), 1);
    }

    #[test]
    #[expect(unsafe_code)]
    fn entomb_releases_what_the_tail_of_an_object_owns() {
        let names = ["area", "perimeter", "scale"].map(SharedStr::from);
        let (room, interface) = room_for!(InterfaceObject, names.len());
        set!(interface.header = header(ObjectLayout::Interface));
        set!(interface.name = SharedStr::from("Shape"));
        set!(interface.package = nowhere());
        set!(interface.namespace_path = Some(SharedStr::from("geometry")));
        set!(interface.method_count = 3);
        set!(interface.dynamic_rules = AtomicOptionThinPtr::none());
        set_tail!(
            interface.methods: InterfaceMethod = names.iter().map(|name| InterfaceMethod {
                name: name.clone(),
                default_fn: None,
            })
        );
        assert_eq!(room.size_in_bytes(), room.layout.size());
        let methods = unsafe { room.object().cast::<InterfaceObject>().as_ref() }.methods();
        assert_eq!(methods.len(), names.len());
        assert_eq!(&*methods[2].name, "scale");

        unsafe { room.object().as_mut().entomb() };
        assert!(room.is_freed_tombstone());
        assert_eq!(names.each_ref().map(SharedStr::strong_count), [1, 1, 1]);
    }

    #[test]
    #[expect(unsafe_code)]
    fn a_callable_is_entombed_without_its_function() {
        let (room, closure) = room_for!(ClosureObject, 0);
        set!(closure.header = header(ObjectLayout::Closure));
        set!(closure.entry = entry());
        set!(closure.function = nowhere());

        unsafe { room.object().as_mut().entomb() };
        assert!(room.is_freed_tombstone());
    }

    #[test]
    #[expect(unsafe_code)]
    fn a_moved_object_is_forwarded_and_its_copy_owns_what_it_owned() {
        let old = Room::of(32);
        let bytes = ThinArc::<[u8]>::from(&[1, 2, 3][..]);
        unsafe {
            old.start()
                .cast::<BytesObject>()
                .write(BytesObject::from_arc(bytes.clone()));
        }
        let new = Room::of(32);
        unsafe {
            ptr::copy_nonoverlapping(old.start.as_ptr(), new.start.as_ptr(), 32);
            old.object().as_mut().forward(new.object());
        }

        let tombstone = unsafe { old.object().cast::<TombstoneObject>().as_ref() };
        assert_eq!(tombstone.header().layout, ObjectLayout::Tombstone);
        assert_eq!(tombstone.forward, Some(new.object()));
        assert_eq!(old.first_words()[0], 0);
        assert_eq!(bytes.strong_count(), 2);
        let moved = unsafe { new.object().cast::<BytesObject>().as_ref() };
        let moved_bytes: Vec<u8> = moved
            .as_atomic_slice()
            .iter()
            .map(|b| b.load(Ordering::Relaxed))
            .collect();
        assert_eq!(moved_bytes, [1, 2, 3]);

        unsafe { new.object().as_mut().entomb() };
        assert_eq!(bytes.strong_count(), 1);
    }

    #[test]
    #[expect(unsafe_code)]
    fn an_unsized_layout_is_read_and_its_tail_written_through_accessors() {
        let (room, instance) = room_for!(InstanceObject, 3);
        set!(instance.header = header(ObjectLayout::Instance));
        set!(instance.type_args = 1);
        set!(instance.fields = 2);
        set!(instance.class = nowhere());
        set_tail!(instance.slots: SharedValue = [100, 101, 102].map(|int| SharedValue::new(Value::int(int))));
        assert_eq!(room.size_in_bytes(), room.layout.size());

        let mut instance = unsafe { room.object().cast::<InstanceObject>().as_mut() };
        let read = instance.as_ref();
        assert_eq!(read.header().layout, ObjectLayout::Instance);
        assert_eq!((*read.type_args(), *read.fields()), (1, 2));
        assert_eq!(*read.class(), nowhere());
        let slots = read.slots();
        assert_eq!(slots.len(), 3);
        assert_eq!(slots[2].get().as_int(), Some(102));
        assert_eq!(
            unsafe { slots[0].swap_unbarriered(Value::boolean(true)) }.as_int(),
            Some(100)
        );

        *instance.slots_mut()[1].get_mut() = Value::float(0.5);
        let slots = instance.as_ref().slots();
        assert_eq!(slots[0].get().as_boolean(), Some(true));
        assert_eq!(slots[1].get().as_float(), Some(0.5));
        assert_eq!(slots[1].get().as_int(), None);
    }

    #[test]
    #[expect(unsafe_code)]
    fn the_tail_of_a_callable_is_as_long_as_its_function_says() {
        let function_room = Room::new();
        let mut params = type_params(2);
        let function = function(&function_room, &mut params, 1);
        assert_eq!(unsafe { function.as_ref() }.capture_count, 1);

        let (room, closure) = room_for!(ClosureObject, 3);
        set!(closure.header = header(ObjectLayout::Closure));
        set!(closure.entry = entry());
        set!(closure.function = function);
        let read = unsafe { room.object().cast::<ClosureObject>().as_ref() };
        assert_eq!(*read.function(), function);
        assert_eq!(read.captures().len(), 3);
        assert_eq!(room.size_in_bytes(), room.layout.size());

        let (room, bound) = room_for!(BoundMethodObject, 2);
        set!(bound.header = header(ObjectLayout::BoundMethod));
        set!(bound.entry = entry());
        set!(bound.function = function);
        set_tail!(bound.type_args: ThinPtr<TypeObject> = [nowhere(), nowhere()]);
        let read = unsafe { room.object().cast::<BoundMethodObject>().as_ref() };
        assert_eq!(read.type_args().len(), 2);
        assert_eq!(room.size_in_bytes(), room.layout.size());

        let (room, realized) = room_for!(RealizedFunctionObject, 2);
        set!(realized.header = header(ObjectLayout::RealizedFunction));
        set!(realized.entry = entry());
        set!(realized.function = function);
        set_tail!(realized.type_args: ThinPtr<TypeObject> = [nowhere(), nowhere()]);
        let read = unsafe { room.object().cast::<RealizedFunctionObject>().as_ref() };
        assert_eq!(read.type_args().len(), 2);
        assert_eq!(room.size_in_bytes(), room.layout.size());
    }

    #[test]
    #[expect(unsafe_code)]
    fn a_layout_with_its_count_in_a_field_has_a_tail_of_that_length() {
        let (room, storage) = room_for!(ArrayStorageObject, 3);
        set!(storage.header = header(ObjectLayout::ArrayStorage));
        set!(storage.capacity = 3);
        let read = unsafe { room.object().cast::<ArrayStorageObject>().as_ref() };
        assert_eq!(read.data().len(), 3);
        assert_eq!(room.size_in_bytes(), room.layout.size());

        let (room, index) = room_for!(MapIndexObject, 4);
        set!(index.header = header(ObjectLayout::MapIndex));
        set!(index.slot_count = 4);
        let read = unsafe { room.object().cast::<MapIndexObject>().as_ref() };
        assert_eq!(read.slots().len(), 4);
        assert_eq!(room.size_in_bytes(), room.layout.size());

        let (room, bigint) = room_for!(BigIntObject, 3);
        set!(bigint.header = header(ObjectLayout::BigInt));
        set!(bigint.limb_count = 3);
        let read = unsafe { room.object().cast::<BigIntObject>().as_ref() };
        assert_eq!(read.limbs().len(), 3);
        assert_eq!(room.size_in_bytes(), room.layout.size());

        let (room, bigint) = room_for!(BigIntObject, 0);
        set!(bigint.header = header(ObjectLayout::BigInt));
        let read = unsafe { room.object().cast::<BigIntObject>().as_ref() };
        assert!(read.limbs().is_empty());
        assert_eq!(room.size_in_bytes(), 16);

        let (room, tuple) = room_for!(TupleObject, 2);
        set!(tuple.header = header(ObjectLayout::Tuple));
        set!(tuple.len = 2);
        set_tail!(
            tuple.data: TupleSlot = [1, 2].map(|int| TupleSlot {
                ty: nowhere(),
                value: Value::int(int),
            })
        );
        let read = unsafe { room.object().cast::<TupleObject>().as_ref() };
        assert_eq!(read.data().len(), 2);
        assert_eq!(read.data()[1].value.as_int(), Some(2));
        assert_eq!(room.size_in_bytes(), room.layout.size());

        let (room, table) = room_for!(ImplRuleTableObject, 3);
        set!(table.header = header(ObjectLayout::ImplRuleTable));
        set!(table.len = NonZeroU32::new(3).unwrap());
        set_tail!(table.rules: ThinPtr<ImplRuleObject> = [nowhere(), nowhere(), nowhere()]);
        let read = unsafe { room.object().cast::<ImplRuleTableObject>().as_ref() };
        assert_eq!(read.rules().len(), 3);
        assert_eq!(room.size_in_bytes(), room.layout.size());

        let (room, instance) = room_for!(RustInstanceObject, 2);
        set!(instance.header = header(ObjectLayout::RustInstance));
        set!(instance.type_args = 2);
        set!(instance.class = nowhere());
        set_tail!(instance.slots: ThinPtr<TypeObject> = [nowhere(), nowhere()]);
        let read = unsafe { room.object().cast::<RustInstanceObject>().as_ref() };
        assert_eq!(read.slots().len(), 2);
        assert_eq!(room.size_in_bytes(), room.layout.size());
    }

    #[test]
    #[expect(unsafe_code)]
    fn the_entries_of_a_map_are_as_long_as_their_records_and_their_hashes() {
        const CAPACITY: usize = 8;
        let (room, entries) =
            room_for!(MapEntriesObject, CAPACITY, CAPACITY * mem::size_of::<u32>());
        set!(entries.header = header(ObjectLayout::MapEntries));
        set!(entries.capacity = CAPACITY as u64);
        assert_eq!(room.layout.size(), 304);

        let read = unsafe { room.object().cast::<MapEntriesObject>().as_ref() };
        assert_eq!(read.records().len(), CAPACITY);
        assert_eq!(room.size_in_bytes(), 304);
    }

    #[test]
    #[expect(unsafe_code)]
    fn a_declaration_has_a_tail_of_the_length_it_says_and_releases_it() {
        let name = SharedStr::from("Shape");

        let field_names = ["width", "height"].map(SharedStr::from);
        let (room, class) = room_for!(ClassObject, field_names.len());
        set!(class.header = header(ObjectLayout::Class));
        set!(class.field_count = 2);
        set!(class.name = name.clone());
        set_tail!(
            class.fields: ClassField = field_names.iter().map(|field| ClassField {
                name: field.clone(),
                ty: TyTemplate::<TypeHead>::List(Box::new(TyTemplate::Int)),
                docstring: None,
                attrs: ClassFieldAttributes {
                    description: None,
                    alias: None,
                    skip: false,
                    stream_done: false,
                    must_exist: false,
                    json_rename: None,
                    json_flatten: false,
                    json_fallback: false,
                    json_omit_null: false,
                    redact: false,
                    other: (),
                },
            })
        );
        assert_eq!(room.size_in_bytes(), room.layout.size());
        let read = unsafe { room.object().cast::<ClassObject>().as_ref() };
        assert_eq!(read.fields().len(), 2);
        assert_eq!(&*read.fields()[1].name, "height");
        unsafe { room.object().as_mut().entomb() };
        assert_eq!(field_names.each_ref().map(SharedStr::strong_count), [1, 1]);

        let (room, an_enum) = room_for!(EnumObject, 3);
        set!(an_enum.header = header(ObjectLayout::Enum));
        set!(an_enum.count = 3);
        set!(an_enum.name = name.clone());
        set_tail!(an_enum.variants: ThinPtr<EnumVariantObject> = [nowhere(), nowhere(), nowhere()]);
        assert_eq!(room.size_in_bytes(), room.layout.size());
        let read = unsafe { room.object().cast::<EnumObject>().as_ref() };
        assert_eq!(read.variants().len(), 3);
        unsafe { room.object().as_mut().entomb() };

        let handle = ThinArc::new(());
        let (room, host) = room_for!(HostClosureObject, 2);
        set!(host.header = header(ObjectLayout::HostClosure));
        set!(host.entry = entry());
        set!(host.handle = handle.clone());
        set!(host.return_ty = nowhere());
        set!(host.throws_ty = nowhere());
        set!(host.arity = 2);
        set_tail!(host.params: ThinPtr<TypeObject> = [nowhere(), nowhere()]);
        assert_eq!(room.size_in_bytes(), room.layout.size());
        let read = unsafe { room.object().cast::<HostClosureObject>().as_ref() };
        assert_eq!(read.params().len(), 2);
        unsafe { room.object().as_mut().entomb() };
        assert_eq!(handle.strong_count(), 1);

        assert_eq!(name.strong_count(), 1);
    }

    #[test]
    #[expect(unsafe_code)]
    fn a_sized_layout_is_written_through_deref() {
        let room = Room::new();
        unsafe {
            room.start().cast::<ArrayObject>().write(ArrayObject {
                header: header(ObjectLayout::Array),
                len: 1,
                ty: nowhere(),
                ptr: nowhere(),
            });
        }

        let mut array = unsafe { room.object().cast::<ArrayObject>().as_mut() };
        array.len += 4;
        assert_eq!(array.as_ref().len, 5);
    }

    #[test]
    #[expect(unsafe_code)]
    fn object_header_lock_preserves_other_flags() {
        let room = Room::of(16);
        let raw = room.start.as_ptr();
        unsafe { write_header(raw, ObjectLayout::Array) };
        let obj = unsafe { room.object().as_ref() };
        assert_eq!(obj.layout(), ObjectLayout::Array);
        assert_eq!(obj.flags(), ObjectHeaderFlags::empty());

        obj.header()
            .flags
            .fetch_or(ObjectHeaderFlags::SLICE_MARK, Ordering::Relaxed);
        assert!(unsafe { try_lock_object(raw) });
        assert!(!unsafe { try_lock_object(raw) });
        assert_eq!(
            obj.flags(),
            ObjectHeaderFlags::SLICE_MARK | ObjectHeaderFlags::LOCKED
        );
        unsafe { unlock_object(raw) };
        assert_eq!(obj.flags(), ObjectHeaderFlags::SLICE_MARK);
        unsafe { lock_object(raw) };
        assert!(obj.flags().contains(ObjectHeaderFlags::LOCKED));
        unsafe { unlock_object(raw) };
    }

    #[test]
    #[expect(unsafe_code)]
    fn entomb_drops_rust_instance_payload() {
        use std::{
            any::TypeId,
            sync::atomic::{AtomicUsize, Ordering},
        };

        unsafe extern "C" fn drop_counter(data: *mut core::ffi::c_void) {
            let counter = unsafe { &*data.cast::<AtomicUsize>() };
            counter.fetch_add(1, Ordering::Relaxed);
        }

        static DROP_COUNTER_VTABLE: RustPayloadVTable = RustPayloadVTable {
            type_id: TypeId::of::<AtomicUsize>,
            drop_fn: drop_counter,
            clone_fn: None,
            share_fn: None,
            traced: None,
            drops_user_code: false,
        };

        let drops = AtomicUsize::new(0);
        let (room, instance) = room_for!(RustInstanceObject, 1);
        set!(instance.header = header(ObjectLayout::RustInstance));
        set!(instance.type_args = 1);
        set!(instance.class = nowhere());
        let payload = unsafe {
            RustInstanceData::new(
                (&raw const drops).cast_mut().cast(),
                Some(&DROP_COUNTER_VTABLE),
            )
        };
        set!(instance.payload = payload);
        set_tail!(instance.slots: ThinPtr<TypeObject> = [nowhere()]);

        unsafe { room.object().as_mut().entomb() };
        assert!(room.is_freed_tombstone());
        assert_eq!(drops.load(Ordering::Relaxed), 1);
    }
}
