use bex2_heap_types::http_trace::{HttpEvent, HttpRequest};
use btel_records::{
    NetworkAnnouncement, NetworkCompletion, NetworkEventName, NetworkEventRecord, SpanRecord,
};
use btel_settings::{mode::AutoTelemetryLevel, network};
use btel_snapshot::{Shaper, Snapshot, SnapshotValue, host::HostValue};
use btel_types::{CallPathId, InvocationOutcome, TelemetryId, allocate_telemetry_id};

use crate::Recording;

impl Recording {
    pub(super) fn network_open(&self, task: usize, request: &HttpRequest<'_>) -> Option<u64> {
        if self.level == AutoTelemetryLevel::Low || self.shared.is_disabled() {
            return None;
        }
        self.observe(|state| {
            if !state.tasks.contains_key(&task) {
                self.create_task(state, task, None, CallPathId::ROOT, self.context.clone());
            }
            let task = &state.tasks[&task];
            let thread = task.id;
            let id = allocate_telemetry_id();
            let url = network::sanitize_url(request.url, network::Scrub::Telemetry);
            let mut fields = vec![
                ("method".into(), HostValue::String(request.method.into())),
                ("url".into(), HostValue::String(url.clone())),
                ("headers".into(), headers(request.headers, false)),
            ];
            if self.capture_http_bodies
                && let Some(body) = request.body
                && body.len() <= btel_snapshot::host::MAX_BYTES
                && let Ok(text) = std::str::from_utf8(body)
            {
                fields.push(("body".into(), HostValue::String(text.into())));
            }
            let request_value = self.host_value(&HostValue::Map(vec![(
                "request".into(),
                HostValue::Map(fields),
            )]));
            self.span_in_context(
                thread,
                task.context(),
                SpanRecord::NetworkSpanAnnouncement(Box::new(NetworkAnnouncement {
                    id,
                    parent_id: task.parent_span(),
                    call_path: task.path(),
                    started_at: self.clock.read(),
                    method: request.method.into(),
                    url: url.into_boxed_str(),
                    request: request_value,
                })),
            );
            state.network.insert(id, thread);
            Some(id.get())
        })
    }

    pub(super) fn network_event(&self, span: TelemetryId, event: &HttpEvent<'_>) {
        self.observe(|state| {
            let Some(&thread) = state.network.get(&span) else {
                return;
            };
            if matches!(
                event,
                HttpEvent::End | HttpEvent::Close | HttpEvent::Error | HttpEvent::Drop
            ) {
                state.network.remove(&span);
                self.network_closed(thread, span, event);
                return;
            }
            let (name, payload) = match event {
                HttpEvent::Connection {
                    status,
                    headers: values,
                } => (
                    NetworkEventName::Connection,
                    self.host_value(&HostValue::Map(vec![
                        ("status".into(), HostValue::Int(*status)),
                        ("headers".into(), headers(values, true)),
                    ])),
                ),
                HttpEvent::Body(body) => (NetworkEventName::Data, self.network_body(body)),
                HttpEvent::Sse { event, data, id } => (
                    NetworkEventName::Data,
                    self.capture_http_bodies
                        .then(|| {
                            let text = |value: Option<&str>| {
                                value
                                    .filter(|value| value.len() <= btel_snapshot::host::MAX_BYTES)
                                    .map_or(HostValue::Null, |value| {
                                        HostValue::String(value.into())
                                    })
                            };
                            self.host_value(&HostValue::Map(vec![
                                ("event".into(), text(*event)),
                                ("data".into(), text(Some(data))),
                                ("id".into(), text(*id)),
                            ]))
                        })
                        .flatten(),
                ),
                HttpEvent::Await => (NetworkEventName::Await, None),
                HttpEvent::End | HttpEvent::Close | HttpEvent::Error | HttpEvent::Drop => return,
            };
            self.span(
                thread,
                SpanRecord::NetworkEvent(Box::new(NetworkEventRecord {
                    span,
                    name,
                    at: self.clock.read(),
                    payload,
                })),
            );
        });
    }

    pub(super) fn network_closed(
        &self,
        thread: TelemetryId,
        span: TelemetryId,
        event: &HttpEvent<'_>,
    ) {
        let at = self.clock.read();
        let (event, outcome) = match event {
            HttpEvent::End => (Some(NetworkEventName::End), InvocationOutcome::Ok),
            HttpEvent::Close => (Some(NetworkEventName::Close), InvocationOutcome::Cancelled),
            HttpEvent::Drop => (Some(NetworkEventName::Drop), InvocationOutcome::Cancelled),
            _ => (None, InvocationOutcome::Errored),
        };
        if let Some(name) = event {
            self.span(
                thread,
                SpanRecord::NetworkEvent(Box::new(NetworkEventRecord {
                    span,
                    name,
                    at,
                    payload: None,
                })),
            );
        }
        // Native transport errors may quote unsanitized user URLs. Record the
        // terminal outcome without copying those strings.
        self.span(
            thread,
            SpanRecord::NetworkSpanCompletion(Box::new(NetworkCompletion {
                span,
                completed_at: at,
                outcome,
                error: None,
            })),
        );
    }

    fn network_body(&self, body: &[u8]) -> Option<Snapshot> {
        if !self.capture_http_bodies || body.len() > btel_snapshot::host::MAX_BYTES {
            return None;
        }
        if let Ok(text) = std::str::from_utf8(body) {
            return self.host_value(&HostValue::String(text.into()));
        }
        let mut builder = self.shared.acquire_snapshot()?;
        let value = builder.bytes(body);
        let id = builder.leaves().object(value)?;
        Some(builder.finish(SnapshotValue::Object(id), &mut Shaper::default()))
    }

    fn host_value(&self, value: &HostValue) -> Option<Snapshot> {
        Some(btel_snapshot::host::capture(
            self.shared.acquire_snapshot()?,
            value,
        ))
    }
}

fn headers(values: &[(String, String)], response: bool) -> HostValue {
    let allow = if response {
        network::RESPONSE_HEADERS
    } else {
        network::REQUEST_HEADERS
    };
    let pairs = values
        .iter()
        .take(btel_snapshot::host::MAX_VALUES / 4)
        .map(|(name, value)| {
            let name = name.to_ascii_lowercase();
            let permitted = allow.contains(&name.as_str())
                || response
                    && network::RESPONSE_HEADER_PREFIXES
                        .iter()
                        .any(|prefix| name.starts_with(prefix));
            let value = if permitted && value.len() <= btel_snapshot::host::MAX_BYTES {
                value.clone()
            } else {
                network::hash(value)
            };
            (name, HostValue::String(value))
        })
        .collect();
    HostValue::Map(pairs)
}
