/// Collapse a client's `ai.Credential?` option to the value to put on the
/// wire, reading the environment at REQUEST time (never at construction).
///
///   * a literal string resolves to itself, unless it is blank — a
///     whitespace-only credential is treated as "not configured" so the rest of
///     the chain can supply one;
///   * a `baml.env.Ref` resolves to `ref.get()` — `null` when the named
///     variable is unset, which lets the caller continue down its own chain (or
///     raise the same error it raises for an unconfigured option);
///   * `null` falls back to `env_fallback`, the provider's canonical variable
///     name, looked up with `baml.env.get`. A `null` `env_fallback` means the
///     provider has no canonical variable and the result is `null`.
///
/// A BLANK value is "not configured" at EVERY rung, not just the literal one:
/// `export OPENAI_API_KEY=` otherwise resolved to `""` and every client built
/// `Authorization: Bearer ` — a provider 401 in place of the local "no
/// credential configured" error the same client raises when the variable is
/// absent entirely. The two spellings of "I did not set this" now behave alike.
///
/// This IS the whole chain a client needs: explicit credential (a literal or an
/// `env.NAME` ref) → the provider's canonical variable (`env_fallback`).
function resolve_credential(cred: root.Credential?, env_fallback: string?) -> string? {
    own explicit: string? = match (cred) {
        borrow literal: string => root.internal._configured(literal),
        borrow named: baml.env.Ref => root.internal._configured(named.get() ?? ""),
        null => null,
    };
    if own value: string = explicit {
        return value;
    }
    if borrow fallback: string = env_fallback {
        return root.internal._configured(baml.env.get(fallback) ?? "");
    }
    null
}

/// Scrub credentials out of free text before it becomes an
/// `ai.errors.Failure.detail` or a captured request's URL, replacing them
/// with `REDACTED`: in every URL its userinfo, fragment and the value of each
/// credential-named query parameter (`key=`, `api_key=`, `access_token=`,
/// `X-Amz-Signature=`, `sig=`, …), and outside a URL the value of each
/// credential-named assignment (`api_key=…`, `api_key="…"`,
/// `"api_key": "…"`, `Authorization: Bearer …`). Other values, such as
/// `api-version=`, are kept, so a credential under a name that does not look
/// like one is not caught.
function redact_url_secrets(text: string) -> string {
    root.internal._sanitize_text(text)
}

/// The failure for a request whose transport failed before any response
/// arrived, from the `baml.errors.Io` the HTTP call raised. Its message can
/// name the request URL, so it is passed through `redact_url_secrets`.
function transport_failure(provider: string, error: baml.errors.Io) -> root.errors.NetworkFailure {
    root.errors.NetworkFailure {
        status_code: null,
        provider: provider,
        detail: `transport failed before a response arrived: ${redact_url_secrets(error.message)}`,
        raw_body: null,
    }
}

/// The failure for a `baml.http.send_sse` call that could not open its stream.
///
/// `send_sse` rejects a non-2xx response itself, with a `baml.errors.Io` whose
/// message is "SSE request failed with status N: body". The status is recovered
/// and classified by `ai.errors.classify_http`, as for a unary request, so a
/// 400 or 401 is never a retry-safe `NetworkFailure`, and the body is kept as
/// the provider sent it. Any other `Io` is a `transport_failure`.
function sse_failure(provider: string, error: baml.errors.Io) -> root.errors.Failure {
    own marker = "SSE request failed with status ";
    if (error.message.starts_with(marker)) {
        own rest = error.message.slice(marker.length(), error.message.length());
        if own separator: int = rest.index_of(":") {
            own status = baml.Int.parse(rest.slice(0, separator).trim()) catch_all (e) {
                _ => 0,
            };
            if (status > 0) {
                return root.errors.classify_http(
                    provider,
                    status,
                    rest.slice(separator + 1, rest.length()).trim(),
                );
            }
        }
    }
    transport_failure(provider, error)
}

/// Sanitize request headers before a request snapshot rides an
/// `ai.events.ModelCall`: the value of each credential-named header
/// (`authorization`, `x-api-key`, an APIM `ocp-apim-subscription-key`,
/// `x-amz-security-token`, `cookie`, …) is replaced with `REDACTED`, and the
/// rest are kept. Unlike previews, the request `invoke` actually sends DOES
/// carry auth headers. Names are kept.
function redact_request_headers(headers: map<string, string>) -> map<string, string> {
    own out: map<string, string> = {};
    for (own (name, value) in headers.entries()) {
        own _ = out.set(name, root.internal._sanitize_request_header(name, value));
    }
    out
}

