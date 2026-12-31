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

use crate::bindings::{
    Any, Gc, GcThrow, Panic, Root, Str,
    url::{Domain, Error, ErrorKind, Ipv4, Ipv6},
};

pub struct Natives;

/// RFC 3986 unreserved characters (`A-Za-z0-9-._~`) stay unescaped.
const RFC3986_UNRESERVED: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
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

fn map_parse_error(err: ::url::ParseError, input: impl Into<String>) -> UrlErr {
    let kind = match err {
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
    };
    UrlErr::new(kind, err.to_string(), input)
}

fn strip_sensitive(url: &mut ::url::Url) {
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_query(None);
    url.set_fragment(None);
}

/// Diagnostic-safe URL rendering: strips credentials, query, and fragment, and
/// bounds opaque URL inspection to at most one nested hierarchical `blob:` URL.
fn redacted_url(parsed: &::url::Url) -> String {
    if parsed.cannot_be_a_base() {
        if parsed.scheme() == "blob"
            && let Ok(mut inner) = ::url::Url::parse(parsed.path())
            && !inner.cannot_be_a_base()
        {
            strip_sensitive(&mut inner);
            return format!("blob:{inner}");
        }
        return format!("{}:<redacted>", parsed.scheme());
    }
    let mut safe = parsed.clone();
    strip_sensitive(&mut safe);
    safe.into()
}

fn wrap_url<'s>(
    gc: &mut Gc<'s>,
    res: Result<::url::Url, UrlErr>,
) -> Result<Root<'s, crate::bindings::url::Url::Instance>, GcThrow<'s, Root<'s, Error::Instance>>> {
    match res {
        Ok(u) => Ok(crate::bindings::url::Url::instance(gc, crate::url::Url(u))),
        Err(err) => Err(err.into_throw(gc)),
    }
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

fn to_file_path_impl(parsed: &::url::Url) -> Result<String, UrlErr> {
    let invalid = |msg: &str| {
        let safe = redacted_url(parsed);
        UrlErr::new(ErrorKind::InvalidFilePath, format!("{msg}: {safe}"), safe)
    };
    if parsed.scheme() != "file" || !matches!(parsed.host_str(), None | Some("" | "localhost")) {
        return Err(invalid("URL cannot be converted to a local file path"));
    }
    file_path::from_url(parsed)
        .ok_or_else(|| invalid("URL cannot be converted to a local file path"))?
        .map_err(|_| invalid("file path decoded from URL is not valid UTF-8"))
}

fn from_file_path_impl(path: &str) -> Result<::url::Url, UrlErr> {
    file_path::to_url(path).ok_or_else(|| {
        UrlErr::new(
            ErrorKind::InvalidFilePath,
            format!("path is not an absolute file path: {path:?}"),
            path,
        )
    })
}

/// Conversions between `file:` URLs and paths. `from_url` is `None` when the URL
/// has no path form, and `Some(Err(_))` when that path is not UTF-8.
#[cfg(windows)]
mod file_path {
    use std::ffi::OsString;

    use url::Url;

    pub(crate) fn from_url(url: &Url) -> Option<Result<String, OsString>> {
        Some(url.to_file_path().ok()?.into_os_string().into_string())
    }

    pub(crate) fn to_url(path: &str) -> Option<Url> {
        Url::from_file_path(path).ok()
    }
}

/// Unix paths, on Unix and in wasm programs, for which the `url` crate has no
/// conversions.
#[cfg(not(windows))]
mod file_path {
    use std::string::FromUtf8Error;

    use percent_encoding::{AsciiSet, CONTROLS, percent_decode_str, utf8_percent_encode};
    use serde::de::{
        DeserializeSeed, IntoDeserializer, SeqAccess,
        value::{Error, SeqAccessDeserializer},
    };
    use url::Url;

    /// The WHATWG path percent-encode set, plus the characters that would
    /// otherwise split or decode a segment.
    const SEGMENT: &AsciiSet = &CONTROLS
        .add(b' ')
        .add(b'"')
        .add(b'<')
        .add(b'>')
        .add(b'`')
        .add(b'#')
        .add(b'?')
        .add(b'{')
        .add(b'}')
        .add(b'/')
        .add(b'%')
        .add(b'\\');

