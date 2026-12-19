use btel_records::{FutureErrorLink, OriginEvidence, UnresolvedOrigin};
use btel_types::{FunctionId, TelemetryId};

const MAX_LANDINGS: usize = 1024;

#[derive(Clone, Copy, Debug)]
struct Landing {
    depth: usize,
    function: Option<FunctionId>,
    handler_pc: usize,
    context_slot: usize,
    trusted: bool,
    raise: TelemetryId,
    origin: OriginEvidence,
}

#[derive(Debug, Default)]
pub(crate) struct ErrorBook {
    landings: Vec<Landing>,
    evicted: bool,
    escaped: Option<FutureErrorLink>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LandingMatch {
    Origin(OriginEvidence, Option<TelemetryId>),
    Ambiguous(u32),
    Unresolved(UnresolvedOrigin),
}

impl ErrorBook {
    pub(crate) fn clear(&mut self) {
        self.landings.clear();
        self.evicted = false;
        self.escaped = None;
    }

    pub(crate) fn prune(&mut self, live_frames: usize) {
        self.landings.retain(|landing| landing.depth < live_frames);
    }

    pub(crate) fn begin_raise(&mut self, live_frames: usize) {
        self.escaped = None;
        self.prune(live_frames);
    }

    #[allow(clippy::too_many_arguments, reason = "one flat note")]
    pub(crate) fn land(
        &mut self,
        depth: usize,
        function: Option<FunctionId>,
        handler_pc: usize,
        context_slot: usize,
        trusted: bool,
        raise: TelemetryId,
        origin: OriginEvidence,
    ) {
        self.landings.retain(|landing| {
            landing.depth < depth
                || (landing.depth == depth
                    && landing.function == function
                    && landing.handler_pc != handler_pc)
        });
        if self.landings.len() >= MAX_LANDINGS {
            self.landings.remove(0);
            self.evicted = true;
        }
        self.landings.push(Landing {
            depth,
            function,
            handler_pc,
            context_slot,
            trusted,
            raise,
            origin,
        });
    }

    pub(crate) fn set_escaped(&mut self, link: FutureErrorLink) {
        self.escaped = Some(link);
    }

    pub(crate) fn take_escaped(&mut self) -> Option<FutureErrorLink> {
        self.escaped.take()
    }

    pub(crate) fn lookup(
        &self,
        frames: &[(usize, Option<FunctionId>)],
        holds: impl Fn(usize) -> bool,
    ) -> LandingMatch {
        if self.evicted {
            return LandingMatch::Unresolved(UnresolvedOrigin::LandingsEvicted);
        }
        let matched: Vec<&Landing> = self
            .landings
            .iter()
            .filter(|note| frames.contains(&(note.depth, note.function)))
            .filter(|note| holds(note.context_slot))
            .collect();
        if matched.iter().any(|note| !note.trusted) {
            return LandingMatch::Unresolved(UnresolvedOrigin::NoLanding);
        }
        let mut origins: Vec<OriginEvidence> = Vec::new();
        for note in &matched {
            if !origins.contains(&note.origin) {
                origins.push(note.origin);
            }
        }
        match (origins.as_slice(), matched.as_slice()) {
            ([], _) => LandingMatch::Unresolved(UnresolvedOrigin::NoLanding),
            ([origin], [only]) => LandingMatch::Origin(*origin, Some(only.raise)),
            ([origin], _) => LandingMatch::Origin(*origin, None),
            (many, _) => LandingMatch::Ambiguous(u32::try_from(many.len()).unwrap_or(u32::MAX)),
        }
    }
}

#[cfg(test)]
mod tests {
    use btel_types::allocate_telemetry_id;

    use super::*;

    fn function() -> FunctionId {
        btel_types::FunctionIdAllocator::default()
            .allocate()
            .unwrap()
    }

    const A: usize = 100;
    const B: usize = 150;
    const C: usize = 300;

    #[test]
    fn a_rethrow_is_linked_by_the_context_it_carries() {
        let f = Some(function());
        let (a, b) = (allocate_telemetry_id(), allocate_telemetry_id());
        let mut book = ErrorBook::default();
        book.land(1, f, A, 5, true, a, OriginEvidence::Known(a));
        book.land(1, f, B, 6, true, b, OriginEvidence::Known(b));
        let live = [(1, f)];
        assert_eq!(
            book.lookup(&live, |slot| slot == 5),
            LandingMatch::Origin(OriginEvidence::Known(a), Some(a))
        );
        assert_eq!(
            book.lookup(&live, |slot| slot == 6),
            LandingMatch::Origin(OriginEvidence::Known(b), Some(b))
        );
        assert_eq!(
            book.lookup(&live, |_| false),
            LandingMatch::Unresolved(UnresolvedOrigin::NoLanding)
        );
    }

    #[test]
    fn a_rethrow_caught_again_keeps_its_origin() {
        let f = Some(function());
        let origin = allocate_telemetry_id();
        let again = allocate_telemetry_id();
        let mut book = ErrorBook::default();
        book.land(0, f, A, 5, true, origin, OriginEvidence::Known(origin));
        book.land(1, f, B, 6 + 64, true, again, OriginEvidence::Known(origin));
        let live = [(0, f), (1, f)];
        assert_eq!(
            book.lookup(&live, |slot| slot == 5 || slot == 6 + 64),
            LandingMatch::Origin(OriginEvidence::Known(origin), None)
        );
    }

    #[test]
    fn a_note_counts_only_while_its_frame_lives() {
        let ids = btel_types::FunctionIdAllocator::default();
        let (f, g) = (ids.allocate().ok(), ids.allocate().ok());
        assert_ne!(f, g);
        let a = allocate_telemetry_id();
        let mut book = ErrorBook::default();
        book.land(1, f, A, 5, true, a, OriginEvidence::Known(a));
        assert_eq!(
            book.lookup(&[(1, g)], |slot| slot == 5),
            LandingMatch::Unresolved(UnresolvedOrigin::NoLanding)
        );
        book.land(0, f, C, 7, true, a, OriginEvidence::Known(a));
        assert_eq!(book.landings.len(), 1);
        book.prune(0);
        assert!(book.landings.is_empty());
    }

    #[test]
    fn a_context_slot_an_instruction_writes_proves_nothing() {
        let f = Some(function());
        let a = allocate_telemetry_id();
        let mut book = ErrorBook::default();
        book.land(1, f, A, 5, false, a, OriginEvidence::Known(a));
        assert_eq!(
            book.lookup(&[(1, f)], |slot| slot == 5),
            LandingMatch::Unresolved(UnresolvedOrigin::NoLanding)
        );
    }

    #[test]
    fn eviction_makes_lookups_unresolved_until_cleared() {
        let f = Some(function());
        let raise = allocate_telemetry_id();
        let mut book = ErrorBook::default();
        for depth in 0..=MAX_LANDINGS {
            book.land(depth, f, A, 5, true, raise, OriginEvidence::Known(raise));
        }
        assert_eq!(
            book.lookup(&[(0, f)], |_| true),
            LandingMatch::Unresolved(UnresolvedOrigin::LandingsEvicted)
        );
        book.clear();
        book.land(0, f, A, 5, true, raise, OriginEvidence::Known(raise));
        assert_eq!(
            book.lookup(&[(0, f)], |slot| slot == 5),
            LandingMatch::Origin(OriginEvidence::Known(raise), Some(raise))
        );
    }
}
