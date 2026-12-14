#![allow(non_snake_case, non_camel_case_types)]

pub mod bindings;
#[cfg(not(test))]
mod glue;

#[cfg(test)]
mod test_backing {
    impl ::baml_native_rt::RustClassBacking for crate::url::Origin {
        type Marker = crate::bindings::url::Origin::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::url::Url {
        type Marker = crate::bindings::url::Url::Instance;
    }
}

use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

use baml_native_rt::Array;

use crate::bindings::{
    Any, Gc, GcThrow, Panic, Ref, Root, Str,
    ops::Ordering,
    url::{Domain, Error, ErrorKind, Ipv4, Ipv6},
};

pub struct Natives;

/// RFC 3986 unreserved characters (`A-Za-z0-9-._~`) are left unescaped; every
/// other byte is percent-encoded as uppercase `%XX`.
const RFC3986_UNRESERVED_ENCODE_SET: &percent_encoding::AsciiSet =
    &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'.')
        .remove(b'_')
        .remove(b'~');

static NEXT_OPAQUE_ORIGIN_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum OriginInner {
    Tuple {
        scheme: String,
        host: ::url::Host<String>,
        port: u16,
    },
    Opaque(u64),
}

impl OriginInner {
    fn from_url(parsed: &::url::Url) -> Self {
        match parsed.origin() {
            ::url::Origin::Tuple(scheme, host, port) => Self::Tuple { scheme, host, port },
            ::url::Origin::Opaque(_) => {
                Self::Opaque(NEXT_OPAQUE_ORIGIN_ID.fetch_add(1, AtomicOrdering::Relaxed))
            }
        }
    }

    fn is_tuple(&self) -> bool {
        matches!(self, Self::Tuple { .. })
    }

    fn is_opaque(&self) -> bool {
        matches!(self, Self::Opaque(_))
    }

    fn scheme(&self) -> Option<String> {
        match self {
            Self::Tuple { scheme, .. } => Some(scheme.clone()),
            Self::Opaque(_) => None,
        }
    }

    fn host_str(&self) -> Option<String> {
        match self {
            Self::Tuple { host, .. } => Some(host.to_string()),
            Self::Opaque(_) => None,
        }
    }

    fn port(&self) -> Option<i64> {
        match self {
            Self::Tuple { port, .. } => Some(i64::from(*port)),
            Self::Opaque(_) => None,
        }
    }

    fn ascii_serialization(&self) -> String {
        match self {
            Self::Tuple { scheme, host, port } => {
                ::url::Origin::Tuple(scheme.clone(), host.clone(), *port).ascii_serialization()
            }
            Self::Opaque(_) => "null".to_owned(),
        }
    }

    fn hash_key(&self) -> Vec<u8> {
        match self {
            Self::Tuple { scheme, host, port } => {
                let host_s = host.to_string();
                let mut buf = Vec::with_capacity(1 + scheme.len() + 1 + host_s.len() + 1 + 2);
                buf.push(b'T');
                buf.extend_from_slice(scheme.as_bytes());
                buf.push(0);
                buf.extend_from_slice(host_s.as_bytes());
                buf.push(0);
                buf.extend_from_slice(&port.to_le_bytes());
                buf
            }
            Self::Opaque(id) => {
                let mut buf = Vec::with_capacity(9);
                buf.push(b'O');
                buf.extend_from_slice(&id.to_le_bytes());
                buf
            }
        }
    }
}

pub mod url {
    use super::OriginInner;

    pub struct Origin(pub(crate) OriginInner);

    pub struct Url(pub(crate) ::url::Url);
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct UrlErr {
    kind: ErrorKind,
    message: String,
    input: String,
}

impl UrlErr {
    fn new(kind: ErrorKind, message: impl Into<String>, input: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            input: input.into(),
        }
    }

    fn into_throw<'s>(self, gc: &mut Gc<'s>) -> GcThrow<'s, Root<'s, Error::Instance>> {
        GcThrow::Error(gc.alloc_owned(Error::Owned {
            kind: self.kind,
            message: self.message,
            input: self.input,
        }))
    }
}

fn classify_parse_error(err: ::url::ParseError) -> ErrorKind {
    match err {
        ::url::ParseError::RelativeUrlWithoutBase => ErrorKind::RelativeWithoutBase,
        ::url::ParseError::RelativeUrlWithCannotBeABaseBase
        | ::url::ParseError::SetHostOnCannotBeABaseUrl => ErrorKind::CannotBeABase,
        ::url::ParseError::EmptyHost
        | ::url::ParseError::IdnaError
        | ::url::ParseError::InvalidDomainCharacter
        | ::url::ParseError::InvalidIpv4Address
        | ::url::ParseError::InvalidIpv6Address => ErrorKind::InvalidHost,
        ::url::ParseError::InvalidPort => ErrorKind::InvalidPort,
        _ => ErrorKind::InvalidSyntax,
    }
}

fn map_parse_error(err: ::url::ParseError, input: impl Into<String>) -> UrlErr {
    UrlErr::new(classify_parse_error(err), err.to_string(), input)
}

fn parse_url_impl(input: &str, base: Option<&::url::Url>) -> Result<::url::Url, UrlErr> {
    let res = match base {
        Some(base_url) => base_url.join(input),
        None => ::url::Url::parse(input),
    };
    res.map_err(|err| map_parse_error(err, input))
}

fn parse_host_impl(input: &str) -> Result<::url::Host<String>, UrlErr> {
    ::url::Host::parse(input).map_err(|err| map_parse_error(err, input))
}