/// The environment variables a credential chain consulted, as a readable list,
/// for the "no credential configured" error a client raises when the whole
/// chain came back empty.
///
/// The point is the `Ref` arm: `api_key = env.MY_KEY` pointing at an UNSET
/// variable resolves to `null` and falls through to the rest of the chain, so
/// without this the error would name only the provider's canonical variable and
/// never mention the one the caller actually asked for. Values are never
/// included — only names.
function credential_sources(cred: root.Credential?, canonical_env: string?) -> string {
    own names: string[] = [];
    if borrow named: baml.env.Ref = cred {
        names.push(named.name);
    }
    if borrow canonical: string = canonical_env {
        names.push(canonical);
    }
    if (names.length() == 0) {
        "(no environment variable was named)"
    } else {
        names.join(", ")
    }
}

/// A note for an error raised after a client moved past credential options
/// that were configured as `env.NAME` but read nothing: such an option counts
/// as not configured (see `resolve_credential`), so the error comes from a
/// later source and would not otherwise mention it. `options` maps each
/// option's name to its value. Empty when no option is affected. Only
/// variable names are included, never values.
function unset_credentials_note(options: map<string, root.Credential?>) -> string {
    own unset: string[] = [];
    for (own (option, entry_value) in options.entries()) {
        if borrow named: baml.env.Ref = entry_value {
            if (resolve_credential(named, null) == null) {
                unset.push(`${option} (env.${named.name})`);
            }
        }
    }
    if (unset.length() == 0) {
        ""
    } else {
        ` (unset or blank, so not used: ${unset.join(", ")})`
    }
}

/// Send, classify non-2xx via `ai.errors.classify_http`, decode the body as T.
/// T = json-shaped envelope class; unknown fields are ignored by the decoder.
/// The request runs under its own `timeout` and `connect_timeout` (see
/// `baml.http.Request`); a client puts its `ai.LlmTimeoutOptions` there.
function send_as<T>(req: baml.http.Request, provider: string) -> T {
    own resp = baml.http.send(req) catch_all (e) {
        own timeout: baml.errors.Timeout => throw timeout,
        borrow io: baml.errors.Io => throw transport_failure(provider, io),
        _ => throw e,
    };
    own text = resp.text() catch_all (e) {
        own timeout: baml.errors.Timeout => throw timeout,
        _ => {
            throw root.errors.NetworkFailure {
                status_code: null,
                provider: provider,
                detail: "the response body could not be read completely",
                raw_body: null,
            };
        },
    };
    if (!resp.ok()) {
        throw root.errors.classify_http(provider, resp.status_code, text, headers = resp.headers);
    }
    baml.json.decode<T>(text) catch_all (e) {
        borrow parse => {
            throw root.errors.InvalidResponse {
                provider: provider,
                message: parse.to_string(),
                raw_body: text,
                status_code: resp.status_code,
            };
        },
    }
}

/// `send_as_with_wire`'s result: the decoded envelope plus the wire record.
class SentAs<T> {
    value: T,
    call: root.events.ModelCall,
}

