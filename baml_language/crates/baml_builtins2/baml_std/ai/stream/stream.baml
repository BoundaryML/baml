//! Streaming: the raw text-delta stream of one model turn (TurnStream), the
//! typed partial-value stream returned to BAML and host SDKs (Stream), and the
//! one-turn streaming runner (from_spec). Streaming is a client capability: a
//! client that can stream implements StreamingClient; the compiler-private
//! `Fn@stream` entry binds the authored function's spec and calls from_spec.
//!
//! Phase 1 scope: one model turn, no tool loop. A spec whose toolbox is not
//! empty is rejected with baml.errors.InvalidArgument.
//!
//! ─── Stream termination contract ─────────────────────────────────────────────
//!
//! A TurnStream can end two ways, and they are NOT the same event:
//!
//!   1. TERMINAL EVENT. The decoder yields `TurnDone` because the provider sent
//!      its explicit end-of-turn marker — OpenAI `[DONE]` / `response.completed`,
//!      Anthropic `message_stop`, Gemini a chunk carrying `finishReason`.
//!      The turn is complete and everything the model produced was received.
//!   2. SOCKET CLOSE. `SseStream.next()` returns null: the connection ended.
//!      With no terminal event before it, that is a TRUNCATED turn — a proxy
//!      timing out, a dropped connection, a provider killing the response
//!      mid-generation. The text received so far is a PREFIX of the answer.
//!
//! By default a TurnStream treats (2) as (1): the stream completes and
//! `final_turn()` reports `StopReason.Complete`. That default exists for
//! protocols with no terminal sentinel at all, and it is unsafe for every
//! protocol that HAS one — a mid-stream disconnect is silently reported to the
//! caller as a successful, complete turn carrying truncated text.
//!
//! A decoder whose protocol has a terminal event therefore opts in to strict
//! termination by passing its provider id as `from_sse`'s `require_terminal`:
//!
//!     ai.stream.TurnStream.from_sse(sse, decode, require_terminal = "anthropic")
//!
//! A strict stream that reaches end-of-connection without ever having decoded a
//! `TurnDone` throws `ai.errors.NetworkFailure` ("stream ended before the
//! provider's terminal event") from `next()` / `final_turn()` instead of
//! fabricating a completed turn. `NetworkFailure.retry_safety()` is `Safe`, and
//! that is honest here: the streaming path runs one turn with no tool loop, and
//! a turn that never finished is never committed to the journal, so nothing
//! local advanced and re-issuing the request replays no effects.
//!
//! Opting in is per call site and additive: a `from_sse` call that omits
//! `require_terminal` keeps the historical close-completes-the-turn behavior,
//! and `from_chunks` (scripted, no wire) is never strict.

/// A client that can render the same request as `invoke` but streamed.
/// Implementors must also implement Client (`requires`).
interface StreamingClient requires root.Client {
    /// InvokeError, not just Failure | UnknownError: a streaming invocation
    /// preserves Timeout/Cancelled/CompilationError exactly like Client.invoke.
    function invoke_stream(self, input: root.ModelTurnInput) -> TurnStream
        throws root.errors.InvokeError;
}

/// One decoded raw SSE event, as produced by `baml.http.SseStream.next()`:
/// the batch string is a JSON array of these objects.
class SseEvent {
    event: string?,
    data: string?,
    id: string?,
}

/// One `SseStream.next()` batch -> the raw SSE events it contains. Provider
/// decoders parse each event's `data` payload with their own envelope classes.
function decode_sse_batch(batch: string) -> SseEvent[] {
    baml.json.decode<SseEvent[]>(batch)
}

// The provider-agnostic events a decoder yields from one SSE batch.

/// One incremental piece of assistant text. The delta contract: the chunk is
/// NOT the accumulated text so far, it is only the newly arrived piece.
class TextDelta {
    text: string,
}

/// Turn metadata as it arrives on the wire. Providers send stop_reason and
/// token counts on different events; each TurnMeta carries what its event had
/// and TurnStream folds the non-null values together, count by count (last
/// write wins).
class TurnMeta {
    stop_reason: root.content.StopReason?,
    usage: root.events.Usage?,
    // The model the response names, when this event names it.
    resolved_model: string?,
}

/// The provider's explicit end-of-turn marker — the decoded form of `[DONE]`,
/// `response.completed`, `message_stop`, a chunk with `finishReason`, …
///
/// A decoder for a protocol that HAS such a marker must yield TurnDone when it
/// sees it AND its `from_sse` call must pass `require_terminal` (see the
/// termination contract at the top of this file); the stream then reports a
/// connection that closed early as a failure instead of a complete turn. For a
/// protocol with no terminal marker, TurnDone is optional and a socket close
/// still completes the turn.
class TurnDone {}

/// Non-empty content that is not assistant text: a reasoning or tool-input
/// delta, or a complete tool-call or file part. There is nothing to deliver to
/// the caller, but the model is producing output, which is what
/// `first_token_timeout` and `stream_token_timeout` measure. A decoder yields
/// it for every content-bearing event that produces no TextDelta; events that
/// carry no content (`message_start`, `response.created`, pings, usage-only
/// frames, empty deltas) yield nothing.
class ContentSeen {}

