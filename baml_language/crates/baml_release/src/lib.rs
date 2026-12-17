#![warn(clippy::disallowed_methods)]
#![allow(clippy::print_stdout, clippy::print_stderr)]

pub mod manifest;
// The repository contract validates release matrices in tests. Runtime
// archive consumers also build in containers that mount only the workspace.
#[cfg(test)]
pub mod platforms;

use std::{
    io::{Cursor, Read},
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use anyhow::Result;
pub use manifest::{Artifact, Channel, ToolchainManifest, WrapperManifest};
use sha2::{Digest, Sha256};

/// Resolve the BAML home directory (`~/.baml`), the root under which the
/// toolchain stores installed releases, config, and other per-user state.
///
/// Resolution order:
///   1. `$BAML_HOME`, if set to a non-empty value.
///   2. The user's home directory joined with `.baml`.
///   3. A relative `.baml` as a last resort when no home directory is known.
///
/// This is the single source of truth shared by the `baml` wrapper and the
/// `baml-cli` toolchain binary. The rule lives in `baml_env::baml_home_from`.
pub fn baml_home() -> PathBuf {
    baml_env::baml_home_from(baml_env::os_var("BAML_HOME"), std::env::home_dir())
}

pub const MANIFEST_SCHEMA: u32 = 1;
pub const DEFAULT_MANIFEST_BASE_URL: &str = "https://pkg.boundaryml.com/manifest/v1";
const DOWNLOAD_TIMEOUT: Duration = Duration::from_mins(10);
const DOWNLOAD_ATTEMPTS: u32 = 3;

pub const SUPPORTED_RELEASE_TARGETS: &[&str] = &[
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "aarch64-unknown-linux-gnu",
    "aarch64-unknown-linux-musl",
    "x86_64-unknown-linux-gnu",
    "x86_64-unknown-linux-musl",
    "x86_64-pc-windows-msvc",
    "aarch64-pc-windows-msvc",
];

/// Non-host compilation targets whose runtime and stdlib archives are published
/// under `ToolchainManifest.target_libs` and fetched on demand.
pub const SUPPORTED_TARGET_LIB_TRIPLES: &[&str] = &["wasm32-unknown-unknown"];

#[derive(Debug, Clone)]
pub struct ReleaseSpec {
    pub version: String,
    pub target: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Product {
    Toolchain,
    Wrapper,
}

impl Product {
    pub fn tag_prefix(self) -> &'static str {
        match self {
            Product::Toolchain => "baml-language",
            Product::Wrapper => "baml-wrapper",
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum FetchError {
    #[error("network error fetching {url}: {source}")]
    Network { url: String, source: reqwest::Error },
    #[error("HTTP {status} fetching {url}")]
    HttpStatus {
        url: String,
        status: reqwest::StatusCode,
    },
    #[error("manifest 404 for version {version} (not released yet?)")]
    ManifestNotFound { version: String },
    #[error("manifest schema {got} not supported (max {max}); run `baml self update`")]
    ManifestSchemaTooNew { got: u32, max: u32 },
    #[error("target {target} not built for version {version}")]
    TargetNotInManifest { target: String, version: String },
    #[error("sha256 mismatch for {url}: expected {expected}, got {got}")]
    ChecksumMismatch {
        url: String,
        expected: String,
        got: String,
    },
    #[error("archive missing expected binary {name}")]
    BinaryNotInArchive { name: String },
    #[error("archive contains unsafe path {path}")]
    UnsafeArchivePath { path: String },
    #[error("invalid release manifest: {0}")]
    InvalidManifest(String),
    #[error("disk error: {0}")]
    Io(#[from] std::io::Error),
    #[error("zip archive error: {0}")]
    Zip(#[from] zip::result::ZipError),
}

#[derive(Debug, Clone)]
pub struct Fetcher {
    pub spec: ReleaseSpec,
    pub product: Product,
    artifact: Artifact,
}

impl Fetcher {
    pub fn from_artifact(spec: ReleaseSpec, product: Product, artifact: Artifact) -> Self {
        Self {
            spec,
            product,
            artifact,
        }
    }

    /// Resolve the toolchain archive for `spec` through the release manifest
    /// (`$BAML_MANIFEST_BASE_URL/version/<version>.json`), the same source the
    /// wrapper installs toolchains from. That archive also carries the pack
    /// host binary.
    pub fn from_toolchain_manifest(spec: ReleaseSpec) -> Result<Self, FetchError> {
        let url = format!("{}/version/{}.json", manifest_base_url(), spec.version);
        let bytes = download_bytes(&url).map_err(|err| match err {
            FetchError::ManifestNotFound { .. } => FetchError::ManifestNotFound {
                version: spec.version.clone(),
            },
            other => other,
        })?;
        let manifest: ToolchainManifest = serde_json::from_slice(&bytes)
            .map_err(|err| FetchError::InvalidManifest(format!("{url}: {err}")))?;
        if manifest.schema > MANIFEST_SCHEMA {
            return Err(FetchError::ManifestSchemaTooNew {
                got: manifest.schema,
                max: MANIFEST_SCHEMA,
            });
        }
        manifest
            .validate()
            .map_err(|err| FetchError::InvalidManifest(format!("{url}: {err}")))?;
        if manifest.version != spec.version {
            return Err(FetchError::InvalidManifest(format!(
                "{url}: manifest version {} does not match requested version {}",
                manifest.version, spec.version
            )));
        }
        let artifact = manifest
            .artifacts
            .get(&spec.target)
            .or_else(|| {
                manifest
                    .target_libs
                    .as_ref()
                    .and_then(|libs| libs.get(&spec.target))
            })
            .cloned()
            .ok_or_else(|| FetchError::TargetNotInManifest {
                target: spec.target.clone(),
                version: spec.version.clone(),
            })?;
        Ok(Self::from_artifact(spec, Product::Toolchain, artifact))
    }

    pub fn artifact_url(&self) -> String {
        self.artifact.url.clone()
    }

    /// Download the release archive and verify its checksum, *without*
    /// validating the full product layout. Callers that only need a single
    /// binary out of the archive (`fetch_binary`) don't care whether the
    /// archive also ships the vsix or playground assets: extracting one entry
    /// by name into memory is safe regardless of the surrounding layout, and
    /// the checksum is what guarantees authenticity.
    fn download_and_verify(&self) -> Result<Vec<u8>, FetchError> {
        let url = self.artifact_url();
        let archive = download_bytes(&url).map_err(|err| match err {
            FetchError::ManifestNotFound { .. } => FetchError::HttpStatus {
                url: url.clone(),
                status: reqwest::StatusCode::NOT_FOUND,
            },
            other => other,
        })?;
        verify_sha256(&archive, &url, &self.artifact.sha256)?;
        Ok(archive)
    }

    /// Pull a single binary out of the release archive. Used by `baml pack`
    /// (to embed `baml-pack-host`). Deliberately skips archive layout
    /// validation: requiring the playground assets / vsix here would make
    /// `baml pack` fail on an archive that has a perfectly good host binary.
    /// Extraction itself errors with
    /// `BinaryNotInArchive` if the requested binary is absent.
    pub fn fetch_binary(&self, binary_name: &str) -> Result<Vec<u8>, FetchError> {
        let url = self.artifact_url();
        let archive = self.download_and_verify()?;
        extract_binary_from_archive(&archive, &url, binary_name)
    }

    /// Pull every regular file under `prefix` (a relative directory such as
    /// `lib/x86_64-unknown-linux-musl`) out of the release archive. Used by
    /// `--native --target <T>` to fetch the target's runtime and stdlib
    /// archives. Paths are returned relative to `prefix`; any entry that
    /// would escape it is rejected.
    pub fn fetch_dir(&self, prefix: &str) -> Result<Vec<(PathBuf, Vec<u8>)>, FetchError> {
        let url = self.artifact_url();
        let archive = self.download_and_verify()?;
        extract_dir_from_archive(&archive, &url, prefix)
    }
}

pub fn manifest_base_url() -> String {
    baml_env::raw_var("BAML_MANIFEST_BASE_URL")
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_MANIFEST_BASE_URL.to_string())
        .trim_end_matches('/')
        .to_string()
}

pub fn release_host_target_triple() -> Result<&'static str> {
    #[cfg(target_env = "musl")]
    const IS_MUSL: bool = true;
    #[cfg(not(target_env = "musl"))]
    const IS_MUSL: bool = false;

    match (std::env::consts::OS, std::env::consts::ARCH, IS_MUSL) {
        ("macos", "aarch64", _) => Ok("aarch64-apple-darwin"),
        ("macos", "x86_64", _) => Ok("x86_64-apple-darwin"),
        ("linux", "aarch64", true) => Ok("aarch64-unknown-linux-musl"),
        ("linux", "aarch64", false) => Ok("aarch64-unknown-linux-gnu"),
        ("linux", "x86_64", true) => Ok("x86_64-unknown-linux-musl"),
        ("linux", "x86_64", false) => Ok("x86_64-unknown-linux-gnu"),
        ("windows", "x86_64", _) => Ok("x86_64-pc-windows-msvc"),
        ("windows", "aarch64", _) => Ok("aarch64-pc-windows-msvc"),
        (os, arch, _) => anyhow::bail!(
            "no released BAML artifact is available for {arch}-{os}. \
             Install the matching toolchain via `baml toolchain install <version>`."
        ),
    }
}

pub fn validate_release_target_triple(target: &str) -> Result<&str> {
    if SUPPORTED_RELEASE_TARGETS.contains(&target) {
        Ok(target)
    } else {
        anyhow::bail!(
            "unsupported release target `{target}`. Supported targets: {}",
            SUPPORTED_RELEASE_TARGETS.join(", ")
        )
    }
}

/// Validate a target triple eligible for on-demand `lib/<target>/` download
/// (either a host release target or a target-only library triple such as
/// `wasm32-unknown-unknown`).
pub fn validate_target_lib_triple(target: &str) -> Result<&str> {
    if SUPPORTED_RELEASE_TARGETS.contains(&target) || SUPPORTED_TARGET_LIB_TRIPLES.contains(&target)
    {
        Ok(target)
    } else {
        anyhow::bail!(
            "unsupported target `{target}`. Supported targets: {}, {}",
            SUPPORTED_RELEASE_TARGETS.join(", "),
            SUPPORTED_TARGET_LIB_TRIPLES.join(", ")
        )
    }
}

pub fn release_archive_filename(product: Product, version: &str, target: &str) -> String {
    let ext = if target.ends_with("windows-msvc") {
        "zip"
    } else {
        "tar.gz"
    };
    format!("{}-{version}-{target}.{ext}", product.tag_prefix())
}

pub fn validate_sha256(hash: &str) -> Result<String> {
    if hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(hash.to_ascii_lowercase())
    } else {
        anyhow::bail!("invalid SHA-256 checksum `{hash}`")
    }
}

pub fn verify_release_archive_checksum_text(
    archive_bytes: &[u8],
    archive_url: &str,
    checksum_text: &str,
) -> Result<(), FetchError> {
    let archive_name = archive_url.rsplit('/').next().unwrap_or(archive_url);
    let expected = parse_release_checksum(checksum_text, archive_name).map_err(|_| {
        FetchError::BinaryNotInArchive {
            name: archive_name.to_string(),
        }
    })?;
    let got = format!("{:x}", Sha256::digest(archive_bytes));
    compare_sha256(archive_url, &expected, &got)
}

pub fn verify_sha256(
    archive_bytes: &[u8],
    archive_url: &str,
    expected: &str,
) -> Result<(), FetchError> {
    let expected = validate_sha256(expected).map_err(|_| FetchError::ChecksumMismatch {
        url: archive_url.to_string(),
        expected: expected.to_string(),
        got: "invalid sha256".to_string(),
    })?;
    let got = format!("{:x}", Sha256::digest(archive_bytes));
    compare_sha256(archive_url, &expected, &got)
}

fn compare_sha256(archive_url: &str, expected: &str, got: &str) -> Result<(), FetchError> {
    if got != expected {
        return Err(FetchError::ChecksumMismatch {
            url: archive_url.to_string(),
            expected: expected.to_string(),
            got: got.to_string(),
        });
    }
    Ok(())
}

pub fn parse_release_checksum(checksum_text: &str, archive_name: &str) -> Result<String> {
    for line in checksum_text.lines() {
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(name) = parts.next() else {
            continue;
        };
        if name == archive_name {
            return validate_sha256(hash);
        }
    }
    anyhow::bail!("Checksum file did not contain an entry for {archive_name}")
}

/// Accept secure downloads and explicit loopback HTTP development servers.
pub fn validate_download_url(value: &str) -> Result<()> {
    let url = reqwest::Url::parse(value)?;
    let loopback = matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "::1"));
    if url.scheme() != "https"
        && !(url.scheme() == "http"
            && loopback
            && url.username().is_empty()
            && url.password().is_none())
    {
        anyhow::bail!("URL must use HTTPS (HTTP is allowed only on loopback)");
    }
    Ok(())
}

fn validate_redirect_url(next: &reqwest::Url, previous: &[reqwest::Url]) -> Result<()> {
    validate_download_url(next.as_str())?;
    if next.scheme() != "https" && previous.iter().any(|url| url.scheme() == "https") {
        anyhow::bail!("HTTPS downloads must not redirect to HTTP");
    }
    Ok(())
}

/// Validate every release redirect and preserve HTTPS transport.
pub fn release_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() > 10 {
            return attempt.error("too many release download redirects");
        }
        match validate_redirect_url(attempt.url(), attempt.previous()) {
            Ok(()) => attempt.follow(),
            Err(error) => attempt.error(error.to_string()),
        }
    })
}

