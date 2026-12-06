/// Content a model can see or hear: an image, audio clip, video clip, PDF, or
/// any class of yours that holds the same fields.
///
/// A value holds any non-empty subset of a URL, raw bytes and base64 text. A
/// form it lacks is built from one it has the first time it is asked for, and
/// kept: `bytes()` and `base64()` each compute at most once. The MIME type tells
/// the modality (`image/...`, `audio/...`, `video/...`, `application/pdf`).
///
/// Implement it in the class body; the class declares the five fields.
interface Media requires reflect.AnyClass {
    /// The URL the content lives at, if it has one.
    _url: string?,
    /// The raw content, once known.
    _bytes: uint8array?,
    /// The content as base64 text, once known.
    _base64: string?,
    /// The MIME type, if known.
    _mime_type: string?,
    /// The base name of the file the content was read from, if any.
    _name: string?,

    /// Returns the raw content: the held bytes, else the base64 text decoded,
    /// else the content fetched from the URL. The content is kept, and each
    /// call returns its own copy.
    ///
    /// # Throws
    ///
    /// - `Io` if the URL cannot be fetched or answers with an error status.
    /// - `Timeout` if fetching the URL takes longer than 30 seconds.
    /// - `InvalidArgument` if the base64 text is invalid, or the value holds
    ///   no content at all.
    function bytes(self) -> uint8array
        throws root.errors.Io | root.errors.Timeout | root.errors.InvalidArgument
    {
        let kept = root.sync.atomic(
            self,
            () -> uint8array
                throws root.errors.Io | root.errors.Timeout | root.errors.InvalidArgument
            {
                if let held: uint8array = self._bytes {
                    return held;
                }
                let made = if let text: string = self._base64 {
                    uint8array.from_base64(text)
                } else {
                    _fetch(self._url)
                };
                self._bytes = made;
                made
            },
        );
        // The kept array stays the value's own.
        kept.slice(0, kept.length())
    }

    /// Returns the content as base64 text: the held text, else `bytes()`
    /// encoded. The result is kept.
    ///
    /// # Throws
    ///
    /// As `bytes()`.
    function base64(self) -> string
        throws root.errors.Io | root.errors.Timeout | root.errors.InvalidArgument
    {
        root.sync.atomic(
            self,
            () -> string throws root.errors.Io | root.errors.Timeout | root.errors.InvalidArgument {
                if let held: string = self._base64 {
                    return held;
                }
                let made = self.bytes().to_base64();
                self._base64 = made;
                made
            },
        )
    }

    /// Fetches the content from the URL again, keeps it as the bytes, and drops
    /// the base64 text built from the old content.
    ///
    /// # Throws
    ///
    /// - `Io` if the URL cannot be fetched or answers with an error status.
    /// - `Timeout` if fetching takes longer than 30 seconds.
    /// - `InvalidArgument` if the value has no URL.
    function refresh(self) -> void
        throws root.errors.Io | root.errors.Timeout | root.errors.InvalidArgument
    {
        let fresh = _fetch(self._url);
        root.sync.atomic(self, () -> void throws never {
            self._bytes = fresh;
            self._base64 = null;
        })
    }

    /// Returns the URL, or `null` if the value was not built from one.
    function url(self) -> string? throws never {
        self._url
    }

    /// Returns the MIME type, or `null` if not set.
    function mime_type(self) -> string? throws never {
        self._mime_type
    }

    /// Returns the name, or `null` if it has none. A value built from a file is
    /// named by the file's base name.
    function name(self) -> string? throws never {
        self._name
    }

    /// Returns the MIME type the content has: the one set, else the one its URL
    /// or name implies by its extension, else `application/octet-stream`. The
    /// media classes fall back to their own default (`image/png` for an image).
    function effective_mime_type(self) -> string throws never {
        self._mime_type ?? mime_for(self._url ?? self._name ?? "", "application/octet-stream")
    }
}

/// The content at `url`. A `data:` URL is decoded in place; any other URL is
/// fetched with a 30 second deadline.
function _fetch(url: string?) -> uint8array
    throws root.errors.Io | root.errors.Timeout | root.errors.InvalidArgument
{
    let source = url
        ?? throw root.errors.InvalidArgument {
            message: "media holds no URL, bytes or base64 content",
        };
    if (source.starts_with("data:")) {
        if let marker: int = source.index_of(";base64,") {
            return uint8array.from_base64(source.slice(marker + 8, source.length()));
        }
        throw root.errors.InvalidArgument {
            message: "a data: URL with no ;base64, marker has no payload to read",
        };
    }
    let response = root.http.fetch(source, timeout = root.time.Duration.from_seconds(30));
    if (!response.ok()) {
        throw root.errors.Io {
            message: `media URL ${source} returned HTTP ${response.status_code}`,
        };
    }
    response.bytes()
}

