use serde_json::json;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{body_json, header, method, path, query_param},
};

use super::*;

const DASHBOARD: &str = "dsh_0123456789abcdef0123456789abcdef";
const VERSION: &str = "dsv_0123456789abcdef0123456789abcdef";
const REFRESH: &str = "bdry_session_native";

struct Servers {
    api: MockServer,
    storage: MockServer,
}
impl Servers {
    async fn start() -> Self {
        Self {
            api: MockServer::start().await,
            storage: MockServer::start().await,
        }
    }
    async fn run<T: Send + 'static>(
        &self,
        call: impl FnOnce(DashboardClient) -> T + Send + 'static,
    ) -> T {
        let api = self.api.uri();
        tokio::task::spawn_blocking(move || call(client(&api)))
            .await
            .unwrap()
    }
    async fn credentials(&self, storage_token: &str) {
        for request in self.api.received_requests().await.unwrap() {
            let bundle = request.url.path().ends_with("/bundle");
            assert_eq!(
                request.headers.get("authorization").unwrap(),
                &format!("Bearer {}", if bundle { storage_token } else { REFRESH })
            );
        }
        assert!(self.storage.received_requests().await.unwrap().is_empty());
    }
}
fn client(api: &str) -> DashboardClient {
    DashboardClient::new(Endpoint::parse(api).unwrap(), serde_json::from_value(json!({"refreshToken": REFRESH, "caller": {"userId":"user", "email":"user@example.test"}})).unwrap()).unwrap()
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
        let html = b"<!doctype html>\n<h1>Private dashboard</h1>".to_vec();
        let mut body = json!({"name": "Overview", "sha256": hex::encode(Sha256::digest(&html)), "size": html.len()});
        let prepare = if let Some(expected) = expected {
            body["expectedVersion"] = json!(expected);
            format!("/v1/dashboards/{DASHBOARD}/versions")
        } else {
            body["key"] = json!("overview");
            body["environmentId"] = json!("production");
            "/v1/projects/acme%2Fapp/dashboards".into()
        };
        Mock::given(method("POST"))
            .and(path(&prepare))
            .and(body_json(body))
            .respond_with(ResponseTemplate::new(201).set_body_json({
                let mut value = pending(&servers.api.uri());
                value.as_object_mut().unwrap().remove("dataPlaneUrl");
                value
            }))
            .expect(1)
            .mount(&servers.api)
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
            .mount(&servers.api)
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
        let requests = servers.api.received_requests().await.unwrap();
        assert_eq!(
            requests
                .iter()
                .find(|request| request.method == reqwest::Method::PUT)
                .unwrap()
                .body,
            html
        );
        let control = servers.api.received_requests().await.unwrap();
        assert_eq!(control.len(), 2);
        assert!(
            control
                .iter()
                .filter(|request| request.method != reqwest::Method::PUT)
                .all(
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
                "code": "PERMISSION_REQUIRED", "retryable": false, "message": format!("denied {REFRESH}")
            }))).expect(1).mount(&servers.api).await;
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
        assert!(
            servers
                .storage
                .received_requests()
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(servers.api.received_requests().await.unwrap().len(), 1);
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
        let mut response = pending(&servers.api.uri());
        response[field] = value;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(201).set_body_json(response))
            .expect(1)
            .mount(&servers.api)
            .await;
        assert!(
            servers
                .run(|client| client.publish_dashboard(&publication(Some(1)), b"html".to_vec()))
                .await
                .is_err()
        );
        let requests = servers.api.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, reqwest::Method::POST);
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
async fn a_response_cannot_send_html_or_capabilities_to_a_different_endpoint() {
    for upload in [true, false] {
        let servers = Servers::start().await;
        if upload {
            Mock::given(method("POST"))
                .respond_with(
                    ResponseTemplate::new(201).set_body_json(pending(&servers.storage.uri())),
                )
                .mount(&servers.api)
                .await;
        } else {
            Mock::given(method("GET"))
                .and(path(format!("/v1/dashboards/{DASHBOARD}")))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(json!({"dashboard":metadata(b"private HTML",1)})),
                )
                .mount(&servers.api)
                .await;
            Mock::given(method("GET"))
                .and(path(format!("/v1/dashboards/{DASHBOARD}/bundle-access")))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(read_access(&servers.storage.uri())),
                )
                .mount(&servers.api)
                .await;
        }
        let error = servers
            .run(move |client| {
                if upload {
                    client
                        .publish_dashboard(&publication(Some(1)), b"private HTML".to_vec())
                        .unwrap_err()
                } else {
                    client
                        .get_dashboard(&DashboardLookup::Id(DASHBOARD.into()), true)
                        .err()
                        .unwrap()
                }
            })
            .await;
        assert!(
            servers
                .storage
                .received_requests()
                .await
                .unwrap()
                .is_empty()
        );
        assert!(matches!(error, Error::Protocol(_)));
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
    let html = b"<!doctype html>\n<h1>Private saved dashboard</h1>";
    let mut renamed = metadata(html, 2);
    renamed["latest"]["id"] = json!("dsv_ffffffffffffffffffffffffffffffff");
    Mock::given(method("GET"))
        .and(path("/v1/projects/acme%2Fapp/dashboards/overview"))
        .respond_with(ResponseTemplate::new(200).set_body_json(renamed))
        .expect(3)
        .mount(&servers.api)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/v1/dashboards/{DASHBOARD}/bundle-access")))
        .and(query_param("version", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(read_access(&servers.api.uri())))
        .expect(1)
        .mount(&servers.api)
        .await;
    Mock::given(method("GET"))
        .and(path(format!("/v1/dashboard-versions/{VERSION}/bundle")))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(html.as_slice()))
        .expect(1)
        .mount(&servers.api)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("/v1/dashboards/{DASHBOARD}/delete")))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&servers.api)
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
        .api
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
            .mount(&servers.api)
            .await;
        let mut access = read_access(&servers.api.uri());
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
            .mount(&servers.api)
            .await;
        Mock::given(method("GET"))
            .and(path(format!("/v1/dashboard-versions/{VERSION}/bundle")))
            .respond_with(
                ResponseTemplate::new(200).set_body_string(if invalid == "hash" {
                    "xxxx"
                } else {
                    "wrong"
                }),
            )
            .expect(u64::from(matches!(invalid, "hash" | "size")))
            .mount(&servers.api)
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
                "message": format!("denied {REFRESH}")})),
        )
        .expect(1)
        .mount(&servers.api)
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
async fn a_refused_native_login_is_not_retried_or_sent_elsewhere() {
    let servers = Servers::start().await;
    Mock::given(method("POST"))
        .and(path(format!("/v1/dashboards/{DASHBOARD}/delete")))
        .respond_with(ResponseTemplate::new(401))
        .expect(1)
        .mount(&servers.api)
        .await;
    let error = servers
        .run(|client| client.delete_dashboard(&DashboardLookup::Id(DASHBOARD.into())))
        .await
        .unwrap_err();
    assert_eq!(error.status(), Some(StatusCode::UNAUTHORIZED));
    assert_eq!(servers.api.received_requests().await.unwrap().len(), 1);
    assert!(
        servers
            .storage
            .received_requests()
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn publication_rejects_metadata_for_a_different_bundle_or_project() {
    for field in ["version", "project"] {
        let servers = Servers::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(201).set_body_json(pending(&servers.api.uri())))
            .expect(1)
            .mount(&servers.api)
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
            .mount(&servers.api)
            .await;
        assert!(
            servers
                .run(|client| {
                    let mut publication = publication(None);
                    publication.lookup = DashboardLookup::Key {
                        project: "app".into(),
                        key: "overview".into(),
                    };
                    client.publish_dashboard(&publication, b"html".to_vec())
                })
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
            ResponseTemplate::new(201).set_body_json(pending(&servers.api.uri()))
        } else {
            ResponseTemplate::new(307).insert_header("Location", redirected.uri())
        };
        Mock::given(method("POST"))
            .respond_with(preparation)
            .expect(1)
            .mount(&servers.api)
            .await;
        Mock::given(method("PUT"))
            .respond_with(ResponseTemplate::new(307).insert_header("Location", redirected.uri()))
            .expect(u64::from(storage_redirect))
            .mount(&servers.api)
            .await;
        let error = servers
            .run(|client| client.publish_dashboard(&publication(Some(1)), b"html".to_vec()))
            .await
            .unwrap_err();
        assert_eq!(error.status(), Some(StatusCode::TEMPORARY_REDIRECT));
        assert!(redirected.received_requests().await.unwrap().is_empty());
    }
}
