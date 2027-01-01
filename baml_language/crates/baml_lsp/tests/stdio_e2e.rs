use std::{
    path::Path,
    time::{Duration, Instant},
};

use baml_lsp::{LspChannel, LspServer, ServerConfig, SubmitResult};
use lsp_server::{Message, Notification, Request, RequestId};
use lsp_types::Url;

/// Generous on purpose: every wait below is for *behavior*, and the first
/// one covers a cold type-check of the whole stdlib in a debug build, which
/// is ~20s on a developer machine. The budget exists to fail a hang, not to
/// measure speed.
const WAIT: Duration = Duration::from_secs(60);

struct Session {
    channel: LspChannel,
    transcript: Vec<Message>,
}

impl Session {
    fn new(server: &LspServer) -> Self {
        Self {
            channel: server.open_channel(),
            transcript: Vec::new(),
        }
    }

    fn send(&self, message: Message) -> SubmitResult {
        let started = Instant::now();
        let mut message = Some(message);
        loop {
            let next = message.take().expect("message available");
            match self.channel.submit(next.clone()) {
                SubmitResult::Backpressure => {
                    assert!(started.elapsed() < WAIT, "backpressure never cleared");
                    message = Some(next);
                    std::thread::sleep(Duration::from_millis(2));
                }
                other => return other,
            }
        }
    }