/// The MIME type that `source`, a file name or URL, implies by its extension,
/// or `fallback` when the extension says nothing. A URL's query and fragment
/// are not part of its extension. Containers that hold audio or video (webm,
/// mp4, mkv) go by `fallback`: audio when it is an `audio/` type.
///
/// Host media constructors run without the engine and keep a copy of this
/// table, `mime_for` in `crates/bex_vm_types/src/media.rs`; change both.
function mime_for(source: string, fallback: string) -> string throws never {
    let path = source;
    if (source.includes("://")) {
        if let query: int = path.index_of("?") {
            path = path.slice(0, query);
        }
        if let fragment: int = path.index_of("#") {
            path = path.slice(0, fragment);
        }
    }
    let extension = if let dot: int = path.last_index_of(".") {
        path.slice(dot + 1, path.length())
    } else {
        ""
    };
    if (extension.includes("/") || extension.includes("\\")) {
        return fallback;
    }
    let audio = fallback.starts_with("audio/");
    match (extension.to_lower_case()) {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "ogg" => "audio/ogg",
        "webm" => {
            if (audio) {
                "audio/webm"
            } else {
                "video/webm"
            }
        },
        "mov" => "video/quicktime",
        // Bedrock expects audio/mp4 for m4a-style input.
        "mp4" => {
            if (audio) {
                "audio/mp4"
            } else {
                "video/mp4"
            }
        },
        "avi" => "video/x-msvideo",
        "mkv" => {
            if (audio) {
                "audio/x-matroska"
            } else {
                "video/x-matroska"
            }
        },
        "pdf" => "application/pdf",
        _ => fallback,
    }
}

/// The last segment of `path`, or `null` when it has none.
function _file_name(path: string) -> string? throws never {
    let trimmed = path;
    while (trimmed.length() > 1 && trimmed.ends_with("/")) {
        trimmed = trimmed.slice(0, trimmed.length() - 1);
    }
    let base = if let slash: int = trimmed.last_index_of("/") {
        trimmed.slice(slash + 1, trimmed.length())
    } else {
        trimmed
    };
    if (base == "" || base == "/" || base == "..") {
        return null;
    }
    base
}

/// The MIME types are equal, and either both have a URL and the URLs are
/// equal, or neither has a URL and the content is equal. Nothing is fetched;
/// the name is not compared.
function _same(a: Media, b: Media) -> bool throws never {
    if (a._mime_type != b._mime_type) {
        return false;
    }
    if let a_url: string = a._url {
        if let b_url: string = b._url {
            return a_url == b_url;
        }
        return false;
    }
    if (b._url != null) {
        return false;
    }
    let a_bytes = _held_bytes(a);
    if (a_bytes == null && _held_bytes(b) == null) {
        // Neither decodes: base64 text that is not valid is compared as text.
        return a._base64 == b._base64;
    }
    a_bytes == _held_bytes(b)
}

/// Hashes what `_same` compares: the URL if there is one, else the content.
function _hash(m: Media, state: root.hash.Hasher) -> void throws never {
    if let url: string = m._url {
        state.write(url.to_utf8());
        return;
    }
    if let content: uint8array = _held_bytes(m) {
        state.write(content);
    } else if let text: string = m._base64 {
        state.write(text.to_utf8());
    }
}

/// The content without fetching: the held bytes, else the base64 text decoded.
/// `null` when neither is held or the text is not valid base64.
function _held_bytes(m: Media) -> uint8array? throws never {
    if let held: uint8array = m._bytes {
        return held;
    }
    if let text: string = m._base64 {
        return uint8array.from_base64(text) catch_all (_) {
            _ => null,
        };
    }
    null
}