/// One provider-agnostic event decoded from an SSE batch: a piece of
/// assistant text, content that is not text, the turn metadata that arrived
/// alongside it, or the provider's end-of-turn marker.
type Event = TextDelta | ContentSeen | TurnMeta | TurnDone;

/// The single end-of-stream marker returned by both raw turn streams and typed
/// function streams. A nominal sentinel is required because null may itself be
/// a valid partial value.
class Done {}

/// Pulls every normalized event that is ready, or `Done` once the turn is
/// over.
///
/// The callback behind `TurnStream.from_event_source`: it lets a composite
/// client relay a member's events without exposing that member's wire
/// format. The text deltas of one batch reach the caller as one
/// `TurnStream.next()` batch, so a source holding several ready events
/// returns them together rather than one per call.
///
/// # Panics
///
/// - The stream panics if the source returns an empty batch. A source waits
///   until it has at least one event or the turn is over, so the stream never
///   spins on a source with nothing ready.
type EventSource = () -> Event[] | Done throws root.errors.InvokeError;

/// The raw text-delta stream of ONE model turn. Pull-based: nothing is read
/// from the wire until `next()` or `final_turn()` is called.
///
/// `next()` yields DELTA chunks (each item is only the newly arrived text,
/// never the accumulated prefix) and returns Done when the turn is over.
/// `final_turn()` drains the rest of the stream and returns the completed
/// turn: the accumulated text as one Text block, the folded stop_reason, and
/// usage where the wire provided token counts.
class _TurnStreamState {
    cursor: int,
    pending: Event[],
    pcursor: int,
    text: string,
    stop_reason: root.content.StopReason?,
    usage: root.events.Usage?,
    done: bool,
    saw_terminal: bool,
    resolved_model: string?,
    settled: root.ModelTurn?,
    content_deltas: int,
    token_waited: baml.time.Duration,
    ttft: baml.time.Duration?,
    sse_responses: root.events.SseEventRecord[]?,
}

function _new_turn_stream_state(waited: baml.time.Duration) -> baml.sync.Mutex<_TurnStreamState> {
    baml.sync.Mutex.new(_TurnStreamState {
        cursor: 0,
        pending: [],
        pcursor: 0,
        text: "",
        stop_reason: null,
        usage: null,
        done: false,
        saw_terminal: false,
        resolved_model: null,
        settled: null,
        content_deltas: 0,
        token_waited: waited,
        ttft: null,
        sse_responses: null,
    })
}

class TurnStream {
    // callback-backed streams: composite clients use this to relay normalized
    // events from a selected member without exposing provider wire details.
    _event_source: EventSource?,
    // wire-backed streams: the SSE connection plus a per-provider decoder
    // that turns one `SseStream.next()` batch into StreamEvents.
    _sse: baml.http.SseStream?,
    _decode: ((string) -> Event[] throws root.errors.InvokeError)?,
    // scripted streams (tests): literal delta chunks, no network.
    _chunks: string[],
    // strict termination (see the contract at the top of this file): the
    // provider id when this stream requires an explicit TurnDone, null when a
    // socket close is allowed to complete the turn.
    _require_terminal: string?,
    // Surfaced by final_turn(). _wire_call is this stream's own call record,
    // which provider invoke_stream implementations set. A stream with token
    // counts and no call records no usage. _child_turns holds a composite
    // relay's member attempts, shared via Mutex with the relay.
    _wire_call: root.events.ModelCall?,
    _requested_model: string?,
    _child_turns: baml.sync.Mutex<root.ModelTurn[]>,
    _call_started: baml.time.Instant?,
    // TTFT base: stamped when the SSE response opened (legacy TTFT semantics);
    // falls back to _call_started when a provider did not set it.
    _ttft_from: baml.time.Instant?,
    // The two token deadlines of a wire-backed stream (see
    // `root.LlmTimeoutOptions`); null is not enforced. `_first_token_timeout`
    // applies until the first non-empty content delta is delivered, and
    // `_stream_token_timeout` between content deltas after it: the two never
    // run at the same time.
    _first_token_timeout: baml.time.Duration?,
    _stream_token_timeout: baml.time.Duration?,
    _capture_sse: bool,
    // Mutable streaming state behind a Mutex so TurnStream stays usable through
    // shared `self` handles (closures, relays).
    _state: baml.sync.Mutex<_TurnStreamState>,

