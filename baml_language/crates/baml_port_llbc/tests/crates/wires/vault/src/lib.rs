//! A crate that stays in Rust: what it takes and gives is plain data, which
//! crosses by value.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::num::NonZero;

pub struct Limits {
    pub workers: NonZero<usize>,
    pub retries: Option<NonZero<u8>>,
    pub name: String,
}

pub struct Host {
    pub v4: Ipv4Addr,
    pub v6: Option<Ipv6Addr>,
    pub port: u16,
}

pub fn limits(text: &str) -> Limits {
    let mut parts = text.split(',');
    let workers = parts.next().and_then(|p| p.parse().ok());
    Limits {
        workers: workers.unwrap_or(NonZero::<usize>::MIN),
        retries: parts.next().and_then(|p| p.parse().ok()),
        name: text.to_uppercase(),
    }
}

pub fn doubled(limits: Limits) -> Limits {
    Limits {
        workers: limits.workers.saturating_mul(NonZero::new(2).unwrap()),
        ..limits
    }
}

pub fn host(text: &str) -> Host {
    Host {
        v4: text.parse().unwrap_or(Ipv4Addr::LOCALHOST),
        v6: text.parse().ok(),
        port: text.len() as u16,
    }
}

pub fn shown(host: &Host) -> String {
    match host.v6 {
        Some(v6) => format!("{v6} port {}", host.port),
        None => format!("{} port {}", host.v4, host.port),
    }
}
