use serde_json::json;
use wiremock::{
    Mock, MockServer, Request, ResponseTemplate,
    matchers::{body_json, header, method, path, query_param},
};

use super::*;

const DASHBOARD: &str = "dsh_0123456789abcdef0123456789abcdef";
const VERSION: &str = "dsv_0123456789abcdef0123456789abcdef";
const REFRESH: &str = "bdry_session_native";
const ACCESS: &str = "bdry_session_access";

struct Servers {
    api: MockServer,
    control: MockServer,
    storage: MockServer,
}

impl Servers {
    async fn start() -> Self {
        let servers = Self {
            api: MockServer::start().await,
            control: MockServer::start().await,
            storage: MockServer::start().await,
        };
        Mock::given(method("POST"))
            .and(path("/v1/auth/refresh"))
            .and(body_json(json!({"refreshToken": REFRESH})))
            .respond_with(ResponseTemplate::new(200).set_body_json(session(ACCESS)))
            .expect(1)
            .mount(&servers.api)
            .await;
        servers
    }
    async fn run<T: Send + 'static>(
        &self,
        call: impl FnOnce(DashboardClient) -> T + Send + 'static,
    ) -> T {
        let api = self.api.uri();
        let control = self.control.uri();
        tokio::task::spawn_blocking(move || call(client(&api, &control)))
            .await
            .unwrap()
    }
    async fn project(&self) {
        Mock::given(method("GET"))
            .and(path("/v1/session"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({"organizations": [
                    {"slug": "acme", "projects": [{"id": "app", "name": "app"}]}
                ]})),
            )
            .mount(&self.control)
            .await;
    }
    async fn environment(&self) {
        Mock::given(method("GET"))
            .and(path("/v1/environment-lookup"))
            .and(query_param("project", "acme/app"))
            .and(query_param("environment", "production"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"projectId": "app", "environmentId": "env-production"})),
            )
            .expect(1)
            .mount(&self.control)
            .await;
    }
    async fn credentials(&self, storage_token: &str) {
        let api = self.api.received_requests().await.unwrap();
        assert_eq!(api.len(), 1);
        assert!(!api[0].headers.contains_key("authorization"));
        for request in self.control.received_requests().await.unwrap() {
            assert_eq!(
                request.headers.get("authorization").unwrap(),
                &format!("Bearer {ACCESS}")
            );
            assert!(!String::from_utf8_lossy(&request.body).contains(REFRESH));
        }
        for request in self.storage.received_requests().await.unwrap() {
            assert_eq!(
                request.headers.get("authorization").unwrap(),
                &format!("Bearer {storage_token}")
            );
            assert!(!format!("{:?}", request.headers).contains(REFRESH));
            assert!(!format!("{:?}", request.headers).contains(ACCESS));
        }
    }
}

fn client(api: &str, control: &str) -> DashboardClient {
    DashboardClient::new(Endpoint::parse(control).unwrap(), Client::new(Endpoint::parse(api).unwrap()).unwrap(),
        serde_json::from_value(json!({"refreshToken": REFRESH, "caller": {"userId": "user", "email": "user@example.test"}})).unwrap()).unwrap()
}
fn session(token: &str) -> Value {
    json!({"accessToken": token, "refreshToken": REFRESH, "expiresAt": 4_102_444_800_u64, "caller": {"userId": "user", "email": "user@example.test"}})
}
fn lookup() -> DashboardLookup {
    DashboardLookup::Key {
        project: "acme/app".into(),
        key: "overview".into(),
    }
}
fn publication(expected: Option<u64>) -> Publication {
    Publication {
        lookup: if expected.is_some() {
            DashboardLookup::Id(DASHBOARD.into())
        } else {
            lookup()
        },
        environment: "production".into(),
        name: "Overview".into(),
        expected_version: expected,
    }
}
fn pending(storage: &str) -> Value {
    json!({"dashboardId": DASHBOARD, "versionId": VERSION, "dataPlaneUrl": storage, "uploadToken": "upload-secret", "expiresAt": 4_102_444_800_u64})
}
fn metadata(html: &[u8], version: u64) -> Value {
    json!({"id": DASHBOARD, "projectId": "app", "key": "overview", "latest": {"id": VERSION, "version": version,
        "name": "Overview", "createdBy": "user", "createdAt": 1, "sha256": hex::encode(Sha256::digest(html)), "size": html.len()}})
}
fn read_access(storage: &str) -> Value {
    json!({"bundleId": VERSION, "dataPlaneUrl": storage, "accessToken": "read-secret", "expiresAt": 4_102_444_800_u64})
}