fn from_file_path_impl(path: &str) -> Result<::url::Url, UrlErr> {
    #[cfg(any(unix, windows))]
    {
        ::url::Url::from_file_path(path).map_err(|()| {
            UrlErr::new(
                ErrorKind::InvalidFilePath,
                format!("path is not an absolute file path: {path:?}"),
                path,
            )
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        Err(UrlErr::new(
            ErrorKind::Unsupported,
            "file-path conversion is not supported on this target",
            path,
        ))
    }
}

/// Returns a diagnostic-safe rendering of `parsed` with userinfo (username /
/// password), query parameters, and fragment stripped so conversion and setter
/// errors never leak credentials or tokens to logs/stderr.
///
/// For `cannot_be_a_base` (opaque) URLs, inspects at most one nested
/// hierarchical URL under `blob:` (e.g. `blob:https://user:pass@host/id` ->
/// `blob:https://host/id`) and replaces all other opaque payloads with
/// `<scheme>:<redacted>` so neither secrets nor pathological nested schemes
/// (`"a:".repeat(N)`) can leak or cause quadratic work.
fn redacted_url_for_diagnostic(parsed: &::url::Url) -> String {
    if parsed.cannot_be_a_base() {
        if parsed.scheme() == "blob"
            && let Ok(inner) = ::url::Url::parse(parsed.path())
            && !inner.cannot_be_a_base()
        {
            let mut safe_inner = inner;
            let _ = safe_inner.set_username("");
            let _ = safe_inner.set_password(None);
            safe_inner.set_query(None);
            safe_inner.set_fragment(None);
            return format!("blob:{safe_inner}");
        }
        return format!("{}:<redacted>", parsed.scheme());
    }
    let mut safe = parsed.clone();
    let _ = safe.set_username("");
    let _ = safe.set_password(None);
    safe.set_query(None);
    safe.set_fragment(None);
    safe.into()
}

fn to_file_path_impl(parsed: &::url::Url) -> Result<String, UrlErr> {
    #[cfg(any(unix, windows))]
    {
        // Enforce the documented local `file://` contract before delegating:
        // reject non-`file` schemes and non-local hosts (including Windows UNC
        // shares like `file://server/share/path`).
        let is_local_host = matches!(parsed.host_str(), None | Some("" | "localhost"));
        if parsed.scheme() != "file" || !is_local_host {
            let safe = redacted_url_for_diagnostic(parsed);
            return Err(UrlErr::new(
                ErrorKind::InvalidFilePath,
                format!("URL cannot be converted to a local file path: {safe}"),
                safe,
            ));
        }
        let path_buf = parsed.to_file_path().map_err(|()| {
            let safe = redacted_url_for_diagnostic(parsed);
            UrlErr::new(
                ErrorKind::InvalidFilePath,
                format!("URL cannot be converted to a local file path: {safe}"),
                safe,
            )
        })?;
        path_buf.into_os_string().into_string().map_err(|_| {
            let safe = redacted_url_for_diagnostic(parsed);
            UrlErr::new(
                ErrorKind::InvalidFilePath,
                format!("file path decoded from URL is not valid UTF-8: {safe}"),
                safe,
            )
        })
    }
    #[cfg(not(any(unix, windows)))]
    {
        let safe = redacted_url_for_diagnostic(parsed);
        Err(UrlErr::new(
            ErrorKind::Unsupported,
            "file-path conversion is not supported on this target",
            safe,
        ))
    }
}

fn with_scheme_impl(parsed: &::url::Url, scheme: &str) -> Result<::url::Url, UrlErr> {
    let mut cloned = parsed.clone();
    cloned.set_scheme(scheme).map_err(|()| {
        UrlErr::new(
            ErrorKind::InvalidScheme,
            format!("invalid scheme or disallowed scheme transition: {scheme:?}"),
            scheme,
        )
    })?;
    Ok(cloned)
}

fn with_username_impl(parsed: &::url::Url, username: &str) -> Result<::url::Url, UrlErr> {
    if parsed.cannot_be_a_base() {
        return Err(UrlErr::new(
            ErrorKind::CannotBeABase,
            "cannot set username on a cannot-be-a-base URL",
            username,
        ));
    }
    let mut cloned = parsed.clone();
    cloned.set_username(username).map_err(|()| {
        UrlErr::new(
            ErrorKind::InvalidSyntax,
            format!(
                "cannot set username on URL {}",
                redacted_url_for_diagnostic(parsed)
            ),
            username,
        )
    })?;
    Ok(cloned)
}

fn with_password_impl(parsed: &::url::Url, password: Option<&str>) -> Result<::url::Url, UrlErr> {
    if parsed.cannot_be_a_base() {
        return Err(UrlErr::new(
            ErrorKind::CannotBeABase,
            "cannot set password on a cannot-be-a-base URL",
            "",
        ));
    }
    let mut cloned = parsed.clone();
    cloned.set_password(password).map_err(|()| {
        UrlErr::new(
            ErrorKind::InvalidSyntax,
            format!(
                "cannot set password on URL {}",
                redacted_url_for_diagnostic(parsed)
            ),
            "",
        )
    })?;
    Ok(cloned)
}

fn with_host_impl(parsed: &::url::Url, host: Option<&str>) -> Result<::url::Url, UrlErr> {
    if parsed.cannot_be_a_base() {
        return Err(UrlErr::new(
            ErrorKind::CannotBeABase,
            "cannot set host on a cannot-be-a-base URL",
            host.unwrap_or_default(),
        ));
    }
    let is_empty_host = host.is_none_or(str::is_empty);
    if is_empty_host
        && (!parsed.username().is_empty() || parsed.password().is_some() || parsed.port().is_some())
    {
        return Err(UrlErr::new(
            ErrorKind::InvalidHost,
            "cannot clear host while URL has credentials or a port",
            host.unwrap_or_default(),
        ));
    }
    let mut cloned = parsed.clone();
    cloned
        .set_host(host)
        .map_err(|err| map_parse_error(err, host.unwrap_or_default()))?;
    Ok(cloned)
}

fn with_port_impl(parsed: &::url::Url, port: Option<i64>) -> Result<::url::Url, UrlErr> {
    let input = port.map_or_else(String::new, |p| p.to_string());
    if parsed.cannot_be_a_base() {
        return Err(UrlErr::new(
            ErrorKind::CannotBeABase,
            "cannot set port on a cannot-be-a-base URL",
            input,
        ));
    }
    let port_u16 = match port {
        Some(p) => {
            let Ok(v) = u16::try_from(p) else {
                return Err(UrlErr::new(
                    ErrorKind::InvalidPort,
                    format!("port {p} is outside the valid range 0..=65535"),
                    input,
                ));
            };
            Some(v)
        }
        None => None,
    };
    let mut cloned = parsed.clone();
    cloned.set_port(port_u16).map_err(|()| {
        UrlErr::new(
            ErrorKind::InvalidPort,
            format!(
                "cannot set port on URL {}",
                redacted_url_for_diagnostic(parsed)
            ),
            input,
        )
    })?;
    Ok(cloned)
}

fn with_path_impl(parsed: &::url::Url, path: &str) -> Result<::url::Url, UrlErr> {
    if parsed.cannot_be_a_base() {
        return Err(UrlErr::new(
            ErrorKind::CannotBeABase,
            "cannot set path on a cannot-be-a-base URL",
            path,
        ));
    }
    let mut cloned = parsed.clone();
    cloned.set_path(path);
    Ok(cloned)
}

fn with_query_pairs_impl(parsed: &::url::Url, pairs: &[(String, String)]) -> ::url::Url {
    let mut cloned = parsed.clone();
    if pairs.is_empty() {
        cloned.set_query(None);
    } else {
        cloned
            .query_pairs_mut()
            .clear()
            .extend_pairs(pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    }
    cloned
}

fn percent_encode_impl(input: &str) -> String {
    percent_encoding::utf8_percent_encode(input, RFC3986_UNRESERVED_ENCODE_SET).to_string()
}

fn percent_decode_impl(input: &str) -> String {
    percent_encoding::percent_decode_str(input)
        .decode_utf8_lossy()
        .into_owned()
}

fn percent_decode_bytes_impl(input: &str) -> Vec<u8> {
    percent_encoding::percent_decode_str(input).collect()
}

fn form_urlencode_impl(pairs: &[(String, String)]) -> String {
    let mut serializer = ::url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        serializer.append_pair(k, v);
    }
    serializer.finish()
}

fn form_urldecode_impl(input: &str) -> Vec<(String, String)> {
    ::url::form_urlencoded::parse(input.as_bytes())
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

#[allow(
    clippy::too_many_arguments,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
fn format_ipv6_segments(
    s0: i64,
    s1: i64,
    s2: i64,
    s3: i64,
    s4: i64,
    s5: i64,
    s6: i64,
    s7: i64,
) -> String {
    let addr = std::net::Ipv6Addr::new(
        s0 as u16, s1 as u16, s2 as u16, s3 as u16, s4 as u16, s5 as u16, s6 as u16, s7 as u16,
    );
    let bracketed = ::url::Host::<String>::Ipv6(addr).to_string();
    bracketed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(&bracketed)
        .to_owned()
}

fn alloc_host<'s, S: AsRef<str>>(gc: &mut Gc<'s>, host: &::url::Host<S>) -> Root<'s, Any> {
    match host {
        ::url::Host::Domain(name) => gc
            .alloc_owned(Domain::Owned {
                name: name.as_ref().to_owned(),
            })
            .into_any(),
        ::url::Host::Ipv4(addr) => {
            let [a, b, c, d] = addr.octets();
            gc.alloc_owned(Ipv4::Owned {
                octets: (i64::from(a), i64::from(b), i64::from(c), i64::from(d)),
            })
            .into_any()
        }
        ::url::Host::Ipv6(addr) => {
            let [s0, s1, s2, s3, s4, s5, s6, s7] = addr.segments();
            gc.alloc_owned(Ipv6::Owned {
                segments: (
                    i64::from(s0),
                    i64::from(s1),
                    i64::from(s2),
                    i64::from(s3),
                    i64::from(s4),
                    i64::from(s5),
                    i64::from(s6),
                    i64::from(s7),
                ),
            })
            .into_any()
        }
    }
}

impl crate::bindings::url::Rust for Natives {
    fn _parse<'s>(
        gc: &mut Gc<'s>,
        input: Root<'s, Str>,
        base: Option<Root<'s, crate::bindings::url::Url::Instance>>,
    ) -> Result<Root<'s, crate::bindings::url::Url::Instance>, GcThrow<'s, Root<'s, Error::Instance>>>
    {
        let input_str = gc.str(&input).to_owned();
        let base_url = base
            .as_ref()
            .map(|b| gc.rust_ref::<crate::url::Url>(b).0.clone());
        match parse_url_impl(&input_str, base_url.as_ref()) {
            Ok(parsed) => Ok(crate::bindings::url::Url::instance(
                gc,
                crate::url::Url(parsed),
            )),
            Err(err) => Err(err.into_throw(gc)),
        }
    }

    fn _try_parse<'s>(
        gc: &mut Gc<'s>,
        input: Root<'s, Str>,
        base: Option<Root<'s, crate::bindings::url::Url::Instance>>,
    ) -> Result<Option<Root<'s, crate::bindings::url::Url::Instance>>, Panic<'s>> {
        let input_str = gc.str(&input).to_owned();
        let base_url = base
            .as_ref()
            .map(|b| gc.rust_ref::<crate::url::Url>(b).0.clone());
        Ok(parse_url_impl(&input_str, base_url.as_ref())
            .ok()
            .map(|parsed| crate::bindings::url::Url::instance(gc, crate::url::Url(parsed))))
    }

    fn _is_valid<'s>(
        gc: &mut Gc<'s>,
        input: Root<'s, Str>,
        base: Option<Root<'s, crate::bindings::url::Url::Instance>>,
    ) -> Result<bool, Panic<'s>> {
        let input_str = gc.str(&input);
        let base_url = base.as_ref().map(|b| &gc.rust_ref::<crate::url::Url>(b).0);
        Ok(parse_url_impl(input_str, base_url).is_ok())
    }

    fn parse_host<'s>(
        gc: &mut Gc<'s>,
        input: Root<'s, Str>,
    ) -> Result<Root<'s, Any>, GcThrow<'s, Root<'s, Error::Instance>>> {
        let input_str = gc.str(&input).to_owned();
        match parse_host_impl(&input_str) {
            Ok(host) => Ok(alloc_host(gc, &host)),
            Err(err) => Err(err.into_throw(gc)),
        }
    }

    fn from_file_path<'s>(
        gc: &mut Gc<'s>,
        path: Root<'s, Str>,
    ) -> Result<Root<'s, crate::bindings::url::Url::Instance>, GcThrow<'s, Root<'s, Error::Instance>>>
    {
        let path_str = gc.str(&path).to_owned();
        match from_file_path_impl(&path_str) {
            Ok(parsed) => Ok(crate::bindings::url::Url::instance(
                gc,
                crate::url::Url(parsed),
            )),
            Err(err) => Err(err.into_throw(gc)),
        }
    }

    fn percent_encode(input: &str) -> String {
        percent_encode_impl(input)
    }

    fn percent_decode(input: &str) -> String {
        percent_decode_impl(input)
    }

    fn percent_decode_bytes(input: &str) -> Vec<u8> {
        percent_decode_bytes_impl(input)
    }

    fn form_urlencode(pairs: Vec<(String, String)>) -> String {
        form_urlencode_impl(&pairs)
    }

    fn form_urldecode(input: &str) -> Vec<(String, String)> {
        form_urldecode_impl(input)
    }

    fn _format_ipv6(
        s0: i64,
        s1: i64,
        s2: i64,
        s3: i64,
        s4: i64,
        s5: i64,
        s6: i64,
        s7: i64,
    ) -> String {
        format_ipv6_segments(s0, s1, s2, s3, s4, s5, s6, s7)
    }
}