fn download_bytes(url: &str) -> Result<Vec<u8>, FetchError> {
    validate_download_url(url).map_err(|error| FetchError::InvalidManifest(error.to_string()))?;
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(DOWNLOAD_TIMEOUT)
        .user_agent("baml-release/1")
        .redirect(release_redirect_policy())
        .build()
        .map_err(|source| FetchError::Network {
            url: url.to_string(),
            source,
        })?;

    let mut last_error = None;
    for attempt in 1..=DOWNLOAD_ATTEMPTS {
        match client.get(url).send() {
            Ok(response) if response.status() == reqwest::StatusCode::NOT_FOUND => {
                return Err(FetchError::ManifestNotFound {
                    version: url.to_string(),
                });
            }
            Ok(response) if response.status().is_success() => {
                return response
                    .bytes()
                    .map(|bytes| bytes.to_vec())
                    .map_err(|source| FetchError::Network {
                        url: url.to_string(),
                        source,
                    });
            }
            Ok(response)
                if response.status().is_server_error() || response.status().is_redirection() =>
            {
                if response.status().is_redirection() {
                    return Err(FetchError::HttpStatus {
                        url: url.to_string(),
                        status: response.status(),
                    });
                }
                last_error = response.error_for_status().err();
            }
            Ok(response) => {
                return response
                    .error_for_status()
                    .map(|_| Vec::new())
                    .map_err(|source| FetchError::Network {
                        url: url.to_string(),
                        source,
                    });
            }
            Err(source) => {
                last_error = Some(source);
            }
        }
        if attempt < DOWNLOAD_ATTEMPTS {
            thread::sleep(Duration::from_secs(2));
        }
    }
    if let Some(source) = last_error {
        Err(FetchError::Network {
            url: url.to_string(),
            source,
        })
    } else {
        Err(FetchError::HttpStatus {
            url: url.to_string(),
            status: reqwest::StatusCode::INTERNAL_SERVER_ERROR,
        })
    }
}

