//! Writing declarations as the bytes they are in an arena image.
//!
//! This crate knows the layout of every declaration, so it is what writes
//! one as a [`Definition`], into the [`DefinitionSink`] of whoever is
//! defining an arena.
//!
//! For each declaration the compiler makes a recipe, a value shaped like
//! the declaration's struct that says what each field holds, and
//! [`Bake::bake`] writes it. A recipe is made by `#[derive(Bake)]` from the
//! struct it is for, with a field for every field, so a field cannot be
//! forgotten or written at the wrong offset. Only a type whose layout the
//! language guarantees can be baked: a `repr(C)` struct of such types, and
//! the few written out here.

use std::{convert::Infallible, marker::PhantomData, num::NonZeroU64};

use baml_type::{RealizedTy, StructuralInterface, TyTemplate};
pub use bex2_heap_types_macros::Bake;

use crate::{
    ArenaList, ArenaMap, ArenaOption, AssocIndex, AtomicOptionThinPtr, CalleeLayout, ClassKind,
    Definition, DefinitionSink, EdgeKind, EntryPoint, Fixup, FixupValue, IdIn, ImageTypeId,
    LangPackage, MapEntry, MapEntryRecipe, ObjectLayout, PackageSurface, RustPayloadKind,
    SharedStr, SlotIndex, Symbol, ThinPtr, TypeHead, TypeTag, Value, section,
};

/// A type that can be written as the bytes it is in an arena.
pub trait Bake {
    /// What says what one of these holds.
    type Recipe<Outside>;

    /// Writes one at `at`.
    fn bake<S: DefinitionSink>(
        recipe: Self::Recipe<S::Outside>,
        at: usize,
        into: &mut DefinitionWriter<'_, S>,
    );
}

/// A [`Bake`] type that ends in a slice, so how many bytes one takes depends
/// on how long the slice is.
pub trait BakeTailed: Bake {
    /// What it is aligned to.
    const ALIGN: usize;

    /// The bytes one takes with `len` elements in its tail.
    fn size_with_tail(len: usize) -> usize;

    /// How many elements the tail of `recipe` has.
    fn tail_len<O>(recipe: &Self::Recipe<O>) -> usize;
}

/// The one definition being baked.
///
/// It starts as zeroes, and what a recipe says goes in each field is
/// written over them. What is not written stays zero.
pub struct DefinitionWriter<'arena, S: DefinitionSink> {
    definition: Definition<Vec<u8>, S::Outside>,
    /// What the definition is for: where its strings are numbered, and
    /// where what it points at that is made with it goes.
    pub arena: &'arena mut S,
}

impl<'arena, S: DefinitionSink> DefinitionWriter<'arena, S> {
    /// `size` zero bytes, aligned to `align`.
    pub fn zeroed(size: usize, align: usize, arena: &'arena mut S) -> Self {
        Self {
            definition: Definition {
                align,
                contents: vec![0; size],
                fixups: Vec::new(),
            },
            arena,
        }
    }

    /// What a field holds that is a plain value.
    pub fn bytes(&mut self, at: usize, bytes: &[u8]) {
        self.definition.contents[at..at + bytes.len()].copy_from_slice(bytes);
    }

    /// `value` goes at `at` when the image is placed.
    pub fn fixup(&mut self, at: usize, value: Fixup<S::Outside>) {
        self.definition.fixups.push((at, value));
    }

    /// The address of `target` goes at `at`.
    pub fn address(&mut self, at: usize, target: Symbol<S::Outside>) {
        self.fixup(at, FixupValue::Address { target, addend: 0 });
    }

    /// A [`SharedStr`] of `text` goes at `at`.
    pub fn string(&mut self, at: usize, text: &str) {
        let text = self.arena.text(text);
        self.fixup(at, FixupValue::String(text));
    }

    /// The definition, and what it was for.
    fn finish(self) -> (Definition<Vec<u8>, S::Outside>, &'arena mut S) {
        (self.definition, self.arena)
    }
}

/// The name of one `T` among an arena's data, which is defined once. A
/// pointer to the `T` can be baked before it is.
pub struct Place<T: ?Sized> {
    allocation: IdIn<section::Data>,
    holds: PhantomData<*const T>,
}

impl<T: ?Sized + Bake> Place<T> {
    pub fn new(arena: &mut impl DefinitionSink) -> Self {
        Self {
            allocation: arena.reserve(),
            holds: PhantomData,
        }
    }