impl crate::bindings::url::Origin::Rust for crate::url::Origin {
    fn is_tuple(&self) -> bool {
        self.0.is_tuple()
    }

    fn is_opaque(&self) -> bool {
        self.0.is_opaque()
    }

    fn scheme(&self) -> Option<String> {
        self.0.scheme()
    }

    fn host<'s>(&self, gc: &mut Gc<'s>) -> Result<Option<Root<'s, Any>>, Panic<'s>> {
        match &self.0 {
            OriginInner::Tuple { host, .. } => Ok(Some(alloc_host(gc, host))),
            OriginInner::Opaque(_) => Ok(None),
        }
    }

    fn host_str(&self) -> Option<String> {
        self.0.host_str()
    }

    fn port(&self) -> Option<i64> {
        self.0.port()
    }

    fn _to_string(&self) -> String {
        self.0.ascii_serialization()
    }

    fn _eq<'s>(
        &self,
        gc: &mut Gc<'s>,
        other: Root<'s, crate::bindings::url::Origin::Instance>,
    ) -> Result<bool, Panic<'s>> {
        let other = gc.rust_ref::<crate::url::Origin>(&other);
        Ok(self.0 == other.0)
    }

    fn _hash_key(&self) -> Vec<u8> {
        self.0.hash_key()
    }
}