    /// A turn stream over a live SSE connection. `decode` receives the raw
    /// batch string from `sse.next()` (a JSON array of SseEvent objects; see
    /// decode_sse_batch) and yields the events it contains.
    ///
    /// `require_terminal` opts into the strict termination contract: pass the
    /// provider id (`"anthropic"`, `"openai"`, …) when the protocol has an
    /// explicit end-of-turn event that the decoder yields as `TurnDone`. The
    /// stream then throws `ai.errors.NetworkFailure` if the connection ends
    /// before that event arrives, rather than reporting the truncated text as a
    /// completed turn. Leave it null (the default) only for a protocol whose
    /// sole end-of-turn signal IS the socket closing.
    ///
    /// `timeout_options` supplies the two token deadlines, which this stream enforces:
    /// `next()` throws `baml.errors.Timeout` with `timeout_type`
    /// `"first_token_timeout"` when no non-empty content delta arrives in
    /// time, and `"stream_token_timeout"` when the gap between two of them is
    /// too long. Content is a non-empty `TextDelta` or a `ContentSeen`.
    /// `dispatched` is when the request attempt was sent (before connecting),
    /// which is where the first-token clock starts; it defaults to now. If the
    /// first-token deadline has already passed, the stream is closed and this
    /// throws that `Timeout`. `timeout_options.timeout` and `timeout_options.connect_timeout`
    /// are the transport's and are not read here.
    function from_sse(
        sse: baml.http.SseStream,
        decode: (string) -> Event[] throws root.errors.InvokeError,
        require_terminal: string? = null,
        timeout_options: root.LlmTimeoutOptions? = null,
        dispatched: baml.time.Instant? = null,
    ) -> TurnStream {
        let first_token_timeout = _token_limit(timeout_options?.first_token_timeout);
        // Everything since dispatch was spent waiting on the provider.
        let waited = match (dispatched) {
            let at: baml.time.Instant => at.elapsed(),
            null => baml.time.Duration.from_nanoseconds(0),
        };
        if let limit: baml.time.Duration = first_token_timeout {
            if (waited.to_nanoseconds() >= limit.to_nanoseconds()) {
                sse.close();
                throw _token_timeout_error(limit, "first_token_timeout");
            }
        }
        TurnStream {
            _event_source: null,
            _sse: sse.clone(),
            _decode: decode,
            _chunks: [],
            _require_terminal: require_terminal,
            _wire_call: null,
            _requested_model: null,
            _child_turns: baml.sync.Mutex.new([]),
            _call_started: null,
            _ttft_from: null,
            _first_token_timeout: first_token_timeout,
            _stream_token_timeout: _token_limit(timeout_options?.stream_token_timeout),
            _capture_sse: false,
            _state: _new_turn_stream_state(waited),
        }
    }

    /// A turn stream fed from literal delta chunks — the scripted counterpart
    /// of a live stream, for tests. There is no wire to be cut, so a scripted
    /// stream is never strict: the turn completes as StopReason.Complete after
    /// the last chunk.
    function from_chunks(chunks: string[]) -> TurnStream {
        TurnStream {
            _event_source: null,
            _sse: null,
            _decode: null,
            _chunks: chunks.clone(),
            _require_terminal: null,
            _wire_call: null,
            _requested_model: null,
            _child_turns: baml.sync.Mutex.new([]),
            _call_started: null,
            _ttft_from: null,
            _first_token_timeout: null,
            _stream_token_timeout: null,
            _capture_sse: false,
            _state: _new_turn_stream_state(baml.time.Duration.from_nanoseconds(0)),
        }
    }

    /// A stream backed by one normalized-event callback. Reliability clients
    /// use this to relay a chosen member's deltas and final metadata while
    /// retaining TurnStream's ordinary accumulation and termination behavior.
    /// The source itself owns any retry/fallback policy; once it returns a
    /// batch, the TextDeltas in it are immediately visible to the caller,
    /// together as one `next()` batch.
    ///
    /// `call` records the model call behind the source, when there is one: it
    /// is the turn's call, and the token counts the source's `TurnMeta`
    /// events carry are its usage. A relay that makes no call itself leaves
    /// it null.
    function from_event_source(
        next_event: EventSource,
        call: root.events.ModelCall? = null,
    ) -> TurnStream {
        TurnStream {
            _event_source: next_event,
            _sse: null,
            _decode: null,
            _chunks: [],
            _require_terminal: null,
            _wire_call: call.clone(),
            _requested_model: null,
            _child_turns: baml.sync.Mutex.new([]),
            _call_started: null,
            _ttft_from: null,
            _first_token_timeout: null,
            _stream_token_timeout: null,
            _capture_sse: false,
            _state: _new_turn_stream_state(baml.time.Duration.from_nanoseconds(0)),
        }
    }

    /// (internal) Stamp time-to-first-token on this stream's wire record, once.
    function _stamp_first_delta(self) -> void {
        if (self._wire_call == null || self._wire_call?.timing?.ttft != null) {
            return;
        }
        if let base: baml.time.Instant = self._ttft_from ?? self._call_started {
            self._state.with((mut st: _TurnStreamState) -> void throws never {
                if (st.ttft == null) {
                    st.ttft = base.elapsed();
                }
            });
        }
    }

    /// (internal) A non-empty content delta was delivered: the first-token
    /// deadline is met, and the stream-token clock starts over.
    function _saw_content(self) -> void {
        self._state.with((mut st: _TurnStreamState) -> void throws never {
            st.content_deltas += 1;
            st.token_waited = baml.time.Duration.from_nanoseconds(0);
        });
    }