    /// What a pointer to the `T` holds.
    pub const fn pointer(&self) -> Pointer<T> {
        Pointer {
            allocation: self.allocation,
            holds: PhantomData,
        }
    }

    /// Defines the `T`.
    pub fn fill<S: DefinitionSink>(self, recipe: T::Recipe<S::Outside>, arena: &mut S)
    where
        T: Sized,
    {
        self.define(recipe, size_of::<T>(), align_of::<T>(), arena);
    }

    /// Defines the `T`, with as long a tail as `recipe` has.
    pub fn fill_tailed<S: DefinitionSink>(self, recipe: T::Recipe<S::Outside>, arena: &mut S)
    where
        T: BakeTailed,
    {
        let size = T::size_with_tail(T::tail_len(&recipe));
        self.define(recipe, size, T::ALIGN, arena);
    }

    fn define<S: DefinitionSink>(
        self,
        recipe: T::Recipe<S::Outside>,
        size: usize,
        align: usize,
        arena: &mut S,
    ) {
        let mut writer = DefinitionWriter::zeroed(size, align, arena);
        T::bake(recipe, 0, &mut writer);
        let (definition, arena) = writer.finish();
        arena.define(self.allocation, definition);
    }
}

/// Where a `T` is or will be, for a pointer to it.
pub struct Pointer<T: ?Sized> {
    allocation: IdIn<section::Data>,
    holds: PhantomData<*const T>,
}

impl<T: ?Sized> Clone for Pointer<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T: ?Sized> Copy for Pointer<T> {}

impl<T: ?Sized> Pointer<T> {
    pub const fn allocation(self) -> IdIn<section::Data> {
        self.allocation
    }

    /// The same place, as a pointer to a `U` names it.
    ///
    /// What is there is also a `U`: for a declaration and the object it is.
    pub const fn cast<U: ?Sized>(self) -> Pointer<U> {
        Pointer {
            allocation: self.allocation,
            holds: PhantomData,
        }
    }
}

/// A pointer to a `T` in a recipe: either defined in this arena or supplied by
/// the host when the image is placed.
pub enum BakedPtr<T: ?Sized, Outside> {
    Local(Pointer<T>),
    Outside(Outside),
}

impl<T: ?Sized, Outside: Clone> Clone for BakedPtr<T, Outside> {
    fn clone(&self) -> Self {
        match self {
            Self::Local(pointer) => Self::Local(*pointer),
            Self::Outside(outside) => Self::Outside(outside.clone()),
        }
    }
}

impl<T: ?Sized, Outside: Copy> Copy for BakedPtr<T, Outside> {}

impl<T: ?Sized, Outside> From<Pointer<T>> for BakedPtr<T, Outside> {
    fn from(pointer: Pointer<T>) -> Self {
        Self::Local(pointer)
    }
}

/// A type tag in a recipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BakedTag<Outside> {
    /// Known to the compiler.
    Known(TypeTag),
    /// The first of the image's own tags plus `offset`: see
    /// [`FixupValue::OwnTag`].
    Own { offset: u32 },
    /// Resolved from a foreign declaration when the image is placed.
    Outside(Outside),
}

/// Marker type for baking a `u32` global variable slot index (`PackageObject::global_slots`).
/// Has the exact size and alignment of `u32` so `MapEntry<LocalName, BakedGlobalSlot>`
/// matches `MapEntry<LocalName, u32>`.
#[repr(transparent)]
pub struct BakedGlobalSlot(pub u32);

const _: () = assert!(
    size_of::<BakedGlobalSlot>() == size_of::<u32>()
        && align_of::<BakedGlobalSlot>() == align_of::<u32>()
);

/// A global variable slot index in a recipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BakedGlobalSlotRecipe<Outside> {
    /// Known to the compiler.
    Known(u32),
    /// Allocated by this image (`global_base + offset`).
    Own { offset: u32 },
    /// Resolved from a foreign package global when the image is placed.
    Outside(Outside),
}

impl<Outside> From<u32> for BakedGlobalSlotRecipe<Outside> {
    fn from(slot: u32) -> Self {
        Self::Known(slot)
    }
}

impl Bake for BakedGlobalSlot {
    type Recipe<O> = BakedGlobalSlotRecipe<O>;

