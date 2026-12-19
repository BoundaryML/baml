use std::sync::Arc;

use baml_base::ConcreteMediaKind;
use bex_str::BexStr;

#[derive(Debug)]
pub struct MediaValue {
    pub kind: ConcreteMediaKind,
    mime_type: Option<String>,
    content: MediaContent,
}

impl PartialEq for MediaValue {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
            || (self.kind == other.kind
                && self.mime_type() == other.mime_type()
                && self.read_content(|mine| {
                    other.read_content(|theirs| match (mine, theirs) {
                        (
                            MediaContent::Url { url: mine, .. },
                            MediaContent::Url { url: theirs, .. },
                        ) => mine == theirs,
                        (MediaContent::Url { .. }, MediaContent::Base64 { .. }) => false,
                        (
                            MediaContent::Base64 {
                                base64_data: mine,
                                name: my_name,
                            },
                            MediaContent::Base64 {
                                base64_data: theirs,
                                name: their_name,
                            },
                        ) => mine == theirs && my_name == their_name,
                        (MediaContent::Base64 { .. }, MediaContent::Url { .. }) => false,
                    })
                }))
    }
}

impl Eq for MediaValue {}

impl std::hash::Hash for MediaValue {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.kind.hash(state);
        self.mime_type().hash(state);
        self.read_content(|content| match content {
            MediaContent::Url { url, .. } => url.hash(state),
            MediaContent::Base64 { base64_data, name } => {
                base64_data.hash(state);
                name.hash(state);
            }
        });
    }
}

impl MediaValue {
    pub fn new(kind: ConcreteMediaKind, content: MediaContent, mime_type: Option<String>) -> Self {
        Self {
            kind,
            mime_type,
            content,
        }
    }

    pub fn from_url(kind: ConcreteMediaKind, url: &str, mime_type: Option<&str>) -> Arc<Self> {
        Arc::new(Self::new(
            kind,
            MediaContent::Url {
                url: url.to_string(),
                base64_data: None,
            },
            mime_type.map(str::to_string),
        ))
    }

    pub fn from_file_content(
        kind: ConcreteMediaKind,
        file: &str,
        base64: BexStr,
        mime_type: Option<&str>,
    ) -> Arc<Self> {
        let name = std::path::Path::new(file)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned());
        let mime_type =
            mime_type.unwrap_or_else(|| mime_for(name.as_deref().unwrap_or_default(), kind));
        Arc::new(Self::new(
            kind,
            MediaContent::Base64 {
                base64_data: base64,
                name,
            },
            Some(mime_type.to_owned()),
        ))
    }

    pub fn from_base64(
        kind: ConcreteMediaKind,
        base64: BexStr,
        mime_type: Option<&str>,
    ) -> Arc<Self> {
        Arc::new(Self::new(
            kind,
            MediaContent::Base64 {
                base64_data: base64,
                name: None,
            },
            mime_type.map(str::to_string),
        ))
    }

    pub fn mime_type(&self) -> Option<String> {
        self.mime_type.clone()
    }

    pub fn read_mime_type<R>(&self, read: impl FnOnce(Option<&str>) -> R) -> R {
        read(self.mime_type.as_deref())
    }

    pub fn url(&self) -> Option<String> {
        self.read_content(|c| c.url().map(str::to_owned))
    }

    pub fn name(&self) -> Option<String> {
        self.read_content(|c| c.name().map(str::to_owned))
    }

    pub fn base64(&self) -> BexStr {
        self.read_content(|c| c.base64_data().cloned().unwrap_or_else(BexStr::empty))
    }

    pub fn read_content<T>(&self, f: impl FnOnce(&MediaContent) -> T) -> T {
        f(&self.content)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum MediaContent {
    Url {
        url: String,
        base64_data: Option<BexStr>,
    },
    Base64 {
        base64_data: BexStr,
        name: Option<String>,
    },
}

pub fn mime_for(source: &str, kind: ConcreteMediaKind) -> &'static str {
    let audio = matches!(kind, ConcreteMediaKind::Audio);
    match extension(source).to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "ogg" => "audio/ogg",
        "webm" if audio => "audio/webm",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mp4" if audio => "audio/mp4",
        "mp4" => "video/mp4",
        "avi" => "video/x-msvideo",
        "mkv" if audio => "audio/x-matroska",
        "mkv" => "video/x-matroska",
        "pdf" => "application/pdf",
        _ => match kind {
            ConcreteMediaKind::Image => "image/png",
            ConcreteMediaKind::Audio => "audio/mpeg",
            ConcreteMediaKind::Video => "video/mp4",
            ConcreteMediaKind::Pdf => "application/pdf",
        },
    }
}

fn extension(source: &str) -> &str {
    let path = if source.contains("://") {
        source.find(['?', '#']).map_or(source, |end| &source[..end])
    } else {
        source
    };
    match path.rsplit_once('.') {
        Some((_, extension)) if !extension.contains(['/', '\\']) => extension,
        Some(_) | None => "",
    }
}