/// Same contract as `send_as`, plus the ModelCall record billed to `model`;
/// its `usage` and resolved model are the caller's to fill once it decodes the
/// response (`ai.internal.with_own_call`). On a non-2xx or transport failure
/// this still throws the same classified error `send_as` throws — composite
/// clients build failed attempts from the error itself (`_failed_attempt`),
/// so no record accompanies a throw. `capture_wire`
/// gates the request/response bodies; status, headers, and timing are always
/// recorded. The request's URL and headers are redacted
/// (`redact_url_secrets`, `redact_request_headers`) before storing; bodies are
/// stored as sent and received.
function send_as_with_wire<T>(
    req: baml.http.Request,
    model: root.events.ModelKey,
    capture_wire: bool = true,
) -> SentAs<T> {
    own provider = model.provider;
    own started = baml.time.Instant.now();
    own resp = baml.http.send(req) catch_all (e) {
        own timeout: baml.errors.Timeout => throw timeout,
        borrow io: baml.errors.Io => throw transport_failure(provider, io),
        _ => throw e,
    };
    own text = resp.text() catch_all (e) {
        own timeout: baml.errors.Timeout => throw timeout,
        _ => {
            throw root.errors.NetworkFailure {
                status_code: null,
                provider: provider,
                detail: "the response body could not be read completely",
                raw_body: null,
            };
        },
    };
    if (!resp.ok()) {
        throw root.errors.classify_http(provider, resp.status_code, text, headers = resp.headers);
    }
    own value = baml.json.decode<T>(text) catch_all (e) {
        borrow parse => {
            throw root.errors.InvalidResponse {
                provider: provider,
                message: parse.to_string(),
                raw_body: text,
                status_code: resp.status_code,
            };
        },
    };
    own elapsed = started.elapsed();
    own call = root.events.ModelCall {
        resolved_model: model.clone(),
        usage: null,
        timing: root.events.Timing {
            start_time: own started,
            duration: own elapsed,
            ttft: null,
        },
        http_request: if (capture_wire) {
            baml.http.Request {
                method: req.method,
                url: redact_url_secrets(req.url),
                headers: redact_request_headers(req.headers),
                body: req.body,
            }
        } else {
            null
        },
        http_response: root.events.HttpResponse {
            status: resp.status_code,
            headers: resp.headers.clone(),
            body: if (capture_wire) { text } else { null },
        },
        sse_responses: null,
    };
    SentAs {
        value: own value,
        call: own call,
    }
}

/// The return type's schema as prompt text, in the standard dialect —
/// exactly what ${ctx.output_format()} renders in an LLM function block.
function render_output_format(t: reflect.Type) -> string throws reflect.errors.CompilationError {
    root.internal.validate_output_type(t);
    root.internal.render_output_format(t)
}

/// Provider-neutral media payload after resolving, when requested, ordinary
/// HTTP(S) URLs. Google Cloud `gs://` URLs remain URLs.
class ResolvedMedia {
    url: string?,
    base64: string?,
    mime_type: string,
}

/// Resolve BAML media for provider request lowering. This mirrors the media
/// resolution pass in `sys_llm`: content the value holds is used, and URL
/// fetching is selected by the provider. A URL the provider takes as is is
/// never fetched, and content already loaded from a URL is sent only to a
/// provider that wants bytes.
function resolve_media(media: baml.media.Media, fetch_url: bool) -> ResolvedMedia {
    root.internal._resolve_media_content(
        media.url(),
        root.internal._held_base64(media, fetch_url),
        media.effective_mime_type(),
        fetch_url,
    )
}

/// Resolve media for a request preview without fetching a URL. Existing base64
/// and `data:` payloads are preserved; provider-specific renderers decide
/// whether an ordinary URL is supported on their wire form.
function resolve_media_preview(media: baml.media.Media) -> ResolvedMedia {
    root.internal._resolve_media_preview_content(
        media.url(),
        root.internal._held_base64(media, false),
        media.effective_mime_type(),
    )
}

/// Deep-merge a client's `request_body` passthrough into its serialized
/// request. Call this as the LAST step of building the wire body:
///
///     let body = baml.json.from(typed_request);
///     let merged = ai.wire.merge_request_body(body, c.request_body);
///     baml.json.stringify(merged)
///
/// Maps merge recursively, a `null` override value DELETES that key (the
/// engine's removal contract — `{"max_tokens": null}` removes the default the
/// client injected), and every other value replaces wholesale. A `null`
/// `overrides` means "no passthrough configured" and returns `base` unchanged;
/// it never deletes the whole body.
function merge_request_body(base: baml.json.json, overrides: baml.json.json?) -> baml.json.json {
    match (overrides) {
        null => root.internal._clone_json(base),
        _ => root.internal._merge_json(base, overrides),
    }
}