    fn bake<S: DefinitionSink>(
        recipe: BakedGlobalSlotRecipe<S::Outside>,
        at: usize,
        into: &mut DefinitionWriter<'_, S>,
    ) {
        match recipe {
            BakedGlobalSlotRecipe::Known(slot) => into.bytes(at, &slot.to_le_bytes()),
            BakedGlobalSlotRecipe::Own { offset } => {
                into.fixup(at, FixupValue::OwnGlobal { offset });
            }
            BakedGlobalSlotRecipe::Outside(outside) => {
                into.fixup(at, FixupValue::ForeignGlobal(Symbol::External(outside)));
            }
        }
    }
}

macro_rules! bake_as_bytes {
    ($($ty:ty),*) => {
        $(impl Bake for $ty {
            type Recipe<O> = $ty;

            fn bake<S: DefinitionSink>(recipe: $ty, at: usize, into: &mut DefinitionWriter<'_, S>) {
                into.bytes(at, &recipe.to_le_bytes());
            }
        })*
    };
}
bake_as_bytes!(u8, u16, u32, u64, i64);

impl Bake for bool {
    type Recipe<O> = bool;

    fn bake<S: DefinitionSink>(recipe: bool, at: usize, into: &mut DefinitionWriter<'_, S>) {
        into.bytes(at, &[u8::from(recipe)]);
    }
}

impl Bake for () {
    type Recipe<O> = ();

    fn bake<S: DefinitionSink>((): (), _at: usize, _into: &mut DefinitionWriter<'_, S>) {}
}

impl Bake for Option<NonZeroU64> {
    type Recipe<O> = Option<NonZeroU64>;

    fn bake<S: DefinitionSink>(recipe: Self, at: usize, into: &mut DefinitionWriter<'_, S>) {
        // `None` is zero: the language guarantees it.
        into.bytes(at, &recipe.map_or(0, NonZeroU64::get).to_le_bytes());
    }
}

/// An object's header: only which layout it has. Its flags start clear.
impl Bake for crate::ObjectHeader {
    type Recipe<O> = ObjectLayout;

    fn bake<S: DefinitionSink>(
        recipe: ObjectLayout,
        at: usize,
        into: &mut DefinitionWriter<'_, S>,
    ) {
        into.bytes(at, &[recipe as u8, 0]);
    }
}

impl Bake for crate::StringHash {
    type Recipe<O> = u32;

    fn bake<S: DefinitionSink>(recipe: u32, at: usize, into: &mut DefinitionWriter<'_, S>) {
        into.bytes(at, &recipe.to_le_bytes());
    }
}

impl<T: ?Sized> Bake for ThinPtr<T> {
    type Recipe<O> = BakedPtr<T, O>;

    fn bake<S: DefinitionSink>(
        recipe: BakedPtr<T, S::Outside>,
        at: usize,
        into: &mut DefinitionWriter<'_, S>,
    ) {
        let target = match recipe {
            BakedPtr::Local(pointer) => Symbol::Defined(pointer.allocation.into()),
            BakedPtr::Outside(outside) => Symbol::External(outside),
        };
        into.address(at, target);
    }
}

impl<T: ?Sized> Bake for Option<ThinPtr<T>> {
    type Recipe<O> = Option<BakedPtr<T, O>>;

    fn bake<S: DefinitionSink>(
        recipe: Option<BakedPtr<T, S::Outside>>,
        at: usize,
        into: &mut DefinitionWriter<'_, S>,
    ) {
        // `None` is the null address, which is what is there already.
        if let Some(pointer) = recipe {
            let target = match pointer {
                BakedPtr::Local(pointer) => Symbol::Defined(pointer.allocation.into()),
                BakedPtr::Outside(outside) => Symbol::External(outside),
            };
            into.address(at, target);
        }
    }
}

/// The arena a declaration is in. It is not something the image defines, so
/// a pointer to it has no [`Place`].
pub struct OwnArena;

impl Bake for OwnArena {
    type Recipe<O> = OwnArena;

    fn bake<S: DefinitionSink>(OwnArena: OwnArena, at: usize, into: &mut DefinitionWriter<'_, S>) {
        into.fixup(at, FixupValue::Arena);
    }
}

impl Bake for SharedStr {
    type Recipe<O> = String;

    fn bake<S: DefinitionSink>(recipe: String, at: usize, into: &mut DefinitionWriter<'_, S>) {
        into.string(at, &recipe);
    }
}

impl Bake for Option<SharedStr> {
    type Recipe<O> = Option<String>;

    fn bake<S: DefinitionSink>(
        recipe: Option<String>,
        at: usize,
        into: &mut DefinitionWriter<'_, S>,
    ) {
        // `None` is the null address, which is what is there already.
        if let Some(text) = recipe {
            into.string(at, &text);
        }
    }
}

impl Bake for TyTemplate<TypeHead> {
    type Recipe<O> = ImageTypeId;