    /// (internal) One wire pull, bounded by whichever token deadline is
    /// running: `first_token_timeout` until the first content delta, then
    /// `stream_token_timeout`. The clock only runs here, while waiting on the
    /// provider. A batch with no content in it does not reset it, so the next
    /// pull gets what is left of the same budget.
    ///
    /// The transport's own `Timeout` (the request's end-to-end limit) is
    /// carried out of the timed body as a value so it is never mistaken for
    /// the token deadline, then rethrown unchanged.
    function _pull(self, sse: baml.http.SseStream) -> string? {
        let (let content_deltas, let token_waited) = self._state.with(
            (mut st: _TurnStreamState) -> (int, baml.time.Duration) throws never {
                (st.content_deltas, st.token_waited)
            },
        );
        let timeout_type = if (content_deltas > 0) {
            "stream_token_timeout"
        } else {
            "first_token_timeout"
        };
        let active = if (content_deltas > 0) {
            self._stream_token_timeout
        } else {
            self._first_token_timeout
        };
        match (active) {
            null => sse.next(),
            let limit: baml.time.Duration => {
                let remaining = limit.sub(token_waited);
                if (remaining.to_nanoseconds() <= 0n) {
                    self._finish();
                    throw _token_timeout_error(limit, timeout_type);
                }
                let pull_started = baml.time.Instant.now();
                let pulled = baml.future.with_timeout(remaining, () -> {
                    sse.next() catch (e) {
                        let transport: baml.errors.Timeout => transport,
                    }
                }) catch (e) {
                    baml.errors.Timeout => {
                        self._finish();
                        throw _token_timeout_error(limit, timeout_type);
                    },
                };
                let elapsed = pull_started.elapsed();
                self._state.with((mut st: _TurnStreamState) -> void throws never {
                    st.token_waited = st.token_waited.add(elapsed);
                });
                match (pulled) {
                    let transport: baml.errors.Timeout => throw transport.clone(),
                    let batch: string => batch,
                    null => null,
                }
            },
        }
    }

    /// (internal) Append a raw SSE batch to the wire record when capture is on. Telemetry
    /// must never fail the stream, so a malformed batch is skipped.
    function _capture_batch(self, batch: string) -> void {
        if (!self._capture_sse || self._wire_call == null) {
            return;
        }
        let none: SseEvent[] = [];
        let decoded = decode_sse_batch(batch) catch_all (e) {
            _ => none,
        };
        let initial = self._wire_call?.sse_responses;
        self._state.with((mut st: _TurnStreamState) -> void throws never {
            let records: root.events.SseEventRecord[] = match (st.sse_responses) {
                let existing: root.events.SseEventRecord[] => existing.clone(),
                null => match (initial) {
                    let seed: root.events.SseEventRecord[] => seed.clone(),
                    null => [],
                },
            };
            for (let e in decoded) {
                records.push(root.events.SseEventRecord {
                    event: e.event,
                    data: e.data,
                    id: e.id,
                });
            }
            st.sse_responses = records;
        });
    }

    /// (internal) Marks the turn over and releases the SSE connection
    /// behind it, if this stream has one.
    function _finish(self) -> void {
        self._state.with((mut st: _TurnStreamState) -> void throws never {
            st.done = true;
        });
        if let sse: baml.http.SseStream = self._sse {
            sse.close();
        }
        // A stream nobody finalizes still bills; settle it as it ends.
        let _ = self._settled_turn();
    }

    /// (internal) The strict-termination check: a no-op unless this stream required an
    /// explicit terminal event and the stream ended without one, in which case
    /// the truncated turn is reported as the transport failure it is instead of
    /// being passed off as complete. Called on every end-of-stream path.
    function _check_terminal(self) -> void {
        if let provider: string = self._require_terminal {
            let (let saw_terminal, let text) = self._state.with(
                (mut st: _TurnStreamState) -> (bool, string) throws never {
                    (st.saw_terminal, st.text)
                },
            );
            if (!saw_terminal) {
                let partial: string? = if (text == "") { null } else { text };
                throw root.errors.NetworkFailure {
                    status_code: null,
                    provider: provider,
                    detail: `stream ended before the provider's terminal event: the connection closed after ${text.length()} characters of assistant text with no end-of-turn event, so the turn is truncated`,
                    raw_body: partial,
                };
            }
        }
    }

