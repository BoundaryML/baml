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
    pub fn new(id: u32) -> Self {
        assert!(
            id & 0xF000_0000 == 0,
            "FileId::new({id}) exceeds 28-bit limit — top 4 bits are reserved"
        );
        FileId(id)
    }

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
    fn default() -> Self {
        Self::fake()
    }
}

impl Span {
    pub fn new(file_id: FileId, range: TextRange) -> Self {
        Span { file_id, range }
    }

    pub fn fake() -> Self {
        Span {
            file_id: FileId::sentinel(),
            range: TextRange::empty(TextSize::new(0)),
        }
    }
}

pub type Name = SmolStr;

/// Who wrote a path, which decides how its first segment is read.
///
/// A path's first segment is ordinarily a NAME of the scope it is written in
/// — a binding, a package the writer's package reaches, an item of its
/// namespace — and resolution looks it up there. Syntax the compiler lowers
/// to library calls (`spawn { .. }`, `env.X`, a prompt template) writes
/// paths into a language package, and those must mean that package whatever
/// the surrounding scope binds: a parameter called `ai` must not capture the
/// lowering of the function it belongs to. The compiler marks such a path
/// `Compiler`; HIR reads its first segment as the language package BY
/// IDENTITY (rustc's `$crate`), and no name in any scope shadows it. The AST
/// itself knows nothing of which packages those are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PathOrigin {
    Written,
    Compiler,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Path {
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
    pub fn new(segments: Vec<Name>) -> Self {
        debug_assert!(!segments.is_empty(), "Path must have at least one segment");
        Self {
            segments: Cow::Owned(segments),
            origin: PathOrigin::Written,
        }
    }

    pub fn bare(name: Name) -> Self {
        Self::new(vec![name])
    }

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

    pub fn leaf(&self) -> &Name {
        self.segments.last().expect("Path is non-empty")
    }
}

#[macro_export]
macro_rules! static_path {
    ($($segment:ident).+) => {{
        const SEGMENTS: &[$crate::Name] = &[$($crate::Name::new_static(stringify!($segment))),+];
        SEGMENTS
    }};
}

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

#[derive(
    Debug, Clone, PartialEq, Eq, Hash, Copy, PartialOrd, Ord, BorshSerialize, BorshDeserialize,
)]
pub enum MediaKind {
    Image,
    Audio,
    Video,
    Pdf,
    Generic,
}

impl MediaKind {
    pub const INTERFACE_NAME: &'static str = "baml.media.Media";

    pub const fn concrete(self) -> Option<ConcreteMediaKind> {
        match self {
            MediaKind::Image => Some(ConcreteMediaKind::Image),
            MediaKind::Audio => Some(ConcreteMediaKind::Audio),
            MediaKind::Video => Some(ConcreteMediaKind::Video),
            MediaKind::Pdf => Some(ConcreteMediaKind::Pdf),
            MediaKind::Generic => None,
        }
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
    pub const ALL: [Self; 4] = [Self::Image, Self::Audio, Self::Video, Self::Pdf];

    pub const fn tag_str(self) -> &'static str {
        match self {
            ConcreteMediaKind::Image => "image",
            ConcreteMediaKind::Audio => "audio",
            ConcreteMediaKind::Video => "video",
            ConcreteMediaKind::Pdf => "pdf",
        }
    }

    pub const fn wrapper_class(self) -> crate::LangItem {
        match self {
            ConcreteMediaKind::Image => crate::lang_item!(Baml: media.Image),
            ConcreteMediaKind::Audio => crate::lang_item!(Baml: media.Audio),
            ConcreteMediaKind::Video => crate::lang_item!(Baml: media.Video),
            ConcreteMediaKind::Pdf => crate::lang_item!(Baml: media.Pdf),
        }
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

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, BorshSerialize, BorshDeserialize)]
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

/// As derived, except that a bigint feeds bytes that do not depend on the
/// target: its own `Hash` feeds digits as wide as a pointer.
impl std::hash::Hash for Literal {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        match self {
            Literal::Int(value) => value.hash(state),
            Literal::Bigint(value) => value.to_signed_bytes_le().hash(state),
            Literal::Float(text) | Literal::String(text) => text.hash(state),
            Literal::Bool(value) => value.hash(state),
        }
    }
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