// ---------------------------------------------------------------------------
// Journal sanitization (PLAN P0.6).
//
// The replay hazards every provider shares, fixed once instead of four times.
// pi-ai's `transform-messages.ts` is the reference behavior; what the BAML
// journal can express is a subset, and the differences are called out here
// because they are load-bearing for anyone porting the rest of pi's rules:
//
//   * ERRORED/ABORTED TURNS. `ai.Journal` has no errored-turn marker: a client
//     failure is THROWN as an `ai.errors.Failure`, so a turn that died on the
//     wire never reaches the log at all (`ai.Agent._attempt_turn` appends the
//     AssistantMessage only after `invoke` returns). The residue such a turn
//     CAN leave — an AssistantMessage carrying nothing replayable — is dropped
//     by the empty-turn rule below. The runner's repair loop is deliberately
//     NOT touched: a turn whose answer failed to parse is committed together
//     with the correction UserMessage, and the model needs to see both.
//   * REASONING SIGNATURES. `ai.content.Reasoning` is a readable summary with
//     no signature/encrypted-payload field, so there is no signature to strip
//     and no redacted variant to detect. What IS keyed on identity: reasoning
//     produced by a DIFFERENT client is dropped, since replaying one
//     model's thinking to another is what the signature would have guarded.
//   * TOOL-CALL ID REWRITING (pi's per-API `normalizeToolCallId`) is not done
//     here: the id shape a provider accepts is that provider's business, and
//     rewriting ids centrally would desynchronize them from the journal.
//
// Client identity is the provider of `ai.events.AssistantMessage.resolved_model`
// plus its `requested_model`, which the runner copies from the answering
// turn. The requested model, not the resolved one, because a client knows only
// what it asks for; a model switch inside one provider still counts as a
// different client, like pi's provider+api+model comparison.

// ---------------------------------------------------------------------------
// Content blocks on the wire. Every turn a client lowers — a rendered prompt
// message, a journal user turn, a tool result, a model turn — is a list of
// `root.content.Block`, so each client has ONE lowering path per block
// kind and declares, beside it, what it does with each kind at each position:
//
//   Accept   lower natively at that position;
//   Degrade  keep the text in place and move the media into one `user` turn
//            after the run of tool results it came from (`degrade_tool_media`
//            below) — lowering stays pure, the journal keeps the original
//            event;
//   Reject   a typed client error before any request is sent.

/// A rendered prompt message's parts as content blocks: a `string` part is
/// `Text`, a media part is `Media` with null provenance. The rendered prompt
/// then lowers through the same path as the journal's turns.
///
/// A `ai.CacheDelimiter` is dropped, and the text on either side of it is
/// joined back into one `Text` block, so a client that lowers these blocks
/// sends exactly what it would send for the same prompt without the
/// `${cache(...)}`. A client whose wire has a cache marker lowers
/// `prompt_parts(message)` instead.
function prompt_blocks(message: root.PromptMessage) -> root.content.Block[] {
    own out: root.content.Block[] = [];
    // True right after a dropped delimiter: text that follows continues the
    // `Text` block before the delimiter rather than starting a new one.
    own rejoin = false;
    for (borrow part in message.parts) {
        match (part) {
            borrow text: string => {
                own joined = false;
                if (rejoin && out.length() > 0) {
                    own combined: string? = if borrow last: root.content.Text = out[out.length() - 1]
                    {
                        `${last.text}${text}`
                    } else {
                        null
                    };
                    if own merged: string = combined {
                        out[out.length() - 1] = root.content.Text { text: merged };
                        joined = true;
                    }
                }
                if (!joined) {
                    out.push(root.content.Text { text: text });
                }
                rejoin = false;
                null
            },
            borrow media: root.MediaPart => {
                out.push(root.content.Media {
                    media: root.internal._clone_media_part(media),
                    provider_id: null,
                    revised_prompt: null,
                });
                rejoin = false;
                null
            },
            borrow delimiter: root.CacheDelimiter => {
                rejoin = true;
                null
            },
        };
    }
    out
}