impl crate::bindings::url::Url::Rust for crate::url::Url {
    fn join<'s>(
        &self,
        gc: &mut Gc<'s>,
        input: Root<'s, Str>,
    ) -> Result<Root<'s, crate::bindings::url::Url::Instance>, GcThrow<'s, Root<'s, Error::Instance>>>
    {
        let input_str = gc.str(&input).to_owned();
        match parse_url_impl(&input_str, Some(&self.0)) {
            Ok(parsed) => Ok(crate::bindings::url::Url::instance(
                gc,
                crate::url::Url(parsed),
            )),
            Err(err) => Err(err.into_throw(gc)),
        }
    }

    fn to_file_path<'s>(
        &self,
        gc: &mut Gc<'s>,
    ) -> Result<Root<'s, Str>, GcThrow<'s, Root<'s, Error::Instance>>> {
        match to_file_path_impl(&self.0) {
            Ok(path) => Ok(gc.alloc_str(&path)),
            Err(err) => Err(err.into_throw(gc)),
        }
    }

    fn scheme(&self) -> String {
        self.0.scheme().to_owned()
    }

    fn username(&self) -> String {
        self.0.username().to_owned()
    }

    fn password(&self) -> Option<String> {
        self.0.password().map(str::to_owned)
    }

    fn host<'s>(&self, gc: &mut Gc<'s>) -> Result<Option<Root<'s, Any>>, Panic<'s>> {
        Ok(self.0.host().map(|h| alloc_host(gc, &h)))
    }

    fn host_str(&self) -> Option<String> {
        self.0.host_str().map(str::to_owned)
    }

    fn domain(&self) -> Option<String> {
        self.0.domain().map(str::to_owned)
    }

    fn port(&self) -> Option<i64> {
        self.0.port().map(i64::from)
    }

    fn port_or_known_default(&self) -> Option<i64> {
        self.0.port_or_known_default().map(i64::from)
    }

    fn origin<'s>(
        &self,
        gc: &mut Gc<'s>,
    ) -> Result<Root<'s, crate::bindings::url::Origin::Instance>, Panic<'s>> {
        Ok(crate::bindings::url::Origin::instance(
            gc,
            crate::url::Origin(OriginInner::from_url(&self.0)),
        ))
    }

    fn path(&self) -> String {
        self.0.path().to_owned()
    }

    fn path_segments(&self) -> Option<Vec<String>> {
        self.0
            .path_segments()
            .map(|segs| segs.map(str::to_owned).collect())
    }

    fn query(&self) -> Option<String> {
        self.0.query().map(str::to_owned)
    }

    fn query_pairs(&self) -> Vec<(String, String)> {
        self.0
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect()
    }

    fn query_param(&self, name: &str) -> Option<String> {
        self.0
            .query_pairs()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.into_owned())
    }

    fn fragment(&self) -> Option<String> {
        self.0.fragment().map(str::to_owned)
    }

    fn cannot_be_a_base(&self) -> bool {
        self.0.cannot_be_a_base()
    }

    fn as_str(&self) -> String {
        self.0.as_str().to_owned()
    }

    fn with_scheme<'s>(
        &self,
        gc: &mut Gc<'s>,
        scheme: Root<'s, Str>,
    ) -> Result<Root<'s, crate::bindings::url::Url::Instance>, GcThrow<'s, Root<'s, Error::Instance>>>
    {
        let scheme_str = gc.str(&scheme).to_owned();
        match with_scheme_impl(&self.0, &scheme_str) {
            Ok(updated) => Ok(crate::bindings::url::Url::instance(
                gc,
                crate::url::Url(updated),
            )),
            Err(err) => Err(err.into_throw(gc)),
        }
    }

    fn with_username<'s>(
        &self,
        gc: &mut Gc<'s>,
        username: Root<'s, Str>,
    ) -> Result<Root<'s, crate::bindings::url::Url::Instance>, GcThrow<'s, Root<'s, Error::Instance>>>
    {
        let user_str = gc.str(&username).to_owned();
        match with_username_impl(&self.0, &user_str) {
            Ok(updated) => Ok(crate::bindings::url::Url::instance(
                gc,
                crate::url::Url(updated),
            )),
            Err(err) => Err(err.into_throw(gc)),
        }
    }

    fn with_password<'s>(
        &self,
        gc: &mut Gc<'s>,
        password: Option<Root<'s, Str>>,
    ) -> Result<Root<'s, crate::bindings::url::Url::Instance>, GcThrow<'s, Root<'s, Error::Instance>>>
    {
        let pass_str = password.as_ref().map(|p| gc.str(p).to_owned());
        match with_password_impl(&self.0, pass_str.as_deref()) {
            Ok(updated) => Ok(crate::bindings::url::Url::instance(
                gc,
                crate::url::Url(updated),
            )),
            Err(err) => Err(err.into_throw(gc)),
        }
    }

    fn with_host<'s>(
        &self,
        gc: &mut Gc<'s>,
        host: Option<Root<'s, Str>>,
    ) -> Result<Root<'s, crate::bindings::url::Url::Instance>, GcThrow<'s, Root<'s, Error::Instance>>>
    {
        let host_str = host.as_ref().map(|h| gc.str(h).to_owned());
        match with_host_impl(&self.0, host_str.as_deref()) {
            Ok(updated) => Ok(crate::bindings::url::Url::instance(
                gc,
                crate::url::Url(updated),
            )),
            Err(err) => Err(err.into_throw(gc)),
        }
    }

    fn with_port<'s>(
        &self,
        gc: &mut Gc<'s>,
        port: Option<i64>,
    ) -> Result<Root<'s, crate::bindings::url::Url::Instance>, GcThrow<'s, Root<'s, Error::Instance>>>
    {
        match with_port_impl(&self.0, port) {
            Ok(updated) => Ok(crate::bindings::url::Url::instance(
                gc,
                crate::url::Url(updated),
            )),
            Err(err) => Err(err.into_throw(gc)),
        }
    }

    fn with_path<'s>(
        &self,
        gc: &mut Gc<'s>,
        path: Root<'s, Str>,
    ) -> Result<Root<'s, crate::bindings::url::Url::Instance>, GcThrow<'s, Root<'s, Error::Instance>>>
    {
        let path_str = gc.str(&path).to_owned();
        match with_path_impl(&self.0, &path_str) {
            Ok(updated) => Ok(crate::bindings::url::Url::instance(
                gc,
                crate::url::Url(updated),
            )),
            Err(err) => Err(err.into_throw(gc)),
        }
    }

    fn with_query<'s>(
        &self,
        gc: &mut Gc<'s>,
        query: Option<Root<'s, Str>>,
    ) -> Result<Root<'s, crate::bindings::url::Url::Instance>, Panic<'s>> {
        let mut cloned = self.0.clone();
        cloned.set_query(query.as_ref().map(|q| gc.str(q)));
        Ok(crate::bindings::url::Url::instance(
            gc,
            crate::url::Url(cloned),
        ))
    }

    fn with_query_pairs<'s>(
        &self,
        gc: &mut Gc<'s>,
        pairs: Root<'s, Array<(Str, Str)>>,
    ) -> Result<Root<'s, crate::bindings::url::Url::Instance>, Panic<'s>> {
        let len = gc.array_len(&pairs);
        let mut owned_pairs = Vec::with_capacity(len);
        for idx in 0..len {
            if let Some(elem) = gc.array_get(&pairs, idx) {
                let any = elem.into_any();
                let k = any
                    .tuple_get(0)
                    .and_then(Ref::<Any>::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let v = any
                    .tuple_get(1)
                    .and_then(Ref::<Any>::as_str)
                    .unwrap_or_default()
                    .to_owned();
                owned_pairs.push((k, v));
            }
        }
        let updated = with_query_pairs_impl(&self.0, &owned_pairs);
        Ok(crate::bindings::url::Url::instance(
            gc,
            crate::url::Url(updated),
        ))
    }

    fn append_query_pair<'s>(
        &self,
        gc: &mut Gc<'s>,
        key: Root<'s, Str>,
        value: Root<'s, Str>,
    ) -> Result<Root<'s, crate::bindings::url::Url::Instance>, Panic<'s>> {
        let k = gc.str(&key).to_owned();
        let v = gc.str(&value).to_owned();
        let mut cloned = self.0.clone();
        cloned.query_pairs_mut().append_pair(&k, &v);
        Ok(crate::bindings::url::Url::instance(
            gc,
            crate::url::Url(cloned),
        ))
    }

    fn with_fragment<'s>(
        &self,
        gc: &mut Gc<'s>,
        fragment: Option<Root<'s, Str>>,
    ) -> Result<Root<'s, crate::bindings::url::Url::Instance>, Panic<'s>> {
        let mut cloned = self.0.clone();
        cloned.set_fragment(fragment.as_ref().map(|f| gc.str(f)));
        Ok(crate::bindings::url::Url::instance(
            gc,
            crate::url::Url(cloned),
        ))
    }

    fn _eq<'s>(
        &self,
        gc: &mut Gc<'s>,
        other: Root<'s, crate::bindings::url::Url::Instance>,
    ) -> Result<bool, Panic<'s>> {
        let other = gc.rust_ref::<crate::url::Url>(&other);
        Ok(self.0.as_str() == other.0.as_str())
    }

    fn _cmp<'s>(
        &self,
        gc: &mut Gc<'s>,
        other: Root<'s, crate::bindings::url::Url::Instance>,
    ) -> Result<Ordering, Panic<'s>> {
        let other = gc.rust_ref::<crate::url::Url>(&other);
        Ok(match self.0.as_str().cmp(other.0.as_str()) {
            std::cmp::Ordering::Less => Ordering::Less,
            std::cmp::Ordering::Equal => Ordering::Equal,
            std::cmp::Ordering::Greater => Ordering::Greater,
        })
    }
}