pub fn extract_binary_from_archive(
    archive_bytes: &[u8],
    url: &str,
    binary_name: &str,
) -> Result<Vec<u8>, FetchError> {
    if archive_url_is_zip(url) {
        extract_binary_from_zip(archive_bytes, binary_name)
    } else {
        extract_binary_from_tar_gz(archive_bytes, binary_name)
    }
}

fn extract_binary_from_tar_gz(
    archive_bytes: &[u8],
    binary_name: &str,
) -> Result<Vec<u8>, FetchError> {
    let decoder = flate2::read::GzDecoder::new(Cursor::new(archive_bytes));
    let mut archive = tar::Archive::new(decoder);
    for entry in archive.entries()? {
        let mut entry = entry?;
        if entry
            .path()
            .ok()
            .and_then(|path| path.file_name().map(|name| name == binary_name))
            .unwrap_or(false)
        {
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes)?;
            return Ok(bytes);
        }
    }
    Err(FetchError::BinaryNotInArchive {
        name: binary_name.to_string(),
    })
}

fn extract_binary_from_zip(archive_bytes: &[u8], binary_name: &str) -> Result<Vec<u8>, FetchError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(archive_bytes))?;
    for i in 0..archive.len() {
        let mut file = archive.by_index(i)?;
        if Path::new(file.name())
            .file_name()
            .map(|name| name == binary_name)
            .unwrap_or(false)
        {
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            return Ok(bytes);
        }
    }
    Err(FetchError::BinaryNotInArchive {
        name: binary_name.to_string(),
    })
}

