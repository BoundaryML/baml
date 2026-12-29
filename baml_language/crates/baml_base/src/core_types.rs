//! Core types used throughout the compiler.

use std::{borrow::Cow, fmt};

use borsh::{BorshDeserialize, BorshSerialize};
use smol_str::SmolStr;
use text_size::{TextRange, TextSize};

/// Borsh adapters for `num_bigint::BigInt`, which has no native borsh impl.
/// Encoded as a length-prefixed little-endian two's-complement byte string —
/// `BigInt::to_signed_bytes_le` / `from_signed_bytes_le` are the canonical
/// binary form and round-trip without loss.
pub mod borsh_bigint {
    use borsh::{BorshDeserialize, BorshSerialize};
    use num_bigint::BigInt;

    pub fn serialize<W: std::io::Write>(value: &BigInt, writer: &mut W) -> std::io::Result<()> {
        let bytes = value.to_signed_bytes_le();
        BorshSerialize::serialize(&bytes, writer)
    }

    pub fn deserialize<R: std::io::Read>(reader: &mut R) -> std::io::Result<BigInt> {
        let bytes = Vec::<u8>::deserialize_reader(reader)?;
        Ok(BigInt::from_signed_bytes_le(&bytes))
    }
}

/// How a parameter or call argument is passed under BAML's ownership model.
///
/// - `Read` (default): read-only borrow (`x: T`, `self`).
/// - `Mut`: exclusive mutable borrow (`mut x: T`, `mut self`).
/// - `Move`: takes ownership (`move x: T`, `move self`).
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    BorshSerialize,
    BorshDeserialize,
)]
pub enum PassMode {
    #[default]
    Read,
    Mut,
    Move,
}

impl PassMode {
    pub const fn is_read(self) -> bool {
        matches!(self, Self::Read)
    }

    pub const fn is_mut(self) -> bool {
        matches!(self, Self::Mut)
    }

    pub const fn is_move(self) -> bool {
        matches!(self, Self::Move)
    }

    pub const fn prefix_str(self) -> &'static str {
        match self {
            Self::Read => "",
            Self::Mut => "mut ",
            Self::Move => "move ",
        }
    }
}

impl fmt::Display for PassMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read => Ok(()),
            Self::Mut => f.write_str("mut"),
            Self::Move => f.write_str("move"),
        }
    }
}

/// Unique identifier for a source file.
///
/// ## Bit layout
///
/// ```text
///   3 3 2 2 2 2 2 2 2 2 2 2 1 1 1 1 1 1 1 1 1 1
///   1 0 9 8 7 6 5 4 3 2 1 0 9 8 7 6 5 4 3 2 1 0 9 8 7 6 5 4 3 2 1 0
///  ├─┬─┬─┬─┼───────────────────────────────────────────────────────────┤
///  │ tag   │                    index (28 bits)                        │
///  └───────┴──────────────────────────────────────────────────────────-┘
/// ```
///
/// - **tag `0x0`** — real file (assigned by the host database)
/// - **tag `0x1`** — synthetic stream expansion of the origin file at `index`
/// - **tag `0xF`** — sentinel / fake (used by `Span::fake()` and `Span::default()`)
///
/// ## Why not `enum FileId { Real(u32), Stream(u32), Sentinel }`?
///
/// `FileId` is stored inside every `Span` (`file_id` + `TextRange` = 12 bytes).
/// An enum would widen `FileId` from 4 to 8 bytes (discriminant + alignment),
/// inflating `Span` from 12 to 16 bytes — a 33% increase across millions of spans.
///
/// ## Prior art
///
/// - **Roslyn** (C#): synthetic `SyntaxTree`s constructed with a virtual file path.
/// - **Clang**: bit 31 of `SourceLocation` distinguishes file vs macro-expansion locs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, BorshSerialize, BorshDeserialize)]
pub struct FileId(u32);