    fn bake<S: DefinitionSink>(recipe: ImageTypeId, at: usize, into: &mut DefinitionWriter<'_, S>) {
        into.fixup(at, FixupValue::Template(recipe));
    }
}

impl Bake for RealizedTy<TypeHead> {
    type Recipe<O> = ImageTypeId;

    fn bake<S: DefinitionSink>(recipe: ImageTypeId, at: usize, into: &mut DefinitionWriter<'_, S>) {
        into.fixup(at, FixupValue::Realized(recipe));
    }
}

impl Bake for TypeTag {
    type Recipe<O> = BakedTag<O>;

    fn bake<S: DefinitionSink>(
        recipe: BakedTag<S::Outside>,
        at: usize,
        into: &mut DefinitionWriter<'_, S>,
    ) {
        match recipe {
            BakedTag::Known(tag) => into.bytes(at, &tag.raw().to_le_bytes()),
            BakedTag::Own { offset } => into.fixup(at, FixupValue::OwnTag { offset }),
            BakedTag::Outside(outside) => {
                into.fixup(at, FixupValue::ForeignTag(Symbol::External(outside)));
            }
        }
    }
}

/// A serialized package compile surface, baked as an inline byte slice in the
/// arena's data section so it lives as long as the arena.
impl Bake for PackageSurface {
    type Recipe<O> = Vec<u8>;

    fn bake<S: DefinitionSink>(recipe: Vec<u8>, at: usize, into: &mut DefinitionWriter<'_, S>) {
        let len = recipe.len() as u64;
        into.bytes(at + Self::LEN_OFFSET, &len.to_le_bytes());
        if recipe.is_empty() {
            // `NonNull::dangling()` for `u8` is address 1.
            into.bytes(at + Self::PTR_OFFSET, &1u64.to_le_bytes());
        } else {
            let bytes = into.arena.push(Definition {
                align: 1,
                contents: recipe,
                fixups: Vec::new(),
            });
            into.address(at + Self::PTR_OFFSET, Symbol::Defined(bytes.into()));
        }
    }
}

/// A list bakes with its elements, which are a definition of their own.
impl<T: Bake> Bake for ArenaList<T> {
    type Recipe<O> = Vec<T::Recipe<O>>;

    fn bake<S: DefinitionSink>(
        recipe: Vec<T::Recipe<S::Outside>>,
        at: usize,
        into: &mut DefinitionWriter<'_, S>,
    ) {
        // An empty list is all zeroes, which is what is there already.
        if recipe.is_empty() {
            return;
        }
        let len = recipe.len();
        let mut elements =
            DefinitionWriter::zeroed(len * size_of::<T>(), align_of::<T>(), into.arena);
        for (index, element) in recipe.into_iter().enumerate() {
            T::bake(element, index * size_of::<T>(), &mut elements);
        }
        let (elements, arena) = elements.finish();
        let elements = arena.push(elements);
        into.bytes(at + Self::LEN_OFFSET, &(len as u64).to_le_bytes());
        into.address(at + Self::POINTER_OFFSET, Symbol::Defined(elements.into()));
    }
}

/// A map bakes as the list of its entries.
impl<K: Bake, V: Bake> Bake for ArenaMap<K, V> {
    type Recipe<O> = Vec<MapEntryRecipe<K, V, O>>;

    fn bake<S: DefinitionSink>(
        recipe: Self::Recipe<S::Outside>,
        at: usize,
        into: &mut DefinitionWriter<'_, S>,
    ) {
        ArenaList::<MapEntry<K, V>>::bake(recipe, at, into);
    }
}

impl<T: Bake> Bake for ArenaOption<T> {
    type Recipe<O> = Option<T::Recipe<O>>;

    fn bake<S: DefinitionSink>(
        recipe: Option<T::Recipe<S::Outside>>,
        at: usize,
        into: &mut DefinitionWriter<'_, S>,
    ) {
        // A byte that says whether the value is there, then the value where
        // its alignment lets it start. Absent is zero, which is what is
        // there already.
        if let Some(value) = recipe {
            into.bytes(at, &[1]);
            T::bake(value, at + 1usize.next_multiple_of(align_of::<T>()), into);
        }
    }
}

/// Starts absent: all zeroes, which is what is there already.
impl<T: ?Sized> Bake for AtomicOptionThinPtr<T> {
    type Recipe<O> = ();