/// Extract every regular file below `prefix` from a toolchain archive, keyed by
/// its path relative to `prefix`. Errors with `BinaryNotInArchive` when the
/// archive holds nothing below `prefix`.
pub fn extract_dir_from_archive(
    archive_bytes: &[u8],
    url: &str,
    prefix: &str,
) -> Result<Vec<(PathBuf, Vec<u8>)>, FetchError> {
    let prefix = Path::new(prefix.trim_matches('/'));
    let mut files = Vec::new();
    let mut take = |raw: &str, read: &mut dyn Read| -> Result<(), FetchError> {
        let path = Path::new(raw.trim_start_matches("./"));
        let Ok(relative) = path.strip_prefix(prefix) else {
            return Ok(());
        };
        if relative.as_os_str().is_empty() {
            return Ok(());
        }
        if !relative
            .components()
            .all(|component| matches!(component, std::path::Component::Normal(_)))
        {
            return Err(FetchError::UnsafeArchivePath {
                path: raw.to_string(),
            });
        }
        let mut bytes = Vec::new();
        read.read_to_end(&mut bytes)?;
        files.push((relative.to_path_buf(), bytes));
        Ok(())
    };
    if archive_url_is_zip(url) {
        let mut archive = zip::ZipArchive::new(Cursor::new(archive_bytes))?;
        for i in 0..archive.len() {
            let mut file = archive.by_index(i)?;
            if !file.is_file() {
                continue;
            }
            let name = file.name().replace('\\', "/");
            take(&name, &mut file)?;
        }
    } else {
        let decoder = flate2::read::GzDecoder::new(Cursor::new(archive_bytes));
        let mut archive = tar::Archive::new(decoder);
        for entry in archive.entries()? {
            let mut entry = entry?;
            if !entry.header().entry_type().is_file() {
                continue;
            }
            let name = entry.path()?.to_string_lossy().into_owned();
            take(&name, &mut entry)?;
        }
    }
    if files.is_empty() {
        return Err(FetchError::BinaryNotInArchive {
            name: format!("{}/", prefix.display()),
        });
    }
    Ok(files)
}

