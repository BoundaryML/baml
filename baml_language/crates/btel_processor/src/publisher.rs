use std::num::NonZeroUsize;

use btel_records::SpanRecord;
use btel_types::{CallPathNodeId, TelemetryId};
use rustc_hash::FxHashMap;

use crate::AggregateDelta;

pub trait Publisher<I, V> {
    const DETACH_RECORDS: bool = false;
    const ERROR_EVIDENCE: bool = false;

    fn aggregate(&mut self, delta: AggregateDelta);
    fn sysop_time(
        &mut self,
        _call_path: btel_types::CallPathId,
        _elapsed: btel_types::ClockDuration,
    ) {
    }
    fn after_detached_aggregate(&mut self) {}
    fn span(&mut self, thread: TelemetryId, record: &mut SpanRecord<I, V>);
    fn flush(&mut self);
    fn before_detached_span(&mut self, _record: &SpanRecord<I, V>) {}
    fn after_detached_span(&mut self) {}
    fn before_batch(&mut self, _max_records: usize) {}
    fn before_span_chunk(&mut self, _records: usize) {}
    fn after_batch(&mut self, _records: usize) {}
    fn manages_flush_deadline(&self) -> bool {
        false
    }
    fn deadline(&self) -> Option<web_time::Instant> {
        None
    }
    fn max_chunks_per_batch(&self) -> usize {
        btel_settings::processor::UNLIMITED_PUBLISHER_BATCH
    }
    fn finish(&mut self) {
        self.flush();
    }
}

pub(crate) fn publish_aggregate<I, V, P: Publisher<I, V>>(
    publisher: &mut P,
    delta: AggregateDelta,
) {
    publisher.aggregate(delta);
    if P::DETACH_RECORDS {
        publisher.after_detached_aggregate();
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PublisherStats {
    pub aggregate_updates: u64,
    pub function_completions: u64,
    pub span_records: u64,
    pub flushed_nodes: u64,
}

pub struct NoSinkPublisher {
    aggregates: FxHashMap<CallPathNodeId, AggregateDelta>,
    max_nodes: NonZeroUsize,
    stats: PublisherStats,
}

impl Default for NoSinkPublisher {
    fn default() -> Self {
        Self::new(btel_settings::processor::NO_SINK_MAX_NODES)
    }
}

impl NoSinkPublisher {
    pub fn new(max_nodes: NonZeroUsize) -> Self {
        Self {
            aggregates: FxHashMap::default(),
            max_nodes,
            stats: PublisherStats::default(),
        }
    }
    pub fn stats(&self) -> PublisherStats {
        self.stats
    }
    pub fn pending(&self) -> &FxHashMap<CallPathNodeId, AggregateDelta> {
        &self.aggregates
    }

    fn flush_window(&mut self) {
        self.stats.flushed_nodes = self
            .stats
            .flushed_nodes
            .saturating_add(self.aggregates.len() as u64);
        self.aggregates.clear();
    }

    fn accept(&mut self, delta: AggregateDelta) {
        self.stats.aggregate_updates = self.stats.aggregate_updates.saturating_add(1);
        self.stats.function_completions =
            self.stats.function_completions.saturating_add(delta.count);
        if let Some(current) = self.aggregates.get_mut(&delta.node) {
            if let Some(merged) = current.checked_merge(delta) {
                *current = merged;
                return;
            }
            self.flush_window();
        } else if self.aggregates.len() == self.max_nodes.get() {
            self.flush_window();
        }
        self.aggregates.insert(delta.node, delta);
    }
}

impl<I, V> Publisher<I, V> for NoSinkPublisher {
    fn aggregate(&mut self, delta: AggregateDelta) {
        self.accept(delta);
    }
    fn span(&mut self, _: TelemetryId, _: &mut SpanRecord<I, V>) {
        self.stats.span_records = self.stats.span_records.saturating_add(1);
    }
    fn flush(&mut self) {
        self.flush_window();
    }
}
