//! Dashboard management and HTML use the configured API data plane. The saved login stays
//! at that endpoint; a transfer carries only its capability for one bundle.
use std::{
    io::Read as _,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use reqwest::{Method, StatusCode, blocking::Response};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{ApiErrorBody, Endpoint, Error, HttpFailure, Secret, StoredSession, error::Result};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_METADATA_BYTES: u64 = 1024 * 1024;
const MAX_ERROR_BYTES: u64 = 16 * 1024;

#[derive(Debug, Clone)]
pub enum DashboardLookup {
    Key { project: String, key: String },
    Id(String),
}

#[derive(Debug, Clone)]
pub struct Publication {
    pub lookup: DashboardLookup,
    pub environment: String,
    pub name: String,
    pub expected_version: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreparedVersion {
    dashboard_id: String,
    version_id: String,
    #[serde(default)]
    data_plane_url: Option<String>,
    upload_token: Secret,
    expires_at: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishedDashboard {
    pub id: String,
    pub project_id: String,
    pub key: String,
    pub latest: PublishedVersion,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishedVersion {
    pub id: String,
    pub name: String,
    pub created_by: String,
    pub created_at: u64,
    pub version: u64,
    pub sha256: String,
    pub size: u64,
}

pub struct RetrievedDashboard {
    pub dashboard: PublishedDashboard,
    pub html: Option<Vec<u8>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadAccess {
    #[serde(default)]
    data_plane_url: Option<String>,
    bundle_id: String,
    access_token: Secret,
    expires_at: u64,
}

pub struct DashboardClient {
    endpoint: Endpoint,
    login: StoredSession,
    http: reqwest::blocking::Client,
}

impl DashboardClient {
    pub fn new(endpoint: Endpoint, login: StoredSession) -> Result<Self> {
        require(
            login
                .refresh_token
                .expose()
                .starts_with(crate::credentials::SESSION_PREFIX),
            "Dashboard operations require a saved login; run baml cloud auth login",
        )?;
        Ok(Self {
            endpoint,
            login,
            http: reqwest::blocking::Client::builder()
                .timeout(REQUEST_TIMEOUT)
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(transport)?,
        })
    }

    fn url(&self, segments: &[&str]) -> Result<url::Url> {
        let mut url = url::Url::parse(self.endpoint.as_str())?;
        url.path_segments_mut()
            .map_err(|()| Error::Endpoint("Boundary API must be a base URL"))?
            .pop_if_empty()
            .extend(segments);
        Ok(url)
    }

    fn send(&self, method: &Method, url: &url::Url, body: Option<&Value>) -> Result<Response> {
        let mut request = self
            .http
            .request(method.clone(), url.clone())
            .bearer_auth(self.login.refresh_token.expose());
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().map_err(transport)?;
        if !response.status().is_success() {
            return Err(failure(response, &[self.login.refresh_token.expose()]).into());
        }
        Ok(response)
    }

    fn get<T: DeserializeOwned>(&self, url: &url::Url) -> Result<T> {
        read_json(self.send(&Method::GET, url, None)?)
    }

    fn metadata(&self, lookup: &DashboardLookup) -> Result<PublishedDashboard> {
        match lookup {
            DashboardLookup::Key { project, key } => {
                let dashboard: PublishedDashboard =
                    self.get(&self.url(&["v1", "projects", project, "dashboards", key])?)?;
                require(
                    dashboard_id(&dashboard.id)
                        && dashboard.key == *key
                        && (project.contains('/') || dashboard.project_id == *project),
                    "Boundary returned a different dashboard",
                )?;
                Ok(dashboard)
            }
            DashboardLookup::Id(id) => {
                #[derive(Deserialize)]
                struct History {
                    dashboard: PublishedDashboard,
                }
                require(dashboard_id(id), "Invalid dashboard ID")?;
                let history: History = self.get(&self.url(&["v1", "dashboards", id])?)?;
                require(
                    history.dashboard.id == *id,
                    "Boundary returned a different dashboard",
                )?;
                Ok(history.dashboard)
            }
        }
    }

    fn id(&self, lookup: &DashboardLookup) -> Result<String> {
        if let DashboardLookup::Id(id) = lookup {
            require(dashboard_id(id), "Invalid dashboard ID")?;
            return Ok(id.clone());
        }
        Ok(self.metadata(lookup)?.id)
    }

    /// Creation needs dashboards:write. An update by ID needs no dashboard read permission.
    pub fn publish_dashboard(
        &self,
        publication: &Publication,
        html: Vec<u8>,
    ) -> Result<PublishedDashboard> {
        require(!html.is_empty(), "Dashboard HTML is empty")?;
        let sha256 = hex::encode(Sha256::digest(&html));
        let size = html.len() as u64;
        let (url, body, expected_id, expected_project) = if let Some(expected) =
            publication.expected_version
        {
            let id = self.id(&publication.lookup)?;
            (
                self.url(&["v1", "dashboards", &id, "versions"])?,
                json!({"name": publication.name, "expectedVersion": expected, "sha256": sha256, "size": size}),
                Some(id),
                None,
            )
        } else {
            let DashboardLookup::Key { project, key } = &publication.lookup else {
                return Err(Error::Protocol("Create a dashboard with --key, not --id"));
            };
            (
                self.url(&["v1", "projects", project, "dashboards"])?,
                json!({"key": key, "name": publication.name, "environmentId": publication.environment, "sha256": sha256, "size": size}),
                None,
                Some(project.clone()),
            )
        };
        let upload: PreparedVersion = read_json(self.send(&Method::POST, &url, Some(&body))?)?;
        require(
            dashboard_id(&upload.dashboard_id) && version_id(&upload.version_id),
            "Boundary returned an invalid dashboard or version ID",
        )?;
        require(
            expected_id
                .as_ref()
                .is_none_or(|id| *id == upload.dashboard_id),
            "Boundary prepared a different dashboard",
        )?;
        let (storage, remaining) = self.dashboard_storage(
            upload
                .data_plane_url
                .as_deref()
                .unwrap_or(self.endpoint.as_str()),
            upload.expires_at,
        )?;
        let response = self
            .http
            .put(format!(
                "{}/v1/dashboard-versions/{}/bundle",
                storage.as_str(),
                upload.version_id
            ))
            .bearer_auth(upload.upload_token.expose())
            .header(reqwest::header::CONTENT_TYPE, "text/html")
            .body(html)
            .timeout(upload_timeout(size, remaining))
            .send()
            .map_err(transport)?;
        if !response.status().is_success() {
            return Err(self.storage_failure(response, &upload.upload_token).into());
        }
        let published: PublishedDashboard = read_json(response)?;
        require(
            published.id == upload.dashboard_id
                && published.latest.id == upload.version_id
                && published.latest.sha256 == sha256
                && published.latest.size == size,
            "Boundary published a different dashboard bundle",
        )?;
        require(
            expected_project
                .is_none_or(|project| project.contains('/') || project == published.project_id),
            "Boundary published a dashboard in a different project",
        )?;
        if let DashboardLookup::Key { key, .. } = &publication.lookup {
            require(
                published.key == *key,
                "Boundary published a different dashboard",
            )?;
        }
        require(
            publication.expected_version.unwrap_or(0).checked_add(1)
                == Some(published.latest.version),
            "Boundary published an unexpected dashboard version",
        )?;
        Ok(published)
    }

    fn dashboard_storage(&self, url: &str, expires_at: u64) -> Result<(Endpoint, Duration)> {
        let storage = Endpoint::parse(url)?;
        require(
            !self.endpoint.as_str().starts_with("https:") || storage.as_str().starts_with("https:"),
            "Boundary dashboard transfer cannot downgrade HTTPS",
        )?;
        let remaining = Duration::from_secs(expires_at)
            .checked_sub(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|_| Error::Protocol("System clock is before the Unix epoch"))?,
            )
            .filter(|time| !time.is_zero())
            .ok_or(Error::Protocol(
                "Dashboard capability expired; request it again",
            ))?;
        Ok((storage, remaining))
    }

    fn storage_failure(&self, response: Response, capability: &Secret) -> HttpFailure {
        failure(
            response,
            &[self.login.refresh_token.expose(), capability.expose()],
        )
    }

    /// Metadata needs dashboards:read; a bundle capability is requested only for a download.
    pub fn get_dashboard(
        &self,
        lookup: &DashboardLookup,
        download: bool,
    ) -> Result<RetrievedDashboard> {
        let dashboard = self.metadata(lookup)?;
        let html = if download {
            let mut url = self.url(&["v1", "dashboards", &dashboard.id, "bundle-access"])?;
            // Pin the read to the metadata's version, even if another save publishes meanwhile.
            url.query_pairs_mut()
                .append_pair("version", &dashboard.latest.version.to_string());
            let access: ReadAccess = self.get(&url)?;
            // A rename creates a metadata version that reuses an earlier bundle.
            require(
                version_id(&access.bundle_id),
                "Boundary returned an invalid dashboard bundle ID",
            )?;
            let (storage, remaining) = self.dashboard_storage(
                access
                    .data_plane_url
                    .as_deref()
                    .unwrap_or(self.endpoint.as_str()),
                access.expires_at,
            )?;
            let response = self
                .http
                .get(format!(
                    "{}/v1/dashboard-versions/{}/bundle",
                    storage.as_str(),
                    access.bundle_id
                ))
                .bearer_auth(access.access_token.expose())
                .timeout(upload_timeout(dashboard.latest.size, remaining))
                .send()
                .map_err(transport)?;
            if !response.status().is_success() {
                return Err(self.storage_failure(response, &access.access_token).into());
            }
            let mut html = Vec::new();
            response
                .take(dashboard.latest.size.saturating_add(1))
                .read_to_end(&mut html)
                .map_err(Error::Read)?;
            require(
                html.len() as u64 == dashboard.latest.size
                    && hex::encode(Sha256::digest(&html)) == dashboard.latest.sha256,
                "Boundary returned a different dashboard bundle",
            )?;
            Some(html)
        } else {
            None
        };
        Ok(RetrievedDashboard { dashboard, html })
    }

    /// Deletion by ID needs dashboards:delete alone. Resolving a key also needs dashboards:read.
    pub fn delete_dashboard(&self, lookup: &DashboardLookup) -> Result<String> {
        let id = self.id(lookup)?;
        let response = self.send(
            &Method::POST,
            &self.url(&["v1", "dashboards", &id, "delete"])?,
            None,
        )?;
        require(
            response.status() == StatusCode::NO_CONTENT,
            "Boundary returned an unexpected delete response",
        )?;
        Ok(id)
    }
}

// Allow slow uplinks at 64 KiB/s plus response time, bounded by ten minutes and the capability.
fn upload_timeout(size: u64, remaining: Duration) -> Duration {
    Duration::from_secs(30_u64.saturating_add(size.div_ceil(64 * 1024)).min(600)).min(remaining)
}

fn require(condition: bool, message: &'static str) -> Result<()> {
    if condition {
        Ok(())
    } else {
        Err(Error::Protocol(message))
    }
}

fn transport(error: reqwest::Error) -> Error {
    Error::Transport(error.without_url())
}

fn read_json<T: DeserializeOwned>(response: Response) -> Result<T> {
    let mut bytes = Vec::new();
    response
        .take(MAX_METADATA_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(Error::Read)?;
    require(
        bytes.len() as u64 <= MAX_METADATA_BYTES,
        "Boundary response exceeded the size limit",
    )?;
    serde_json::from_slice(&bytes).map_err(|_| Error::Protocol("Invalid Boundary response"))
}

fn failure(response: Response, secrets: &[&str]) -> HttpFailure {
    let mut failure = HttpFailure::new(response.status());
    failure.retry_after = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| {
            value
                .parse::<u64>()
                .ok()
                .map(Duration::from_secs)
                .or_else(|| {
                    httpdate::parse_http_date(value)
                        .ok()
                        .map(|at| at.duration_since(SystemTime::now()).unwrap_or_default())
                })
        });
    let mut bytes = Vec::new();
    if response
        .take(MAX_ERROR_BYTES + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 > MAX_ERROR_BYTES
    {
        return failure;
    }
    if let Ok(mut body) = serde_json::from_slice::<ApiErrorBody>(&bytes) {
        if body.code.is_empty()
            || body.code.len() > 128
            || !body
                .code
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
            || secrets
                .iter()
                .any(|secret| !secret.is_empty() && body.code.contains(secret))
        {
            return failure;
        }
        if let Some(message) = &mut body.message {
            for secret in secrets.iter().filter(|secret| !secret.is_empty()) {
                *message = message.replace(secret, "[REDACTED]");
            }
            *message = message
                .chars()
                .filter(|ch| {
                    (!ch.is_control() || *ch == '\n')
                        && !matches!(*ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                })
                .collect();
        }
        failure.body = Some(Arc::new(body));
    }
    failure
}

fn dashboard_id(value: &str) -> bool {
    prefixed_id(value, "dsh_")
}
fn version_id(value: &str) -> bool {
    prefixed_id(value, "dsv_")
}
fn prefixed_id(value: &str, prefix: &str) -> bool {
    value.strip_prefix(prefix).is_some_and(|id| {
        id.len() == 32
            && id
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    })
}

#[cfg(test)]
mod tests;