    fn bake<S: DefinitionSink>((): (), _at: usize, _into: &mut DefinitionWriter<'_, S>) {}
}

/// Where a function's code is: something with an address that this crate
/// knows nothing more of.
impl Bake for EntryPoint {
    type Recipe<O> = Symbol<O>;

    fn bake<S: DefinitionSink>(
        recipe: Symbol<S::Outside>,
        at: usize,
        into: &mut DefinitionWriter<'_, S>,
    ) {
        let value = FixupValue::Address {
            target: recipe,
            addend: 0,
        };
        into.fixup(at, value);
    }
}

impl Bake for CalleeLayout {
    type Recipe<O> = CalleeLayout;

    fn bake<S: DefinitionSink>(
        recipe: CalleeLayout,
        at: usize,
        into: &mut DefinitionWriter<'_, S>,
    ) {
        into.bytes(at, &recipe.raw());
    }
}

impl Bake for ClassKind {
    type Recipe<O> = ClassKind;

    fn bake<S: DefinitionSink>(recipe: ClassKind, at: usize, into: &mut DefinitionWriter<'_, S>) {
        into.bytes(at, &recipe.bits().to_le_bytes());
    }
}

/// An enum of one byte with no fields bakes as that byte.
macro_rules! bake_as_its_byte {
    ($($ty:ty),*) => {
        $(impl Bake for $ty {
            type Recipe<O> = $ty;

            fn bake<S: DefinitionSink>(recipe: $ty, at: usize, into: &mut DefinitionWriter<'_, S>) {
                const { assert!(size_of::<$ty>() == 1) };
                into.bytes(at, &[recipe as u8]);
            }
        })*
    };
}
bake_as_its_byte!(RustPayloadKind, EdgeKind, LangPackage, StructuralInterface);

/// A number under another name bakes as the number.
macro_rules! bake_as_its_number {
    ($($ty:ty),*) => {
        $(impl Bake for $ty {
            type Recipe<O> = $ty;

            fn bake<S: DefinitionSink>(recipe: $ty, at: usize, into: &mut DefinitionWriter<'_, S>) {
                into.bytes(at, &recipe.raw().to_le_bytes());
            }
        })*
    };
}
bake_as_its_number!(AssocIndex, SlotIndex);

/// A value cannot be baked: what one holds may be on the collected heap.
/// Its recipe has no instance, so a list of values bakes only when empty.
impl Bake for Value {
    type Recipe<O> = Infallible;

    fn bake<S: DefinitionSink>(
        recipe: Infallible,
        _at: usize,
        _into: &mut DefinitionWriter<'_, S>,
    ) {
        match recipe {}
    }
}
// Rust tests: what is baked cannot be observed from BAML.
#[cfg(test)]
mod tests {
    use std::{alloc, ptr::NonNull};

    use super::*;
    use crate::{
        ClassAttributesRecipe, ClassObject, ClassObjectRecipe, EdgeRecipe, EnumVariantAttributes,
        EnumVariantAttributesRecipe, EnumVariantObject, EnumVariantObjectRecipe, FunctionIdentity,
        FunctionIdentityRecipe, ImageSection, ImageTextId, LocalNameRecipe, PackageKind,
        PackageKindRecipe, PackageObject, PackageObjectRecipe, RawFunctionObject,
        RawFunctionObjectRecipe, RawFunctionTypeParamRecipe, StringObject, StringObjectRecipe,
    };

    /// The data of an arena and its strings, where what is outside it is
    /// named by a number.
    #[derive(Default)]
    struct Arena {
        /// `None` is a name that was reserved and has not been defined.
        data: Vec<Option<Definition<Vec<u8>, u32>>>,
        texts: Vec<String>,
    }

    impl DefinitionSink for Arena {
        type Outside = u32;

        fn reserve(&mut self) -> IdIn<section::Data> {
            self.data.push(None);
            IdIn::new(self.data.len() - 1)
        }

        fn define(&mut self, id: IdIn<section::Data>, definition: Definition<Vec<u8>, u32>) {
            assert!(self.data[id.index()].replace(definition).is_none());
        }

        fn text(&mut self, text: &str) -> ImageTextId {
            let known = self.texts.iter().position(|known| known == text);
            let index = known.unwrap_or_else(|| {
                self.texts.push(text.to_owned());
                self.texts.len() - 1
            });
            ImageTextId(u32::try_from(index).unwrap())
        }
    }