#[cfg(test)]
mod tests {
    extern crate bex2_runtime;

    use super::*;

    #[test]
    fn whatwg_parsing_and_normalization() {
        let u = parse_url_impl("  HTTPS://EXAMPLE.COM:443/docs/v1/../v2/guide.html  ", None)
            .expect("valid url");
        assert_eq!(u.as_str(), "https://example.com/docs/v2/guide.html");
        assert_eq!(u.scheme(), "https");
        assert_eq!(u.domain(), Some("example.com"));
        assert_eq!(u.port(), None);
        assert_eq!(u.port_or_known_default(), Some(443));

        // IDNA / Punycode
        let idn = parse_url_impl("https://MÜNCHEN.de", None).expect("idn");
        assert_eq!(idn.as_str(), "https://xn--mnchen-3ya.de/");
        assert_eq!(idn.domain(), Some("xn--mnchen-3ya.de"));

        // IPv4 shorthand expansion
        let v4 = parse_url_impl("http://127.1:80/a", None).expect("ipv4");
        assert_eq!(v4.as_str(), "http://127.0.0.1/a");
        assert_eq!(v4.host_str(), Some("127.0.0.1"));
        assert_eq!(v4.domain(), None);

        // RFC 5952 IPv6 compression
        let v6 = parse_url_impl("http://[2001:0db8:0000:0000::1]:8080/", None).expect("ipv6");
        assert_eq!(v6.as_str(), "http://[2001:db8::1]:8080/");
        assert_eq!(v6.host_str(), Some("[2001:db8::1]"));
        assert_eq!(format_ipv6_segments(0, 0, 0, 0, 0, 0, 0, 1), "::1");
        assert_eq!(
            format_ipv6_segments(0x2001, 0x0db8, 0, 0, 0, 0, 0, 1),
            "2001:db8::1"
        );
    }