impl FileId {
    /// Create a `FileId` for a real source file.
    ///
    /// # Panics
    /// Panics if `id` uses the top 4 bits (reserved for tags).
    pub fn new(id: u32) -> Self {
        assert!(
            id & 0xF000_0000 == 0,
            "FileId::new({id}) exceeds 28-bit limit — top 4 bits are reserved"
        );
        FileId(id)
    }

    /// Sentinel value for fake/default spans. Not a real file.
    ///
    /// Bypasses the `new()` assert — the sentinel uses tag `0xF`.
    pub fn sentinel() -> FileId {
        FileId(u32::MAX)
    }

    pub fn as_u32(self) -> u32 {
        self.0
    }
}

impl fmt::Display for FileId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// A span in source code, tracking both file and position
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Span {
    pub file_id: FileId,
    pub range: TextRange,
}

// `TextRange` (from the `text-size` crate) doesn't impl `BorshSerialize` /
// `BorshDeserialize`, so we write the impls by hand as `(start_u32, end_u32)`
// — the same shape `text-size`'s serde impl uses.
impl BorshSerialize for Span {
    fn serialize<W: std::io::Write>(&self, writer: &mut W) -> std::io::Result<()> {
        BorshSerialize::serialize(&self.file_id, writer)?;
        let start: u32 = self.range.start().into();
        let end: u32 = self.range.end().into();
        BorshSerialize::serialize(&start, writer)?;
        BorshSerialize::serialize(&end, writer)?;
        Ok(())
    }
}

impl BorshDeserialize for Span {
    fn deserialize_reader<R: std::io::Read>(reader: &mut R) -> std::io::Result<Self> {
        let file_id = FileId::deserialize_reader(reader)?;
        let start = u32::deserialize_reader(reader)?;
        let end = u32::deserialize_reader(reader)?;
        // `TextRange::new` panics on `end < start`. A malformed envelope
        // should surface as a clean borsh error rather than a thread crash.
        if start > end {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("invalid Span range: start ({start}) > end ({end})"),
            ));
        }
        Ok(Span {
            file_id,
            range: TextRange::new(TextSize::new(start), TextSize::new(end)),
        })
    }
}

impl Default for Span {
    /// Creates a sentinel span that doesn't refer to any real file.
    ///
    /// Uses `u32::MAX` as the file ID to avoid conflicts with real files.
    fn default() -> Self {
        Self::fake()
    }
}

impl Span {
    pub fn new(file_id: FileId, range: TextRange) -> Self {
        Span { file_id, range }
    }

    /// Create a fake span for testing or when no real span is available.
    ///
    /// Uses a sentinel `FileId` (`u32::MAX`) that's unlikely to conflict with real files.
    pub fn fake() -> Self {
        Span {
            file_id: FileId::sentinel(),
            range: TextRange::empty(TextSize::new(0)),
        }
    }
}

/// An interned string - used for identifiers, keywords, etc.
pub type Name = SmolStr;

/// Who wrote a path, which decides how its first segment is read.
///
/// A path's first segment is ordinarily a NAME of the scope it is written in
/// — a binding, a package the writer's package reaches, an item of its
/// namespace — and resolution looks it up there. Syntax the compiler lowers
/// to library calls (`spawn { .. }`, `env.X`, an LLM function's body) writes
/// paths into a language package, and those must mean that package whatever
/// the surrounding scope binds: a parameter called `ai` must not capture the
/// lowering of the function it belongs to. The compiler marks such a path
/// `Compiler`; HIR reads its first segment as the language package BY
/// IDENTITY (rustc's `$crate`), and no name in any scope shadows it. The AST
/// itself knows nothing of which packages those are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PathOrigin {
    /// Source wrote it; its first segment is a name of the surrounding scope.
    Written,
    /// The compiler wrote it: its first segment is a language package's fixed
    /// name, read by identity, or an item of the writer's own namespace —
    /// never a name of the surrounding scope.
    Compiler,
}