    /// All READY text deltas, or Done when the turn is over. Metadata events
    /// are folded silently; calling next() after Done keeps returning Done.
    ///
    /// Drain-ready-then-deliver: every event already decoded (the wire layer
    /// returns whole batches — everything that queued while the caller was
    /// busy) is returned as ONE batch, and the wire is only pulled when no
    /// deliverable text is in hand. Delta boundaries are preserved — every
    /// element is one provider text delta, so consumers that want each SSE
    /// delta individually iterate the batch. A consumer that keeps up sees
    /// one-element batches; a consumer that falls behind (e.g. a partial
    /// parse slower than the token interval) gets the whole backlog in one
    /// return instead of replaying it delta by delta — the pull-model
    /// equivalent of the legacy engine's latest-snapshot watch channel. A
    /// returned batch is never empty.
    function next(self) -> string[] | Done {
        let ready: string[] = [];
        while (true) {
            let (let is_done, let saw_turn_done, let drained) = self._state.with(
                (mut st: _TurnStreamState) -> (bool, bool, string[]) throws never {
                    if (st.done) {
                        return (true, false, []);
                    }
                    let out: string[] = [];
                    // deliver every decoded event before pulling more from the wire
                    while (st.pcursor < st.pending.length()) {
                        let e = st.pending.at(st.pcursor);
                        st.pcursor += 1;
                        match (e) {
                            let d: TextDelta => {
                                if (
                                    self._wire_call != null
                                        && self._wire_call?.timing?.ttft == null
                                        && st.ttft == null
                                ) {
                                    if let base: baml.time.Instant =
                                        self._ttft_from ?? self._call_started
                                    {
                                        st.ttft = base.elapsed();
                                    }
                                }
                                if (d.text != "") {
                                    st.content_deltas += 1;
                                    st.token_waited = baml.time.Duration.from_nanoseconds(0);
                                }
                                st.text = `${st.text}${d.text}`;
                                out.push(d.text);
                                null
                            },
                            let seen: ContentSeen => {
                                st.content_deltas += 1;
                                st.token_waited = baml.time.Duration.from_nanoseconds(0);
                                null
                            },
                            let m: TurnMeta => {
                                if let s: root.content.StopReason = m.stop_reason {
                                    st.stop_reason = s;
                                }
                                if let u: root.events.Usage = m.usage {
                                    st.usage = _overlay_usage(st.usage, u);
                                }
                                if let model: string = m.resolved_model {
                                    st.resolved_model = model;
                                }
                                null
                            },
                            let d: TurnDone => {
                                st.saw_terminal = true;
                                return (false, true, out);
                            },
                            null => null,
                        };
                    }
                    (false, false, out)
                },
            );
            for (let t in drained) {
                ready.push(t);
            }
            if (is_done) {
                return Done {};
            }
            if (saw_turn_done) {
                self._finish();
                // text decoded ahead of the terminal is delivered
                // now; Done follows on the next call (_done is set).
                if (ready.length() > 0) {
                    return ready;
                }
                return Done {};
            }
            // never block on the wire while holding deliverable text
            if (ready.length() > 0) {
                return ready;
            }
            if let source: EventSource = self._event_source {
                match (source()) {
                    let events: Event[] => {
                        // Pulling again at once would spin; see EventSource.
                        if (events.length() == 0) {
                            baml.sys.panic("an EventSource returned an empty batch");
                        }
                        self._state.with((mut st: _TurnStreamState) -> void throws never {
                            for (let e in events) {
                                st.pending.push(move e);
                            }
                        });
                        null
                    },
                    let done: Done => {
                        self._finish();
                        return done;
                    },
                };
                continue;
            }
            match (self._sse) {
                let sse: baml.http.SseStream => {
                    match (self._pull(sse)) {
                        null => {
                            // end of connection. On a strict stream with no
                            // TurnDone decoded this is a truncated turn, and
                            // _check_terminal throws rather than completing it.
                            self._finish();
                            self._check_terminal();
                            return Done {};
                        },
                        let batch: string => {
                            self._capture_batch(batch);
                            if let decode: (string) -> Event[]
                                throws root.errors.InvokeError = self._decode
                            {
                                let decoded_events = decode(batch);
                                self._state.with((mut st: _TurnStreamState) -> void throws never {
                                    for (let e in decoded_events) {
                                        st.pending.push(move e);
                                    }
                                });
                                null
                            } else {
                                null
                            };
                            null
                        },
                    };
                    null
                },
                null => {
                    // scripted: each chunk is one delta
                    let chunk = self._state.with(
                        (mut st: _TurnStreamState) -> string? throws never {
                            match (self._chunks.at(st.cursor)) {
                                let c: string => {
                                    if (
                                        self._wire_call != null
                                            && self._wire_call?.timing?.ttft == null
                                            && st.ttft == null
                                    ) {
                                        if let base: baml.time.Instant =
                                            self._ttft_from ?? self._call_started
                                        {
                                            st.ttft = base.elapsed();
                                        }
                                    }
                                    st.cursor += 1;
                                    st.text = `${st.text}${c}`;
                                    c
                                },
                                null => null,
                            }
                        },
                    );
                    match (chunk) {
                        let c: string => {
                            return [c];
                        },
                        null => {
                            self._finish();
                            return Done {};
                        },
                    }
                },
            };
        }
    }