/// The JSON form of `m`, a media value of `kind` (`image`, `audio`, `video` or
/// `pdf`): `{"kind", "source", "value", "mime"}`, and `"name"` when it has one.
/// `source` is `url` when it has a URL, whose text is `value`; else `base64`,
/// with the content as base64 text (empty when it holds none).
function _to_json(m: Media, kind: string) -> root.json.json throws never {
    let out: map<string, root.json.json> = map {};
    out["kind"] = kind;
    if let url: string = m._url {
        out["source"] = "url";
        out["value"] = url;
    } else {
        out["source"] = "base64";
        out["value"] = if let text: string = m._base64 {
            text
        } else if let bytes: uint8array = m._bytes {
            bytes.to_base64()
        } else {
            ""
        };
    }
    out["mime"] = m._mime_type;
    if let name: string = m._name {
        out["name"] = name;
    }
    out
}

/// What a JSON media object of `kind` holds. `name` is kept only for base64
/// content: a URL is not a file.
class _Envelope {
    url: string?,
    base64: string?,
    mime: string?,
    name: string?,
}

/// Reads the JSON form `_to_json` writes, for a value of `kind`. `inline` is
/// another spelling of the `base64` source; a `file` source is refused, since
/// reading a path out of data would let any JSON name a file to read. A key
/// that is not a string reads as absent.
function _from_json(j: root.json.json, kind: string) -> _Envelope throws root.json.DecodeError {
    let object = match (j) {
        let object: map<string, root.json.json> => object,
        _ => {
            throw root.json.DecodeError {
                message: "expected tagged media object {kind, source, value, mime}",
                path: "",
            };
        },
    };
    let text = (key: string) -> string? throws never {
        if let value: string = object.get(key) {
            return value;
        }
        null
    };
    let tagged = text("kind")
        ?? throw root.json.DecodeError {
            message: "media object missing `kind`",
            path: "",
        };
    if (tagged != kind) {
        throw root.json.DecodeError {
            message: "media kind mismatch: expected `" + kind + "`, got `" + tagged + "`",
            path: "",
        };
    }
    let source = text("source")
        ?? throw root.json.DecodeError {
            message: "media object missing `source`",
            path: "",
        };
    let value = text("value")
        ?? throw root.json.DecodeError {
            message: "media object missing `value`",
            path: "",
        };
    let mime = text("mime");
    match (source) {
        "url" => _Envelope {
            url: value,
            base64: null,
            mime: mime,
            name: null,
        },
        "base64" | "inline" => _Envelope {
            url: null,
            base64: value,
            mime: mime,
            name: text("name"),
        },
        "file" => {
            throw root.json.DecodeError {
                message: "media source `file` is not supported: a file is read when the value is built (use `from_file`), so JSON carries its content as `base64`",
                path: "",
            };
        },
        _ => {
            throw root.json.DecodeError {
                message: "unknown media source `" + source + "` (expected url|base64)",
                path: "",
            };
        },
    }
}

/// A PDF document value.
///
/// Backed by a URL or by base64-encoded content. A file is read when the
/// value is built from it: the value holds its content, never its path.
class Pdf {
    _url: string?,
    _bytes: uint8array?,
    _base64: string?,
    _mime_type: string?,
    _name: string?,

    implements Media {
        function effective_mime_type(self) -> string throws never {
            self._mime_type ?? Pdf.infer_mime_type(self._url ?? self._name ?? "")
        }
    }