    #[test]
    fn parse_errors_classified() {
        let rel = parse_url_impl("/relative/path", None).unwrap_err();
        assert_eq!(rel.kind, ErrorKind::RelativeWithoutBase);

        let mailto = parse_url_impl("mailto:user@example.com", None).unwrap();
        let join_err = parse_url_impl("relative", Some(&mailto)).unwrap_err();
        assert_eq!(join_err.kind, ErrorKind::CannotBeABase);

        let bad_port = parse_url_impl("https://example.com:99999/", None).unwrap_err();
        assert_eq!(bad_port.kind, ErrorKind::InvalidPort);

        let empty_host = parse_url_impl("https://:80/path", None).unwrap_err();
        assert_eq!(empty_host.kind, ErrorKind::InvalidHost);

        let empty_host2 = parse_url_impl("https://", None).unwrap_err();
        assert_eq!(empty_host2.kind, ErrorKind::InvalidHost);

        let bad_v6 = parse_url_impl("http://[::1/", None).unwrap_err();
        assert_eq!(bad_v6.kind, ErrorKind::InvalidHost);
    }

    #[test]
    fn parse_host_variants() {
        assert_eq!(
            parse_host_impl("MÜNCHEN.de").unwrap(),
            ::url::Host::Domain("xn--mnchen-3ya.de".to_owned())
        );
        assert_eq!(
            parse_host_impl("127.1").unwrap(),
            ::url::Host::<String>::Ipv4(std::net::Ipv4Addr::LOCALHOST)
        );
        assert_eq!(
            parse_host_impl("[::1]").unwrap(),
            ::url::Host::<String>::Ipv6(std::net::Ipv6Addr::LOCALHOST)
        );
        assert_eq!(
            parse_host_impl("").unwrap_err().kind,
            ErrorKind::InvalidHost
        );
    }

