function _header(headers: map<string, string>, lower: string, canonical: string) -> string? {
    headers.get(lower) ?? headers.get(canonical)
}

function _int_header(headers: map<string, string>, lower: string, canonical: string) -> int? {
    if let raw: string = _header(headers, lower, canonical) {
        let parsed: int? = baml.Int.parse(raw.trim()) catch (e) {
            baml.errors.ParseError => null,
        };
        if let value: int = parsed {
            if (value >= 0) {
                return value;
            }
        }
    }
    null
}

function _retry_after_ms(headers: map<string, string>?) -> int? {
    if let h: map<string, string> = headers {
        if let ms: int = _int_header(h, "retry-after-ms", "Retry-After-Ms") {
            return ms;
        }
        if let seconds: int = _int_header(h, "retry-after", "Retry-After") {
            return seconds * 1000;
        }
    }
    null
}
