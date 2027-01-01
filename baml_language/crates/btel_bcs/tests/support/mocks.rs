use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use tokio::sync::Notify;
use wiremock::{Mock, MockServer, Request, ResponseTemplate, matchers::method};

use super::support::response;

/// Answers every prepare with a plan that uploads each candidate not in `skips`.
pub(crate) fn plans(server: &MockServer, skips: &[u32]) -> Mock {
    let (base, skips) = (server.uri(), skips.to_vec());
    Mock::given(method("POST")).respond_with(move |request: &Request| {
        ResponseTemplate::new(200).set_body_json(response(request, &base, &skips))
    })
}

pub(crate) fn stores() -> Mock {
    Mock::given(method("PUT")).respond_with(ResponseTemplate::new(200))
}

/// Stores every upload, but refuses those to the paths `held` picks until the
/// flag is set. The notification says one of those arrived.
pub(crate) fn held_stores(
    held: impl Fn(&str) -> bool + Send + Sync + 'static,
) -> (Mock, Arc<Notify>, Arc<AtomicBool>) {
    let entered = Arc::new(Notify::new());
    let release = Arc::new(AtomicBool::new(false));
    let (observed, released) = (entered.clone(), release.clone());
    let mock = Mock::given(method("PUT")).respond_with(move |request: &Request| {
        if !held(request.url.path()) {
            return ResponseTemplate::new(200);
        }
        observed.notify_one();
        ResponseTemplate::new(if released.load(Ordering::Acquire) {
            200
        } else {
            503
        })
    });
    (mock, entered, release)
}