    /// Drain the stream and return the completed turn. Safe to call at any
    /// point (including after Done); calling twice returns an equal turn.
    ///
    /// On a strict stream (from_sse's `require_terminal`) that ended without the
    /// provider's terminal event this throws ai.errors.NetworkFailure instead of
    /// returning a turn — the stop_reason default below must never turn a
    /// truncated stream into a `StopReason.Complete` answer.
    function final_turn(self) -> root.ModelTurn {
        while (true) {
            match (self.next()) {
                let d: Done => {
                    break;
                },
                _ => null,
            };
        }
        // next() throws on the truncated path it discovers itself; this also
        // covers a stream finished by some other route (a Done delivered from
        // an already-closed stream) before the terminal event was seen.
        self._check_terminal();
        self._settled_turn()
    }

    /// (internal) The turn, settled once: when the stream finishes, or here when
    /// it ended by another route.
    function _settled_turn(self) -> root.ModelTurn {
        let existing = self._state.with(
            (mut st: _TurnStreamState) -> root.ModelTurn? throws never {
                st.settled.clone()
            },
        );
        if let turn: root.ModelTurn = existing {
            return turn.clone();
        }
        let turn = self._settle();
        self._state.with((mut st: _TurnStreamState) -> void throws never {
            st.settled = turn.clone();
        });
        turn
    }

    /// (internal) Fold the stream into its turn. Runs exactly once per stream
    /// (`_settled_turn`): telemetry charges the usage of the turn's own calls
    /// when it returns, as it does for `ai.Client.invoke`.
    function _settle(self) -> root.ModelTurn {
        let (let text, let stop_reason, let usage, let resolved_model, let ttft, let sse_responses) =
            self._state.with(
                (mut st: _TurnStreamState) -> (
                    string,
                    root.content.StopReason?,
                    root.events.Usage?,
                    string?,
                    baml.time.Duration?,
                    root.events.SseEventRecord[]?,
                ) throws never {
                    (
                        st.text,
                        st.stop_reason,
                        st.usage.clone(),
                        st.resolved_model,
                        st.ttft,
                        st.sse_responses.clone(),
                    )
                },
            );
        let child_turns = self._child_turns.with(
            (mut ct: root.ModelTurn[]) -> root.ModelTurn[] throws never { ct.clone() },
        );
        let turn = root.ModelTurn {
            content: [root.content.Text { text: text }],
            stop_reason: stop_reason ?? root.content.StopReason.Complete,
            calls: [],
            child_turns: child_turns.clone(),
        };
        if let raw_call: root.events.ModelCall = self._wire_call {
            let call = raw_call.clone();
            if (call.timing.ttft == null) {
                call.timing.ttft = ttft;
            }
            if (call.timing.duration == null) {
                if let started: baml.time.Instant = self._call_started {
                    call.timing.duration = started.elapsed();
                }
            }
            if let records: root.events.SseEventRecord[] = sse_responses {
                call.sse_responses = records.clone();
            }
            // As a whole response finishes: the model it named, else the one
            // asked for.
            return root.internal.with_own_call(
                turn,
                call,
                usage,
                self._requested_model,
                resolved_model,
            );
        }
        // A relay answers as the member attempt that succeeded, the last one.
        if (child_turns.length() > 0) {
            let answered = child_turns[child_turns.length() - 1].clone();
            turn.resolved_model = answered.resolved_model;
            turn.requested_model = answered.requested_model;
        }
        turn
    }
}

/// (internal) `base` with every count `next` reports replaced: a provider
/// reports its counts across several events, the latest value of each winning.
function _overlay_usage(base: root.events.Usage?, next: root.events.Usage) -> root.events.Usage {
    root.events.Usage {
        input_tokens: next.input_tokens ?? base?.input_tokens,
        output_tokens: next.output_tokens ?? base?.output_tokens,
        cached_input_tokens: next.cached_input_tokens ?? base?.cached_input_tokens,
        reasoning_tokens: next.reasoning_tokens ?? base?.reasoning_tokens,
        cache_write_input_tokens: next.cache_write_input_tokens ?? base?.cache_write_input_tokens,
        uncached_input_tokens: next.uncached_input_tokens ?? base?.uncached_input_tokens,
    }
}

/// (internal) A configured token deadline, or null when there is none: a zero
/// or negative duration means no limit.
function _token_limit(limit: baml.time.Duration?) -> baml.time.Duration? {
    match (limit) {
        null => null,
        let configured: baml.time.Duration => {
            if (configured.to_nanoseconds() > 0n) {
                configured
            } else {
                null
            }
        },
    }
}

/// (internal) The error for an elapsed token deadline. `timeout_type` is the
/// `LlmTimeoutOptions` field that set it.
function _token_timeout_error(
    limit: baml.time.Duration,
    timeout_type: string,
) -> baml.errors.Timeout {
    let waiting_for = if (timeout_type == "first_token_timeout") {
        "the first content from the model"
    } else {
        "more content from the model"
    };
    baml.errors.Timeout {
        message: `no ${waiting_for} within ${limit.to_milliseconds()}ms (${timeout_type})`,
        duration: limit,
        timeout_type: timeout_type,
    }
}