    #[test]
    fn origin_tuple_and_opaque_semantics() {
        let a = parse_url_impl("HTTPS://EXAMPLE.COM:443/a", None).unwrap();
        let b = parse_url_impl("https://example.com/b?x=1", None).unwrap();
        let c = parse_url_impl("https://example.com:8443/b", None).unwrap();
        let blob = parse_url_impl(
            "blob:https://example.com/550e8400-e29b-41d4-a716-446655440000",
            None,
        )
        .unwrap();

        let oa = OriginInner::from_url(&a);
        let ob = OriginInner::from_url(&b);
        let oc = OriginInner::from_url(&c);
        let oblob = OriginInner::from_url(&blob);

        assert!(oa.is_tuple());
        assert!(!oa.is_opaque());
        assert_eq!(oa, ob);
        assert_eq!(oa, oblob);
        assert_ne!(oa, oc);
        assert_eq!(oa.ascii_serialization(), "https://example.com");
        assert_eq!(oc.ascii_serialization(), "https://example.com:8443");
        assert_eq!(oa.port(), Some(443));
        assert_eq!(oc.port(), Some(8443));
        assert_eq!(oa.hash_key(), ob.hash_key());

        let file1 = parse_url_impl("file:///tmp/a", None).unwrap();
        let file2 = parse_url_impl("file:///tmp/a", None).unwrap();
        let data = parse_url_impl("data:text/plain,hello", None).unwrap();
        let mailto = parse_url_impl("mailto:a@example.com", None).unwrap();

        let of1 = OriginInner::from_url(&file1);
        let of2 = OriginInner::from_url(&file2);
        let odata = OriginInner::from_url(&data);
        let omail = OriginInner::from_url(&mailto);

        assert!(of1.is_opaque());
        assert!(!of1.is_tuple());
        assert_eq!(of1.scheme(), None);
        assert_eq!(of1.host_str(), None);
        assert_eq!(of1.port(), None);
        assert_eq!(of1.ascii_serialization(), "null");

        // Reflexivity holds for the same origin, distinct opaque origins never compare equal.
        assert_eq!(of1, of1);
        assert_ne!(of1, of2);
        assert_ne!(of1, odata);
        assert_ne!(odata, omail);
        assert_ne!(of1.hash_key(), of2.hash_key());
    }

    #[test]
    fn strict_immutable_setters() {
        let base = parse_url_impl("https://example.com/a", None).unwrap();
        let updated = with_path_impl(&base, "/b/c").unwrap();
        assert_eq!(base.as_str(), "https://example.com/a");
        assert_eq!(updated.as_str(), "https://example.com/b/c");

        let mailto = parse_url_impl("mailto:a@example.com", None).unwrap();
        assert_eq!(
            with_path_impl(&mailto, "/x").unwrap_err().kind,
            ErrorKind::CannotBeABase
        );
        assert_eq!(
            with_host_impl(&mailto, Some("example.com"))
                .unwrap_err()
                .kind,
            ErrorKind::CannotBeABase
        );
        assert_eq!(
            with_port_impl(&mailto, Some(80)).unwrap_err().kind,
            ErrorKind::CannotBeABase
        );
        assert_eq!(
            with_username_impl(&mailto, "u").unwrap_err().kind,
            ErrorKind::CannotBeABase
        );
        assert_eq!(
            with_password_impl(&mailto, Some("p")).unwrap_err().kind,
            ErrorKind::CannotBeABase
        );

        // Port range and default-port normalization
        assert_eq!(
            with_port_impl(&base, Some(-1)).unwrap_err().kind,
            ErrorKind::InvalidPort
        );
        assert_eq!(
            with_port_impl(&base, Some(65536)).unwrap_err().kind,
            ErrorKind::InvalidPort
        );
        let with_default_port = with_port_impl(&base, Some(443)).unwrap();
        assert_eq!(with_default_port.port(), None);
        assert_eq!(with_default_port.as_str(), "https://example.com/a");

        // Disallowed scheme transition
        assert_eq!(
            with_scheme_impl(&base, "mailto").unwrap_err().kind,
            ErrorKind::InvalidScheme
        );
        let switched = with_scheme_impl(&base, "http").unwrap();
        assert_eq!(switched.as_str(), "http://example.com/a");

        // Empty query_pairs clears query to None
        let with_q = parse_url_impl("https://example.com/?a=1", None).unwrap();
        let cleared = with_query_pairs_impl(&with_q, &[]);
        assert_eq!(cleared.query(), None);
        assert_eq!(cleared.as_str(), "https://example.com/");
    }