#[tokio::test]
async fn publication_uses_separate_credentials_and_exact_bytes_for_create_and_update() {
    for expected in [None, Some(4)] {
        let servers = Servers::start().await;
        if expected.is_none() {
            servers.environment().await;
        }
        let html = b"<!doctype html>\n<h1>Private dashboard</h1>".to_vec();
        let mut body = json!({"name": "Overview", "sha256": hex::encode(Sha256::digest(&html)), "size": html.len()});
        let prepare = if let Some(expected) = expected {
            body["expectedVersion"] = json!(expected);
            format!("/v1/dashboards/{DASHBOARD}/versions")
        } else {
            body["key"] = json!("overview");
            body["environmentId"] = json!("env-production");
            "/v1/projects/app/dashboards".into()
        };
        Mock::given(method("POST"))
            .and(path(&prepare))
            .and(body_json(body))
            .respond_with(ResponseTemplate::new(201).set_body_json(pending(&servers.storage.uri())))
            .expect(1)
            .mount(&servers.control)
            .await;
        Mock::given(method("PUT"))
            .and(path(format!("/v1/dashboard-versions/{VERSION}/bundle")))
            .and(header("content-type", "text/html"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_secs(2))
                    .set_body_json(metadata(&html, expected.map_or(1, |version| version + 1))),
            )
            .expect(1)
            .mount(&servers.storage)
            .await;
        let sent = html.clone();
        let published = servers
            .run(move |mut client| {
                client.http = reqwest::blocking::Client::builder()
                    .timeout(Duration::from_secs(1))
                    .redirect(reqwest::redirect::Policy::none())
                    .build()
                    .unwrap();
                client.publish_dashboard(&publication(expected), sent)
            })
            .await
            .unwrap();
        assert_eq!(
            published.latest.version,
            expected.map_or(1, |version| version + 1)
        );
        assert_eq!(
            servers.storage.received_requests().await.unwrap()[0].body,
            html
        );
        let control = servers.control.received_requests().await.unwrap();
        assert_eq!(control.len(), if expected.is_some() { 1 } else { 2 });
        assert!(
            control.iter().all(
                |request| !String::from_utf8_lossy(&request.body).contains("Private dashboard")
            )
        );
        servers.credentials("upload-secret").await;
    }
}