    implements root.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            _same(self, other)
        }
    }

    implements root.Hash {
        function hash(self, state: root.hash.Hasher) -> void throws never {
            _hash(self, state)
        }
    }

    implements root.ToJson {
        function to_json(self) -> root.json.json throws never {
            _to_json(self, "pdf")
        }
    }

    implements root.FromJson {
        function from_json(j: root.json.json) -> Self throws root.json.DecodeError {
            let read = _from_json(j, "pdf");
            if let name: string = read.name {
                return Pdf.from_file_content(name, read.base64 ?? "", read.mime);
            }
            Pdf {
                _url: read.url,
                _bytes: null,
                _base64: read.base64,
                _mime_type: read.mime,
                _name: null,
            }
        }
    }

    /// Creates a `Pdf` value that refers to `url`; nothing is fetched until
    /// the content is asked for. The MIME type defaults to `application/pdf`.
    function from_url(url: string, mime_type: string?) -> pdf throws never {
        Pdf {
            _url: url,
            _bytes: null,
            _base64: null,
            _mime_type: mime_type ?? "application/pdf",
            _name: null,
        }
    }

    /// Creates a `Pdf` value from base64-encoded content. The text is not
    /// checked until the bytes are asked for.
    function from_base64(base64: string, mime_type: string?) -> pdf throws never {
        Pdf {
            _url: null,
            _bytes: null,
            _base64: base64,
            _mime_type: mime_type,
            _name: null,
        }
    }

    /// Creates a `Pdf` value from raw content.
    function from_bytes(bytes: uint8array, mime_type: string?) -> pdf throws never {
        Pdf {
            _url: null,
            _bytes: bytes.slice(0, bytes.length()),
            _base64: null,
            _mime_type: mime_type,
            _name: null,
        }
    }

    /// Creates a `Pdf` value from the content of a local file, which is
    /// read now. The value is named by the file's base name. Optionally
    /// specify `mime_type`; otherwise it is inferred from the file's name.
    ///
    /// # Throws
    ///
    /// - `Io` if the file cannot be opened or read.
    /// - `InvalidArgument` only as `baml.fs.open` declares it: a path that
    ///   cannot be opened is `Io`.
    function from_file(file: string, mime_type: string?) -> pdf
        throws root.errors.Io | root.errors.InvalidArgument
    {
        let handle = root.fs.open(file, "r");
        defer { handle.close() }
        let base = _file_name(file);
        Pdf {
            _url: null,
            _bytes: handle.bytes(),
            _base64: null,
            _mime_type: mime_type ?? Pdf.infer_mime_type(base ?? ""),
            _name: base,
        }
    }

    /// Creates a `Pdf` value from base64-encoded content that was read
    /// from `file`. The value is named by the file's base name. Optionally
    /// specify `mime_type`; otherwise it is inferred from the file's name.
    function from_file_content(file: string, base64: string, mime_type: string?) -> pdf
        throws never
    {
        let base = _file_name(file);
        Pdf {
            _url: null,
            _bytes: null,
            _base64: base64,
            _mime_type: mime_type ?? Pdf.infer_mime_type(base ?? ""),
            _name: base,
        }
    }

    /// Returns the MIME type that `source`, a file name or URL, implies for
    /// a PDF: by its extension, or `application/pdf` when the extension says
    /// nothing. A URL's query and fragment are not part of its extension.
    function infer_mime_type(source: string) -> string throws never {
        mime_for(source, "application/pdf")
    }
}

/// An audio clip value.
///
/// Backed by a URL or by base64-encoded content. A file is read when the
/// value is built from it: the value holds its content, never its path.
class Audio {
    _url: string?,
    _bytes: uint8array?,
    _base64: string?,
    _mime_type: string?,
    _name: string?,

    implements Media {
        function effective_mime_type(self) -> string throws never {
            self._mime_type ?? Audio.infer_mime_type(self._url ?? self._name ?? "")
        }
    }

    implements root.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            _same(self, other)
        }
    }

    implements root.Hash {
        function hash(self, state: root.hash.Hasher) -> void throws never {
            _hash(self, state)
        }
    }

    implements root.ToJson {
        function to_json(self) -> root.json.json throws never {
            _to_json(self, "audio")
        }
    }

    implements root.FromJson {
        function from_json(j: root.json.json) -> Self throws root.json.DecodeError {
            let read = _from_json(j, "audio");
            if let name: string = read.name {
                return Audio.from_file_content(name, read.base64 ?? "", read.mime);
            }
            Audio {
                _url: read.url,
                _bytes: null,
                _base64: read.base64,
                _mime_type: read.mime,
                _name: null,
            }
        }
    }

    /// Creates an `Audio` value that refers to `url`; nothing is fetched until
    /// the content is asked for.
    function from_url(url: string, mime_type: string?) -> audio throws never {
        Audio {
            _url: url,
            _bytes: null,
            _base64: null,
            _mime_type: mime_type,
            _name: null,
        }
    }

    /// Creates an `Audio` value from base64-encoded content. The text is not
    /// checked until the bytes are asked for.
    function from_base64(base64: string, mime_type: string?) -> audio throws never {
        Audio {
            _url: null,
            _bytes: null,
            _base64: base64,
            _mime_type: mime_type,
            _name: null,
        }
    }

    /// Creates an `Audio` value from raw content.
    function from_bytes(bytes: uint8array, mime_type: string?) -> audio throws never {
        Audio {
            _url: null,
            _bytes: bytes.slice(0, bytes.length()),
            _base64: null,
            _mime_type: mime_type,
            _name: null,
        }
    }

    /// Creates an `Audio` value from the content of a local file, which is
    /// read now. The value is named by the file's base name. Optionally
    /// specify `mime_type`; otherwise it is inferred from the file's name.
    ///
    /// # Throws
    ///
    /// - `Io` if the file cannot be opened or read.
    /// - `InvalidArgument` only as `baml.fs.open` declares it: a path that
    ///   cannot be opened is `Io`.
    function from_file(file: string, mime_type: string?) -> audio
        throws root.errors.Io | root.errors.InvalidArgument
    {
        let handle = root.fs.open(file, "r");
        defer { handle.close() }
        let base = _file_name(file);
        Audio {
            _url: null,
            _bytes: handle.bytes(),
            _base64: null,
            _mime_type: mime_type ?? Audio.infer_mime_type(base ?? ""),
            _name: base,
        }
    }

    /// Creates an `Audio` value from base64-encoded content that was read
    /// from `file`. The value is named by the file's base name. Optionally
    /// specify `mime_type`; otherwise it is inferred from the file's name.
    function from_file_content(file: string, base64: string, mime_type: string?) -> audio
        throws never
    {
        let base = _file_name(file);
        Audio {
            _url: null,
            _bytes: null,
            _base64: base64,
            _mime_type: mime_type ?? Audio.infer_mime_type(base ?? ""),
            _name: base,
        }
    }

    /// Returns the MIME type that `source`, a file name or URL, implies for
    /// an audio clip: by its extension, or `audio/mpeg` when the extension says
    /// nothing. A URL's query and fragment are not part of its extension.
    function infer_mime_type(source: string) -> string throws never {
        mime_for(source, "audio/mpeg")
    }
}