    /// What stands for the address of the arena.
    const ARENA: u64 = 0xa7e4a;

    /// What stands for the address of what is outside the arena.
    fn external_address(external: u32) -> u64 {
        0x4000 + u64::from(external)
    }

    /// The data of what was defined, in memory, with every fixup written.
    struct InMemory {
        base: NonNull<u8>,
        layout: alloc::Layout,
        /// Where each allocation of the data starts.
        offsets: Vec<usize>,
        strings: Vec<usize>,
    }

    impl InMemory {
        #[expect(unsafe_code)]
        fn new(arena: &Arena) -> Self {
            let (mut size, mut align) = (0usize, 1);
            let data: Vec<&Definition<Vec<u8>, u32>> = (arena.data.iter())
                .map(|definition| definition.as_ref().expect("every place was filled"))
                .collect();
            let offsets: Vec<usize> = (data.iter())
                .map(|definition| {
                    let bytes = &definition.contents;
                    let start = size.next_multiple_of(definition.align);
                    size = start + bytes.len();
                    align = align.max(definition.align);
                    start
                })
                .collect();
            let layout = alloc::Layout::from_size_align(size, align).unwrap();
            let mut strings = Vec::new();
            // SAFETY: the layout is not of zero size, and every write below
            // is inside it: each is at a place in an allocation.
            let base = unsafe {
                let base = NonNull::new(alloc::alloc_zeroed(layout)).unwrap();
                for (definition, &start) in data.iter().zip(&offsets) {
                    let bytes = &definition.contents;
                    base.add(start)
                        .copy_from_nonoverlapping(NonNull::from(&bytes[..]).cast(), bytes.len());
                    for (offset, value) in &definition.fixups {
                        let place = base.add(start + offset);
                        match value {
                            FixupValue::Address { target, addend } => {
                                let target = match *target {
                                    Symbol::Defined(allocation) => {
                                        assert_eq!(allocation.section(), ImageSection::Data);
                                        base.add(offsets[allocation.index()]).as_ptr() as u64
                                    }
                                    Symbol::External(external) => external_address(external),
                                };
                                place
                                    .cast::<u64>()
                                    .write(target.wrapping_add_signed(*addend));
                            }
                            FixupValue::Arena => place.cast::<u64>().write(ARENA),
                            FixupValue::String(text) => {
                                let text = arena.texts[text.0 as usize].as_str();
                                place.cast::<SharedStr>().write(SharedStr::from(text));
                                strings.push(start + offset);
                            }
                            FixupValue::Template(_)
                            | FixupValue::Realized(_)
                            | FixupValue::OwnTag { .. }
                            | FixupValue::ForeignTag(_)
                            | FixupValue::OwnGlobal { .. }
                            | FixupValue::ForeignGlobal(_)
                            | FixupValue::OwnTypeIndex(_)
                            | FixupValue::OwnPackageId => {
                                unreachable!("the tests bake no type, tag, or global fixup")
                            }
                        }
                    }
                }
                base
            };
            Self {
                base,
                layout,
                offsets,
                strings,
            }
        }

        #[expect(unsafe_code)]
        fn address<T: ?Sized>(&self, pointer: Pointer<T>) -> NonNull<()> {
            // SAFETY: an allocation is inside the memory.
            unsafe {
                self.base
                    .add(self.offsets[pointer.allocation().index()])
                    .cast()
            }
        }

        #[expect(unsafe_code)]
        fn get<T>(&self, pointer: Pointer<T>) -> &T {
            // SAFETY: the place was filled with a `T`, and everything in it
            // that was left for later has been written.
            unsafe { self.address(pointer).cast::<T>().as_ref() }
        }
    }

    impl Drop for InMemory {
        #[expect(unsafe_code)]
        fn drop(&mut self) {
            // SAFETY: each place holds the string written to it in `new`,
            // and the memory was allocated with this layout.
            unsafe {
                for &at in &self.strings {
                    self.base.add(at).cast::<SharedStr>().drop_in_place();
                }
                alloc::dealloc(self.base.as_ptr(), self.layout);
            }
        }
    }

