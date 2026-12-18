//! A crate that stays in Rust: the futures it gives need a tokio runtime.

use std::time::Duration;

pub struct Client {
    delay: Duration,
}

impl Client {
    pub fn new(millis: u64) -> Client {
        Client {
            delay: Duration::from_millis(millis),
        }
    }

    pub async fn fetch(&self, key: &str) -> Result<usize, String> {
        tokio::time::sleep(self.delay).await;
        if key.is_empty() {
            return Err("no key".to_string());
        }
        Ok(key.len())
    }
}

pub async fn double(n: u32) -> u32 {
    tokio::time::sleep(Duration::from_millis(1)).await;
    n * 2
}
