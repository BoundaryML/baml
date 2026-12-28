use std::{fmt, hash};

use crate::{
    ClassObject, EnumObject, InterfaceObject, Object, ObjectHeader, ObjectLayout, PackageObject,
    ThinPtr, TypeAliasObject,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct TypeTag(u64);

impl TypeTag {
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> u64 {
        self.0
    }
}

pub const TAG_NULL: TypeTag = TypeTag(0);
pub const TAG_BOOL: TypeTag = TypeTag(1);
pub const TAG_INT: TypeTag = TypeTag(2);
pub const TAG_FLOAT: TypeTag = TypeTag(3);
pub const TAG_OMITTED: TypeTag = TypeTag(4);
/// Truncated; this is some class instance but must be dereferenced for the full type tag
///
/// Has no meaning as a [`TypeTag`]; the slot is only reserved for use as a [`TruncatedTypeTag`]
pub const TAG_TRUNC_CLASS: TypeTag = TypeTag(5);
/// Truncated; this is some enum variant but must be dereferenced for the full type tag
///
/// Has no meaning as a [`TypeTag`]; the slot is only reserved for use as a [`TruncatedTypeTag`]
pub const TAG_TRUNC_ENUM: TypeTag = TypeTag(6);

/// The tag of a `string`, an array and a map in a [`Value`](crate::Value).
pub const TAG_OBJ_STRING: TruncatedTypeTag = TruncatedTypeTag::from_raw(7);
pub const TAG_OBJ_ARRAY: TruncatedTypeTag = TruncatedTypeTag::from_raw(8);
pub const TAG_OBJ_MAP: TruncatedTypeTag = TruncatedTypeTag::from_raw(9);

/// Truncates a class [`TypeTag`] into a 32-bit [`TruncatedTypeTag`] suitable for
/// a `ValueHeader`, falling back to [`TAG_TRUNC_CLASS`] when the full 64-bit
/// tag exceeds `u32::MAX`.
#[inline]
#[allow(clippy::cast_possible_truncation)]
pub const fn truncate_class_tag(tag: TypeTag) -> TruncatedTypeTag {
    let raw = tag.raw();
    if raw <= u32::MAX as u64 {
        TruncatedTypeTag::from_raw(raw as u32)
    } else {
        TruncatedTypeTag::from_raw(TAG_TRUNC_CLASS.raw() as u32)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct TruncatedTypeTag(u32);

impl TruncatedTypeTag {
    pub const NULL: Self = Self::of_immediate(TAG_NULL);
    pub const BOOL: Self = Self::of_immediate(TAG_BOOL);
    pub const INT: Self = Self::of_immediate(TAG_INT);
    pub const FLOAT: Self = Self::of_immediate(TAG_FLOAT);
    pub const OMITTED: Self = Self::of_immediate(TAG_OMITTED);

    pub const fn from_raw(raw: u32) -> Self {
        Self(raw)
    }

    #[inline]
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// Whether this tag identifies an immediate scalar rather than a heap object pointer.
    #[inline]
    pub const fn is_immediate(self) -> bool {
        (self.0 as u64) <= TAG_OMITTED.0
    }

    /// Whether this tag identifies a heap object pointer rather than an immediate scalar.
    #[inline]
    pub const fn is_object(self) -> bool {
        (self.0 as u64) > TAG_OMITTED.0
    }

    /// The tag of a value that holds no pointer, which is the same truncated
    /// or not.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "checked on the line before to be one of the five smallest tags"
    )]
    const fn of_immediate(tag: TypeTag) -> Self {
        assert!(tag.0 <= TAG_OMITTED.0);
        Self(tag.0 as u32)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TypeHead {
    type_tag: TypeTag,
    declaration: ThinPtr<Object>,
}

impl TypeHead {
    /// Creates a [`TypeHead`] binding `type_tag` to a live, non-moving
    /// declaration object in a [`PackageArena`](crate::PackageArena).
    ///
    /// # Safety
    ///
    /// - `declaration` must point to an initialized [`ClassObject`],
    ///   [`EnumObject`], [`InterfaceObject`], or [`TypeAliasObject`] whose
    ///   owning [`PackageArena`](crate::PackageArena) outlives every read of
    ///   this [`TypeHead`] (including any [`TypeObject`](crate::TypeObject)
    ///   carrying it).
    #[expect(unsafe_code)]
    pub const unsafe fn new(type_tag: TypeTag, declaration: ThinPtr<Object>) -> Self {
        Self {
            type_tag,
            declaration,
        }
    }

    pub const fn type_tag(self) -> TypeTag {
        self.type_tag
    }

    pub const fn declaration(self) -> ThinPtr<Object> {
        self.declaration
    }
}

/// Formats a declaration's compact display name matching `bex_vm_types::TypeHead`:
/// elides the implicit `user.` package prefix while preserving namespaces and
/// non-`user` package prefixes (`ns.Foo`, `pkg.ns.Foo`).
fn format_declaration_display_name(
    package: Option<ThinPtr<PackageObject>>,
    namespace_path: Option<&str>,
    name: &str,
) -> String {
    // SAFETY: `PackageObject` lives in a non-moving `PackageArena` whose
    // lifetime dominates the declaration holding this pointer.
    #[expect(unsafe_code)]
    let pkg_ref = package.map(|p| unsafe { p.as_ref() });
    let pkg_prefix = pkg_ref.as_ref().and_then(|pkg| {
        let claimed: &str = &pkg.claimed_name;
        (claimed != "user" && !claimed.is_empty()).then_some(claimed)
    });
    let ns = namespace_path.filter(|s| !s.is_empty());
    match (pkg_prefix, ns) {
        (Some(pkg), Some(ns)) => format!("{pkg}.{ns}.{name}"),
        (Some(pkg), None) => format!("{pkg}.{name}"),
        (None, Some(ns)) => format!("{ns}.{name}"),
        (None, None) => name.to_owned(),
    }
}

impl baml_type::HeadDisplay for TypeHead {
    fn head_display_name(&self) -> String {
        // SAFETY: `TypeHead::new`'s safety contract guarantees `self.declaration`
        // points to a live, non-moving declaration object in a `PackageArena`.
        #[expect(unsafe_code)]
        unsafe {
            let layout = (*self.declaration.addr().as_ptr().cast::<ObjectHeader>()).layout;
            match layout {
                ObjectLayout::Class => {
                    let cls = self.declaration.cast::<ClassObject>().as_ref();
                    // Spell compiler aliases (`baml.media.*` -> `image`/`audio`/`pdf`/`video`,
                    // `baml.Set` -> `set`) identically to `baml_type::TypeName::display_name`.
                    if cls.package().is_some_and(|p| {
                        p.as_ref().kind == crate::PackageKind::Language(crate::LangPackage::Baml)
                    }) {
                        match (cls.namespace_path().as_deref(), &**cls.name()) {
                            (Some("media"), "Image") => return "image".to_owned(),
                            (Some("media"), "Audio") => return "audio".to_owned(),
                            (Some("media"), "Pdf") => return "pdf".to_owned(),
                            (Some("media"), "Video") => return "video".to_owned(),
                            (None | Some(""), "Set") => return "set".to_owned(),
                            _ => {}
                        }
                    }
                    format_declaration_display_name(
                        *cls.package(),
                        cls.namespace_path().as_deref(),
                        cls.name(),
                    )
                }
                ObjectLayout::Enum => {
                    let enm = self.declaration.cast::<EnumObject>().as_ref();
                    format_declaration_display_name(
                        *enm.package(),
                        enm.namespace_path().as_deref(),
                        enm.name(),
                    )
                }
                ObjectLayout::Interface => {
                    let iface = self.declaration.cast::<InterfaceObject>().as_ref();
                    format_declaration_display_name(
                        Some(*iface.package()),
                        iface.namespace_path().as_deref(),
                        iface.name(),
                    )
                }
                ObjectLayout::TypeAlias => {
                    let alias = self.declaration.cast::<TypeAliasObject>().as_ref();
                    format_declaration_display_name(
                        alias.package,
                        alias.namespace_path.as_deref(),
                        &alias.name,
                    )
                }
                _ => format!("<type #{}>", self.type_tag.raw()),
            }
        }
    }
}

impl fmt::Display for TypeHead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&baml_type::HeadDisplay::head_display_name(self))
    }
}

impl PartialEq for TypeHead {
    fn eq(&self, other: &Self) -> bool {
        self.type_tag == other.type_tag
    }
}
impl Eq for TypeHead {}

impl PartialOrd for TypeHead {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for TypeHead {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.type_tag.cmp(&other.type_tag)
    }
}

impl hash::Hash for TypeHead {
    fn hash<H: hash::Hasher>(&self, state: &mut H) {
        self.type_tag.hash(state);
    }
}
