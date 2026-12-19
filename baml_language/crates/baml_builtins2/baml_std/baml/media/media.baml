interface Media requires reflect.AnyClass {
    _url: string?,
    _bytes: uint8array?,
    _base64: string?,
    _mime_type: string?,
    _name: string?,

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
        kept.slice(0, kept.length())
    }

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

    function refresh(self) -> void
        throws root.errors.Io | root.errors.Timeout | root.errors.InvalidArgument
    {
        let fresh = _fetch(self._url);
        root.sync.atomic(self, () -> void throws never {
            self._bytes = fresh;
            self._base64 = null;
        })
    }

    function url(self) -> string? throws never {
        self._url
    }

    function mime_type(self) -> string? throws never {
        self._mime_type
    }

    function name(self) -> string? throws never {
        self._name
    }

    function effective_mime_type(self) -> string throws never {
        self._mime_type ?? mime_for(self._url ?? self._name ?? "", "application/octet-stream")
    }
}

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
        return a._base64 == b._base64;
    }
    a_bytes == _held_bytes(b)
}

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

class _Envelope {
    url: string?,
    base64: string?,
    mime: string?,
    name: string?,
}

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

    function from_url(url: string, mime_type: string?) -> pdf throws never {
        Pdf {
            _url: url,
            _bytes: null,
            _base64: null,
            _mime_type: mime_type ?? "application/pdf",
            _name: null,
        }
    }

    function from_base64(base64: string, mime_type: string?) -> pdf throws never {
        Pdf {
            _url: null,
            _bytes: null,
            _base64: base64,
            _mime_type: mime_type,
            _name: null,
        }
    }

    function from_bytes(bytes: uint8array, mime_type: string?) -> pdf throws never {
        Pdf {
            _url: null,
            _bytes: bytes.slice(0, bytes.length()),
            _base64: null,
            _mime_type: mime_type,
            _name: null,
        }
    }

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

    function infer_mime_type(source: string) -> string throws never {
        mime_for(source, "application/pdf")
    }
}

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

    function from_url(url: string, mime_type: string?) -> audio throws never {
        Audio {
            _url: url,
            _bytes: null,
            _base64: null,
            _mime_type: mime_type,
            _name: null,
        }
    }

    function from_base64(base64: string, mime_type: string?) -> audio throws never {
        Audio {
            _url: null,
            _bytes: null,
            _base64: base64,
            _mime_type: mime_type,
            _name: null,
        }
    }

    function from_bytes(bytes: uint8array, mime_type: string?) -> audio throws never {
        Audio {
            _url: null,
            _bytes: bytes.slice(0, bytes.length()),
            _base64: null,
            _mime_type: mime_type,
            _name: null,
        }
    }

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

    function infer_mime_type(source: string) -> string throws never {
        mime_for(source, "audio/mpeg")
    }
}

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

    function from_url(url: string, mime_type: string?) -> video throws never {
        Video {
            _url: url,
            _bytes: null,
            _base64: null,
            _mime_type: mime_type,
            _name: null,
        }
    }

    function from_base64(base64: string, mime_type: string?) -> video throws never {
        Video {
            _url: null,
            _bytes: null,
            _base64: base64,
            _mime_type: mime_type,
            _name: null,
        }
    }

    function from_bytes(bytes: uint8array, mime_type: string?) -> video throws never {
        Video {
            _url: null,
            _bytes: bytes.slice(0, bytes.length()),
            _base64: null,
            _mime_type: mime_type,
            _name: null,
        }
    }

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

    function infer_mime_type(source: string) -> string throws never {
        mime_for(source, "video/mp4")
    }
}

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

    function from_url(url: string, mime_type: string?) -> image throws never {
        Image {
            _url: url,
            _bytes: null,
            _base64: null,
            _mime_type: mime_type,
            _name: null,
        }
    }

    function from_base64(base64: string, mime_type: string?) -> image throws never {
        Image {
            _url: null,
            _bytes: null,
            _base64: base64,
            _mime_type: mime_type,
            _name: null,
        }
    }

    function from_bytes(bytes: uint8array, mime_type: string?) -> image throws never {
        Image {
            _url: null,
            _bytes: bytes.slice(0, bytes.length()),
            _base64: null,
            _mime_type: mime_type,
            _name: null,
        }
    }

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

    function infer_mime_type(source: string) -> string throws never {
        mime_for(source, "image/png")
    }
}