    pub(crate) fn from_url(url: &Url) -> Option<Result<String, FromUtf8Error>> {
        let mut path = Vec::with_capacity(url.path().len());
        for segment in url.path_segments()? {
            path.push(b'/');
            path.extend(percent_decode_str(segment));
        }
        Some(String::from_utf8(path))
    }

    pub(crate) fn to_url(path: &str) -> Option<Url> {
        if !path.starts_with('/') {
            return None;
        }
        let mut serialization = "file://".to_owned();
        for segment in path.split('/').filter(|s| !s.is_empty() && *s != ".") {
            serialization.push('/');
            serialization.extend(utf8_percent_encode(segment, SEGMENT));
        }
        if serialization == "file://" {
            serialization.push('/');
        }
        let parts = Parts {
            serialization,
            next: 0,
        };
        Url::deserialize_internal(SeqAccessDeserializer::new(parts)).ok()
    }

    /// The fields of a `file:` URL without a host, as `Url::deserialize_internal`
    /// reads them. Parsing the text instead would resolve `..`, which changes
    /// what a path through a symlink refers to.
    struct Parts {
        serialization: String,
        next: usize,
    }

    impl<'de> SeqAccess<'de> for Parts {
        type Error = Error;

        fn next_element_seed<T: DeserializeSeed<'de>>(
            &mut self,
            seed: T,
        ) -> Result<Option<T::Value>, Error> {
            let field = self.next;
            self.next += 1;
            match field {
                0 => seed.deserialize(std::mem::take(&mut self.serialization).into_deserializer()),
                // The end of `file`.
                1 => seed.deserialize(4u32.into_deserializer()),
                // The username, host and path all start after `file://`.
                2 | 3 | 4 | 7 => seed.deserialize(7u32.into_deserializer()),
                5 => seed.deserialize("None".into_deserializer()),
                // No port, query, or fragment.
                6 | 8 | 9 => seed.deserialize(().into_deserializer()),
                _ => return Ok(None),
            }
            .map(Some)
        }
    }
}

fn with_host_impl(parsed: &::url::Url, host: Option<&str>) -> Result<::url::Url, UrlErr> {
    if parsed.cannot_be_a_base() {
        return Err(UrlErr::new(
            ErrorKind::CannotBeABase,
            "cannot set host on a cannot-be-a-base URL",
            host.unwrap_or_default(),
        ));
    }
    if host.is_none_or(str::is_empty)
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
    let port_u16 = port
        .map(|p| {
            u16::try_from(p).map_err(|_| {
                UrlErr::new(
                    ErrorKind::InvalidPort,
                    format!("port {p} is outside the valid range 0..=65535"),
                    &input,
                )
            })
        })
        .transpose()?;
    let mut cloned = parsed.clone();
    cloned.set_port(port_u16).map_err(|()| {
        UrlErr::new(
            ErrorKind::InvalidPort,
            format!("cannot set port on URL {}", redacted_url(parsed)),
            input,
        )
    })?;
    Ok(cloned)
}

impl crate::bindings::url::Rust for Natives {
    fn _parse<'s>(
        gc: &mut Gc<'s>,
        input: Root<'s, Str>,
        base: Option<Root<'s, crate::bindings::url::Url::Instance>>,
    ) -> Result<Root<'s, crate::bindings::url::Url::Instance>, GcThrow<'s, Root<'s, Error::Instance>>>
    {
        let input_str = gc.str(&input).to_owned();
        let res = match base.as_ref() {
            Some(b) => gc.rust_ref::<crate::url::Url>(b).0.join(&input_str),
            None => ::url::Url::parse(&input_str),
        }
        .map_err(|err| map_parse_error(err, &input_str));
        wrap_url(gc, res)
    }

    fn parse_host<'s>(
        gc: &mut Gc<'s>,
        input: Root<'s, Str>,
    ) -> Result<Root<'s, Any>, GcThrow<'s, Root<'s, Error::Instance>>> {
        let input_str = gc.str(&input).to_owned();
        match ::url::Host::parse(&input_str).map_err(|err| map_parse_error(err, &input_str)) {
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
        let res = from_file_path_impl(&path_str);
        wrap_url(gc, res)
    }

    fn percent_encode(input: &str) -> String {
        percent_encoding::utf8_percent_encode(input, RFC3986_UNRESERVED).to_string()
    }

    fn percent_decode(input: &str) -> String {
        percent_encoding::percent_decode_str(input)
            .decode_utf8_lossy()
            .into_owned()
    }

    fn percent_decode_bytes(input: &str) -> Vec<u8> {
        percent_encoding::percent_decode_str(input).collect()
    }

    fn form_urlencode(pairs: Vec<(String, String)>) -> String {
        let mut ser = ::url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in &pairs {
            ser.append_pair(k, v);
        }
        ser.finish()
    }

    fn form_urldecode(input: &str) -> Vec<(String, String)> {
        ::url::form_urlencoded::parse(input.as_bytes())
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect()
    }

    #[allow(
        clippy::too_many_arguments,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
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
}