fn archive_url_is_zip(url: &str) -> bool {
    Path::new(url)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("zip"))
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    #[test]
    fn release_redirects_preserve_secure_transport() {
        let secure = reqwest::Url::parse("https://pkg.boundaryml.com/release").unwrap();
        let loopback = reqwest::Url::parse("http://127.0.0.1:1234/release").unwrap();
        let insecure = reqwest::Url::parse("http://example.com/release").unwrap();
        assert!(validate_redirect_url(&secure, std::slice::from_ref(&secure)).is_ok());
        assert!(validate_redirect_url(&loopback, std::slice::from_ref(&loopback)).is_ok());
        assert!(validate_redirect_url(&secure, std::slice::from_ref(&loopback)).is_ok());
        assert!(validate_redirect_url(&loopback, std::slice::from_ref(&secure)).is_err());
        assert!(validate_redirect_url(&insecure, &[secure]).is_err());
    }

    #[test]
    fn download_urls_require_https_or_loopback() {
        for url in [
            "https://example.com",
            "http://127.0.0.1:8000",
            "http://[::1]/manifest",
        ] {
            validate_download_url(url).unwrap();
        }
        for url in [
            "http://example.com",
            "http://127.0.0.1.example.com",
            "http://127.0.0.1@evil.example",
            "file:///tmp/manifest",
        ] {
            assert!(validate_download_url(url).is_err(), "{url}");
        }
    }

    #[test]
    fn baml_home_uses_non_empty_environment_value() {
        assert_eq!(
            baml_env::baml_home_from(
                Some(OsString::from("/custom/baml")),
                Some(PathBuf::from("/home/tester")),
            ),
            PathBuf::from("/custom/baml")
        );
    }

    #[test]
    fn baml_home_ignores_empty_environment_value() {
        assert_eq!(
            baml_env::baml_home_from(Some(OsString::new()), Some(PathBuf::from("/home/tester"))),
            PathBuf::from("/home/tester/.baml")
        );
    }

    #[test]
    fn baml_home_uses_home_directory_when_environment_value_is_absent() {
        assert_eq!(
            baml_env::baml_home_from(None, Some(PathBuf::from("/home/tester"))),
            PathBuf::from("/home/tester/.baml")
        );
    }

    #[test]
    fn baml_home_uses_relative_directory_when_no_home_is_available() {
        assert_eq!(baml_env::baml_home_from(None, None), PathBuf::from(".baml"));
    }

    #[test]
    fn test_release_archive_filename_uses_platform_extension() {
        assert_eq!(
            release_archive_filename(
                Product::Toolchain,
                "1.2.3-nightly.20260602.a",
                "x86_64-unknown-linux-gnu"
            ),
            "baml-language-1.2.3-nightly.20260602.a-x86_64-unknown-linux-gnu.tar.gz"
        );
        assert_eq!(
            release_archive_filename(Product::Wrapper, "0.1.0", "aarch64-pc-windows-msvc"),
            "baml-wrapper-0.1.0-aarch64-pc-windows-msvc.zip"
        );
    }

    #[test]
    fn test_verify_release_archive_checksum_text() {
        let archive_name = "baml-language-1.2.3-nightly.20260602.a-x86_64-unknown-linux-gnu.tar.gz";
        let archive_url = format!("https://example.com/releases/{archive_name}");
        let archive_bytes = b"fake archive bytes";
        let digest = format!("{:x}", Sha256::digest(archive_bytes));
        let checksum_text = format!("{digest}  {archive_name}\n");

        verify_release_archive_checksum_text(archive_bytes, &archive_url, &checksum_text).unwrap();

        let err =
            verify_release_archive_checksum_text(b"different bytes", &archive_url, &checksum_text)
                .unwrap_err();
        assert!(format!("{err}").contains("sha256 mismatch"));
    }

    #[test]
    fn test_validate_release_target_triple_accepts_supported_targets() {
        for target in SUPPORTED_RELEASE_TARGETS {
            assert_eq!(validate_release_target_triple(target).unwrap(), *target);
        }
    }

    #[test]
    fn test_validate_release_target_triple_rejects_unknown_target() {
        let err = validate_release_target_triple("wasm32-unknown-unknown").unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("unsupported release target"), "got: {msg}");
        assert!(msg.contains("aarch64-pc-windows-msvc"), "got: {msg}");
    }

    #[test]
    fn test_extract_binary_from_tar_gz() {
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        {
            let mut builder = tar::Builder::new(&mut gzip);
            let bytes = b"fake host";
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, "nested/baml-pack-host", &bytes[..])
                .unwrap();
            builder.finish().unwrap();
        }
        let archive = gzip.finish().unwrap();
        assert_eq!(
            extract_binary_from_archive(
                &archive,
                "https://example.com/baml-language-1.2.3-x86_64-unknown-linux-gnu.tar.gz",
                "baml-pack-host"
            )
            .unwrap(),
            b"fake host"
        );
    }

    #[test]
    fn test_extract_binary_from_zip() {
        use std::io::Write;

        let mut archive = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut archive);
            zip.start_file(
                "nested/baml-pack-host.exe",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            zip.write_all(b"fake windows host").unwrap();
            zip.finish().unwrap();
        }
        assert_eq!(
            extract_binary_from_archive(
                &archive.into_inner(),
                "https://example.com/baml-language-1.2.3-x86_64-pc-windows-msvc.zip",
                "baml-pack-host.exe"
            )
            .unwrap(),
            b"fake windows host"
        );
    }

    #[test]
    fn test_extract_dir_from_archive_takes_only_the_prefix() {
        use std::io::Write;

        let tar_url = "https://example.com/baml-language-1.2.3-x86_64-unknown-linux-musl.tar.gz";
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        {
            let mut builder = tar::Builder::new(&mut gzip);
            for (path, bytes) in [
                (
                    "./lib/x86_64-unknown-linux-musl/libbex2_runtime.a",
                    &b"runtime"[..],
                ),
                (
                    "./lib/x86_64-unknown-linux-musl/sysroot/libc.a",
                    &b"libc"[..],
                ),
                ("./lib/other/libbex2_runtime.a", &b"other"[..]),
                ("./bin/baml-cli", &b"cli"[..]),
            ] {
                let mut header = tar::Header::new_gnu();
                header.set_size(bytes.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                builder.append_data(&mut header, path, bytes).unwrap();
            }
            builder.finish().unwrap();
        }
        let mut files = extract_dir_from_archive(
            &gzip.finish().unwrap(),
            tar_url,
            "lib/x86_64-unknown-linux-musl",
        )
        .unwrap();
        files.sort();
        assert_eq!(
            files,
            vec![
                (PathBuf::from("libbex2_runtime.a"), b"runtime".to_vec()),
                (PathBuf::from("sysroot/libc.a"), b"libc".to_vec()),
            ]
        );

        let mut archive = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut archive);
            zip.start_file("bin/baml-cli.exe", zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"cli").unwrap();
            zip.finish().unwrap();
        }
        let err = extract_dir_from_archive(
            &archive.into_inner(),
            "https://example.com/baml-language-1.2.3-x86_64-pc-windows-msvc.zip",
            "lib/x86_64-pc-windows-msvc",
        )
        .unwrap_err();
        assert!(
            matches!(err, FetchError::BinaryNotInArchive { .. }),
            "got: {err}"
        );
    }
}
