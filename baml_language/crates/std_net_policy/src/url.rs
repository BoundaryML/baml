use std::{
    fmt,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
};

use crate::headers::basic_auth;

/// The addresses cloud metadata services answer on, over plain HTTP.
const METADATA_IPS: [IpAddr; 5] = [
    IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
    IpAddr::V4(Ipv4Addr::new(169, 254, 170, 2)),
    IpAddr::V4(Ipv4Addr::new(169, 254, 170, 23)),
    IpAddr::V6(Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0023)),
    IpAddr::V6(Ipv6Addr::new(0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254)),
];

/// A URL normalized by the WHATWG parser: the `url` crate natively, the host's
/// `URL` on wasm, where the crate's Unicode tables would add 230 KiB to every
/// program. This only splits what the parser returned.
///
/// Displayed without its username and password, since errors end up in logs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Url {
    href: String,
    /// Offsets into `href`, in order: the end of the scheme, then the start
    /// and end of the user info, then the end of the host and of the port.
    scheme_end: usize,
    userinfo: (usize, usize),
    host_start: usize,
    host_end: usize,
    authority_end: usize,
}

/// Why a string is not a URL.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InvalidUrl {
    /// The input, without what may be a password.
    pub shown: String,
    pub reason: String,
}

impl Url {
    /// # Errors
    /// When `input` is not an absolute URL.
    pub fn parse(input: &str) -> Result<Self, InvalidUrl> {
        normalize(input, None)
            .map(Self::split)
            .map_err(|reason| InvalidUrl {
                // It did not parse, so anything before an `@` may be a password.
                shown: input
                    .rsplit_once('@')
                    .map_or(input, |(_, rest)| rest)
                    .to_string(),
                reason,
            })
    }

    /// Resolves `reference`, a `Location` header for one, against this URL.
    #[must_use]
    pub fn join(&self, reference: &str) -> Option<Self> {
        normalize(reference, Some(&self.href)).ok().map(Self::split)
    }

    fn split(href: String) -> Self {
        let scheme_end = href.find(':').unwrap_or(href.len());
        let has_authority = href[scheme_end..].starts_with("://");
        if !has_authority {
            // `user:password@host` parses as a URL whose scheme is `user`.
            let secret = scheme_end + usize::from(scheme_end < href.len());
            let shown = href.rfind('@').map_or(secret, |at| at + 1);
            return Self {
                scheme_end,
                userinfo: (secret, secret),
                host_start: shown,
                host_end: shown,
                authority_end: shown,
                href,
            };
        }
        let start = scheme_end + 3;
        let authority_end = href[start..]
            .find(['/', '?', '#'])
            .map_or(href.len(), |at| start + at);
        // The parser escapes an `@` in the user info, so there is one at most.
        let (user_end, host_start) = href[start..authority_end]
            .find('@')
            .map_or((start, start), |at| (start + at, start + at + 1));
        let host = &href[host_start..authority_end];
        let port = host.rfind(':').filter(|&at| !host[at..].contains(']'));
        let host_end = host_start + port.unwrap_or(host.len());
        Self {
            scheme_end,
            userinfo: (start, user_end),
            host_start,
            host_end,
            authority_end,
            href,
        }
    }

    /// The whole URL, credentials included.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.href
    }

    #[must_use]
    pub fn scheme(&self) -> &str {
        &self.href[..self.scheme_end]
    }

    /// The host as the URL spells it: an IPv6 address in brackets.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.href[self.host_start..self.host_end]
    }

    #[must_use]
    pub fn port(&self) -> Option<u16> {
        match self.href.get(self.host_end + 1..self.authority_end) {
            Some(port) => port.parse().ok(),
            None => match self.scheme() {
                "http" | "ws" => Some(80),
                "https" | "wss" => Some(443),
                _ => None,
            },
        }
    }

    /// The `Basic` authorization for the username and password in the URL.
    #[must_use]
    pub fn basic_auth(&self) -> Option<String> {
        let userinfo = &self.href[self.userinfo.0..self.userinfo.1];
        match userinfo.split_once(':') {
            Some((user, password)) => basic_auth(user, Some(password)),
            None => basic_auth(userinfo, None),
        }
    }

    /// The URL to request: without credentials and fragment.
    #[must_use]
    pub fn request_target(&self) -> String {
        let mut target = self.to_string();
        if let Some(fragment) = target.find('#') {
            target.truncate(fragment);
        }
        target
    }

    #[must_use]
    pub fn same_origin(&self, other: &Self) -> bool {
        (self.scheme(), self.host(), self.port()) == (other.scheme(), other.host(), other.port())
    }

    /// The origin as a URL of its own: `https://example.com/`.
    #[must_use]
    pub fn origin(&self) -> String {
        let authority = &self.href[self.host_start..self.authority_end];
        format!("{}://{authority}/", self.scheme())
    }

    /// The address the host is, an IPv4 one written as IPv6 as the former.
    fn ip(&self) -> Option<IpAddr> {
        let host = self.host();
        let bare = host.strip_prefix('[').and_then(|h| h.strip_suffix(']'));
        let ip: IpAddr = bare.unwrap_or(host).parse().ok()?;
        Some(ip.to_canonical())
    }

    #[must_use]
    pub fn is_loopback(&self) -> bool {
        self.host().trim_end_matches('.') == "localhost"
            || self.ip().is_some_and(|ip| ip.is_loopback())
    }

    /// A loopback host, or the unspecified address, which reaches the same
    /// listeners.
    #[must_use]
    pub fn is_local_listener(&self) -> bool {
        self.is_loopback() || self.ip().is_some_and(|ip| ip.is_unspecified())
    }

    #[must_use]
    pub fn is_cloud_metadata(&self) -> bool {
        self.ip().is_some_and(|ip| METADATA_IPS.contains(&ip))
    }
}