/// A rendered prompt message's parts for a client that SENDS cache delimiters:
/// the same parts as `message.parts`, with each delimiter made a clean
/// boundary between two content blocks.
///
///   * Text directly before a delimiter is end-trimmed and text directly after
///     one is start-trimmed, and a part left empty is dropped — the treatment
///     text around a media part already gets. The marker sits between two
///     blocks on the wire, so the whitespace that separated them in the
///     template has no block to belong to.
///   * A delimiter whose `args` is null (`${cache()}`) takes
///     `default_cache_args`, which the caller passes from its client's
///     `default_cache_args()`. The delimiter returned carries the resolved
///     value, so the caller never sees a null `args`.
///   * When that default is null too, the delimiter is removed and the text
///     around it is joined, untrimmed: there is nothing to send for it, so it
///     is as if it had not been written.
///
/// What the caller does with a delimiter is its own business (a sibling block,
/// a field on the block before); the positions are as written, and so is every
/// `args` that was not null.
function prompt_parts(
    message: root.PromptMessage,
    default_cache_args: baml.json.json = null,
) -> root.PromptPart[] {
    own out: root.PromptPart[] = [];
    // True right after a delimiter that is kept: the next text is start-trimmed.
    own trim_next = false;
    // True right after a delimiter that is removed: the next text continues
    // the text before it.
    own rejoin = false;
    for (borrow part in message.parts) {
        match (part) {
            borrow text: string => {
                own piece = if (trim_next) { text.trim_start() } else { text };
                own joined = false;
                if (rejoin) {
                    own last: string? = if (borrow s: string = out.at(out.length() - 1)) {
                        s
                    } else {
                        null
                    };
                    if (own last_str: string = last) {
                        own _ = out.pop();
                        out.push(`${last_str}${piece}`);
                        joined = true;
                    }
                }
                if (!joined && piece != "") {
                    out.push(piece);
                }
                trim_next = false;
                rejoin = false;
                null
            },
            borrow media: root.MediaPart => {
                out.push(root.internal._clone_media_part(media));
                trim_next = false;
                rejoin = false;
                null
            },
            borrow delimiter: root.CacheDelimiter => {
                own args = if (delimiter.args == null) {
                    root.internal._clone_json(default_cache_args)
                } else {
                    root.internal._clone_json(delimiter.args)
                };
                if (args == null) {
                    rejoin = !trim_next;
                } else {
                    own last: string? = if (borrow s: string = out.at(out.length() - 1)) {
                        s
                    } else {
                        null
                    };
                    if (own last_str: string = last) {
                        own _ = out.pop();
                        own trimmed = last_str.trim_end();
                        if (trimmed != "") {
                            out.push(trimmed);
                        }
                    }
                    out.push(root.CacheDelimiter { args: own args });
                    trim_next = true;
                    rejoin = false;
                }
                null
            },
        };
    }
    out
}

/// The name of the tool a journal call id belongs to: the `ToolUse` block in
/// the assistant turn that issued it. Null for an id no assistant turn issued.
function tool_name(j: root.Journal, id: string) -> string? {
    for (borrow event in j.entries()) {
        if borrow assistant: root.events.AssistantMessage = event {
            for (borrow block in assistant.content) {
                if borrow use: root.content.ToolUse = block {
                    if (use.id == id) {
                        return use.name;
                    }
                }
            }
        }
    }
    null
}

/// Degrade, as a journal rewrite. A client that carries only some media
/// kinds inside a tool result (`carries`, by `kind()`) lowers the copy of `j`
/// this returns: every other media block has left its result and, behind a
/// one-line note naming the tool, forms ONE `user` turn after the LAST result
/// of the same assistant turn. The results of one turn stay contiguous (Chat
/// Completions, Converse and Responses all reject a `user` message between
/// two of them), `Text` stays where it was, and a result left with no text
/// keeps the `[audio]`-style placeholder so no client sends an empty result.
/// Lowering stays pure: the caller's journal is untouched and the trace still
/// shows the original events.
function degrade_tool_media(j: root.Journal, carries: string[]) -> root.Journal {
    own out: root.events.Event[] = [];
    own attached: root.content.Block[] = [];
    for (borrow event in j.entries()) {
        match (event) {
            borrow completed: root.events.ToolCompleted => {
                own inline: root.content.Block[] = [];
                own moved: root.content.Block[] = [];
                for (borrow block in completed.content) {
                    match (block) {
                        borrow text: root.content.Text => {
                            inline.push(root.content.Text { text: text.text });
                            null
                        },
                        borrow media: root.content.Media => {
                            own cloned = root.content.Media {
                                media: root.internal._clone_media_part(media.media),
                                provider_id: media.provider_id,
                                revised_prompt: media.revised_prompt,
                            };
                            if (carries.includes(media.kind())) {
                                inline.push(own cloned);
                            } else {
                                moved.push(own cloned);
                            }
                            null
                        },
                    };
                }
                if (moved.length() > 0) {
                    if (inline.length() == 0) {
                        inline.push(root.content.Text {
                            text: root.content.text(moved),
                        });
                    }
                    own tool = tool_name(j, completed.id) ?? completed.id;
                    attached.push(root.content.Text {
                        text: "attached from the result of tool `" + tool + "`",
                    });
                    for (own block in moved) {
                        attached.push(own block);
                    }
                }
                out.push(root.events.ToolCompleted {
                    id: completed.id,
                    content: own inline,
                });
                null
            },
            borrow failed: root.events.ToolFailed => {
                out.push(root.events.ToolFailed {
                    id: failed.id,
                    message: failed.message,
                });
                null
            },
            _ => {
                if (attached.length() > 0) {
                    own flushed = attached.take_all();
                    out.push(root.events.UserMessage {
                        content: own flushed,
                        metadata: {},
                    });
                }
                out.push(event.clone());
                null
            },
        };
    }
    if (attached.length() > 0) {
        out.push(root.events.UserMessage {
            content: own attached,
            metadata: {},
        });
    }
    root.Journal { log: own out }
}