    #[test]
    fn what_is_baked_reads_as_the_struct_it_is() {
        let mut arena = Arena::default();
        // Asked for first, so that the variant can point at it.
        let owner = Place::<StringObject>::new(&mut arena);
        let variant = Place::<EnumVariantObject>::new(&mut arena);
        let (owner_at, variant_at) = (owner.pointer(), variant.pointer());
        variant.fill(
            EnumVariantObjectRecipe {
                index: 3,
                type_tag: BakedTag::Known(TypeTag::from_raw(77)),
                owner: owner_at.cast().into(),
                name: "Red".to_owned(),
                docstring: None,
                attrs: EnumVariantAttributesRecipe {
                    description: Some("a colour".to_owned()),
                    alias: Some("Red".to_owned()),
                    skip: true,
                    json_rename: None,
                    other: (),
                },
                tags: Vec::new(),
            },
            &mut arena,
        );
        owner.fill(
            StringObjectRecipe {
                hash: 9,
                byte_len: 3,
                char_len: 3,
                text: Some("Red".to_owned()),
            },
            &mut arena,
        );

        let memory = InMemory::new(&arena);
        let read: &EnumVariantObject = memory.get(variant_at);
        assert_eq!(read.header.layout, ObjectLayout::EnumVariant);
        assert_eq!(read.index, 3);
        assert_eq!(read.type_tag, TypeTag::from_raw(77));
        assert_eq!(
            read.owner.addr().as_ptr() as usize,
            std::ptr::from_ref(memory.get(owner_at)) as usize
        );
        assert_eq!(&*read.name, "Red");
        assert!(read.docstring.is_none());
        let EnumVariantAttributes {
            description,
            alias,
            skip,
            json_rename,
            other: (),
        } = &read.attrs;
        assert_eq!(description.as_deref(), Some("a colour"));
        assert_eq!(alias.as_deref(), Some("Red"));
        assert!(*skip);
        assert!(json_rename.is_none());

        let text = memory.get(owner_at);
        assert_eq!(text.header.layout, ObjectLayout::String);
        assert_eq!((text.byte_len, text.char_len), (3, 3));
        assert_eq!(text.text.as_deref(), Some("Red"));
    }