#[tokio::test]
async fn rejected_preparation_never_uploads_and_public_errors_redact_the_session() {
    for status in [403, 404, 409, 503] {
        let servers = Servers::start().await;
        Mock::given(method("POST")).and(path(format!("/v1/dashboards/{DASHBOARD}/versions")))
            .respond_with(ResponseTemplate::new(status).insert_header("Retry-After", "7").set_body_json(json!({
                "code": "PERMISSION_REQUIRED", "retryable": false, "message": format!("denied {REFRESH} {ACCESS}")
            }))).expect(1).mount(&servers.control).await;
        let error = servers
            .run(|client| client.publish_dashboard(&publication(Some(1)), b"html".to_vec()))
            .await
            .unwrap_err();
        assert_eq!(error.status().unwrap().as_u16(), status);
        assert_eq!(
            error.http_failure().unwrap().retry_after,
            Some(Duration::from_secs(7))
        );
        assert_eq!(
            error.http_failure().unwrap().body.as_ref().unwrap().code,
            "PERMISSION_REQUIRED"
        );
        assert!(!format!("{error:?} {error}").contains(REFRESH));
        assert!(!format!("{error:?} {error}").contains(ACCESS));
        assert!(
            servers
                .storage
                .received_requests()
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(servers.control.received_requests().await.unwrap().len(), 1);
    }
}

#[tokio::test]
async fn untrusted_upload_locations_and_expired_tokens_never_receive_a_credential() {
    for (field, value) in [
        ("versionId", json!("../secret")),
        ("dashboardId", json!("../secret")),
        ("dataPlaneUrl", json!("http://remote.example.test")),
        ("dataPlaneUrl", json!("https://secret@example.test")),
        ("expiresAt", json!(0)),
    ] {
        let servers = Servers::start().await;
        let mut response = pending(&servers.storage.uri());
        response[field] = value;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(201).set_body_json(response))
            .expect(1)
            .mount(&servers.control)
            .await;
        assert!(
            servers
                .run(|client| client.publish_dashboard(&publication(Some(1)), b"html".to_vec()))
                .await
                .is_err()
        );
        assert!(
            servers
                .storage
                .received_requests()
                .await
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn upload_budget_scales_with_size_and_respects_capability_expiry() {
    let lifetime = Duration::from_mins(15);
    assert_eq!(
        upload_timeout(20 * 1024 * 1024, lifetime),
        Duration::from_secs(350)
    );
    assert_eq!(upload_timeout(u64::MAX, lifetime), Duration::from_mins(10));
    assert_eq!(
        upload_timeout(20 * 1024 * 1024, Duration::from_millis(1234)),
        Duration::from_millis(1234)
    );
}

#[tokio::test]
async fn get_downloads_exact_bytes_with_only_the_read_capability_and_delete_uses_access() {
    let servers = Servers::start().await;
    servers.project().await;
    let html = b"<!doctype html>\n<h1>Private saved dashboard</h1>";
    let mut renamed = metadata(html, 2);
    renamed["latest"]["id"] = json!("dsv_ffffffffffffffffffffffffffffffff");
    Mock::given(method("GET"))
        .and(path("/v1/projects/app/dashboards/overview"))
        .respond_with(ResponseTemplate::new(200).set_body_json(renamed))
        .expect(3)
        .mount(&servers.control)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/v1/dashboards/{DASHBOARD}/bundle-access")))
        .and(query_param("version", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(read_access(&servers.storage.uri())))
        .expect(1)
        .mount(&servers.control)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/v1/dashboard-versions/{VERSION}/bundle")))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(html.as_slice()))
        .expect(1)
        .mount(&servers.storage)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("/v1/dashboards/{DASHBOARD}/delete")))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&servers.control)
        .await;
    servers
        .run(move |client| {
            assert!(
                client
                    .get_dashboard(&lookup(), false)
                    .unwrap()
                    .html
                    .is_none()
            );
            assert_eq!(
                client.get_dashboard(&lookup(), true).unwrap().html.unwrap(),
                html
            );
            assert_eq!(client.delete_dashboard(&lookup()).unwrap(), DASHBOARD);
        })
        .await;
    servers.credentials("read-secret").await;
    let deleted = servers
        .control
        .received_requests()
        .await
        .unwrap()
        .into_iter()
        .find(|request| request.method == reqwest::Method::POST)
        .unwrap();
    assert!(deleted.body.is_empty());
}

#[tokio::test]
async fn invalid_read_capabilities_and_tampered_downloads_are_rejected() {
    for invalid in ["url", "id", "expiry", "hash", "size"] {
        let servers = Servers::start().await;
        Mock::given(method("GET"))
            .and(path(format!("/v1/dashboards/{DASHBOARD}")))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({"dashboard": metadata(b"html", 2), "versions": []})),
            )
            .expect(1)
            .mount(&servers.control)
            .await;
        let mut access = read_access(&servers.storage.uri());
        match invalid {
            "url" => access["dataPlaneUrl"] = json!("http://remote.example.test"),
            "id" => access["bundleId"] = json!("../secret"),
            "expiry" => access["expiresAt"] = json!(0),
            _ => {}
        }
        Mock::given(method("GET"))
            .and(path(format!("/v1/dashboards/{DASHBOARD}/bundle-access")))
            .respond_with(ResponseTemplate::new(200).set_body_json(access))
            .expect(1)
            .mount(&servers.control)
            .await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200).set_body_string(if invalid == "hash" {
                    "xxxx"
                } else {
                    "wrong"
                }),
            )
            .expect(u64::from(matches!(invalid, "hash" | "size")))
            .mount(&servers.storage)
            .await;
        let error = servers
            .run(|client| {
                client
                    .get_dashboard(&DashboardLookup::Id(DASHBOARD.into()), true)
                    .err()
                    .unwrap()
            })
            .await;
        assert!(!format!("{error:?} {error}").contains("read-secret"));
    }
}