/// Make one run's journal safe to replay to a client of `provider` asking for
/// `requested_model`, and return the sanitized copy. Every client should lower
/// `ai.wire.sanitize_for_client(input.journal, provider, self.requested_model())`
/// instead of `input.journal`. The rules, in the order they apply per event:
///
///  1. An assistant turn from a DIFFERENT provider or requested model loses its
///     `ai.content.Reasoning` blocks: one model's thinking is not replayable
///     to another (and providers that check reasoning signatures reject it).
///  2. Empty and whitespace-only `ai.content.Text` blocks are dropped from
///     assistant turns.
///  3. An assistant turn left with no blocks at all is dropped entirely —
///     the reasoning-only turn that lowers to `content: []` and makes
///     Anthropic 400, and the same shape an aborted turn leaves behind.
///     Such a turn never has tool calls, so nothing is orphaned by dropping it.
///  4. A tool call with no `ToolCompleted`/`ToolFailed` before the next
///     assistant or user message (or before the end of the journal) gets a
///     synthesized `ToolFailed { message: "No result provided" }`, because
///     most APIs reject a tool call that was never answered.
///
/// Journal-only events (`RunStarted`, `ToolRequested`, `FinalProduced`)
/// pass through untouched — clients skip them anyway — and,
/// like the clients' own lowering, they never close an open tool-result group.
/// Nothing here mutates the journal it is given.
function sanitize_for_client(
    j: root.Journal,
    provider: string,
    requested_model: string,
) -> root.Journal {
    own out: root.events.Event[] = [];
    own pending: string[] = [];
    for (borrow event in j.entries()) {
        match (event) {
            borrow assistant: root.events.AssistantMessage => {
                root.internal._flush_orphaned_calls(mut out, mut pending);
                own same_model = assistant.resolved_model?.provider == provider
                    && assistant.requested_model == requested_model;
                own blocks = root.internal._wire_blocks(assistant.content, same_model);
                if (blocks.length() > 0) {
                    for (borrow block in blocks) {
                        if borrow use: root.content.ToolUse = block {
                            pending.push(use.id);
                        }
                    }
                    own resolved = if borrow rm: root.events.ModelKey = assistant.resolved_model {
                        rm.clone()
                    } else {
                        null
                    };
                    out.push(root.events.AssistantMessage {
                        content: own blocks,
                        resolved_model: own resolved,
                        requested_model: assistant.requested_model,
                    });
                    null
                } else {
                    null
                };
                null
            },
            borrow user: root.events.UserMessage => {
                root.internal._flush_orphaned_calls(mut out, mut pending);
                out.push(user.clone());
                null
            },
            borrow completed: root.events.ToolCompleted => {
                root.internal._resolve_pending_call(mut pending, completed.id);
                out.push(completed.clone());
                null
            },
            borrow failed: root.events.ToolFailed => {
                root.internal._resolve_pending_call(mut pending, failed.id);
                out.push(root.events.ToolFailed {
                    id: failed.id,
                    message: failed.message,
                });
                null
            },
            _ => {
                out.push(event.clone());
                null
            },
        };
    }
    root.internal._flush_orphaned_calls(mut out, mut pending);
    root.Journal { log: own out }
}