impl crate::bindings::url::Origin::Rust for crate::url::Origin {
    fn is_tuple(&self) -> bool {
        matches!(self.0, OriginInner::Tuple { .. })
    }

    fn scheme(&self) -> Option<String> {
        match &self.0 {
            OriginInner::Tuple { scheme, .. } => Some(scheme.clone()),
            OriginInner::Opaque(_) => None,
        }
    }

    fn host<'s>(&self, gc: &mut Gc<'s>) -> Result<Option<Root<'s, Any>>, Panic<'s>> {
        match &self.0 {
            OriginInner::Tuple { host, .. } => Ok(Some(alloc_host(gc, host))),
            OriginInner::Opaque(_) => Ok(None),
        }
    }

    fn port(&self) -> Option<i64> {
        match &self.0 {
            OriginInner::Tuple { port, .. } => Some(i64::from(*port)),
            OriginInner::Opaque(_) => None,
        }
    }

    fn _to_string(&self) -> String {
        match &self.0 {
            OriginInner::Tuple { scheme, host, port } => {
                ::url::Origin::Tuple(scheme.clone(), host.clone(), *port).ascii_serialization()
            }
            OriginInner::Opaque(_) => "null".to_owned(),
        }
    }

    fn _eq<'s>(
        &self,
        gc: &mut Gc<'s>,
        other: Root<'s, crate::bindings::url::Origin::Instance>,
    ) -> Result<bool, Panic<'s>> {
        Ok(self.0 == gc.rust_ref::<crate::url::Origin>(&other).0)
    }

    fn _hash_key(&self) -> Vec<u8> {
        match &self.0 {
            OriginInner::Tuple { scheme, host, port } => {
                let host_s = host.to_string();
                let mut buf = Vec::with_capacity(4 + scheme.len() + host_s.len());
                buf.push(b'T');
                buf.extend_from_slice(scheme.as_bytes());
                buf.push(0);
                buf.extend_from_slice(host_s.as_bytes());
                buf.push(0);
                buf.extend_from_slice(&port.to_le_bytes());
                buf
            }
            OriginInner::Opaque(id) => {
                let mut buf = Vec::with_capacity(9);
                buf.push(b'O');
                buf.extend_from_slice(&id.to_le_bytes());
                buf
            }
        }
    }
}

impl crate::bindings::url::Url::Rust for crate::url::Url {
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
        let inner = match self.0.origin() {
            ::url::Origin::Tuple(scheme, host, port) => OriginInner::Tuple { scheme, host, port },
            ::url::Origin::Opaque(_) => {
                OriginInner::Opaque(NEXT_OPAQUE_ORIGIN_ID.fetch_add(1, AtomicOrdering::Relaxed))
            }
        };
        Ok(crate::bindings::url::Origin::instance(
            gc,
            crate::url::Origin(inner),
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
        let s = gc.str(&scheme).to_owned();
        let mut cloned = self.0.clone();
        let res = cloned.set_scheme(&s).map(|()| cloned).map_err(|()| {
            UrlErr::new(
                ErrorKind::InvalidScheme,
                format!("invalid scheme or disallowed scheme transition: {s:?}"),
                s,
            )
        });
        wrap_url(gc, res)
    }

    fn with_username<'s>(
        &self,
        gc: &mut Gc<'s>,
        username: Root<'s, Str>,
    ) -> Result<Root<'s, crate::bindings::url::Url::Instance>, GcThrow<'s, Root<'s, Error::Instance>>>
    {
        let u = gc.str(&username).to_owned();
        let res = if self.0.cannot_be_a_base() {
            Err(UrlErr::new(
                ErrorKind::CannotBeABase,
                "cannot set username on a cannot-be-a-base URL",
                u,
            ))
        } else {
            let mut cloned = self.0.clone();
            cloned.set_username(&u).map(|()| cloned).map_err(|()| {
                UrlErr::new(
                    ErrorKind::InvalidSyntax,
                    format!("cannot set username on URL {}", redacted_url(&self.0)),
                    u,
                )
            })
        };
        wrap_url(gc, res)
    }

