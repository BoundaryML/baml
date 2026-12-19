//! A crate that stays in Rust: what it takes and gives is plain data, which
//! crosses by value.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::num::NonZero;
use std::ops::{Range, RangeInclusive};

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

pub struct Span {
    pub lines: Range<usize>,
    pub columns: RangeInclusive<u8>,
    pub offsets: Option<Range<i32>>,
}

pub fn span(text: &str) -> Span {
    let width = text.len();
    Span {
        lines: width..width * 2,
        columns: 0..=u8::try_from(width).unwrap_or(u8::MAX),
        offsets: (width % 2 == 0).then(|| -(width as i32)..3),
    }
}

/// The span with each range emptied from its front.
pub fn drained(mut span: Span) -> Span {
    span.lines.by_ref().for_each(drop);
    span.columns.by_ref().for_each(drop);
    span
}

pub fn measured(span: &Span) -> String {
    let offsets = span.offsets.clone().map_or(0, |o| o.len());
    format!(
        "{} lines, {} columns, {offsets} offsets, last column {:?}",
        span.lines.len(),
        span.columns.clone().count(),
        span.columns.clone().last()
    )
}