/// A video clip value.
///
/// Backed by a URL or by base64-encoded content. A file is read when the
/// value is built from it: the value holds its content, never its path.
class Video {
    _url: string?,
    _bytes: uint8array?,
    _base64: string?,
    _mime_type: string?,
    _name: string?,

    implements Media {
        function effective_mime_type(self) -> string throws never {
            self._mime_type ?? Video.infer_mime_type(self._url ?? self._name ?? "")
        }
    }

    implements root.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            _same(self, other)
        }
    }

    implements root.Hash {
        function hash(self, state: root.hash.Hasher) -> void throws never {
            _hash(self, state)
        }
    }

    implements root.ToJson {
        function to_json(self) -> root.json.json throws never {
            _to_json(self, "video")
        }
    }

    implements root.FromJson {
        function from_json(j: root.json.json) -> Self throws root.json.DecodeError {
            let read = _from_json(j, "video");
            if let name: string = read.name {
                return Video.from_file_content(name, read.base64 ?? "", read.mime);
            }
            Video {
                _url: read.url,
                _bytes: null,
                _base64: read.base64,
                _mime_type: read.mime,
                _name: null,
            }
        }
    }

    /// Creates a `Video` value that refers to `url`; nothing is fetched until
    /// the content is asked for.
    function from_url(url: string, mime_type: string?) -> video throws never {
        Video {
            _url: url,
            _bytes: null,
            _base64: null,
            _mime_type: mime_type,
            _name: null,
        }
    }

    /// Creates a `Video` value from base64-encoded content. The text is not
    /// checked until the bytes are asked for.
    function from_base64(base64: string, mime_type: string?) -> video throws never {
        Video {
            _url: null,
            _bytes: null,
            _base64: base64,
            _mime_type: mime_type,
            _name: null,
        }
    }

    /// Creates a `Video` value from raw content.
    function from_bytes(bytes: uint8array, mime_type: string?) -> video throws never {
        Video {
            _url: null,
            _bytes: bytes.slice(0, bytes.length()),
            _base64: null,
            _mime_type: mime_type,
            _name: null,
        }
    }

    /// Creates a `Video` value from the content of a local file, which is
    /// read now. The value is named by the file's base name. Optionally
    /// specify `mime_type`; otherwise it is inferred from the file's name.
    ///
    /// # Throws
    ///
    /// - `Io` if the file cannot be opened or read.
    /// - `InvalidArgument` only as `baml.fs.open` declares it: a path that
    ///   cannot be opened is `Io`.
    function from_file(file: string, mime_type: string?) -> video
        throws root.errors.Io | root.errors.InvalidArgument
    {
        let handle = root.fs.open(file, "r");
        defer { handle.close() }
        let base = _file_name(file);
        Video {
            _url: null,
            _bytes: handle.bytes(),
            _base64: null,
            _mime_type: mime_type ?? Video.infer_mime_type(base ?? ""),
            _name: base,
        }
    }

    /// Creates a `Video` value from base64-encoded content that was read
    /// from `file`. The value is named by the file's base name. Optionally
    /// specify `mime_type`; otherwise it is inferred from the file's name.
    function from_file_content(file: string, base64: string, mime_type: string?) -> video
        throws never
    {
        let base = _file_name(file);
        Video {
            _url: null,
            _bytes: null,
            _base64: base64,
            _mime_type: mime_type ?? Video.infer_mime_type(base ?? ""),
            _name: base,
        }
    }

    /// Returns the MIME type that `source`, a file name or URL, implies for
    /// a video clip: by its extension, or `video/mp4` when the extension says
    /// nothing. A URL's query and fragment are not part of its extension.
    function infer_mime_type(source: string) -> string throws never {
        mime_for(source, "video/mp4")
    }
}