impl MediaContent {
    pub fn base64_data(&self) -> Option<&BexStr> {
        match self {
            MediaContent::Base64 { base64_data, .. } => Some(base64_data),
            MediaContent::Url { base64_data, .. } => base64_data.as_ref(),
        }
    }

    pub fn url(&self) -> Option<&str> {
        match self {
            MediaContent::Url { url, .. } => Some(url),
            MediaContent::Base64 { .. } => None,
        }
    }

    pub fn name(&self) -> Option<&str> {
        match self {
            MediaContent::Base64 { name, .. } => name.as_deref(),
            MediaContent::Url { .. } => None,
        }
    }
}

impl std::fmt::Display for MediaValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.read_content(|content| write!(f, "{}::{}", self.kind, content))
    }
}

impl std::fmt::Display for MediaContent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MediaContent::Url { url, base64_data } => {
                write!(f, "url({url}, loaded={})", base64_data.is_some())
            }
            MediaContent::Base64 { base64_data, .. } => {
                let len = base64_data.byte_len();
                if len <= 10 {
                    write!(f, "base64({base64_data}, len={len})")
                } else {
                    let start = &base64_data[..5];
                    let end = &base64_data[len.saturating_sub(5)..];
                    write!(f, "base64({start}...{end}, len={len})")
                }
            }
        }
    }
}

