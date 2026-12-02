//! Dashboard management uses the control plane. The saved login is refreshed only at its API
//! endpoint; storage requests carry a capability for one bundle, never the login.
use std::{
    io::Read as _,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use reqwest::{Method, StatusCode, blocking::Response};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{
    ApiErrorBody, Client, Endpoint, Error, HttpFailure, Secret, StoredSession, error::Result,
};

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
    data_plane_url: String,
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
    data_plane_url: String,
    bundle_id: String,
    access_token: Secret,
    expires_at: u64,
}

struct Access {
    token: Secret,
    expires_at: u64,
}

pub struct DashboardClient {
    control: Endpoint,
    api: Client,
    login: StoredSession,
    http: reqwest::blocking::Client,
    access: Mutex<Option<Access>>,
}

impl DashboardClient {
    pub fn new(control: Endpoint, api: Client, login: StoredSession) -> Result<Self> {
        require(
            login
                .refresh_token
                .expose()
                .starts_with(crate::credentials::SESSION_PREFIX),
            "Dashboard operations require a saved login; run baml cloud auth login",
        )?;
        Ok(Self {
            control,
            api,
            login,
            http: reqwest::blocking::Client::builder()
                .timeout(REQUEST_TIMEOUT)
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(transport)?,
            access: Mutex::new(None),
        })
    }

    fn token(&self) -> Result<Secret> {
        let timestamp = now()?;
        let mut access = self
            .access
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(access) = access
            .as_ref()
            .filter(|access| access.expires_at > timestamp)
        {
            return Ok(access.token.clone());
        }
        let session = self.api.refresh(&self.login)?;
        require(
            session.expires_at > now()?,
            "Boundary returned an expired login",
        )?;
        let token = session.access_token;
        *access = Some(Access {
            token: token.clone(),
            expires_at: session.expires_at,
        });
        Ok(token)
    }

    fn url(&self, segments: &[&str]) -> Result<url::Url> {
        let mut url = url::Url::parse(self.control.as_str())?;
        url.path_segments_mut()
            .map_err(|()| Error::Endpoint("Boundary control API must be a base URL"))?
            .pop_if_empty()
            .extend(segments);
        Ok(url)
    }

    fn send(&self, method: &Method, url: &url::Url, body: Option<&Value>) -> Result<Response> {
        for attempt in 0..2 {
            let token = self.token()?;
            let mut request = self
                .http
                .request(method.clone(), url.clone())
                .bearer_auth(token.expose());
            if let Some(body) = body {
                request = request.json(body);
            }
            let response = request.send().map_err(transport)?;
            // A refused access token changes nothing. Renew once at the login's own endpoint.
            if attempt == 0 && response.status() == StatusCode::UNAUTHORIZED {
                let mut access = self
                    .access
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if access
                    .as_ref()
                    .is_some_and(|access| access.token.expose() == token.expose())
                {
                    *access = None;
                }
                continue;
            }
            if !response.status().is_success() {
                return Err(failure(
                    response,
                    &[token.expose(), self.login.refresh_token.expose()],
                )
                .into());
            }
            return Ok(response);
        }
        unreachable!("the last request returns")
    }

    fn get<T: DeserializeOwned>(&self, url: &url::Url) -> Result<T> {
        read_json(self.send(&Method::GET, url, None)?)
    }

    fn project(&self, selected: &str) -> Result<String> {
        #[derive(Deserialize)]
        struct Session {
            organizations: Vec<Organization>,
        }
        #[derive(Deserialize)]
        struct Organization {
            slug: Option<String>,
            projects: Vec<Project>,
        }
        #[derive(Deserialize)]
        struct Project {
            id: String,
            name: String,
        }
        let (organization, project) = selected
            .split_once('/')
            .filter(|(org, project)| {
                !org.is_empty() && !project.is_empty() && !project.contains('/')
            })
            .ok_or(Error::Protocol(
                "Cloud project must be organization/project",
            ))?;
        let session: Session = self.get(&self.url(&["v1", "session"])?)?;
        session
            .organizations
            .into_iter()
            .filter(|org| org.slug.as_deref() == Some(organization))
            .flat_map(|org| org.projects)
            .find(|candidate| candidate.name == project)
            .map(|project| project.id)
            .ok_or_else(|| HttpFailure::new(StatusCode::NOT_FOUND).into())
    }

    fn metadata(&self, lookup: &DashboardLookup) -> Result<PublishedDashboard> {
        match lookup {
            DashboardLookup::Key { project, key } => {
                let project = self.project(project)?;
                let dashboard: PublishedDashboard =
                    self.get(&self.url(&["v1", "projects", &project, "dashboards", key])?)?;
                require(
                    dashboard_id(&dashboard.id)
                        && dashboard.key == *key
                        && dashboard.project_id == project,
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
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase")]
            struct Environment {
                project_id: String,
                environment_id: String,
            }
            let DashboardLookup::Key { project, key } = &publication.lookup else {
                return Err(Error::Protocol("Create a dashboard with --key, not --id"));
            };
            let mut lookup = self.url(&["v1", "environment-lookup"])?;
            lookup
                .query_pairs_mut()
                .append_pair("project", project)
                .append_pair("environment", &publication.environment);
            let environment: Environment = self.get(&lookup)?;
            (
                self.url(&["v1", "projects", &environment.project_id, "dashboards"])?,
                json!({"key": key, "name": publication.name, "environmentId": environment.environment_id, "sha256": sha256, "size": size}),
                None,
                Some(environment.project_id),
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
        let (storage, remaining) =
            self.dashboard_storage(&upload.data_plane_url, upload.expires_at)?;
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
            expected_project.is_none_or(|project| project == published.project_id),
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
            !self.control.as_str().starts_with("https:") || storage.as_str().starts_with("https:"),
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
        let access = self
            .access
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        failure(
            response,
            &[
                self.login.refresh_token.expose(),
                capability.expose(),
                access.as_ref().map_or("", |access| access.token.expose()),
            ],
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
            let (storage, remaining) =
                self.dashboard_storage(&access.data_plane_url, access.expires_at)?;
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

fn now() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Protocol("System clock is before the Unix epoch"))?
        .as_secs())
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