    #[test]
    #[expect(unsafe_code)]
    fn declarations_that_point_at_each_other_read_as_what_they_are() {
        let mut arena = Arena::default();
        let package = Place::<PackageObject>::new(&mut arena);
        let class = Place::<ClassObject>::new(&mut arena);
        let method = Place::<RawFunctionObject>::new(&mut arena);
        let (package_at, class_at, method_at) =
            (package.pointer(), class.pointer(), method.pointer());

        method.fill(
            RawFunctionObjectRecipe {
                layout: CalleeLayout::new([1, 2, 3, 4, 5, 6]),
                entry: Symbol::External(7),
                identity: FunctionIdentityRecipe::ClassMethod {
                    class: class_at.into(),
                    name: "area".to_owned(),
                },
                owner: package_at.into(),
                namespace: Some("shapes".to_owned()),
                docstring: None,
                type_args: vec![
                    RawFunctionTypeParamRecipe {
                        name: "T".to_owned(),
                        bounds: Vec::new(),
                    },
                    RawFunctionTypeParamRecipe {
                        name: "U".to_owned(),
                        bounds: Vec::new(),
                    },
                ],
                value_args: Vec::new(),
                signature: None,
                capture_count: 2,
                body_required_type_args: 1,
            },
            &mut arena,
        );
        class.fill_tailed(
            ClassObjectRecipe {
                field_count: 0,
                type_args: 2,
                kind: ClassKind::PANIC,
                type_tag: BakedTag::Known(TypeTag::from_raw(41)),
                name: "Square".to_owned(),
                package: Some(package_at.into()),
                namespace_path: Some("shapes".to_owned()),
                docstring: None,
                methods: vec![MapEntryRecipe {
                    key: "area".to_owned(),
                    value: method_at.into(),
                }],
                cleanup: Some(7),
                attrs: ClassAttributesRecipe {
                    description: None,
                    alias: Some("sq".to_owned()),
                    stream_done: false,
                    redact: true,
                    other: (),
                },
                tags: Vec::new(),
                rust_payload: RustPayloadKind::None,
                fields: Vec::new(),
            },
            &mut arena,
        );
        package.fill(
            PackageObjectRecipe {
                kind: PackageKindRecipe::Language(LangPackage::Reflect),
                claimed_name: "geometry".to_owned(),
                claimed_version: "1.0.0".to_owned(),
                arena: OwnArena,
                dependencies: vec![EdgeRecipe {
                    name: "shapes_dep".to_owned(),
                    target: class_at.cast().into(),
                    kind: EdgeKind::ReExported,
                }],
                classes: vec![MapEntryRecipe {
                    key: LocalNameRecipe {
                        name: "Square".to_owned(),
                        namespace: "shapes".to_owned(),
                    },
                    value: class_at.into(),
                }],
                enums: Vec::new(),
                free_functions: Vec::new(),
                interfaces: Vec::new(),
                impl_rules: Vec::new(),
                type_aliases: Vec::new(),
                global_consts: Vec::new(),
                global_slots: vec![MapEntryRecipe {
                    key: LocalNameRecipe {
                        name: "count".to_owned(),
                        namespace: String::new(),
                    },
                    value: BakedGlobalSlotRecipe::Known(5),
                }],
                surface: Some(b"borsh-surface".to_vec()),
                metadata: Some(()),
            },
            &mut arena,
        );

        let memory = InMemory::new(&arena);
        let address_of = |pointer: Pointer<ClassObject>| memory.address(pointer);

        let function = memory.get(method_at);
        assert_eq!(function.header.layout, ObjectLayout::RawFunction);
        assert_eq!(function.layout.raw(), [1, 2, 3, 4, 5, 6]);
        assert_eq!(function.entry.as_ptr().as_ptr() as u64, external_address(7));
        let FunctionIdentity::ClassMethod { class, name } = &function.identity else {
            panic!("baked as a class method");
        };
        assert_eq!(class.addr(), address_of(class_at));
        assert_eq!(&**name, "area");
        assert_eq!(function.owner.addr(), memory.address(package_at));
        assert_eq!(function.namespace.as_deref(), Some("shapes"));
        // SAFETY: the lists are in memory that outlives the reads.
        let type_args = unsafe { function.type_args.as_slice_unchecked() };
        assert_eq!(
            type_args.iter().map(|arg| &*arg.name).collect::<Vec<_>>(),
            ["T", "U"]
        );
        assert!(type_args.iter().all(|arg| arg.bounds.is_empty()));
        assert!(function.value_args.is_empty());
        assert!(function.signature.is_none());
        assert_eq!(
            (function.capture_count, function.body_required_type_args),
            (2, 1)
        );

        // SAFETY: a class was baked there, with nothing in its tail.
        let class = unsafe { ThinPtr::<ClassObject>::from_addr(address_of(class_at)).as_ref() };
        assert_eq!((*class.field_count(), *class.type_args()), (0, 2));
        assert_eq!(class.kind().bits(), ClassKind::PANIC.bits());
        assert_eq!(*class.type_tag(), TypeTag::from_raw(41));
        assert_eq!(&**class.name(), "Square");
        assert_eq!(
            class.package().map(ThinPtr::addr),
            Some(memory.address(package_at))
        );
        assert_eq!(class.cleanup().get(), Some(7));
        assert_eq!(class.attrs().alias.as_deref(), Some("sq"));
        assert!(class.attrs().redact && !class.attrs().stream_done);
        // SAFETY: as above.
        let methods = unsafe { class.methods().as_slice_unchecked() };
        assert_eq!(methods.len(), 1);
        assert_eq!(&*methods[0].key, "area");
        assert_eq!(methods[0].value.addr(), memory.address(method_at));
        assert!(class.fields().is_empty());

        let package = memory.get(package_at);
        assert_eq!(package.header.layout, ObjectLayout::Package);
        assert_eq!(package.kind, PackageKind::Language(LangPackage::Reflect));
        assert_eq!(&*package.claimed_name, "geometry");
        assert_eq!(package.arena().addr().as_ptr() as u64, ARENA);
        // SAFETY: as above.
        unsafe {
            let dependencies = package.dependencies.as_slice_unchecked();
            assert_eq!(dependencies.len(), 1);
            assert_eq!(&*dependencies[0].name, "shapes_dep");
            assert_eq!(dependencies[0].target.addr(), address_of(class_at));
            assert_eq!(dependencies[0].kind, EdgeKind::ReExported);
            let classes = package.classes.as_slice_unchecked();
            assert_eq!(&*classes[0].key.name, "Square");
            assert_eq!(&*classes[0].key.namespace, "shapes");
            assert_eq!(classes[0].value.addr(), address_of(class_at));
            let slots = package.global_slots.as_slice_unchecked();
            assert_eq!((&*slots[0].key.name, slots[0].value), ("count", 5));
        }
        assert!(package.enums.is_empty() && package.global_consts.is_empty());
        assert_eq!(
            package.surface.as_option().map(PackageSurface::bytes),
            Some(b"borsh-surface".as_slice())
        );
        assert_eq!(package.metadata, ArenaOption::Some(()));
    }
}