    fn with_password<'s>(
        &self,
        gc: &mut Gc<'s>,
        password: Option<Root<'s, Str>>,
    ) -> Result<Root<'s, crate::bindings::url::Url::Instance>, GcThrow<'s, Root<'s, Error::Instance>>>
    {
        let p = password.as_ref().map(|p| gc.str(p).to_owned());
        let res = if self.0.cannot_be_a_base() {
            Err(UrlErr::new(
                ErrorKind::CannotBeABase,
                "cannot set password on a cannot-be-a-base URL",
                "",
            ))
        } else {
            let mut cloned = self.0.clone();
            cloned
                .set_password(p.as_deref())
                .map(|()| cloned)
                .map_err(|()| {
                    UrlErr::new(
                        ErrorKind::InvalidSyntax,
                        format!("cannot set password on URL {}", redacted_url(&self.0)),
                        "",
                    )
                })
        };
        wrap_url(gc, res)
    }

    fn with_host<'s>(
        &self,
        gc: &mut Gc<'s>,
        host: Option<Root<'s, Str>>,
    ) -> Result<Root<'s, crate::bindings::url::Url::Instance>, GcThrow<'s, Root<'s, Error::Instance>>>
    {
        let h = host.as_ref().map(|h| gc.str(h).to_owned());
        wrap_url(gc, with_host_impl(&self.0, h.as_deref()))
    }

    fn with_port<'s>(
        &self,
        gc: &mut Gc<'s>,
        port: Option<i64>,
    ) -> Result<Root<'s, crate::bindings::url::Url::Instance>, GcThrow<'s, Root<'s, Error::Instance>>>
    {
        wrap_url(gc, with_port_impl(&self.0, port))
    }

    fn with_path<'s>(
        &self,
        gc: &mut Gc<'s>,
        path: Root<'s, Str>,
    ) -> Result<Root<'s, crate::bindings::url::Url::Instance>, GcThrow<'s, Root<'s, Error::Instance>>>
    {
        let p = gc.str(&path).to_owned();
        let res = if self.0.cannot_be_a_base() {
            Err(UrlErr::new(
                ErrorKind::CannotBeABase,
                "cannot set path on a cannot-be-a-base URL",
                p,
            ))
        } else {
            let mut cloned = self.0.clone();
            cloned.set_path(&p);
            Ok(cloned)
        };
        wrap_url(gc, res)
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
}

#[cfg(test)]
mod tests {
    extern crate bex2_runtime;

    use super::*;