/// The typed partial-value stream returned by an LLM function's `@stream`
/// projection. This is the one canonical host-stream class; tagged handles carry
/// its FQN across FFI so host bridges do not need to hardcode a namespace.
///
/// Partial and final values share one type: a partial is the declared type parsed
/// from the text received so far.
class _StreamValue<T> {
    value: T,
}

class _StreamError {
    error: root.errors.InvokeError | trace.SpanError | baml.panics.Panic,
}

class _StreamState<T> {
    text: string,
    finished: bool,
    result: _StreamValue<T> | _StreamError | null,
}

class Stream<T> {
    _provider: string,
    _next_text: () -> string? throws root.errors.InvokeError,
    _release: () -> void throws never,
    _span: trace.Span,
    _cache: sap._ParseCache<T>,
    _state: baml.sync.Mutex<_StreamState<T>>,

    /// Return a partial value, or Done at EOF. EOF also settles the final
    /// parse; a final parse error is cached for final(), preserving Done.
    function next(self) -> T | Done {
        let finished = self._state.with(
            (mut st: _StreamState<T>) -> bool throws never { st.finished },
        );
        if (finished) {
            return Done {};
        }
        let caller = trace.current_context();
        self._span.run(() -> {
            _in_context(() -> { self._next() }, $trace = _context_patch(caller))
        }) catch_all_panics (e, context) {
            _ => {
                self._fail(e, context);
                throw e;
            },
        }
    }

    function _next(self) -> T | Done {
        while (true) {
            match ((self._next_text)()) {
                null => {
                    self._state.with((mut st: _StreamState<T>) -> void throws never {
                        st.finished = true;
                    });
                    self._settle() catch (e) {
                        root.errors.ParseFailed => {},
                    };
                    return Done {};
                },
                let s: string => {
                    let text = self._state.with(
                        (mut st: _StreamState<T>) -> string throws never {
                            st.text = st.text + s;
                            st.text
                        },
                    );
                    let parsed: T | sap._NoYield = self._cache
                        ._parse_partial(text) catch (e) {
                            let parse: baml.errors.LlmClient => {
                                throw root.errors.ParseFailed {
                                    provider: self._provider,
                                    raw_output: text,
                                    message: parse.message,
                                };
                            },
                        };
                    match (parsed) {
                        sap._NoYield => {},
                        let p: T => {
                            return p.clone();
                        },
                    }
                },
            }
        }
    }

    /// Drain and return the cached final value, or rethrow the cached error.
    function final(self) -> T {
        let has_result = self._state.with(
            (mut st: _StreamState<T>) -> bool throws never { st.result != null },
        );
        if (has_result) {
            return self._settle();
        }
        let caller = trace.current_context();
        self._span.run(() -> {
            _in_context(
                () -> {
                    while (
                        !self._state.with(
                            (mut st: _StreamState<T>) -> bool throws never { st.finished },
                        )
                    ) {
                        match ((self._next_text)()) {
                            null => {
                                self._state.with((mut st: _StreamState<T>) -> void throws never {
                                    st.finished = true;
                                });
                            },
                            let s: string => {
                                self._state.with((mut st: _StreamState<T>) -> void throws never {
                                    st.text = st.text + s;
                                });
                            },
                        }
                    }
                    self._settle()
                },
                $trace = _context_patch(caller),
            )
        }) catch_all_panics (e, context) {
            _ => {
                self._fail(e, context);
                throw e;
            },
        }
    }

    function _settle(self) -> T {
        let (let existing, let text) = self._state.with(
            (mut st: _StreamState<T>) -> (_StreamValue<T> | _StreamError | null, string)
                throws never
            {
                (st.result.clone(), st.text)
            },
        );
        match (existing) {
            let result: _StreamValue<T> => {
                return result.value.clone();
            },
            let failure: _StreamError => {
                throw failure.error.clone();
            },
            null => {},
        }
        let value = self._parse_final_value(text) catch_all_panics (e, context) {
            _ => {
                self._fail(e, context);
                throw e;
            },
        };
        self._state.with((mut st: _StreamState<T>) -> void throws never {
            st.result = _StreamValue<T> { value: value.clone() };
        });
        self._span.finish(value);
        value
    }

    function _parse_final_value(self, text: string) -> T {
        self._cache._parse_final(text) catch (e) {
            let parse: baml.errors.LlmClient => {
                throw root.errors.ParseFailed {
                    provider: self._provider,
                    raw_output: text,
                    message: parse.message,
                };
            },
        }
    }

    function _fail(
        self,
        error: root.errors.InvokeError | trace.SpanError | baml.panics.Panic,
        context: baml.errors.Context,
    ) -> void {
        let should_release = self._state.with(
            (mut st: _StreamState<T>) -> bool throws never {
                if (st.result == null) {
                    st.finished = true;
                    st.result = _StreamError { error: error.clone() };
                    true
                } else {
                    false
                }
            },
        );
        if (should_release) {
            (self._release)();
            self._span.fail_with_context(error, context);
        }
    }

