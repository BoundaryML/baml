//! A crate that stays in Rust: its futures need the reactor and the timer
//! of a tokio runtime.

use std::time::Duration;
use tokio::net::TcpListener;

pub struct Client {
    delay: Duration,
}

/// An error that only Rust holds.
pub struct Failure {
    code: u32,
    cause: Box<dyn std::error::Error + Send + Sync>,
}

impl Failure {
    pub fn code(&self) -> u32 {
        self.code + self.cause.to_string().len() as u32
    }
}

impl Client {
    pub fn new(millis: u64) -> Client {
        Client {
            delay: Duration::from_millis(millis),
        }
    }

    /// The length of `key`, once a socket is bound and a timer has fired.
    pub async fn fetch(&self, key: &str) -> Result<usize, String> {
        let listener = TcpListener::bind("127.0.0.1:0").await;
        let listener = listener.map_err(|e| e.to_string())?;
        tokio::time::sleep(self.delay).await;
        if key.is_empty() {
            return Err("no key".to_string());
        }
        let bound = listener.local_addr().is_ok_and(|a| a.port() != 0);
        Ok(if bound { key.len() } else { 0 })
    }

    async fn waited(&self, key: &str) -> Result<usize, Failure> {
        tokio::time::sleep(self.delay).await;
        match key.len() {
            0 => Err(Failure {
                code: 2,
                cause: "no key".into(),
            }),
            n => Ok(n),
        }
    }

    pub async fn measure(&self, key: &str) -> Result<usize, Failure> {
        self.waited(key).await
    }

    pub async fn check(&self, key: &str) -> Result<(), Failure> {
        self.waited(key).await.map(|_| ())
    }

    /// `None` in `Ok` for the key `none`.
    pub async fn find(&self, key: &str) -> Result<Option<usize>, Failure> {
        let n = self.waited(key).await?;
        Ok((key != "none").then_some(n))
    }

    /// `None` for the key `none`.
    pub async fn next(&self, key: &str) -> Option<Result<usize, Failure>> {
        let n = self.waited(key).await;
        (key != "none").then_some(n)
    }
}

pub async fn double(n: u32) -> u32 {
    let bound = TcpListener::bind("127.0.0.1:0").await.is_ok();
    tokio::time::sleep(Duration::from_millis(1)).await;
    if bound { n * 2 } else { 0 }
}