/// An image value.
///
/// Backed by a URL or by base64-encoded content. A file is read when the
/// value is built from it: the value holds its content, never its path.
class Image {
    _url: string?,
    _bytes: uint8array?,
    _base64: string?,
    _mime_type: string?,
    _name: string?,

    implements Media {
        function effective_mime_type(self) -> string throws never {
            self._mime_type ?? Image.infer_mime_type(self._url ?? self._name ?? "")
        }
    }

    implements root.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            _same(self, other)
        }
    }

    implements root.Hash {
        function hash(self, state: root.hash.Hasher) -> void throws never {
            _hash(self, state)
        }
    }

    implements root.ToJson {
        function to_json(self) -> root.json.json throws never {
            _to_json(self, "image")
        }
    }

    implements root.FromJson {
        function from_json(j: root.json.json) -> Self throws root.json.DecodeError {
            let read = _from_json(j, "image");
            if let name: string = read.name {
                return Image.from_file_content(name, read.base64 ?? "", read.mime);
            }
            Image {
                _url: read.url,
                _bytes: null,
                _base64: read.base64,
                _mime_type: read.mime,
                _name: null,
            }
        }
    }

    /// Creates an `Image` value that refers to `url`; nothing is fetched until
    /// the content is asked for.
    function from_url(url: string, mime_type: string?) -> image throws never {
        Image {
            _url: url,
            _bytes: null,
            _base64: null,
            _mime_type: mime_type,
            _name: null,
        }
    }

    /// Creates an `Image` value from base64-encoded content. The text is not
    /// checked until the bytes are asked for.
    function from_base64(base64: string, mime_type: string?) -> image throws never {
        Image {
            _url: null,
            _bytes: null,
            _base64: base64,
            _mime_type: mime_type,
            _name: null,
        }
    }

    /// Creates an `Image` value from raw content.
    function from_bytes(bytes: uint8array, mime_type: string?) -> image throws never {
        Image {
            _url: null,
            _bytes: bytes.slice(0, bytes.length()),
            _base64: null,
            _mime_type: mime_type,
            _name: null,
        }
    }

    /// Creates an `Image` value from the content of a local file, which is
    /// read now. The value is named by the file's base name. Optionally
    /// specify `mime_type`; otherwise it is inferred from the file's name.
    ///
    /// # Throws
    ///
    /// - `Io` if the file cannot be opened or read.
    /// - `InvalidArgument` only as `baml.fs.open` declares it: a path that
    ///   cannot be opened is `Io`.
    function from_file(file: string, mime_type: string?) -> image
        throws root.errors.Io | root.errors.InvalidArgument
    {
        let handle = root.fs.open(file, "r");
        defer { handle.close() }
        let base = _file_name(file);
        Image {
            _url: null,
            _bytes: handle.bytes(),
            _base64: null,
            _mime_type: mime_type ?? Image.infer_mime_type(base ?? ""),
            _name: base,
        }
    }

    /// Creates an `Image` value from base64-encoded content that was read
    /// from `file`. The value is named by the file's base name. Optionally
    /// specify `mime_type`; otherwise it is inferred from the file's name.
    function from_file_content(file: string, base64: string, mime_type: string?) -> image
        throws never
    {
        let base = _file_name(file);
        Image {
            _url: null,
            _bytes: null,
            _base64: base64,
            _mime_type: mime_type ?? Image.infer_mime_type(base ?? ""),
            _name: base,
        }
    }

    /// Returns the MIME type that `source`, a file name or URL, implies for
    /// an image: by its extension, or `image/png` when the extension says
    /// nothing. A URL's query and fragment are not part of its extension.
    function infer_mime_type(source: string) -> string throws never {
        mime_for(source, "image/png")
    }
}
