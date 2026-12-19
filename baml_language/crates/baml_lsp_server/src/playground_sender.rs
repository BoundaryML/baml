use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use tokio::sync::broadcast;

use crate::{playground_notify::PlaygroundNotification, playground_ws::WsOutMessage};

#[derive(Clone, Default)]
pub struct OpenPlaygroundTarget {
    pub project: String,
    pub function_name: Option<String>,
    pub test_name: Option<String>,
    pub testset_name: Option<String>,
}

pub type SharedOpenTarget = Arc<Mutex<Option<OpenPlaygroundTarget>>>;

const BROWSER_SPAWN_DEBOUNCE: Duration = Duration::from_secs(5);

pub struct NativePlaygroundSender {
    broadcast_tx: broadcast::Sender<WsOutMessage>,
    lsp_sender: Arc<dyn baml_lsp::ClientSender>,
    playground_port: u16,
    open_in_browser: bool,
    current_open_target: SharedOpenTarget,
    last_browser_open: Mutex<Option<Instant>>,
}

impl NativePlaygroundSender {
    pub fn new(
        broadcast_tx: broadcast::Sender<WsOutMessage>,
        lsp_sender: Arc<dyn baml_lsp::ClientSender>,
        playground_port: u16,
        open_in_browser: bool,
        current_open_target: SharedOpenTarget,
    ) -> Self {
        Self {
            broadcast_tx,
            lsp_sender,
            playground_port,
            open_in_browser,
            current_open_target,
            last_browser_open: Mutex::new(None),
        }
    }

    fn claim_browser_open(&self) -> bool {
        let mut guard = self.last_browser_open.lock().unwrap();
        let now = Instant::now();
        if let Some(prev) = *guard
            && now.duration_since(prev) < BROWSER_SPAWN_DEBOUNCE
        {
            return false;
        }
        *guard = Some(now);
        true
    }
}

impl NativePlaygroundSender {
    pub fn send_playground_notification(&self, notification: &PlaygroundNotification) {
        if let PlaygroundNotification::OpenPlayground {
            ref project,
            ref function_name,
            ref test_name,
            ref testset_name,
        } = *notification
        {
            if self.open_in_browser {
                *self.current_open_target.lock().unwrap() = Some(OpenPlaygroundTarget {
                    project: project.clone(),
                    function_name: function_name.clone(),
                    test_name: test_name.clone(),
                    testset_name: testset_name.clone(),
                });

                let json = serde_json::to_value(notification).unwrap_or_default();
                let _ = self
                    .broadcast_tx
                    .send(WsOutMessage::PlaygroundNotification { notification: json });

                if self.broadcast_tx.receiver_count() == 0 && self.claim_browser_open() {
                    let url = format!("http://localhost:{}", self.playground_port);
                    std::thread::spawn(move || {
                        if let Err(e) = webbrowser::open(&url) {
                            tracing::error!("Failed to open browser at {}: {}", url, e);
                        }
                    });
                }
            } else {
                let params = serde_json::json!({
                    "port": self.playground_port,
                    "projectPath": project,
                    "functionName": function_name,
                    "testName": test_name,
                    "testsetName": testset_name,
                });
                if let Err(e) = self
                    .lsp_sender
                    .send_notification("baml/openPlayground", params)
                {
                    tracing::error!("Failed to send baml/openPlayground notification: {}", e);
                }
            }
            return;
        }

        if let PlaygroundNotification::ListProjects { ref projects } = *notification {
            let params = serde_json::json!({ "projects": projects });
            if let Err(e) = self
                .lsp_sender
                .send_notification("baml/listProjects", params)
            {
                tracing::error!("Failed to send baml/listProjects notification: {}", e);
            }
        }

        let json = serde_json::to_value(notification).unwrap_or_default();
        let _ = self
            .broadcast_tx
            .send(WsOutMessage::PlaygroundNotification { notification: json });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoopLspSender;
    impl baml_lsp::ClientSender for NoopLspSender {
        fn send_notification(
            &self,
            _: &str,
            _: serde_json::Value,
        ) -> Result<(), baml_lsp::LspError> {
            Ok(())
        }
    }

    fn browser_sender(
        broadcast_tx: broadcast::Sender<WsOutMessage>,
        target: SharedOpenTarget,
    ) -> NativePlaygroundSender {
        NativePlaygroundSender::new(
            broadcast_tx,
            Arc::new(NoopLspSender),
            4265,
            true,
            target,
        )
    }

    #[test]
    fn browser_open_playground_broadcasts_in_place_and_records_target() {
        let (tx, mut rx) = broadcast::channel(8);
        let target: SharedOpenTarget = Arc::new(Mutex::new(None));
        let sender = browser_sender(tx, target.clone());

        sender.send_playground_notification(&PlaygroundNotification::OpenPlayground {
            project: "/tmp/proj".to_string(),
            function_name: Some("Foo".to_string()),
            test_name: None,
            testset_name: None,
        });

        let WsOutMessage::PlaygroundNotification { notification } = rx
            .try_recv()
            .expect("open should broadcast to the connected page")
        else {
            panic!("expected a playground notification");
        };
        assert_eq!(notification["type"], "openPlayground");
        assert_eq!(notification["project"], "/tmp/proj");
        assert_eq!(notification["functionName"], "Foo");

        let recorded = target
            .lock()
            .unwrap()
            .clone()
            .expect("target recorded for RequestState replay");
        assert_eq!(recorded.project, "/tmp/proj");
        assert_eq!(recorded.function_name.as_deref(), Some("Foo"));
    }

    #[test]
    fn claim_browser_open_debounces_rapid_spawns() {
        let (tx, _rx) = broadcast::channel(8);
        let sender = browser_sender(tx, Arc::new(Mutex::new(None)));
        assert!(sender.claim_browser_open(), "first spawn allowed");
        assert!(
            !sender.claim_browser_open(),
            "second spawn within debounce suppressed"
        );
    }
}
