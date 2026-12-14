#![forbid(unsafe_code)]

use std::{
    path::PathBuf,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use baml_bindings::{IoError, KvRecord, OwnedThrow, StrLease, tokio_spawn};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    sync::oneshot,
};

static NEXT_DIR_ID: AtomicU64 = AtomicU64::new(1);

fn sanitize_key(key: &str) -> Result<String, OwnedThrow<IoError::Owned>> {
    if key.is_empty()
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(IoError::Owned::from_display(format!(
            "invalid store key `{key}`: expected [A-Za-z0-9_-]+"
        ))
        .into());
    }
    Ok(format!("{key}.json"))
}

pub struct FileStore {
    root: PathBuf,
}

impl Drop for FileStore {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl baml_bindings::FileStore::Methods for FileStore {
    fn open_temp(prefix: &str) -> Result<Self, OwnedThrow<IoError::Owned>> {
        let safe_prefix: String = prefix
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        let pid = std::process::id();
        let label = if safe_prefix.is_empty() {
            "baml-store"
        } else {
            &safe_prefix
        };
        let root = loop {
            let seq = NEXT_DIR_ID.fetch_add(1, Ordering::Relaxed);
            let candidate = std::env::temp_dir().join(format!("{label}-{pid}-{seq}"));
            match std::fs::create_dir(&candidate) {
                Ok(()) => break candidate,
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(IoError::Owned::from_display(err).into()),
            }
        };
        Ok(Self { root })
    }

    async fn write_record(
        &self,
        record: KvRecord::Owned,
    ) -> Result<i64, OwnedThrow<IoError::Owned>> {
        let filename = sanitize_key(&record.key)?;
        let path = self.root.join(filename);
        let payload =
            serde_json::to_string_pretty(&record).map_err(IoError::Owned::from_display)?;
        let len = payload.len() as i64;
        tokio_spawn(async move { tokio::fs::write(&path, payload).await })
            .await
            .map_err(IoError::Owned::from_display)?;
        Ok(len)
    }

    async fn read_record(
        &self,
        key: StrLease,
    ) -> Result<KvRecord::Owned, OwnedThrow<IoError::Owned>> {
        let filename = sanitize_key(&key)?;
        let path = self.root.join(filename);
        let raw = tokio_spawn(async move { tokio::fs::read_to_string(&path).await })
            .await
            .map_err(IoError::Owned::from_display)?;
        Ok(serde_json::from_str::<KvRecord::Owned>(&raw).map_err(IoError::Owned::from_display)?)
    }
}

pub struct EchoServer {
    port: u16,
    shutdown: Mutex<Option<oneshot::Sender<()>>>,
}

impl Drop for EchoServer {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.shutdown.lock()
            && let Some(tx) = guard.take()
        {
            let _ = tx.send(());
        }
    }
}

impl baml_bindings::EchoServer::Methods for EchoServer {
    async fn start(prefix: StrLease) -> Result<Self, OwnedThrow<IoError::Owned>> {
        let prefix = prefix.to_owned();
        let (tx, mut rx) = oneshot::channel::<()>();
        let port = tokio_spawn(async move {
            let listener = TcpListener::bind("127.0.0.1:0").await?;
            let port = listener.local_addr()?.port();
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = &mut rx => break,
                        accepted = listener.accept() => {
                            let Ok((stream, _)) = accepted else { break };
                            let prefix = prefix.clone();
                            tokio::spawn(async move {
                                let (reader, mut writer) = stream.into_split();
                                let mut line = String::new();
                                let mut buf = BufReader::new(reader);
                                if buf.read_line(&mut line).await.is_ok() {
                                    let trimmed = line.trim_end_matches(['\r', '\n']);
                                    let reply = format!("{prefix}:{trimmed}\n");
                                    let _ = writer.write_all(reply.as_bytes()).await;
                                    let _ = writer.flush().await;
                                }
                            });
                        }
                    }
                }
            });
            Ok::<u16, std::io::Error>(port)
        })
        .await
        .map_err(IoError::Owned::from_display)?;

        Ok(Self {
            port,
            shutdown: Mutex::new(Some(tx)),
        })
    }

    fn port(&self) -> i64 {
        i64::from(self.port)
    }

    async fn roundtrip(&self, message: StrLease) -> Result<String, OwnedThrow<IoError::Owned>> {
        let port = self.port;
        let line = format!("{}\n", message.as_str());
        let reply = tokio_spawn(async move {
            let stream = TcpStream::connect(("127.0.0.1", port)).await?;
            let (reader, mut writer) = stream.into_split();
            writer.write_all(line.as_bytes()).await?;
            writer.flush().await?;
            let mut reply = String::new();
            let mut buf = BufReader::new(reader);
            buf.read_line(&mut reply).await?;
            Ok::<String, std::io::Error>(reply.trim_end_matches(['\r', '\n']).to_owned())
        })
        .await
        .map_err(IoError::Owned::from_display)?;
        Ok(reply)
    }
}
