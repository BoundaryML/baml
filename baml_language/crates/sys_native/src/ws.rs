use std::sync::{Arc, OnceLock};

use sys_ops::io::VmBamlError;
use sys_types::{
    OpOutput,
    resource::{CloseEvent, WebSocketNextOutput, WebSocketResource, WebSocketSendData},
};
use tokio::sync::Mutex as TokioMutex;
use tokio_tungstenite::tungstenite::{Error as WsError, Message as WsMessage};

pub(crate) type WsSink = Box<dyn futures::Sink<WsMessage, Error = WsError> + Send + Unpin>;
pub(crate) type WsSource =
    Box<dyn futures::Stream<Item = Result<WsMessage, WsError>> + Send + Unpin>;

pub(crate) struct WebSocketHandle {
    sink: TokioMutex<Option<WsSink>>,
    source: TokioMutex<Option<WsSource>>,
    close: OnceLock<CloseEvent>,
}

impl WebSocketHandle {
    pub(crate) fn new(sink: WsSink, source: WsSource) -> Arc<Self> {
        Arc::new(Self {
            sink: TokioMutex::new(Some(sink)),
            source: TokioMutex::new(Some(source)),
            close: OnceLock::new(),
        })
    }

    async fn finish(&self, source: &mut Option<WsSource>, close: CloseEvent) -> &CloseEvent {
        use futures::SinkExt;

        if let Some(mut sink) = self.sink.lock().await.take() {
            let _ = sink.close().await;
        }
        *source = None;
        self.close.get_or_init(|| close)
    }

    pub(crate) async fn hangup(&self) {
        use futures::SinkExt;

        match self.source.try_lock() {
            Ok(mut source) => {
                if self.close.get().is_none() {
                    self.finish(&mut source, close_event(1005, String::new()))
                        .await;
                }
            }
            Err(_) => {
                if let Some(mut sink) = self.sink.lock().await.take() {
                    let _ = sink.close().await;
                }
            }
        }
    }
}

fn close_event(code: u16, reason: String) -> CloseEvent {
    CloseEvent {
        code: i64::from(code),
        reason,
    }
}

impl WebSocketResource for WebSocketHandle {
    fn send(self: Arc<Self>, data: WebSocketSendData) -> OpOutput<()> {
        use futures::SinkExt;

        let frame = match data {
            WebSocketSendData::String(text) => WsMessage::text(text),
            WebSocketSendData::Uint8Array(bytes) => WsMessage::binary(bytes),
        };
        OpOutput::async_op(async move {
            let mut sink = self.sink.lock().await;
            let sink = sink.as_mut().ok_or_else(|| VmBamlError::Io {
                message: "WebSocket send failed: the connection is closed".to_string(),
            })?;
            sink.send(frame).await.map_err(|error| VmBamlError::Io {
                message: format!("WebSocket send failed: {error}"),
            })?;
            Ok(())
        })
    }

    fn next(self: Arc<Self>) -> OpOutput<WebSocketNextOutput> {
        use futures::StreamExt;

        OpOutput::async_op(async move {
            if let Some(close) = self.close.get() {
                return Ok(WebSocketNextOutput::CloseEvent(close.clone()));
            }
            let mut source = self.source.lock().await;
            loop {
                let Some(stream) = source.as_mut() else {
                    let close = self.close.get().unwrap_or_else(|| {
                        unreachable!("WebSocket transport released without a close event")
                    });
                    break Ok(WebSocketNextOutput::CloseEvent(close.clone()));
                };
                let frame = match stream.next().await {
                    Some(Ok(frame)) => frame,
                    None => {
                        let close = self
                            .finish(&mut source, close_event(1006, String::new()))
                            .await;
                        break Ok(WebSocketNextOutput::CloseEvent(close.clone()));
                    }
                    Some(Err(error)) => {
                        self.finish(&mut source, close_event(1006, String::new()))
                            .await;
                        return Err(VmBamlError::Io {
                            message: format!("WebSocket receive failed: {error}"),
                        }
                        .into());
                    }
                };
                match frame {
                    WsMessage::Text(text) => {
                        break Ok(WebSocketNextOutput::String(text.as_str().to_string()));
                    }
                    WsMessage::Binary(bytes) => {
                        break Ok(WebSocketNextOutput::Uint8Array(bytes.to_vec()));
                    }
                    WsMessage::Close(frame) => {
                        let close = frame.map_or_else(
                            || close_event(1005, String::new()),
                            |frame| {
                                close_event(
                                    u16::from(frame.code),
                                    frame.reason.as_str().to_string(),
                                )
                            },
                        );
                        let close = self.finish(&mut source, close).await;
                        break Ok(WebSocketNextOutput::CloseEvent(close.clone()));
                    }
                    WsMessage::Ping(_) | WsMessage::Pong(_) | WsMessage::Frame(_) => {}
                }
            }
        })
    }

    fn close(self: Arc<Self>, code: i64, reason: String) -> OpOutput<()> {
        use futures::SinkExt;
        use tokio_tungstenite::tungstenite::protocol::{CloseFrame, frame::coding::CloseCode};

        let close_code = match u16::try_from(code).map(CloseCode::from) {
            Ok(close_code) if close_code.is_allowed() => close_code,
            Ok(_) | Err(_) => {
                return OpOutput::err(VmBamlError::InvalidArgument {
                    message: format!("{code} is not a valid WebSocket close code"),
                });
            }
        };

        if reason.len() > 123 {
            return OpOutput::err(VmBamlError::InvalidArgument {
                message: format!(
                    "WebSocket close reason is {} bytes; a close frame carries at most 123",
                    reason.len()
                ),
            });
        }

        OpOutput::async_op(async move {
            if let Some(sink) = self.sink.lock().await.as_mut() {
                let _ = sink
                    .send(WsMessage::Close(Some(CloseFrame {
                        code: close_code,
                        reason: reason.into(),
                    })))
                    .await;
            }
            Ok(())
        })
    }

    fn measure(&self, meter: &mut sys_types::Meter) {
        if let Some(close) = self.close.get() {
            meter.bytes(close.reason.capacity());
        }
    }
}
