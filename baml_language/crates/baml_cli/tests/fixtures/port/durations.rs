use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Elapsed(Duration);

#[derive(Clone, Debug, Default, PartialEq)]
struct Stats {
    elapsed: Elapsed,
    searches: u64,
}

impl Stats {
    fn add_elapsed(&mut self, duration: Duration) {
        self.elapsed.0 += duration;
    }
}

fn fractional_seconds(d: Duration) -> f64 {
    let fractional = (d.subsec_nanos() as f64) / 1_000_000_000.0;
    d.as_secs() as f64 + fractional
}

pub fn durations(secs: u64) -> Vec<u64> {
    let start = Instant::now();
    let mut stats = Stats::default();
    let fresh = stats.clone();
    stats.add_elapsed(Duration::new(secs, 250_000_000));
    stats.add_elapsed(Duration::from_millis(1_500));
    let total = stats.elapsed.0;
    let later = start.elapsed();
    let sum = total + Duration::from_secs(1);
    vec![
        total.as_secs(),
        total.subsec_nanos() as u64,
        total.subsec_millis() as u64,
        if later >= Duration::default() { 1 } else { 0 },
        if sum > total && total != sum { 1 } else { 0 },
        if fresh == Stats::default() && stats != fresh { 1 } else { 0 },
        if fractional_seconds(total) == 3.75 { 1 } else { 0 },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_durations() {
        assert_eq!(durations(2), vec![3, 750_000_000, 750, 1, 1, 1, 1]);
    }
}