impl fmt::Display for Url {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.href[..self.userinfo.0])?;
        f.write_str(&self.href[self.host_start..])
    }
}

#[cfg(not(target_family = "wasm"))]
fn normalize(input: &str, base: Option<&str>) -> Result<String, String> {
    let base = match base.map(url::Url::parse) {
        Some(Ok(base)) => Some(base),
        Some(Err(e)) => return Err(e.to_string()),
        None => None,
    };
    url::Url::options()
        .base_url(base.as_ref())
        .parse(input)
        .map(String::from)
        .map_err(|e| e.to_string())
}

#[cfg(target_family = "wasm")]
fn normalize(input: &str, base: Option<&str>) -> Result<String, String> {
    baml_native_rt::host::url_parse(input, base).ok_or_else(|| {
        // `URL` gives no reason, and this is the mistake people make.
        let scheme = input.trim_start().split(':').next().unwrap_or("");
        let absolute = scheme.len() < input.trim_start().len()
            && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
        if absolute {
            "invalid URL".to_string()
        } else {
            "relative URL without a base".to_string()
        }
    })
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use super::Url;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn splits_what_the_parser_normalized() {
        for input in [
            "http://example.com",
            "HTTPS://user:p%40ss@EXAMPLE.com:8443/a b?q=1#f",
            "http://user@example.com:80/",
            "http://:pw@example.com/?x=@",
            "ws://[::1]:9000/chat",
            "http://[::ffff:127.0.0.1]/",
            "http://0x7f.1/",
            "https://bücher.example/ü",
            "ftp://example.com/x",
        ] {
            let ours = url(input);
            let theirs = ::url::Url::parse(input).unwrap();
            assert_eq!(ours.as_str(), theirs.as_str());
            assert_eq!(ours.scheme(), theirs.scheme());
            assert_eq!(Some(ours.host()), theirs.host_str());
            if ours.scheme() != "ftp" {
                assert_eq!(ours.port(), theirs.port_or_known_default());
                assert_eq!(
                    ours.origin(),
                    format!("{}/", theirs.origin().ascii_serialization())
                );
            }
            let mut shown = theirs;
            shown.set_username("").unwrap();
            shown.set_password(None).unwrap();
            assert_eq!(ours.to_string(), shown.as_str());
            shown.set_fragment(None);
            assert_eq!(ours.request_target(), shown.as_str());
        }
    }

    #[test]
    fn urls_without_an_authority_have_no_host() {
        let data = url("data:text/plain,b:c");
        assert_eq!(
            (data.scheme(), data.host(), data.port()),
            ("data", "", None)
        );
        assert_eq!(data.to_string(), "data:text/plain,b:c");
        assert_eq!(data.basic_auth(), None);
        let no_scheme = url("bob:hunter2@example.com/p");
        assert_eq!(no_scheme.to_string(), "bob:example.com/p");
    }

    #[test]
    fn invalid_urls_hide_what_may_be_a_password() {
        let err = Url::parse("http://bob:hunter2@exa mple/").unwrap_err();
        assert_eq!(err.shown, "exa mple/");
        assert_eq!(
            Url::parse("/path").unwrap_err().reason,
            "relative URL without a base"
        );
    }

    #[test]
    fn origins_compare_with_default_ports() {
        assert!(url("http://a.test/x").same_origin(&url("http://a.test:80/y?z")));
        assert!(!url("http://a.test/").same_origin(&url("https://a.test/")));
        assert!(!url("http://a.test/").same_origin(&url("http://a.test:81/")));
        assert!(!url("http://a.test/").same_origin(&url("http://b.test/")));
    }

    #[test]
    fn local_and_metadata_hosts_are_known_however_written() {
        for local in [
            "http://localhost/",
            "http://LOCALHOST./",
            "http://127.8.0.1/",
            "http://2130706433/",
            "http://[::1]/",
            "http://[::ffff:127.0.0.1]/",
        ] {
            assert!(url(local).is_loopback(), "{local}");
            assert!(url(local).is_local_listener(), "{local}");
        }
        for any in [
            "http://0.0.0.0/",
            "http://[::]/",
            "http://[::ffff:0.0.0.0]/",
        ] {
            assert!(!url(any).is_loopback(), "{any}");
            assert!(url(any).is_local_listener(), "{any}");
        }
        for metadata in [
            "http://169.254.169.254/",
            "http://[::ffff:169.254.170.2]/",
            "http://169.254.170.23/",
            "http://[fd00:ec2::23]/",
            "http://[fd00:ec2::254]/",
        ] {
            assert!(url(metadata).is_cloud_metadata(), "{metadata}");
            assert!(!url(metadata).is_local_listener(), "{metadata}");
        }
        for public in ["http://localhost.example/", "http://169.254.1.1/"] {
            assert!(!url(public).is_local_listener(), "{public}");
            assert!(!url(public).is_cloud_metadata(), "{public}");
        }
    }

    #[test]
    fn relative_references_keep_the_base() {
        let base = url("https://u:p@a.test/x/y?q");
        assert_eq!(base.join("../z").unwrap().as_str(), "https://u:p@a.test/z");
        assert_eq!(
            base.join("https://a.test/z").unwrap().basic_auth(),
            None,
            "an absolute reference carries its own user info"
        );
        assert_eq!(base.join("http://[bad"), None);
    }
}
