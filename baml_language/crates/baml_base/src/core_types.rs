use std::{borrow::Cow, fmt};

use borsh::{BorshDeserialize, BorshSerialize};
use smol_str::SmolStr;
use text_size::{TextRange, TextSize};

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

    pub fn tag_str(self) -> &'static str {
        match self.concrete() {
            Some(kind) => kind.tag_str(),
            None => "media",
        }
    }

    pub const fn concrete(self) -> Option<ConcreteMediaKind> {
        match self {
            MediaKind::Image => Some(ConcreteMediaKind::Image),
            MediaKind::Audio => Some(ConcreteMediaKind::Audio),
            MediaKind::Video => Some(ConcreteMediaKind::Video),
            MediaKind::Pdf => Some(ConcreteMediaKind::Pdf),
            MediaKind::Generic => None,
        }
    }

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

    pub const fn wrapper_class_name(self) -> &'static str {
        match self {
            ConcreteMediaKind::Image => "baml.media.Image",
            ConcreteMediaKind::Audio => "baml.media.Audio",
            ConcreteMediaKind::Video => "baml.media.Video",
            ConcreteMediaKind::Pdf => "baml.media.Pdf",
        }
    }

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ModuleId(u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
    Info,
}