#[tokio::test]
async fn read_and_delete_denials_preserve_status_and_redact_the_login() {
    for operation in ["get", "delete"] {
        let servers = Servers::start().await;
        Mock::given(path(if operation == "get" {
            format!("/v1/dashboards/{DASHBOARD}")
        } else {
            format!("/v1/dashboards/{DASHBOARD}/delete")
        }))
        .respond_with(
            ResponseTemplate::new(403)
                .set_body_json(json!({"code": "PERMISSION_REQUIRED", "retryable": false,
                "message": format!("denied {REFRESH} {ACCESS}")})),
        )
        .expect(1)
        .mount(&servers.control)
        .await;
        let error = servers
            .run(move |client| {
                let lookup = DashboardLookup::Id(DASHBOARD.into());
                if operation == "get" {
                    client.get_dashboard(&lookup, true).err().unwrap()
                } else {
                    client.delete_dashboard(&lookup).unwrap_err()
                }
            })
            .await;
        assert_eq!(error.status(), Some(StatusCode::FORBIDDEN));
        assert!(!format!("{error:?} {error}").contains(REFRESH));
        assert!(!format!("{error:?} {error}").contains(ACCESS));
        assert!(
            servers
                .storage
                .received_requests()
                .await
                .unwrap()
                .is_empty()
        );
    }
}

#[tokio::test]
async fn delete_by_id_does_not_need_read_and_renews_a_refused_access_token_once() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let api = MockServer::start().await;
    let control = MockServer::start().await;
    let refreshes = Arc::new(AtomicUsize::new(0));
    let count = refreshes.clone();
    Mock::given(method("POST"))
        .and(path("/v1/auth/refresh"))
        .respond_with(move |_: &Request| {
            ResponseTemplate::new(200).set_body_json(session(
                if count.fetch_add(1, Ordering::SeqCst) == 0 {
                    ACCESS
                } else {
                    "bdry_session_renewed"
                },
            ))
        })
        .expect(2)
        .mount(&api)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("/v1/dashboards/{DASHBOARD}/delete")))
        .and(header("authorization", format!("Bearer {ACCESS}")))
        .respond_with(ResponseTemplate::new(401))
        .expect(1)
        .mount(&control)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("/v1/dashboards/{DASHBOARD}/delete")))
        .and(header("authorization", "Bearer bdry_session_renewed"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&control)
        .await;
    let api_url = api.uri();
    let control_url = control.uri();
    tokio::task::spawn_blocking(move || {
        assert_eq!(
            client(&api_url, &control_url)
                .delete_dashboard(&DashboardLookup::Id(DASHBOARD.into()))
                .unwrap(),
            DASHBOARD
        );
    })
    .await
    .unwrap();
    assert_eq!(refreshes.load(Ordering::SeqCst), 2);
    assert_eq!(control.received_requests().await.unwrap().len(), 2);
}

#[tokio::test]
async fn publication_rejects_metadata_for_a_different_bundle_or_project() {
    for field in ["version", "project"] {
        let servers = Servers::start().await;
        servers.environment().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(201).set_body_json(pending(&servers.storage.uri())))
            .expect(1)
            .mount(&servers.control)
            .await;
        let mut published = metadata(b"html", 1);
        if field == "version" {
            published["latest"]["id"] = json!("dsv_ffffffffffffffffffffffffffffffff");
        } else {
            published["projectId"] = json!("another-project");
        }
        Mock::given(method("PUT"))
            .respond_with(ResponseTemplate::new(200).set_body_json(published))
            .expect(1)
            .mount(&servers.storage)
            .await;
        assert!(
            servers
                .run(|client| client.publish_dashboard(&publication(None), b"html".to_vec()))
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn management_and_storage_redirects_never_receive_credentials() {
    for storage_redirect in [false, true] {
        let servers = Servers::start().await;
        let redirected = MockServer::start().await;
        let preparation = if storage_redirect {
            ResponseTemplate::new(201).set_body_json(pending(&servers.storage.uri()))
        } else {
            ResponseTemplate::new(307).insert_header("Location", redirected.uri())
        };
        Mock::given(method("POST"))
            .respond_with(preparation)
            .expect(1)
            .mount(&servers.control)
            .await;
        Mock::given(method("PUT"))
            .respond_with(ResponseTemplate::new(307).insert_header("Location", redirected.uri()))
            .expect(u64::from(storage_redirect))
            .mount(&servers.storage)
            .await;
        let error = servers
            .run(|client| client.publish_dashboard(&publication(Some(1)), b"html".to_vec()))
            .await
            .unwrap_err();
        assert_eq!(error.status(), Some(StatusCode::TEMPORARY_REDIRECT));
        assert!(redirected.received_requests().await.unwrap().is_empty());
    }
}