    implements baml.Cleanup {
        /// Release stream resources and end any still-open tracing lifetime.
        /// Abandonment does not imply cancellation or successful parsing.
        function cleanup(self) -> void throws never {
            self._state.with((mut st: _StreamState<T>) -> void throws never {
                st.finished = true;
            });
            (self._release)() catch_all (e) {
                _ => {
                    self._span.close();
                    throw e;
                },
            };
            self._span.close();
        }
    }
}

/// (internal) Run `body`; its `$trace` layers a context over the current one.
function _in_context<T, E>(body: () -> T throws E) -> T throws E {
    body()
}

/// (internal) A patch that layers `caller`'s context over the span's, so work a
/// stream does for a step keeps the context that step was called in.
function _context_patch(caller: trace.Context) -> trace.Options throws never {
    let metadata: map<string, string | int | float | bool | null> = {};
    for (let (let key, let entry_value) in caller.metadata.entries()) {
        metadata[key] = entry_value;
    }
    trace.context(metadata = metadata, distinct_id = caller.distinct_id)
}

/// One-turn streaming over a spec: render the spec's prompt exactly as the
/// default runner's first turn would, require a streaming-capable client, and
/// return the typed partial stream. The compiler-private `Fn@stream` entry
/// calls this function; host stream helpers reach that companion through the
/// normal bridge.
///
/// Streaming does not run the tool loop yet: a spec with a non-empty toolbox
/// is rejected. The client override is typed as the capability, so passing a
/// non-streaming client fails at the call site; the spec's DEFAULT client is
/// only checked at runtime (ai.errors.StreamingUnsupported when it cannot
/// stream).
//baml:trace_passthrough
function from_spec<T>(
    spec: root.FunctionSpec<T>,
    client: StreamingClient? = null,
    on_event: ((root.events.Event) -> void)? = null,
) -> Stream<T> {
    let selected: StreamingClient = match (client) {
        let s: StreamingClient => s.clone(),
        null => {
            match (spec.default_client) {
                let s: StreamingClient => s.clone(),
                _ => {
                    throw root.errors.StreamingUnsupported {
                        requested_model: spec.default_client.requested_model(),
                    };
                },
            }
        },
    };
    let inputs: map<string, unknown> = {};
    let arguments = spec.arguments();
    for (let (let key, let entry_value) in arguments.entries()) {
        inputs[key] = entry_value;
    }
    inputs["client"] = selected.clone();
    inputs["on_event"] = on_event;
    let span = trace._create_span(
        spec.target(),
        inputs = inputs,
        config = trace._passthrough(),
    );
    span.run(() -> {
        if (!spec.tools().is_empty()) {
            throw baml.errors.InvalidArgument {
                message: `streaming does not run the tool loop yet: ${spec.name()} has a non-empty toolbox`,
            };
        }
        let emit = root.events.guard(on_event);
        let settled = false;
        if let cb: (root.events.Event) -> void throws never = emit {
            cb(root.events.RunStarted {
                spec_name: spec.name(),
                arguments: spec.arguments(),
            });
        }
        let turns = selected.invoke_stream(root.ModelTurnInput {
            prompt: spec.prompt_template,
            journal: root.Journal.new(spec),
            toolbox: spec.tools(),
            output_type: spec.output_type(),
        });
        // A relay has no call of its own until a member answers.
        let provider = turns._wire_call?.resolved_model?.provider ?? "unknown";
        // The host-facing stream is `ai.stream.Stream`. It is provider-agnostic:
        // all it needs is a way to pull the next text delta from TurnStream.
        Stream {
            _provider: provider,
            _next_text: () -> {
                match (turns.next()) {
                    let d: Done => {
                        // Settle: fold the completed turn (this is where the
                        // previously-discarded streamed usage is recovered) and
                        // emit the same events the Agent path emits. The flag
                        // guards re-entry: a listener that pulls this same stream
                        // (e.g. calls final() mid-callback) must not re-settle.
                        if (!settled) {
                            settled = true;
                            if let cb: (root.events.Event) -> void throws never = emit {
                                let turn = turns.final_turn();
                                cb(root.events.AssistantMessage {
                                    content: turn.content.clone(),
                                    resolved_model: turn.resolved_model.clone(),
                                    requested_model: turn.requested_model,
                                });
                                for (let call in turn.all_calls()) {
                                    cb(call);
                                }
                            }
                        }
                        null
                    },
                    let batch: string[] => batch.join(""),
                } catch_all (e) {
                    _ => throw root.errors.normalize(e),
                }
            },
            _release: () -> {
                turns._finish();
            },
            _span: span,
            _cache: sap._new_parse_cache<T>() catch (e) {
                let err: baml.errors.ParseError => {
                    throw baml.errors.InvalidArgument {
                        message: err.message,
                    };
                },
            },
            _state: baml.sync.Mutex.new(_StreamState<T> {
                text: "",
                finished: false,
                result: null,
            }),
        }
    }) catch_all_panics (e, context) {
        _ => {
            span.fail_with_context(e, context);
            throw e;
        },
    }
}