/// A dotted path as the AST carries it — a value path (`x`, `user.name`,
/// `Status.Active`), a type path (`baml.http.Request`), a constructor's type
/// (`root.http.Response { .. }`) — with who wrote it ([`PathOrigin`]).
///
/// Stored as segments so consumers (TIR resolution, MIR field-order lookup)
/// read them directly, rather than re-splitting a dotted `Name`; it derefs to
/// the segment slice. A bare name is one segment — `is_qualified` is the
/// structural `len() > 1` check, not a substring scan.
///
/// `Display` joins with `.` for diagnostics and for places that key off the
/// dotted form (the bytecode emitter's class registry, debug snapshots).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Path {
    /// Borrowed for a path the compiler writes (a constant, see
    /// [`compiler_path!`](crate::compiler_path)); owned for one source wrote.
    segments: Cow<'static, [Name]>,
    origin: PathOrigin,
}

impl std::ops::Deref for Path {
    type Target = [Name];

    fn deref(&self) -> &[Name] {
        &self.segments
    }
}

impl Path {
    /// A path source wrote.
    pub fn new(segments: Vec<Name>) -> Self {
        debug_assert!(!segments.is_empty(), "Path must have at least one segment");
        Self {
            segments: Cow::Owned(segments),
            origin: PathOrigin::Written,
        }
    }

    /// A bare name source wrote.
    pub fn bare(name: Name) -> Self {
        Self::new(vec![name])
    }

    /// A path the compiler writes into a language package: its first segment
    /// is that package, by identity. Spelled once as a constant —
    /// [`compiler_path!`](crate::compiler_path) builds the segments from
    /// identifiers — so the lowering never parses its own text.
    pub const fn compiler(segments: &'static [Name]) -> Self {
        assert!(
            segments.len() > 1,
            "a compiler-written path names a package and an item"
        );
        Self {
            segments: Cow::Borrowed(segments),
            origin: PathOrigin::Compiler,
        }
    }

    /// A path the compiler writes to an item of the writer's own namespace
    /// (`Owner.Method@spec`): its first segment is that item, whatever the
    /// surrounding scope binds.
    pub fn compiler_item(segments: Vec<Name>) -> Self {
        debug_assert!(
            !segments.is_empty(),
            "a compiler-written path names an item"
        );
        Self {
            segments: Cow::Owned(segments),
            origin: PathOrigin::Compiler,
        }
    }

    pub fn segments(&self) -> &[Name] {
        &self.segments
    }

    pub fn origin(&self) -> PathOrigin {
        self.origin
    }

    pub fn is_qualified(&self) -> bool {
        self.segments.len() > 1
    }

    /// The unqualified leaf (e.g., `Response` for `root.http.Response`).
    pub fn leaf(&self) -> &Name {
        self.segments.last().expect("Path is non-empty")
    }
}

/// A dotted path as a constant slice of names: `static_path!(baml.json.json)`
/// is `&[Name; 3]` with `'static` names. The segments are identifiers, so a
/// misspelling is a compile error, never a string parse.
#[macro_export]
macro_rules! static_path {
    ($($segment:ident).+) => {{
        const SEGMENTS: &[$crate::Name] = &[$($crate::Name::new_static(stringify!($segment))),+];
        SEGMENTS
    }};
}

/// A path the compiler writes into a language package, as a constant:
/// `compiler_path!(ai.Prompt)` is the [`Path`] of `ai.Prompt` with
/// [`PathOrigin::Compiler`].
#[macro_export]
macro_rules! compiler_path {
    ($package:ident $(. $segment:ident)+) => {{
        const _: () = assert!(
            $crate::LangPackage::is_manifest_name(stringify!($package)),
            "a compiler-written path names a language package by its manifest name"
        );
        $crate::Path::compiler($crate::static_path!($package $(. $segment)+))
    }};
}

impl fmt::Display for Path {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        for seg in self.segments.iter() {
            if !first {
                f.write_str(".")?;
            }
            f.write_str(seg.as_str())?;
            first = false;
        }
        Ok(())
    }
}

/// A media type: one kind of media, or `Generic` for any of them
/// (`image | audio | video | pdf`). A media value always has a
/// [`ConcreteMediaKind`].
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, Copy, PartialOrd, Ord, BorshSerialize, BorshDeserialize,
)]
pub enum MediaKind {
    Image,
    Audio,
    Video,
    Pdf,
    /// Any media: `image | audio | video | pdf`.
    Generic,
}