    #[test]
    fn redaction_locality_and_host_port_invariants() {
        // Hierarchical credentials & query tokens are stripped from diagnostics.
        let http =
            ::url::Url::parse("https://alice:supersecret@example.com/a?token=secret123#f").unwrap();
        let err = to_file_path_impl(&http).unwrap_err();
        assert_eq!(err.kind, ErrorKind::InvalidFilePath);
        assert_eq!(err.input, "https://example.com/a");
        assert!(!err.message.contains("supersecret") && !err.message.contains("secret123"));

        // Opaque blob URL redacts inner credentials; deeply nested schemes stay O(1).
        let blob =
            ::url::Url::parse("blob:https://alice:supersecret@example.com/id?token=x#f").unwrap();
        assert_eq!(
            to_file_path_impl(&blob).unwrap_err().input,
            "blob:https://example.com/id"
        );
        let nested_blob =
            ::url::Url::parse("blob:blob:https://alice:secret@example.com/id").unwrap();
        assert_eq!(
            to_file_path_impl(&nested_blob).unwrap_err().input,
            "blob:<redacted>"
        );
        let deep = ::url::Url::parse(&format!("{}payload", "a:".repeat(2000))).unwrap();
        assert_eq!(to_file_path_impl(&deep).unwrap_err().input, "a:<redacted>");
        let mailto = ::url::Url::parse("mailto:alice@example.com?subject=secret").unwrap();
        assert_eq!(
            to_file_path_impl(&mailto).unwrap_err().input,
            "mailto:<redacted>"
        );

        // Remote / UNC file URLs are rejected; Unix local paths round-trip.
        let unc = ::url::Url::parse("file://fileserver/share/doc.txt").unwrap();
        assert_eq!(
            to_file_path_impl(&unc).unwrap_err().kind,
            ErrorKind::InvalidFilePath
        );
        #[cfg(unix)]
        {
            let file = ::url::Url::from_file_path("/tmp/hello world/file.txt").unwrap();
            assert_eq!(
                to_file_path_impl(&file).unwrap(),
                "/tmp/hello world/file.txt"
            );

            // The `url` crate is the reference for the Unix rules, which wasm
            // programs share.
            for path in [
                "/",
                "//",
                "/a",
                "/a/",
                "//a//b",
                "/a/./b",
                "/a/../b",
                "/..",
                "/C|/x",
                "/C:/x",
                "/a b\"<>`#?{}%\\|^~[]@!$&'()*+,;=",
                "/tab\tnew\nline\u{7f}",
                "/é/日本/🙂",
                "/%2e%2e/x",
                "",
                "a",
                "./a",
                "~",
            ] {
                let expected = ::url::Url::from_file_path(path).ok();
                let got = from_file_path_impl(path).ok();
                assert_eq!(got, expected, "{path:?}");
                let Some(url) = got else { continue };
                assert_eq!(url.path(), expected.as_ref().unwrap().path());
                assert!(url.host_str().is_none() && url.port().is_none());
                assert!(url.query().is_none() && url.fragment().is_none());
                assert_eq!(
                    to_file_path_impl(&url).unwrap(),
                    url.to_file_path().unwrap().to_str().unwrap()
                );
            }
            for text in [
                "file:///a%20b",
                "file://localhost/a",
                "file:///a%2Fb",
                "file:///%00",
                "file:/x/",
            ] {
                let url = ::url::Url::parse(text).unwrap();
                assert_eq!(
                    to_file_path_impl(&url).unwrap(),
                    url.to_file_path().unwrap().to_str().unwrap(),
                    "{text}"
                );
            }
            let not_utf8 = ::url::Url::parse("file:///%FF").unwrap();
            assert!(to_file_path_impl(&not_utf8).is_err());
            // A Unix path has no drive letters, so nothing is appended to it.
            let colon = from_file_path_impl("/tmp/note:").unwrap();
            assert_eq!(to_file_path_impl(&colon).unwrap(), "/tmp/note:");
        }

        // Clearing host on non-special URLs with credentials/port is rejected; plain clears cleanly.
        let with_user = ::url::Url::parse("foo://user@example.com/a").unwrap();
        assert_eq!(
            with_host_impl(&with_user, Some("")).unwrap_err().kind,
            ErrorKind::InvalidHost
        );
        assert_eq!(
            with_host_impl(&with_user, None).unwrap_err().kind,
            ErrorKind::InvalidHost
        );
        let with_port = ::url::Url::parse("foo://example.com:8080/a").unwrap();
        assert_eq!(
            with_host_impl(&with_port, Some("")).unwrap_err().kind,
            ErrorKind::InvalidHost
        );
        let plain = ::url::Url::parse("foo://example.com/a").unwrap();
        assert_eq!(
            with_host_impl(&plain, Some("")).unwrap().as_str(),
            "foo:///a"
        );

        // Port bounds and cannot-be-a-base checks.
        assert_eq!(
            with_port_impl(&http, Some(-1)).unwrap_err().kind,
            ErrorKind::InvalidPort
        );
        assert_eq!(
            with_port_impl(&http, Some(65536)).unwrap_err().kind,
            ErrorKind::InvalidPort
        );
        assert_eq!(
            with_port_impl(&mailto, Some(80)).unwrap_err().kind,
            ErrorKind::CannotBeABase
        );
    }
}