    fn wait_for<T>(&mut self, what: &str, pick: impl Fn(&[Message]) -> Option<T>) -> T {
        let started = Instant::now();
        loop {
            while let Ok(message) = self.channel.try_recv() {
                self.transcript.push(message);
            }
            if let Some(found) = pick(&self.transcript) {
                return found;
            }
            let remaining = WAIT.checked_sub(started.elapsed()).unwrap_or_else(|| {
                panic!(
                    "timed out waiting for {what}; transcript so far:\n{}",
                    self.render()
                )
            });
            match self
                .channel
                .recv_timeout(remaining.min(Duration::from_millis(50)))
            {
                Ok(message) => self.transcript.push(message),
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                    panic!(
                        "channel closed while waiting for {what}; transcript so far:\n{}",
                        self.render()
                    );
                }
            }
        }
    }

    fn render(&self) -> String {
        self.transcript
            .iter()
            .map(|message| match message {
                Message::Request(request) => {
                    format!("-> request {} {}", request.id, request.method)
                }
                Message::Response(response) => format!(
                    "<- response {} ok={} err={:?}",
                    response.id,
                    response.result.is_some(),
                    response.error.as_ref().map(|e| (e.code, e.message.clone()))
                ),
                Message::Notification(notification) => {
                    format!(
                        "<- notification {} {}",
                        notification.method, notification.params
                    )
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn response(&mut self, id: i32) -> lsp_server::Response {
        self.wait_for(&format!("response {id}"), |messages| {
            messages.iter().find_map(|message| match message {
                Message::Response(response) if response.id == RequestId::from(id) => {
                    Some(response.clone())
                }
                Message::Response(_) | Message::Request(_) | Message::Notification(_) => None,
            })
        })
    }

    fn diagnostics(
        &mut self,
        what: &str,
        uri: &Url,
        accept: impl Fn(&[lsp_types::Diagnostic]) -> bool,
    ) -> lsp_types::PublishDiagnosticsParams {
        self.wait_for(what, |messages| {
            messages.iter().rev().find_map(|message| match message {
                Message::Notification(notification)
                    if notification.method == "textDocument/publishDiagnostics" =>
                {
                    let params: lsp_types::PublishDiagnosticsParams =
                        serde_json::from_value(notification.params.clone()).ok()?;
                    (params.uri == *uri && accept(&params.diagnostics)).then_some(params)
                }
                Message::Notification(_) | Message::Request(_) | Message::Response(_) => None,
            })
        })
    }

    fn close(self) {
        self.channel.close();
    }
}

fn request(id: i32, method: &str, params: serde_json::Value) -> Message {
    Message::Request(Request {
        id: RequestId::from(id),
        method: method.to_string(),
        params,
    })
}

fn notification(method: &str, params: serde_json::Value) -> Message {
    Message::Notification(Notification::new(method.to_string(), params))
}

fn file_uri(path: &Path) -> Url {
    Url::from_file_path(path).expect("absolute path")
}

const VALID: &str = "class Point {\n    x: int\n    y: int\n}\n";
const BROKEN: &str = "class Broken {\n    v: NoSuchType\n}\n";
const FIXED: &str = "class Broken {\n    v: int\n}\n";

#[test]
fn stdio_transcript_end_to_end() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().canonicalize().unwrap();
    let src = workspace.join("baml_src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("main.baml"), VALID).unwrap();
    let broken_path = src.join("broken.baml");
    std::fs::write(&broken_path, BROKEN).unwrap();
    let broken_uri = file_uri(&broken_path);

    let server = LspServer::start(ServerConfig::default()).unwrap();
    let mut session = Session::new(&server);

    session.send(request(
        1,
        "initialize",
        serde_json::json!({
            "processId": null,
            "capabilities": {
                "general": { "positionEncodings": ["utf-16"] },
            },
            "workspaceFolders": [
                { "uri": file_uri(&workspace), "name": "ws" }
            ],
        }),
    ));
    let init = session.response(1);
    assert!(init.error.is_none(), "initialize failed: {:?}", init.error);
    assert!(
        init.result
            .as_ref()
            .and_then(|r| r.get("capabilities"))
            .is_some(),
        "initialize result carries capabilities: {init:?}"
    );
    session.send(notification("initialized", serde_json::json!({})));

    session.send(notification(
        "textDocument/didOpen",
        serde_json::json!({
            "textDocument": {
                "uri": broken_uri,
                "languageId": "baml",
                "version": 1,
                "text": BROKEN,
            }
        }),
    ));
    let published = session.diagnostics(
        "diagnostics for the broken file",
        &broken_uri,
        |diagnostics| !diagnostics.is_empty(),
    );
    assert_eq!(
        published.version,
        Some(1),
        "publication echoes the document version"
    );
    assert!(
        published
            .diagnostics
            .iter()
            .any(|d| d.severity == Some(lsp_types::DiagnosticSeverity::ERROR)),
        "the unresolved type is an error: {published:?}"
    );

    session.send(notification(
        "textDocument/didChange",
        serde_json::json!({
            "textDocument": { "uri": broken_uri, "version": 2 },
            "contentChanges": [ { "text": FIXED } ],
        }),
    ));
    let cleared = session.diagnostics(
        "empty diagnostics after the fix",
        &broken_uri,
        <[lsp_types::Diagnostic]>::is_empty,
    );
    assert_eq!(cleared.version, Some(2));

    session.send(request(
        2,
        "textDocument/formatting",
        serde_json::json!({
            "textDocument": { "uri": broken_uri },
            "options": { "tabSize": 4, "insertSpaces": true },
        }),
    ));
    let formatted = session.response(2);
    assert!(
        formatted.error.is_none(),
        "formatting failed: {:?}",
        formatted.error
    );

    session.send(request(3, "shutdown", serde_json::Value::Null));
    let shutdown = session.response(3);
    assert!(
        shutdown.error.is_none(),
        "shutdown failed: {:?}",
        shutdown.error
    );
    assert_eq!(
        session.send(notification("exit", serde_json::Value::Null)),
        SubmitResult::Exited { normal: true }
    );

    let response_ids: Vec<RequestId> = session
        .transcript
        .iter()
        .filter_map(|message| match message {
            Message::Response(response) => Some(response.id.clone()),
            Message::Request(_) | Message::Notification(_) => None,
        })
        .collect();
    assert_eq!(
        response_ids,
        vec![RequestId::from(1), RequestId::from(2), RequestId::from(3)],
        "{}",
        session.render()
    );
    let error_logs: Vec<&Message> = session
        .transcript
        .iter()
        .filter(|message| match message {
            Message::Notification(notification) => {
                notification.method == "window/logMessage"
                    && notification
                        .params
                        .get("type")
                        .and_then(|value| serde_json::from_value(value.clone()).ok())
                        == Some(lsp_types::MessageType::ERROR)
            }
            Message::Request(_) | Message::Response(_) => false,
        })
        .collect();
    assert!(
        error_logs.is_empty(),
        "no ERROR logMessage may reach the client: {error_logs:?}"
    );

    session.close();
}

#[test]
fn multi_session_overlay_handoff_over_public_channel() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().canonicalize().unwrap();
    let src = workspace.join("baml_src");
    std::fs::create_dir_all(&src).unwrap();
    let doc_path = src.join("shared.baml");
    std::fs::write(&doc_path, FIXED).unwrap();
    let doc_uri = file_uri(&doc_path);

    let server = LspServer::start(ServerConfig::default()).unwrap();
    let mut s1 = Session::new(&server);
    let mut s2 = Session::new(&server);

    for s in [&mut s1, &mut s2] {
        s.send(request(
            1,
            "initialize",
            serde_json::json!({
                "processId": null,
                "capabilities": {},
                "workspaceFolders": [{ "uri": file_uri(&workspace), "name": "ws" }],
            }),
        ));
        assert!(s.response(1).error.is_none());
        s.send(notification("initialized", serde_json::json!({})));
    }

    // Session 1 opens the document with an error; session 2 opens it clean.
    s1.send(notification(
        "textDocument/didOpen",
        serde_json::json!({
            "textDocument": {
                "uri": doc_uri,
                "languageId": "baml",
                "version": 1,
                "text": BROKEN,
            }
        }),
    ));
    let _ = s1.diagnostics("s1 error overlay", &doc_uri, |d| !d.is_empty());

    s2.send(notification(
        "textDocument/didOpen",
        serde_json::json!({
            "textDocument": {
                "uri": doc_uri,
                "languageId": "baml",
                "version": 1,
                "text": FIXED,
            }
        }),
    ));
    let _ = s2.diagnostics(
        "s2 clean overlay",
        &doc_uri,
        <[lsp_types::Diagnostic]>::is_empty,
    );

    // Dropping session 2 promotes session 1's broken overlay directly.
    s2.close();
    let restored = s1.diagnostics("s1 broken overlay restored", &doc_uri, |d| !d.is_empty());
    assert_eq!(restored.version, Some(1));

    s1.close();
}