impl MediaKind {
    /// How a host spells the `baml.media.Media` interface every wrapper class
    /// implements: the type a value of any kind fits.
    pub const INTERFACE_NAME: &'static str = "baml.media.Media";

    /// Tag value used in the BEP-038 `{ kind, source, value, mime }` JSON
    /// shape. `Generic` collapses to `"media"` (any media subtype).
    pub fn tag_str(self) -> &'static str {
        match self.concrete() {
            Some(kind) => kind.tag_str(),
            None => "media",
        }
    }

    /// The one kind this type names, or `None` for `Generic`.
    pub const fn concrete(self) -> Option<ConcreteMediaKind> {
        match self {
            MediaKind::Image => Some(ConcreteMediaKind::Image),
            MediaKind::Audio => Some(ConcreteMediaKind::Audio),
            MediaKind::Video => Some(ConcreteMediaKind::Video),
            MediaKind::Pdf => Some(ConcreteMediaKind::Pdf),
            MediaKind::Generic => None,
        }
    }

    /// Whether a media value of kind `value` inhabits this media type.
    pub fn admits(self, value: ConcreteMediaKind) -> bool {
        self.concrete().is_none_or(|kind| kind == value)
    }
}

impl fmt::Display for MediaKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.concrete() {
            Some(kind) => fmt::Display::fmt(&kind, f),
            None => f.write_str("image | audio | video | pdf"),
        }
    }
}

/// The kind of a media value: exactly one of the media types.
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, Copy, PartialOrd, Ord, BorshSerialize, BorshDeserialize,
)]
pub enum ConcreteMediaKind {
    Image,
    Audio,
    Video,
    Pdf,
}

impl ConcreteMediaKind {
    /// Every kind, in declaration order.
    pub const ALL: [Self; 4] = [Self::Image, Self::Audio, Self::Video, Self::Pdf];

    /// Tag value used in the BEP-038 `{ kind, source, value, mime }` JSON
    /// shape.
    pub const fn tag_str(self) -> &'static str {
        match self {
            ConcreteMediaKind::Image => "image",
            ConcreteMediaKind::Audio => "audio",
            ConcreteMediaKind::Video => "video",
            ConcreteMediaKind::Pdf => "pdf",
        }
    }

    /// The stdlib wrapper class (`baml.media.*`) that carries this media kind
    /// as a nominal value, by identity. What the runtime reaches the class by.
    pub const fn wrapper_class(self) -> crate::LangItem {
        match self {
            ConcreteMediaKind::Image => crate::lang_item!(Baml: media.Image),
            ConcreteMediaKind::Audio => crate::lang_item!(Baml: media.Audio),
            ConcreteMediaKind::Video => crate::lang_item!(Baml: media.Video),
            ConcreteMediaKind::Pdf => crate::lang_item!(Baml: media.Pdf),
        }
    }

    /// [`Self::wrapper_class`] as a wire name (`baml.media.Image`): how a
    /// host spells the class. Single source of truth for the kind ↔
    /// wrapper-class-name mapping, together with
    /// [`ConcreteMediaKind::from_wrapper_class_name`]. Consumers must resolve
    /// wrapper class names through these instead of local string matches.
    pub const fn wrapper_class_name(self) -> &'static str {
        match self {
            ConcreteMediaKind::Image => "baml.media.Image",
            ConcreteMediaKind::Audio => "baml.media.Audio",
            ConcreteMediaKind::Video => "baml.media.Video",
            ConcreteMediaKind::Pdf => "baml.media.Pdf",
        }
    }

    /// The kind a MIME type names by its top-level type (`image/png` is an
    /// image, `application/pdf` a PDF); `None` when it names none of them.
    pub fn of_mime(mime: &str) -> Option<Self> {
        let mime = mime.trim().to_ascii_lowercase();
        if mime == "application/pdf" {
            return Some(ConcreteMediaKind::Pdf);
        }
        match mime.split_once('/')?.0 {
            "image" => Some(ConcreteMediaKind::Image),
            "audio" => Some(ConcreteMediaKind::Audio),
            "video" => Some(ConcreteMediaKind::Video),
            _ => None,
        }
    }

    /// Inverse of [`ConcreteMediaKind::wrapper_class_name`]: the media kind
    /// carried by a stdlib media wrapper class, or `None` for any other class
    /// name.
    pub fn from_wrapper_class_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.wrapper_class_name() == name)
    }
}