impl crate::BexRustData for MediaValue {
    fn measure(&self, meter: &mut crate::Meter) {
        self.read_content(|content| match content {
            MediaContent::Url { url, base64_data } => {
                meter.bytes(url.capacity());
                if let Some(data) = base64_data {
                    meter.string(data);
                }
            }
            MediaContent::Base64 { base64_data, name } => {
                meter.string(base64_data);
                if let Some(name) = name {
                    meter.bytes(name.capacity());
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_media_content_base64_data() {
        let base64 = MediaContent::Base64 {
            base64_data: "abc123".into(),
            name: None,
        };
        assert_eq!(base64.base64_data().map(BexStr::as_str), Some("abc123"));

        let url_no_data = MediaContent::Url {
            url: "http://example.com".to_string(),
            base64_data: None,
        };
        assert_eq!(url_no_data.base64_data(), None);

        let url_with_data = MediaContent::Url {
            url: "http://example.com".to_string(),
            base64_data: Some("xyz".into()),
        };
        assert_eq!(url_with_data.base64_data().map(BexStr::as_str), Some("xyz"));
    }

    #[test]
    fn test_media_content_url() {
        let url = MediaContent::Url {
            url: "http://example.com".to_string(),
            base64_data: None,
        };
        assert_eq!(url.url(), Some("http://example.com"));

        let base64 = MediaContent::Base64 {
            base64_data: "abc".into(),
            name: None,
        };
        assert_eq!(base64.url(), None);
    }

    #[test]
    fn from_url_constructs_arc_with_correct_kind() {
        let arc = MediaValue::from_url(
            ConcreteMediaKind::Pdf,
            "https://example/x.pdf",
            Some("application/pdf"),
        );
        assert_eq!(arc.kind, ConcreteMediaKind::Pdf);
        assert_eq!(arc.url().as_deref(), Some("https://example/x.pdf"));
        assert!(arc.name().is_none());
        assert_eq!(arc.mime_type().as_deref(), Some("application/pdf"));
    }

    #[test]
    fn from_base64_constructs_arc() {
        let arc =
            MediaValue::from_base64(ConcreteMediaKind::Audio, "Zm9v".into(), Some("audio/wav"));
        assert_eq!(arc.kind, ConcreteMediaKind::Audio);
        assert_eq!(arc.base64().as_str(), "Zm9v");
        assert!(arc.url().is_none());
        assert!(arc.name().is_none());
    }

    #[test]
    fn base64_shares_the_payload_it_was_constructed_from() {
        let payload = BexStr::from("QUJD".repeat(64));
        let BexStr::Flat(source) = &payload else {
            panic!("expected a heap-backed payload, got {payload:?}")
        };
        let plain = MediaValue::from_base64(ConcreteMediaKind::Image, payload.clone(), None);
        let named = MediaValue::from_file_content(
            ConcreteMediaKind::Image,
            "cat.png",
            payload.clone(),
            None,
        );
        for read in [plain.base64(), plain.base64(), named.base64()] {
            let BexStr::Flat(shared) = &read else {
                panic!("expected a heap-backed payload, got {read:?}")
            };
            assert!(Arc::ptr_eq(source, shared));
        }
        assert_eq!(plain.base64().content_hash(), payload.content_hash());
    }

    #[test]
    fn base64_is_empty_without_a_payload() {
        let media =
            MediaValue::from_url(ConcreteMediaKind::Image, "https://example.test/x.png", None);
        assert!(media.base64().is_empty());
        media.read_content(|content| assert_eq!(content.base64_data(), None));
    }

    #[test]
    fn content_read_from_a_file_is_named_by_its_base_name() {
        let media = MediaValue::from_file_content(
            ConcreteMediaKind::Pdf,
            "/reports/Q3.PDF",
            "JVBERi0xLjc=".into(),
            None,
        );
        assert_eq!(media.base64().as_str(), "JVBERi0xLjc=");
        assert_eq!(media.name().as_deref(), Some("Q3.PDF"));
        assert_eq!(media.url(), None);
        assert_eq!(media.mime_type().as_deref(), Some("application/pdf"));
        let given = MediaValue::from_file_content(
            ConcreteMediaKind::Image,
            "/tmp/photo.jpg",
            "abc".into(),
            Some("image/x-custom"),
        );
        assert_eq!(given.mime_type().as_deref(), Some("image/x-custom"));
        assert_eq!(given.name().as_deref(), Some("photo.jpg"));
        let nested = MediaValue::from_file_content(
            ConcreteMediaKind::Pdf,
            "/scans.png/q3.pdf",
            "abc".into(),
            None,
        );
        assert_eq!(nested.mime_type().as_deref(), Some("application/pdf"));
        assert_eq!(nested.name().as_deref(), Some("q3.pdf"));
        assert_eq!(
            MediaValue::from_url(ConcreteMediaKind::Image, "https://example.test/a.png", None)
                .name(),
            None
        );
        assert_eq!(
            MediaValue::from_base64(ConcreteMediaKind::Image, "abc".into(), None).name(),
            None
        );
    }

    #[test]
    fn a_mime_type_goes_by_the_extension_then_by_the_kind() {
        for (source, kind, expected) in [
            ("photo.JPG", ConcreteMediaKind::Image, "image/jpeg"),
            ("photo.jpeg", ConcreteMediaKind::Image, "image/jpeg"),
            ("a.webp", ConcreteMediaKind::Image, "image/webp"),
            ("a.gif", ConcreteMediaKind::Image, "image/gif"),
            ("a.svg", ConcreteMediaKind::Image, "image/svg+xml"),
            ("a.wav", ConcreteMediaKind::Audio, "audio/wav"),
            ("a.mp3", ConcreteMediaKind::Audio, "audio/mpeg"),
            ("a.flac", ConcreteMediaKind::Audio, "audio/flac"),
            ("a.ogg", ConcreteMediaKind::Audio, "audio/ogg"),
            ("a.webm", ConcreteMediaKind::Audio, "audio/webm"),
            ("a.webm", ConcreteMediaKind::Video, "video/webm"),
            ("a.mov", ConcreteMediaKind::Video, "video/quicktime"),
            ("a.mp4", ConcreteMediaKind::Audio, "audio/mp4"),
            ("a.mp4", ConcreteMediaKind::Video, "video/mp4"),
            ("a.avi", ConcreteMediaKind::Video, "video/x-msvideo"),
            ("a.mkv", ConcreteMediaKind::Audio, "audio/x-matroska"),
            ("a.mkv", ConcreteMediaKind::Video, "video/x-matroska"),
            ("a.pdf", ConcreteMediaKind::Pdf, "application/pdf"),
            ("a.pdf", ConcreteMediaKind::Image, "application/pdf"),
            ("photo.png.pdf", ConcreteMediaKind::Pdf, "application/pdf"),
            (
                "/scans.png/report.pdf",
                ConcreteMediaKind::Pdf,
                "application/pdf",
            ),
            (
                "/scans.png/report",
                ConcreteMediaKind::Pdf,
                "application/pdf",
            ),
            (
                "C:\\scans.png\\report",
                ConcreteMediaKind::Audio,
                "audio/mpeg",
            ),
            ("photo.avif", ConcreteMediaKind::Image, "image/png"),
            ("a.pngx", ConcreteMediaKind::Audio, "audio/mpeg"),
            (
                "https://example.test/a.gif?as=.png#x.jpg",
                ConcreteMediaKind::Image,
                "image/gif",
            ),
            (
                "https://example.test/a?as=.png",
                ConcreteMediaKind::Video,
                "video/mp4",
            ),
            ("what?.pdf", ConcreteMediaKind::Image, "application/pdf"),
            ("a#1.gif", ConcreteMediaKind::Image, "image/gif"),
            ("", ConcreteMediaKind::Image, "image/png"),
            ("notes.txt", ConcreteMediaKind::Audio, "audio/mpeg"),
            ("clip", ConcreteMediaKind::Video, "video/mp4"),
            ("scan", ConcreteMediaKind::Pdf, "application/pdf"),
        ] {
            assert_eq!(mime_for(source, kind), expected, "{source} as {kind}");
        }
    }
}