    #[test]
    fn percent_and_form_codecs() {
        assert_eq!(
            percent_encode_impl("AZaz09-._~ /?&+#é"),
            "AZaz09-._~%20%2F%3F%26%2B%23%C3%A9"
        );
        assert_eq!(
            percent_decode_impl("hello%20world%2F%C3%A9"),
            "hello world/é"
        );
        assert_eq!(percent_decode_impl("%FF"), "\u{FFFD}");
        assert_eq!(percent_decode_bytes_impl("%FF%00a"), vec![0xFF, 0x00, b'a']);

        let encoded = form_urlencode_impl(&[
            ("a".to_owned(), "1 2".to_owned()),
            ("tag".to_owned(), "a&b".to_owned()),
            ("a".to_owned(), "3".to_owned()),
        ]);
        assert_eq!(encoded, "a=1+2&tag=a%26b&a=3");
        assert_eq!(
            form_urldecode_impl(&encoded),
            vec![
                ("a".to_owned(), "1 2".to_owned()),
                ("tag".to_owned(), "a&b".to_owned()),
                ("a".to_owned(), "3".to_owned()),
            ]
        );
    }

    #[test]
    fn file_path_round_trip() {
        #[cfg(unix)]
        {
            let u = from_file_path_impl("/tmp/hello world/file.txt").unwrap();
            assert_eq!(u.as_str(), "file:///tmp/hello%20world/file.txt");
            assert_eq!(to_file_path_impl(&u).unwrap(), "/tmp/hello world/file.txt");
        }
        assert_eq!(
            from_file_path_impl("relative/path.txt").unwrap_err().kind,
            ErrorKind::InvalidFilePath
        );
        let http_url = parse_url_impl(
            "https://alice:supersecret@example.com/a?token=secret123#frag",
            None,
        )
        .unwrap();
        let err = to_file_path_impl(&http_url).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidFilePath);
        assert!(!err.message.contains("alice"));
        assert!(!err.message.contains("supersecret"));
        assert!(!err.message.contains("secret123"));
        assert!(!err.input.contains("supersecret"));
        assert!(!err.input.contains("secret123"));
        assert!(err.message.contains("https://example.com/a"));

        // Opaque blob URL with embedded credentials must also be redacted.
        let blob_url = parse_url_impl(
            "blob:https://alice:supersecret@example.com/id?token=secret123#frag",
            None,
        )
        .unwrap();
        let blob_err = to_file_path_impl(&blob_url).unwrap_err();
        assert_eq!(blob_err.kind, ErrorKind::InvalidFilePath);
        assert!(!blob_err.message.contains("alice"));
        assert!(!blob_err.message.contains("supersecret"));
        assert!(!blob_err.message.contains("secret123"));
        assert!(!blob_err.input.contains("supersecret"));
        assert_eq!(blob_err.input, "blob:https://example.com/id");

        // Deeply nested opaque schemes must be bounded in O(1) depth without recursion.
        let deep_opaque = format!("{}payload", "a:".repeat(2000));
        let deep_url = parse_url_impl(&deep_opaque, None).unwrap();
        let deep_err = to_file_path_impl(&deep_url).unwrap_err();
        assert_eq!(deep_err.kind, ErrorKind::InvalidFilePath);
        assert_eq!(deep_err.input, "a:<redacted>");

        // Nested blob:blob:... does not recurse past depth 1.
        let nested_blob =
            parse_url_impl("blob:blob:https://alice:secret@example.com/id", None).unwrap();
        let nested_blob_err = to_file_path_impl(&nested_blob).unwrap_err();
        assert_eq!(nested_blob_err.kind, ErrorKind::InvalidFilePath);
        assert_eq!(nested_blob_err.input, "blob:<redacted>");

        // Arbitrary opaque URLs redact their opaque payload.
        let mailto_url = parse_url_impl("mailto:alice@example.com?subject=secret", None).unwrap();
        let mailto_err = to_file_path_impl(&mailto_url).unwrap_err();
        assert_eq!(mailto_err.kind, ErrorKind::InvalidFilePath);
        assert!(!mailto_err.message.contains("alice"));
        assert!(!mailto_err.input.contains("alice"));
        assert_eq!(mailto_err.input, "mailto:<redacted>");

        // Non-local file URLs (remote host / UNC share) must be rejected.
        let remote_file = parse_url_impl("file://fileserver/share/doc.txt", None).unwrap();
        assert_eq!(
            to_file_path_impl(&remote_file).unwrap_err().kind,
            ErrorKind::InvalidFilePath
        );

        // Clearing host on non-special URLs with credentials or a port must fail
        // rather than producing an unparseable serialization (`foo://user@/`).
        let with_user = parse_url_impl("foo://user@example.com/a", None).unwrap();
        assert_eq!(
            with_host_impl(&with_user, Some("")).unwrap_err().kind,
            ErrorKind::InvalidHost
        );
        assert_eq!(
            with_host_impl(&with_user, None).unwrap_err().kind,
            ErrorKind::InvalidHost
        );
        let with_port = parse_url_impl("foo://example.com:8080/a", None).unwrap();
        assert_eq!(
            with_host_impl(&with_port, Some("")).unwrap_err().kind,
            ErrorKind::InvalidHost
        );
        // Empty host remains valid on non-special URLs without credentials or port.
        let plain_non_special = parse_url_impl("foo://example.com/a", None).unwrap();
        let cleared = with_host_impl(&plain_non_special, Some("")).unwrap();
        assert_eq!(cleared.as_str(), "foo:///a");
        assert!(parse_url_impl(cleared.as_str(), None).is_ok());
    }
}