impl From<ConcreteMediaKind> for MediaKind {
    fn from(kind: ConcreteMediaKind) -> Self {
        match kind {
            ConcreteMediaKind::Image => MediaKind::Image,
            ConcreteMediaKind::Audio => MediaKind::Audio,
            ConcreteMediaKind::Video => MediaKind::Video,
            ConcreteMediaKind::Pdf => MediaKind::Pdf,
        }
    }
}

impl fmt::Display for ConcreteMediaKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.tag_str())
    }
}

#[cfg(test)]
mod media_kind_tests {
    use super::{ConcreteMediaKind, MediaKind};

    #[test]
    fn wrapper_class_name_round_trips() {
        for kind in ConcreteMediaKind::ALL {
            let name = kind.wrapper_class_name();
            assert_eq!(ConcreteMediaKind::from_wrapper_class_name(name), Some(kind));
            // The identity and the wire name spell one declaration.
            assert_eq!(kind.wrapper_class().to_string(), name);
        }
        assert_eq!(
            ConcreteMediaKind::from_wrapper_class_name("baml.media.File"),
            None
        );
        assert_eq!(
            ConcreteMediaKind::from_wrapper_class_name("user.Image"),
            None
        );
    }

    #[test]
    fn a_concrete_kind_is_the_type_of_its_own_name() {
        for kind in ConcreteMediaKind::ALL {
            assert_eq!(MediaKind::from(kind).concrete(), Some(kind));
            assert_eq!(MediaKind::from(kind).tag_str(), kind.tag_str());
        }
        assert_eq!(MediaKind::Generic.concrete(), None);
        assert_eq!(MediaKind::Generic.tag_str(), "media");
    }

    #[test]
    fn generic_admits_every_kind_and_a_kind_admits_itself() {
        for value in ConcreteMediaKind::ALL {
            assert!(MediaKind::Generic.admits(value));
            for ty in ConcreteMediaKind::ALL {
                assert_eq!(MediaKind::from(ty).admits(value), ty == value);
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, BorshSerialize, BorshDeserialize)]
pub enum Literal {
    Int(i64),
    Bigint(
        #[borsh(
            serialize_with = "borsh_bigint::serialize",
            deserialize_with = "borsh_bigint::deserialize"
        )]
        num_bigint::BigInt,
    ),
    Float(String),
    String(String),
    Bool(bool),
}

impl Literal {
    /// Whether the value is truthy: every literal is but the zero of each
    /// number base, `false` and `""`. A float literal keeps its source text,
    /// so `-0.0` and `0e5` are read as numbers.
    pub fn is_truthy(&self) -> bool {
        match self {
            Literal::Bool(value) => *value,
            Literal::Int(value) => *value != 0,
            Literal::Bigint(value) => *value != num_bigint::BigInt::ZERO,
            Literal::Float(text) => !text.parse::<f64>().is_ok_and(|value| value == 0.0),
            Literal::String(value) => !value.is_empty(),
        }
    }
}

impl fmt::Display for Literal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Literal::String(s) => write!(f, "{s:?}"),
            Literal::Int(i) => write!(f, "{i}"),
            Literal::Bigint(n) => write!(f, "{n}n"),
            Literal::Float(s) => write!(f, "{s}"),
            Literal::Bool(b) => write!(f, "{b}"),
        }
    }
}

/// Module identifier (for multi-file support)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ModuleId(u32);

/// Severity level for diagnostics
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
    Info,
}
